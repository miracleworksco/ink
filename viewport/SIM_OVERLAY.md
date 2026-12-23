# SimOverlay: Unified Plugin-to-Viewer Visualization Contract

The viewer uses one overlay format for **Ink Sim FEA/Thermal**, **Ink Verify**, **Ink Flow**, **Ink Slicer** and **Ink CAM**. Both native `wgpu` and WebGPU target 60–120 FPS.

## 1. Design Principles

1. **Zero cost when inactive.** When no overlay is active, the viewport dispatches **zero** extra GPU passes, adds **zero** bindings to the raytracer (`eye` / `sheets` / `lamp` / `ao` / `shade`), and renders **zero** HUD chrome. Resting and moving FPS are untouched.
2. **Instant live interactivity.** Overlays composite in lightweight post-passes against the raytracer's existing G-buffer (`gbuf`: world hit distance `t`, surface normal `n`, instance ID `inst`, direct lamp shadow & short-range AO byte `sun`) and `Lit` uniform. Switching colormaps, adjusting min/max bounds, or clicking checks requires zero re-raytracing.
3. **Real studio lighting preserved.** Surface colormaps are shaded using the viewport's **actual** `Lit` uniform (`lit.sun`, `lit.sky_e`, `lit.exposure`, `lit.slice`) and **exact** `curve(c * lit.exposure)` tone curve (hue-preserving Narkowicz ACES + sRGB encode), plus real Schlick Fresnel GGX specular (`f0 = 0.04`). Switching between `Lightbox`, `Dark`, and `Workshop` studios automatically adapts the overlay lighting so it never glows against a dark studio, and near-black ends of `Inferno` still catch studio specular highlights to preserve 3D curvature.
4. **Calibrated section-slice cut caps.** Because `gbuf` records exact world hits `P = eye + d * t` including `SlicePlane` cut caps, sampling the 3D scalar volume at `P` reveals interior stress, temperature, velocity, or pressure automatically. Cut-cap pixels (identified via `lit.slice` plane proximity & normal alignment) are rendered flat at calibrated colorbar luminance so readings on a cut face match the colorbar 1:1.
5. **Every pixel motivated (zero UI slop).** No glassmorphism cards, no rounded status pills, no pulsing badges, no decorative eyebrows, no unmotivated animation. A single quiet scientific colorbar appears **only** while a scalar field overlay is visible.

## 2. The Three GPU Primitives

Every plugin emits one shared `SimOverlay` payload (all 3D coordinates in world millimetres, `f32`):

```rust
pub struct SimOverlay {
    pub id: String,
    pub title: String,                        // Short human label, e.g. "Temperature", "Von Mises Stress"
    pub visible: bool,
    pub scalar: Option<ScalarFieldOverlay>,   // Primitive 1: Surface / Cut-Cap Colormap
    pub vectors: Vec<VectorOverlay>,          // Primitive 2a: 3D Arrows (loads, reactions, heat flux)
    pub polylines: Vec<PolylineOverlay>,      // Primitive 2b: Streamlines, Ribbons, Toolpaths
    pub witnesses: Vec<WitnessOverlay>,       // Primitive 3: Check / Failure Highlights + Focus
}
```

### Primitive 1: `ScalarFieldOverlay` (Surface & Cut-Cap Colormaps)

```rust
pub enum Colormap {
    Viridis,   // Default sequential: perceptually uniform, colorblind-safe (stress, displacement, speed)
    Inferno,   // Perceptually uniform thermal / heat ramp
    Coolwarm,  // Diverging blue-neutral-red around `center` (signed pressure, clearance, delta-T)
    Turbo,     // High-contrast engineering diagnostic ramp (non-uniform; opt-in, not default)
}

pub struct ScalarVolume {
    pub origin_mm: [f32; 3],   // World mm of voxel (0, 0, 0) minimum corner
    pub step_mm: [f32; 3],     // Positive voxel spacing (dx, dy, dz) in mm
    pub dims: [u32; 3],        // Grid dimensions [nx, ny, nz]; 1-voxel-thick axes clamp cleanly to index 0
    pub values: Vec<f32>,      // Length nx * ny * nz (x + nx*(y + ny*z)); NaN = outside / no data
}

pub struct ScalarFieldOverlay {
    pub units: String,                         // e.g. "°C", "MPa", "m/s", "mm"
    pub min: f32,
    pub max: f32,
    pub center: Option<f32>,                   // Diverging midpoint for Coolwarm (defaults to 0.0 when in range)
    pub colormap: Colormap,
    pub opacity: f32,                          // Default 1.0 (unshifted readout; <1.0 blends with studio material)
    pub volume: Option<ScalarVolume>,          // Trilinear 3D field (outer surfaces + slice caps)
    pub part_values: BTreeMap<String, f32>,    // Optional per-part scalar map (e.g. safety factor / thin-wall min)
    pub part_filter: Vec<String>,              // Empty = all parts; non-empty = restrict colormap to matching prefixes
}
```

**Robust sampling & edge cases:**
- **Boundary-clean trilinear interpolation:** For each hit `P`, map axis `k` to `u_k = (dims[k] == 1) ? 0.0 : clamp((P_k - origin_k) / step_k - 0.5, 0.0, dims[k] - 1.0)`. Weight only finite (non-`NaN`) corners among the 8 neighbors and renormalize by `sum_w`.
- **All-`NaN` neighborhood or outside domain:** Keep the original pixel unchanged.
- **Degenerate range (`min == max` or non-finite):** Clamp normalized `t` safely to `0.5`, never `NaN`.
- **Diverging `Coolwarm`:** When `center` is set (default `0.0` if `min < 0 < max`), map `[min, center] → [0.0, 0.5]` and `[center, max] → [0.5, 1.0]` so zero always lands on neutral light grey.
- **Multiple visible scalar overlays:** The last visible overlay in the active stack with `scalar.is_some()` drives both surface sampling and the colorbar (deterministic, zero stacked colorbars).

### Primitive 2: `VectorOverlay` & `PolylineOverlay` (Arrows, Streamlines, Toolpaths)

```rust
pub struct VectorOverlay {
    pub origin_mm: [f32; 3],
    pub vector_mm: [f32; 3],       // Direction & display length in mm
    pub color: [f32; 3],           // sRGB [0..1]
}

pub struct PolylineOverlay {
    pub points_mm: Vec<[f32; 3]>,  // World mm vertices (supports 100k+ segments for CAM/slicer toolpaths)
    pub values: Vec<f32>,          // Empty = uniform `color`; len == points = mapped via `colormap` & `[min, max]`
    pub colormap: Colormap,
    pub min: f32,
    pub max: f32,
    pub color: [f32; 3],           // Uniform fallback sRGB color
    pub radius_mm: f32,            // Tube half-width in mm
    pub directed: bool,            // Static directional chevrons/ticks along path (default false)
    pub animated: bool,            // Explicit live-playback flow pulse only (default false)
}
```

- **Vectors** reuse the existing reversed-Z instanced `arrows.wgsl` pipeline (solid in front of geometry, `0.28` alpha X-ray behind occluding parts).
- **Polylines** render as depth-tested screen-aligned shaded capsules in a two-pass depth-prepass + equal-depth composite against `gbuf`, scaling cleanly to 100k+ segments for real CAM and slicer toolpaths. Static by default; direction shown via static ticks/chevrons unless explicit playback animation is requested.

### Primitive 3: `WitnessOverlay` (Check & Failure Highlights + Camera Focus)

```rust
pub enum WitnessSeverity {
    Error,    // Clash, gouge, failing requirement: crimson (#C92A2A), solid ring
    Warning,  // Near clearance, thin wall, overhang: ochre (#C47B14), 8-dash ring
    Info,     // Measurement witness, peak probe: steel-cyan (#26A6C8), 12-dot ring
}

pub enum WitnessGeometry {
    Point { at_mm: [f32; 3] },
    Segment { a_mm: [f32; 3], b_mm: [f32; 3] },
}

pub struct FocusTarget {
    pub target_mm: [f32; 3],
    pub radius_mm: f32,
    pub direction: Option<[f32; 3]>, // Preferred view normal; None keeps current camera angle (or iso)
}

pub struct WitnessOverlay {
    pub id: String,
    pub label: String,               // Concise title, e.g. "bracket ↔ bolt (−0.42 mm)"
    pub detail: String,              // Exact measurement / verdict
    pub severity: WitnessSeverity,
    pub geometry: WitnessGeometry,
    pub radius_mm: f32,              // Exact problem region radius on surface
    pub parts: Vec<String>,          // Involved part prefixes (restricts surface tint so thin walls don't bleed)
    pub camera_focus: Option<FocusTarget>,
}
```

**High-contrast, non-slop visual treatment:**
- **Constant screen-space unfilled SDF reticle:** Witness highlights project cleanly into screen pixels as an unfilled precision ring + pinpoint center dot (`1.65 px` core over a `2.85 px` contrasting halo: dark `#12141A` on light studios, light `#F5F7FC` on dark studios), never filling or distorting underlying colormap readouts. Occluded interior witnesses stay visible via X-ray attenuation (`0.78` alpha).
- **Shape + color severity encoding:** `Error` renders a continuous **solid** ring, `Warning` renders **8 rounded circular-arc dashes**, and `Info` renders **12 evenly-spaced circular dots**, distinguishing severity independent of color vision.
- **3D witness caliper:** `Segment { a_mm, b_mm }` renders a depth-tested connector + endpoint ticks (`0.48` X-ray alpha when occluded behind housing walls so internal clashes are immediately visible).
- **FOV-aware camera focus:** `focus_witness(id)` computes `distance = max(radius_mm / (0.28 * tan(fov / 2)), max(2.0, model_radius * 0.04))` along `direction` (or the current camera view direction when `direction` is `None`, falling back to canonical iso `(-55°, 30°)`).

## 3. Minimal Scientific Colorbar HUD

Shown **only** when the active overlay stack has a visible `ScalarFieldOverlay`.

- **Placement:** Bottom-right inset (`20 px`), clear of the model silhouette.
- **Geometry:** Vertical ramp (`10 px × 160 px`) with a `1 px` hairline frame (`14%` ink opacity).
- **Ticks & Typography:**
  - Title + units above the ramp (`Temperature (°C)`, `Von Mises (MPa)`).
  - 3–5 clean, rounded `nice_ticks` along the ramp with uniform decimal precision and true Unicode minus signs (`−`, U+2212), never raw arbitrary midpoints.
  - Adapts automatically to studio polarity: dark ink (`#1A1D21`) on `Lightbox` / `Workshop`, light ink (`#E6E9EE`) on `Dark`. Zero opaque card or blur box behind the bar.

## 4. Producer Mapping

| Producer | Scalar Field | Vectors / Polylines | Witnesses |
| :--- | :--- | :--- | :--- |
| **`sim` Structural FEA** | `ScalarVolume` von Mises (MPa) or displacement (mm) (`Viridis`) | Applied loads + support reaction `VectorOverlay`s | Peak stress / failing safety-factor `Point` + `FocusTarget` |
| **`sim` Thermal** | `ScalarVolume` temperature (°C) (`Inferno`) | Heat flux `VectorOverlay`s | Peak temperature hotspot `Point` + `FocusTarget` |
| **The verify plugin** (`interfere`, `wall`, `tool-access`, `swept`, `require`) | Per-part scalar heatmap (`part_values`) for min wall thickness / clearance (avoids voxel aliasing on thin walls) | Swept motion / tool approach `PolylineOverlay` | Exact clash & thin-wall `Segment { a_mm, b_mm }` + `FocusTarget` |
| **`sim/ink-flow`** (`ink flow` LBM) | `ScalarVolume` speed in `m/s` (`Viridis`) or pressure in `Pa` (`Coolwarm`, `center: Some(0.0)`), including live fluid section cut-planes | 4× MSAA RK4 directed 3D streamlines (`PolylineOverlay`, `directed: true`) | Peak velocity / pressure `Point` + `FocusTarget` |
| **A slicer** | 1-voxel-thick layer heatmap or overhang map (`Inferno`) | Static layer toolpaths (`PolylineOverlay` by `PreviewKind`) | `RiskMarker` unsupported overhangs & thin walls |
| **A CAM toolpath planner** | Stock height / residual error (`Viridis`) | Static cutting & rapid `PolylineOverlay`s by `Category` | Gouges, worst residuals, closest rapids |

## 5. Binary Format (`.inkv`) & `ink-engine` Protocol

- **Portable file format (`.inkv`):** Framed binary matching `INKB` (`magic = b"INKV"`, `version = 1u32 LE`, `json_len: u32 LE`, `bin_len: u32 LE`, gzipped UTF-8 JSON header padded to 16 bytes, gzipped packed `f32` binary payload for volume grids and polyline vertices/values). Compact, fast to parse in both Rust (`flate2`) and browser (`DecompressionStream('gzip')`).
- **`ink-engine` HTTP / SSE API:**
  - `EngineStateDto.overlays: Vec<OverlaySummaryDto>`: lightweight metadata only (id, title, visible, scalar range/units/colormap, counts, witnesses with `camera_focus`). Float grids are never pushed over SSE.
  - `GET /overlay/{id}`: serves `.inkv` binary (`application/octet-stream`) or JSON (`application/json` when requested).
  - `POST /overlay`: registers or replaces an overlay (accepts `.inkv` binary or JSON) and broadcasts SSE `State`.
  - `DELETE /overlay/{id}` (or `DELETE /overlay` to clear all).
  - `POST /overlay/{id}/focus/{witness_id}`: highlights the witness and broadcasts `CameraCommand` to frame `camera_focus`.
- **Viewer MCP tools (`ink-engine`):** `viewer_set_overlay`, `viewer_clear_overlays`, `viewer_focus_witness`.

## 6. Performance Targets (To Be Measured on Real GPU)

- **Inactive overlay:** `0.00 ms` target (pass skipped completely; zero raytracer changes).
- **Active scalar + witness surface pass (1080p):** `< 0.3 ms` target on AMD Radeon 8060S / RTX 3080 (single fullscreen pass: 1 G-buffer read + 1 trilinear lookup + studio lighting).
- **Active vectors + polylines:** `< 0.5 ms` target for 10k+ segments; scales to 100k+ segments for CAM/slicer toolpaths via instanced GPU storage buffers.
