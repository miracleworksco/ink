# Slicer

FDM 3D-printer slicing straight from an `.ink` part's exact signed distance
field: no STL, no mesh between. Stage 1 plans layers, walls, infill and a risk
report (overhangs, floating islands, thin walls, thermal hotspots); stage 2
writes modern G-code (relative extrusion, true `G2`/`G3` arcs); `--verify` then
re-reads that G-code and measures it against the exact SDF (walls, corners,
holes, arcs, flow and extruded volume), withholding the G-code if it fails.

For planar skins and infill, verification compares
local extrusion with the plan. On the first affected layer,
`fill_mismatches` gives the zero-based layer, bed coordinates in mm,
sample radius and signed volume difference in mm³ for a gap or excess.
The comparison preserves planned overlaps and the open spaces in sparse infill.
A match cannot establish that the plan itself covers every surface.

Put `(attr orient "rot-x 180")` on a body to print it on its back.
Other choices are `as-placed`, `rot-x 90`, `rot-x -90`, `rot-y 90` and `rot-y -90`.
The rotation starts from the body axes even when the assembly has already
turned it. A mirrored part keeps its handedness. A stated pose skips the search in `--orient auto`.
For a group with designed supports, model the whole group as placed.
`(attr supports true)` enables supports and `(attr supports false)`
rules them out. Check contact with `ink print slice FILE --target PART --verify --json`.

Use `ink spec --section Slicer` for this guide. Native fit and slice work
without a printer or service. Fit tests the selected part in its current
orientation against the machine's build volume (ignoring `--orient`). It does not check supports,
toolhead clearance or actual bed occupancy. Slice verifies before releasing
G-code, and without `--supports` it also fails a part whose walls or islands
start over air (as `ink print-check` would), or with a ledge: a flat underside
that hangs over air past what prints. A bridge (held at both ends) may span the
slicer's 25 mm. Anything else, including any part of a bridge its anchored
strands do not cross (a tab off its side), may reach `sqrt(sqrt(2) x 25 mm x layer height)`
plus a 0.2 mm grid step from material supported below: 2.86 mm at 0.2 mm
layers. That is the widest shoulder strip of a round hole's crown that still
prints as an arch, so hole crowns, counterbores and thread flanks pass and a
6 mm ledge does not. `risk_counts.unsupported_ledges` counts them, and
`--orient auto` then lays the part on its best axis-aligned face. Check the
rest of the risk report separately.

| Step | CLI | Default MCP |
|---|---|---|
| Check volume | `ink print fit part.ink --machine prusa` | `ink_run {"operation":"print.fit","input":{"file":"part.ink","machine":"prusa"}}` |
| Auto-nest plate | `ink print nest asm.ink --all-printable --machine x2d --json` | `ink_write {"operation":"print.nest","input":{"file":"asm.ink","all-printable":true,"machine":"x2d"}}` (add `targets` / `gcode` to slice) |
| Export | `ink print slice part.ink --gcode part.gcode --json` | `ink_write {"operation":"print.slice","input":{"file":"part.ink","gcode":"part.gcode"}}` |
| Choose profile | `ink print slice part.ink --machine prusa --material petg --intent fine --gcode part.gcode` | Add `machine`, `material` and `intent` to the slice input. |
| Plan and risks | `ink print slice part.ink --plan plan.json --report risk.json --json` | Add `plan` and `report`. |
| Preview | `ink print slice part.ink --preview-html view.html --preview-svg l12.svg --preview-layer 12` | Add `preview-html`, `preview-svg` and `preview-layer`. |

Under `--tools=full` or `--tools=minimal`, the legacy `ink` / `ink_write`
`{"command": "print", "query": ..., "file": ..., "options": {...}}` alias also
works. The standalone `ink-slicer part.ink --verify --json` and the unified
`ink slicer` alias retain the original file-first syntax. In that syntax,
use `--verify` for a report even without an output file.

## Turn a photo into editable Ink

Use the measured Bambu PLA Palette recipe file from Studio's
`filament_mixing/standard_color_recipes.json`. Importing a PNG or JPEG needs
no printer. The resulting model contains ordinary colored Ink bodies and
can be edited or rendered without the image or recipe file.

```sh
ink slicer photo.jpg --spectrum "$INK_PALETTE_RECIPES" --photo-ink tile.ink
ink check tile.ink
ink render tile.ink --view top --out tile.png
ink slicer tile.ink --spectrum "$INK_PALETTE_RECIPES" --h3c-palette status.json \
  --profile-dir "$INK_BAMBU_PROFILES" --gcode-3mf tile.gcode.3mf --json
```

The last command also accepts the original photo directly. The default is a
48 mm wide mosaic on white backing. Use `--photo-width` and `--photo-cell`
in millimetres (minimum cell 1.2, default 1.5, up to 4,096 cells). Set
`--photo-colors` to 2–32 recipes (default 12) or `--no-dither` for solid areas.
Apply these options when reading the image. Rendered colors are design targets.

For side artwork, add `--vertical-wall` or `--wrap-radius 10` to the import.
The latter makes a cylindrical wall with a 10 mm radius. Start with a small
image, such as `--photo-width 12 --photo-cell 2 --photo-colors 4`. Vertical
inlays can require many tool changes and solid backing.

## Options

| Option | Values (default first) |
|---|---|
| `--directives PATH` | read a version 1 manufacturing recipe and verify its output |
| `--directives-schema` | print JSON Schema for the recipe and exit, with no input file |
| `--target NAME` | body or assembly target (default: root / all bodies) |
| `--param NAME=VALUE` | a model param's value in place of its file's default, as `ink check` takes it; repeatable, or several at once (`--param th=2,r=3`) |
| `--targets a,b,...` | comma-separated (or repeatable) targets to auto-nest onto build plate(s) |
| `--all-printable` | auto-discover the bodies/instances an assembly declares printed (an FDM process — `fdm` or `3d-print` — or a print material and no process), never routed cables, generated boards or harnesses, catalog, CNC, sheet-metal, purchased, reference or support items |
| `--copies N` | repeat each selected part `N` times on the build plate(s) (default: 1) |
| `--spacing MM` | minimum XY edge-to-edge gap between nested parts in mm (default: 5) |
| `--bed-margin MM` | minimum XY bed-edge margin for nested parts in mm (default: 5) |
| `--no-rotate` | disable 90° Z-rotation during build-plate auto-nesting |
| `--orient as-placed\|auto` | print each part as placed, or, when as-placed exceeds the build volume or walls, islands or ledges start over air, on whichever of its six axis-aligned faces fits the bed and has the fewest unsupported starts (then least overhang, then lowest). Refused with `--directives` or designed support bodies (`--support-body`, `--support-interface-body`, or `(attr role "support" \| "support-interface")`); ignored by `ink print fit`. `--json` names the pose under `orientation` |
| `--plate-index N` | 1-based plate number to slice when a multi-part layout spans more than one plate |
| `--machine` | `bambu` (generic X1-class 256 mm cube), `x1c`, `p1s` (256 mm enclosed CoreXY), `x2d` (256 × 256 × 261 mm), `a1` (256 mm), `a1mini` (180 mm cube, 80 °C max bed), `voron` (Voron Trident 300, 300 × 300 × 250 mm), `voron24-300` (Voron 2.4, 300 × 300 × 260 mm), `voron24` (Voron 2.4, 350 × 350 × 310 mm), `prusa` (250 × 220 × 270 mm), `coreone`, `mk4s` (250 × 210 × 220 mm), `mini` (Prusa MINI / MINI+, 180 mm cube, Bowden, 280 °C nozzle, 100 °C bed). Each is its own preset with datasheet build volume, speed, flow and thermal limits |
| `--list-builtin-profiles` | list built-in printer presets, build plates, thermal limits and export vs hardware-qualified control status (supports `--json`; CLI only) |
| `--material` | `pla`, `petg`, `abs` |
| `--intent` | `everyday`, `draft`, `fine`, `strong` |
| `--infill` | `gyroid`, `cubic` |
| `--quality` | `off`, `bambu`: per-feature acceleration, overhang slowdown and fan, Z-hop, aligned seams, first-layer compensation and bridge strands (which `--supports` then leaves unsupported) |
| `--profile-dir PATH --machine-profile NAME` | an OrcaSlicer or Bambu Studio profile tree (its `resources/profiles`) in place of `--machine`, `--material`, `--intent` and `--quality`. `--filament-profile` and `--process-profile` pick others than the machine's defaults. `--list-profiles` names them (CLI only) |
| `--extruder N` | extruder index whose Orca/Bambu profile columns to use with `--machine-profile` (default: `0`, or `1` with `--nozzle-slot right`) |
| `--no-arcs` | lines only, no `G2`/`G3` |
| `--adaptive` | variable layer height from SDF curvature and exact shelves |
| `--arachne` | fit variable-width walls to narrow features before allocating skin and infill |
| `--scarf [MM]` | sloped scarf seams on outer and hole walls, length 10 mm by default (`--scarf=8`; over MCP, `scarf` requires a numeric length in mm) |
| `--nonplanar` | conformal non-planar top skin within `--toolhead` (`bambu`, `x2d`, `voron`, `prusa`, `mini`) clearance |
| `--conformal-passes 1\|2` | one variable skin by default, or a leveling pass and a finishing shell. The report gives the actual count and any fallback reason |
| `--supports` | automatic trees, or hybrid supports if the part includes designed support bodies |
| `--support-mode` | `auto`, `designed` (authored support bodies), or `hybrid` (trees fill uncovered regions); implies `--supports` |
| `--support-body NAME` | tag an `.ink` body/instance as a designed support (repeatable; implies `--supports`; cannot combine with nesting or `--orient auto`) |
| `--support-interface-body NAME` | tag an `.ink` body/instance as a designed support interface (repeatable; implies `--supports`; cannot combine with nesting or `--orient auto`) |
| `--support-z-gap MM` | top Z contact gap in mm (default `0.20`; minimum `0.05` for single-material printing; implies `--supports`) |
| `--support-xy-gap MM` | horizontal XY breakaway clearance in mm for support interfaces and designed supports (default `0.35`; implies `--supports`) |
| `--support-build-plate-only` | restrict automatic tree support roots strictly to the build plate (implies `--supports`) |
| `--no-support-bridge-exclude` | do not exclude printable bridges from support targets (implies `--supports`) |
| `--support-dissimilar-interface` | allow zero-gap (`0.0` mm) support interfaces for geometry studies only (implies `--supports`; manufacturing output needs `--support-interface-material` or a multi-material recipe) |
| `--support-interface-material MAT` | dual-nozzle zero-gap support-interface mode: schedule support interface layers onto independent nozzle 1 in `MAT` (`pla`, `petg`, `abs`, `asa`, `tpu`; e.g. `pla` or `petg` on Bambu X2D right nozzle) with a prime tower and independent verification; implies `--supports`, writes only `--gcode` / `--gcode-3mf`, and cannot combine with `--directives`, `--adaptive`, `--nonplanar`, or `--nozzle-slot right` |
| `--gcode-3mf PATH` | verified Bambu Lab `.gcode.3mf` package (`--plate textured\|smooth`, `--nozzle-slot left\|right`); requires `--machine x2d` (built-in 0.40 mm) or a Bambu Lab `--profile-dir` + `--machine-profile` with printable start/end G-code templates |
| `--filament-color '#0090DA'` | Set the single-filament package color label. This does not select a physical tray. |
| `--h3c-palette STATUS.json` | Verify assigned CMYKW regions against an H3C stock rack snapshot. Requires `--profile-dir BBL` and `--gcode-3mf study.offline.zip`. Diagnostic only. |
| `--spectrum RECIPES.json` | With `--h3c-palette`, match painted regions or eight gradient bands to measured Bambu PLA Palette blends and generate physical sublayers. |
| `--verify` | independent G-code check against the SDF |
| `--json` | one JSON summary on stdout |

Variable-width walls, scarf seams, supports and non-planar finishing can run
together. Adaptive layers accept variable-width walls but exclude scarf seams,
supports and non-planar finishing. Writing non-planar output (G-code or a Bambu
package) automatically enables SDF verification. In standalone `ink-slicer`,
X2D exports also verify automatically. For other standalone planar exports,
pass `--verify` explicitly
(`ink print slice` always enables `--verify`).

The default keeps fixed offsets and adds centerlines where an offset vanishes.
Use `--arachne` for tapering ribs and narrow webs between holes. Where the
two wall stacks meet, the slicer shares a central bead or varies the widths
and spacing of neighboring beads. Skin and infill use the space left by
those walls. The JSON `arachne` report gives the width range, shared bead
length and flow violations. The legacy fill-clipping counter stays at zero.
`--verify` then holds variable-width walls to the physical checks and to the
part: a bead outside it or a dropped outer wall fails as with fixed walls, and
only the fixed-width wall, corner and hole offsets are advice.

Use a positive support gap with a single material. The
`--support-dissimilar-interface` flag alone only permits zero-gap geometry
studies. Manufacturing output needs a verified second material and tool.

Every valued option takes `--name value` or `--name=value`. `-V` prints the version.

### Voron printers

Pick the preset for the frame: `voron` for a Trident, `voron24-300` or `voron24`
for a 2.4. Each levels with its own command. Heights are the lowest `[stepper_z]`
`position_max` in Voron's published configurations. The 2.4's Manta M8P ones allow
30 mm more, which the presets do not use.

The start G-code heats the bed, brings the nozzle to 150 °C (too cool to ooze, and
the limit for Voron Tap), homes, levels, homes Z again, lifts to 10 mm, crosses to
the first bead and only then heats the nozzle to print. It draws no purge line. It
uses plain Klipper commands, not `PRINT_START`, which owners rewrite and some
configurations lack. `printer.cfg` needs:

| Section | Presets | For |
|---|---|---|
| `[z_tilt]` | `voron` | `Z_TILT_ADJUST` |
| `[quad_gantry_level]` | `voron24-300`, `voron24` | `QUAD_GANTRY_LEVEL` |
| `[bed_mesh]` | none, optional | a mesh you load yourself stays active |

**Klipper does not stop at a command it lacks.** It logs `Unknown command` and
prints on, unleveled. The print server therefore asks Moonraker for the section and
refuses to start without it. OctoPrint cannot say, so the server starts no Voron
through it. It also reads each Voron file again before uploading or starting it: the
file must level, home Z again, never move its own zero and stay between the bed and
the preset's top. A job sliced before these checks has to be sliced again.
Before the first print, run the leveling command from the console and
check that it probes. Set `retries` and `retry_tolerance` in that section too:
without them Klipper accepts any result. The slicer neither measures nor clears a
mesh, and Voron's stock configurations have none.

## Placement

With the default `--orient as-placed` on a single part, the part prints as
modelled (+z up): the slicer sets its lowest point on the bed and centres the
bounding box in X and Y. Every coordinate it reports (risk samples,
verification witnesses, G-code) is on the bed. `placement.bed_offset_mm` in the
JSON (`bed_offset_mm` in `--report`) is what was added to the oriented part's
coordinates, so subtract it to find the spot in the `.ink` file when the part
was not rotated. `placement.bed_bounds_mm` is the part's box on the bed.

When `--orient auto` turns a part, the slicer first applies the axis-aligned
rotation named in `orientation.chosen` (`rot-x 180`, `rot-x 90`, `rot-x -90`,
`rot-y 90`, or `rot-y -90`) and then translates by `placement.bed_offset_mm`.
To map a bed coordinate back to the `.ink` file, subtract
`placement.bed_offset_mm` and apply the inverse of `orientation.chosen`. In
multi-part nesting, each part on a plate is optionally oriented by its
`orientation` (`--orient auto`), then turned counter-clockwise around +Z by
`rotation_z_deg` (`0` or `90`, unless `--no-rotate`) before placement into its
`bed_bounds_mm` (the composed plate has `placement.bed_offset_mm: [0, 0, 0]`);
undo the translation from `bed_bounds_mm`, then undo `rotation_z_deg` and
`orientation` to recover `.ink` coordinates.

Layer height, wall count and infill density follow `--intent`. Uniform layers
round the part's height to whole layers (up to half a layer off). Compare
`summary.layer_count` with the top of `bed_bounds_mm`, or use `--adaptive`,
which ends a layer on every flat face.

### Multi-part build-plate nesting

Use `ink print nest` (or pass `--targets`, `--all-printable` or `--copies N` to
`ink print slice` / `ink-slicer`) to pack multiple parts onto one or more build
plates with 0°/90° Z-rotation, configurable part-to-part clearance (`--spacing`,
default 5 mm) and bed-edge margin (`--bed-margin`, default 5 mm). Layout-only
runs happen only with `ink print nest` when no slice output (`--gcode`,
`--gcode-3mf`, `--plan`, `--report`, `--preview-*`) or `--verify` is requested;
they return per-part placements, gap/margin proofs and numbered plates
(`plate 1`, `plate 2`, ...) without slicing. Passing `--gcode` or `--gcode-3mf`
(or using `ink print slice` / `ink-slicer`) composes the nested plate in Ink's
exact SDF graph, verifies pairwise SDF disjointness and runs full
motion-vs-model G-code verification before writing output. When parts
span multiple plates, select which plate to slice with `--plate-index N`. Any
single part that exceeds the usable bed is reported in `overflow`, named with
its size, and refuses to emit G-code; with `--orient auto` a part no face fits
is refused before any pose is sliced.

A plate holds one filament. A layout packs each material family the parts
declare (`petg`, `abs`, ...) on plates of its own, and `plates[].material`
names it; parts that declare none go with the first family. A slice prints one:
with `--material` (or a filament profile), parts of another family are left
off and listed with the `--material` that prints them; without it, the one
family the parts declare becomes the plate's (`nesting.material_from_model`),
and two are refused.

## Manufacturing recipes

Use the standalone binary to export the schema or run a recipe.

```sh
ink-slicer --directives-schema > recipe.schema.json
ink-slicer channel.ink --machine x2d --directives recipe.json --json --gcode-3mf channel.gcode.3mf
```

For example, this part has a curved roof over a 6 × 16 mm passage. Its floor
ends at 1 mm and its roof starts at 3 mm.

```lisp
(import "std")
(def blank (max (move (cylinder-y 100 24) 0 0 -94.09) (slab-z 0 10) (slab-x -12 12)))
(body channel (shape (subtract blank (move (box 6 16 2) 0 0 2))))
```

With the built-in X2D preset and 0.20 mm layers, this recipe lays a strand
along each side, pauses before the first roof layer and finishes the roof.

```json
{
  "version": 1,
  "regions": {
    "channel": {"min": [-1.45, -7.5, 1.01], "max": [1.45, 7.5, 2.65]},
    "left":    {"min": [-2.55, -7, 0.99], "max": [-1.75, 7, 1.21]},
    "right":   {"min": [1.75, -7, 0.99], "max": [2.55, 7, 1.21]},
    "cable":   {"min": [-1, -3, 1.01], "max": [1, 3, 2.4]},
    "access":  {"min": [-1.3, -3.4, 1.005], "max": [1.3, 3.4, 40]}
  },
  "directives": [
    {"op": "reserve", "volume": "channel", "purpose": "channel"},
    {"op": "reinforce", "region": "left", "layer": 5, "direction": [0, 1], "budget": 1},
    {"op": "reinforce", "region": "right", "layer": 5, "direction": [0, 1], "budget": 1},
    {"op": "insert", "component": "cable", "window": {
      "after_layer": 14, "before_layer": 15, "envelope": "cable", "access": "access",
      "park_mm": [15, 15, 12], "pause": "bambu", "closure": "seal"
    }},
    {"op": "finish", "surface": "part", "method": {"kind": "conformal", "passes": 1, "grain_deg": 0}}
  ]
}
```

Coordinates are XYZ in millimeters in the Ink model, except for `park_mm`
in machine coordinates. The reserved name `part` selects the whole model.
Layer indices start at zero. Recheck them when changing profiles. Insertions
and added paths run in list order after the named layer, then any finishes
due there. Unknown fields, duplicate region names, overlapping claims for
the same operation and path regions overlapping reserves are errors.

### Region geometry

Every entry in `regions` is one of the following JSON values. Existing
version 1 boxes and vector directions keep their original syntax.

| Shape | Example |
|---|---|
| Box | `{"min":[-5,-3,0],"max":[5,3,4]}` |
| Placed Ink body | `{"kind":"body","name":"root/low"}` |
| Inline bounded Ink field | `{"kind":"sdf_expr","expr":"(move (sphere 4) 7 0 4)"}` |
| Vertical cylinder | `{"kind":"cylinder","center":[3,0],"radius":2,"z":[1,5]}` |
| Swept ball, two points for a capsule | `{"kind":"tube","points":[[0,-4,2],[1,0,2],[0,4,2]],"radius":0.6}` |
| Vertical access over a curved path | `{"kind":"slot","points":[[0,-4],[1,0],[0,4]],"radius":1,"z":[1,40]}` |
| Boolean combination | `{"kind":"subtract","a":{"min":[-5,-5,0],"max":[5,5,2]},"b":{"kind":"cylinder","center":[0,0],"radius":2,"z":[-1,3]}}` |

`union`, `intersect` and `subtract` take nested regions `a` and `b`.
Radii must be positive. Paths need at least two points and no zero-length
edges. A body name or instance name must be unique in the selected scene.
Use its full instance path to disambiguate. Assembly transforms apply
before the entire print moves to the bed. Inline fields take a numeric
expression in a fresh Ink document with `std` imported. Use body references
for geometry defined in the input file.

Sweeps test the whole strand or head against the region, including between
move endpoints. Unresolved clearance and ownership checks fail closed.
A reserve tests a cavity already modeled in Ink. It does not excavate one.

### Operations

| Operation | Version 1 behavior |
|---|---|
| `shell` | Choose `walls` from 1 to 20. Local policies splice wall and fill centerlines at field crossings on each layer’s sample plane. Whole-layer bands include the lower Z and exclude the upper Z. |
| `fill` | Choose `field` of `gyroid` or `cubic` and `density` from 0 to 1 for `part` or a local region. Solid skins retain their backing. |
| `finish` | Select a top `surface` and a `method` with `kind` of `planar` or `conformal`. Each conformal region requests 1 or 2 passes, optional raster `grain_deg` from +X and optional `after_layer`. Named regions schedule automatically. A whole-part finish defaults to the end. Two passes may fall back to one. |
| `reinforce` | Print 1 to 1024 continuously backed strands in a named region on `layer`. Set `direction` to a nonzero XY vector or a spine object. Each strand must fit inside the region and clear all reserves. |
| `support` | Set `strategy.kind` on `part` to `auto`, `designed`, `hybrid`, `forbidden` or `material`. A named region can forbid support. The verifier rejects any support that intersects a forbidden region. |
| `material` | Supply an `assignment` with `material` (`pla`, `petg`, `abs`), `tool` and `interface`. Tool 0 owns the bonded part. On independent Klipper extruders, tool 1 zones use `bond` or `interlock`, which offsets the boundary by one nozzle on alternate layers. Fields select centerlines at the layer midpoint. Legacy boxes select at nozzle height. |
| `reserve` | Give a `volume` and `purpose`. A `channel` or `void` excludes all beads including support. A `keep_out` also excludes the head. A `corridor` used as insertion access can close on later layers. Model the cavity in Ink first. |
| `insert` | Name a `component` and specify its `window` as above. The access region must admit the envelope vertically past the print at the pause. `avoid` keeps the hardware clear. `seal` additionally requires deposited roof coverage across the opening and rejects trapped support. |
| `custom_path` | Provide a `region`, model `material`, nonempty `purpose`, `after_layer` and XYZ `points`. A `section` of `kind` `fused` needs `width`, `height` and `backing` of `bed` or `continuous`. A `suspended` section needs `diameter` and `anchors` backing. The scheduler computes travel, extrusion and feed. Raw firmware commands are rejected. |

For example, this direction puts two strands 2.1 mm to either side of an
S-bend. The example assumes a region named `flanks` covering both strands.
A useful shape for it is a wide slot minus a narrower one along the same
spine. The inner slot must leave room for the reserved channel.

```json
{"op":"reinforce","region":"flanks","layer":5,"budget":2,
 "direction":{"spine":[[0,-6],[1,-4],[1,-2],[0,0],[-1,2],[-1,4],[0,6]],
              "spacing_mm":4.2}}
```

`spacing_mm` defaults to the infill bead width. `offset_mm` defaults to
zero and moves the group to the left of the directed spine when positive.
Adjacent offset lines meet at mitered corners. Reversals, unsupported
segments, overlaps and excursions beyond the declared region fail the job.

For several decks, give each a separate `finish` directive. The scheduler
scans the selected top surfaces, orders them by the layer reaching each
crest and skips empty layers after trimming. Use `"after_layer":19` to pin
a finish. A blocked finish fails the recipe. The verifier reconstructs
each footprint independently and treats earlier finishes as obstacles
during subsequent moves. For multiple finishes, inspect
`nonplanar.surfaces` and `verification.surfaces` in print order.
The tests in `bespoke_manufacturing` include complete stepped-deck and
S-bend recipes, plus edits that must prevent release.

For PETG support touching a PLA part on a two-tool Klipper machine, use
this zero-gap recipe with `--machine voron --material pla --gcode bracket.gcode`.

```json
{"version":1,"directives":[{"op":"support","region":"part","strategy":{
  "kind":"material","assignment":{"material":"petg","tool":1,"interface":"breakaway"}
}}]}
```

This schedules the supports and interfaces on PETG, waits for temperature
and switches back to PLA. It requires independently loaded extruders with
position-preserving tool macros. The checker verifies the tool commands and
actual interface deposition. A preset cannot detect the installed hardware.
Bambu multi-tool recipes and zero-gap Bambu packages are unsupported.

**At a pause**, place the component completely inside its declared envelope
and resume only after checking placement. The blocking pause is `M400 U1`
for `bambu`, `PAUSE` for `klipper` or `M0` for `marlin` on the Prusa flavor.
The operator's resume confirms placement. The verifier assumes the firmware
preserves position and state. It cannot sense a loose cable or measure the
head. Use measured envelopes and allow for placement error and bridge sag.

An empty directive list keeps automatic slicing. Nonempty recipes use
uniform layers and linear moves, enable verification and put finish settings
in the recipe. Omit `--adaptive` and `--nonplanar`. Inspect
`execution.manufacturing` in the JSON for swept moves, insertions,
reinforcement, roof, finish, interface and per-tool filament totals.
Estimated time excludes operator and heating waits.

In Rust, use `ink_slicer::intent::Recipe` or `Recipe::from_json`.
For named bodies, call `bind_ink_file` or `bind_ink_str` with the same source
and target as the print. The CLI does this automatically. Apply `configure`
to slice and support settings. Enable bridge paths for
sealed insertions as the CLI does. Call `plan_geometry`, add
requested support geometry, then `compile`. Use `Manufacturing::read_back`
on the emitted text before passing its `geometry_trace` to the planar,
support and conformal verifiers. For multiple finishes pass the configurations
from `Manufacturing::finishes()` in order to `NonPlanarConfig::verify_schedule`.
It returns per-surface reports, the joint planar report and the substrate
trace for support checks. `Recipe::schema()` generates the CLI schema.

## What gets written

Outputs include `--gcode` and `--gcode-3mf` (withheld on verification failure),
`--plan` (planar toolpaths after supports and trimming), `--report` (RiskReport
JSON with verification results and witnesses under `--verify`), `--preview-html` (interactive
viewer), `--preview-svg` (one layer, `--preview-layer N`, middle by default).
No two may be the same file.

## Exit codes and JSON

`0` sliced (and verified, when asked); `1` slicing, printability or verification
failed (the report and summary still written), a part overflowed / did not fit
the build volume, or a multi-plate nested slice omitted `--plate-index N`; `2`
usage, input or file error. With `--json`, stdout is one JSON document, errors
included: `passed`, `files` (each file written: `gcode`, `gcode_3mf`, `plan`,
`report`, `preview_html`, `preview_svg`), `outputs` (the same keys, `null` when
not written), `part_name`, `mode`, `placement`, `machine`, `material`, `intent`,
`gcode_lines`, `elapsed_ms`, `summary` (layers, time, filament), `execution`
(planned vs emitted move totals, plus `manufacturing` for recipes), `warnings`,
`risk_counts` (`overhangs`, `unanchored_walls`, `floating_islands`,
`unsupported_ledges`, `thin_walls`, `thermal_hotspots`), the mode reports
(`adaptive`, `arachne`, `scarf`, `nonplanar`, `supports`, plus `nesting` and
`orientation` when active, and `multimaterial` / `interface_material` in
dual-nozzle support mode), `verification`, `printability` (`passed`, `supports`,
`reason` when `--verify` ran), and `bambu_3mf_verification` (when `--gcode-3mf`
ran). An error is `{"passed": false, "exit_code": 2, "error": ...}` (or
`"exit_code": 1` for overflow or multi-plate selection refusals).

The summary counts depositing planar layers. Filament and estimated motion
time include the supports, seam ramps and all skin passes in the emitted
print body. Time includes travels and retractions. Printer startup, purging,
heating and shutdown are outside the estimate; `--json` reports this
explicitly under `timing` (`motion_time_s`, `total_time_s: null`,
`includes_startup_overhead: false`, `excluded_phases`) alongside
`profile_qualification` (`verified_gcode_export` vs `hardware_qualified_control`).

## Minimal example

```sh
ink print slice bracket.ink --machine prusa --intent draft --gcode bracket.gcode --verify --json
```

Read `risk_counts` and `verification` before printing: a floating island, a
ledge or a failed wall check means changing the part (or adding `--supports` or
`--orient auto`), not the slicer. `verification.passed` says the G-code matches
the part; `printability.passed` says whether it prints as it stands, and
`passed` requires both (unless `--supports` is enabled). Without supports,
walls, islands or ledges over air fail `printability` (`passed: false`, exit 1)
and withhold the G-code: its `reason` (and stderr) say what and where, and the
fix is `--supports`, `--orient auto`, or redesigning the underside.
The risks describe the bare part, so they do not shrink under
`--supports`. There, `--verify` fails if any overhang, island or ledge is
left without support (`verification.supports.ledges` and `supported_ledges`
count the ledges and those supported where they hang farthest).

For planar jobs, `--verify` can flag disconnected part deposits even when
both pieces start on the bed. `separate_part_lines` names two G-code lines
in different pieces. The check projects nominal beads onto XZ and YZ and
excludes removable supports. A bridge on a later layer can join the pieces.
The warning is advisory because a bed can hold several parts. Overlapping
projections can hide a split. A null result also covers skipped checks, including
scarf ramps, nonplanar skin, failed Z order or bed bounds, and part deposits
that do not match planned layer tops. This does not assess bond strength.

## Local print server

On Linux or macOS, run the server as the user who owns the printer
configuration. The unified `ink` executable includes both the client and
server (`ink print-server`). After updating `ink`, restart the server using
that updated executable. A standalone `ink-slicer` build has its own copy of
the server; update it before restarting.

Create a private directory with `mkdir -m 700 -p ~/.ink/print`. Save a JSON
array as `~/.ink/print/printers.json`. Start with `[]` for discovery. Each
entry binds a unique name to a printer and a built-in 0.4 mm profile.

```json
[
  {"id":"bench","driver":"moonraker","url":"http://voron.local:7125","machine":"voron","material":"pla","secret_env":"BENCH_API_KEY"},
  {"id":"shop","driver":"octoprint","url":"https://octo.local","machine":"mk4s","material":"petg","secret_env":"SHOP_API_KEY"},
  {"id":"core","driver":"prusalink","url":"http://prusa.local","machine":"coreone","material":"pla","secret_env":"CORE_API_KEY"},
  {"id":"mini","driver":"prusalink","url":"http://prusa-mini.local","username":"maker","machine":"mini","material":"pla","secret_env":"MINI_PASSWORD"},
  {"id":"lab","driver":"bambu","host":"printer.local","serial":"REPLACE","certificate":"/absolute/path/device.pem","machine":"x2d","material":"pla","secret_env":"LAB_ACCESS_CODE"}
]
```

Use only the entries you need. Supply the named variables to the server
from your secret manager. Keep credentials out of URLs, files, CLI arguments
and MCP. HTTP sends the key in clear text. Use HTTPS where available or an
isolated trusted network. Omit `secret_env` only on HTTP printers that
require no key. Bambu requires LAN access, a trusted copy of that device's
PEM certificate and its serial. Restart to apply configuration changes.

A printer must be on this machine or a private network: loopback, a LAN
range, link-local or a private overlay such as Tailscale. A public address
is refused, and so is a name that leads only to public ones.

For PrusaLink on the printer itself (MINI, MK4S, CORE One), add
`"username":"maker"`. The secret is then the password from the printer's
Settings > Network > PrusaLink screen. The driver signs in with HTTP Digest,
so the password never crosses the network, and it refuses a printer that asks
for anything weaker. Without `username` the secret is sent as an `X-Api-Key`
header, which these printers also accept.

| Driver | Managed presets | Output |
|---|---|---|
| Moonraker | voron (Trident 300), voron24-300, voron24 (2.4 350) | Klipper G-code |
| OctoPrint | prusa, coreone, mk4s, mini; voron, voron24-300 and voron24 to upload only | G-code |
| PrusaLink | prusa, coreone, mk4s, mini | G-code on USB |
| Bambu LAN | x2d, left nozzle, textured PEI, external spool | verified plate 1 in a G-code 3MF |

Managed entries take `pla`, `petg` or `abs`, except that the open-frame `mini`
takes only `pla` or `petg`.

Other Bambu presets (`a1mini`, `a1`, `p1s`, `x1c`) are verified for file export
only (`ink print fit` / `ink print slice`) and are refused by the Bambu LAN
driver until supervised hardware trials qualify them. HTTPS Moonraker,
OctoPrint and PrusaLink entries may also supply `"certificate"` with an
absolute path to a PEM certificate for strict TLS 1.2+ pinning.

Run in the foreground from the trusted project directory. The root limits
entry files. Use trusted designs and imports. The slicer is not sandboxed.
If you keep multiple `ink` binaries, run `print-server` with the full path
to the executable you want to match.

```sh
/path/to/bin/ink print-server --root "$PWD"
```

If you installed the plugin separately, start its own server instead.

```sh
~/.ink/plugins/slicer/bin/ink-slicer print-server --root "$PWD"
```

In another terminal, these commands stop at a locally queued slice.

```sh
ink print discover
ink print printers
ink print status --printer bench
ink print events --printer bench  # live SSE until interrupted
ink print submit part.ink --printer bench
ink print queue --printer bench
```

Discovery lists advertised Moonraker, OctoPrint and PrusaLink services, and
Bambu printers with their serial. Confirm the address with the operator
before adding a registry entry. Bambu still needs its access code and
certificate entered by hand. Discovery never pairs. Status gives state, progress
in percent and nozzle and bed temperatures in Celsius. `attention` means the
printer waits for someone at its screen, such as after a filament runout. Missing readings are
null. A matching live print includes the local job ID.

Submit uses the configured machine and material, everyday layers, linear
moves and mandatory verification. It stores only successful output and refuses
parts exceeding the build volume, parts with designed support bodies unless
`--supports` is passed, any failed `printability` verdict (floating islands,
unanchored walls or unsupported ledges over air without supports), missing or
mode-mismatched `printability` verdicts, and failed SDF or Bambu `.gcode.3mf`
verification. Use `--supports` to add and verify trees. Check `placement`,
`risk_counts`, `warnings` and `summary` before upload. Overhang counts refer to
the bare part. The reported grams come from programmed extrusion and profile
density. Motion seconds exclude startup, waits and shutdown.

All job actions take `--printer ID --job JOB`. Use the returned job ID.

| Action | Effect |
|---|---|
| upload | Transfer the verified artifact without starting it. |
| start | Submit the oldest waiting job after upload and an idle check. On a Voron, also check that Klipper has the leveling section and is not still paused from an earlier print. The printer is asked again right before the start is sent. |
| pause, resume, cancel | Require the same print run, not just the same filename, and a compatible state. |
| remove | Delete the local record and artifact. Does not delete the printer copy or stop a print. |

Start, pause, resume and cancel require `--confirm`. Ask for explicit
operator approval for the specific action, print and printer first. Check
the installed nozzle, build volume, plate, filament and bed clearance.
The server cannot sense these or verify a human gave consent. A successful
command means submitted. Check status for the actual result. Keep status
or events open to reconcile the queue. There is no automatic start or retry.
If the response is lost, check the printer before doing anything else.
A job controls only the run its start began. Someone printing the same file
again at the printer starts another run, which ends the job.

| Driver | What tells two runs of one file apart |
|---|---|
| PrusaLink | The printer's job number, for the file at the top of the USB drive. |
| Moonraker | The number and start time of the run's entry in the print history. |
| OctoPrint | How many prints of the file have already ended, in its print log. The API key needs permission to list files. See below: OctoPrint rarely says. |
| Bambu LAN | A `subtask_id` made for that start alone. A reprint from the printer's screen does not carry it. |

If the printer cannot name the run, control is refused. When it names one only
later, that run is the job's only if Moonraker or OctoPrint shows the same history
before it as before the start. PrusaLink keeps no such history, so the server watches
for the job number for 10 s after the start. It takes none that appears later, none
once the print has stopped, finished or failed, and none after a look that failed or
took over a second: one lost answer from a PrusaLink printer just after a start means
that print has to be controlled at the printer.
Otherwise it may be a reprint, and the job stays unidentified: control it at the printer, then `remove` the job once the printer is idle.

**Expect to control OctoPrint prints from OctoPrint itself.** It gives no count for a
file until a first print of it is in the log, and every job uploads a file of its own.
Uploading, starting and status work. Pause, resume and cancel are refused, and the job
stays `submitted` until you `remove` it with `--confirm`, which the next job waits for.
OctoPrint also logs no end for a print cut off by a power loss, and any end only
after a while. So a job there must also agree with OctoPrint's clock: after a pause that
nobody watched for longer than the print had run, control is refused.

A submitted job without a final observation can be removed only with
`--confirm` and a fresh idle check. A changed configuration requires
a new slice.

Use `ink_run` for `print.discover` and `print.printers` with empty input.
Use the registry's machine preset for `print.fit`. Queue a verified slice with
`ink_write {"operation":"print.submit","input":{"file":"part.ink","printer":"bench","supports":true}}`.
Read `print.queue` and `print.status` with `ink_run` and `{"printer":"bench"}`.
Check the queue after a timeout before submitting again. Streaming, upload
and physical controls are CLI and service operations only.

### Desktop API

The server speaks HTTP over `~/.ink/print/api.sock` in the private spool
directory. Any process running as that user can command the server.
Keep it local. Send a JSON object with `Content-Type: application/json` to
`POST /v1/ACTION`. Use the CLI option names as keys, for example
`{"printer":"bench","file":"part.ink","supports":true}` for `/v1/slice`.
File paths are relative to the server root or absolute inside it. Only
the JSON boolean true confirms a command. Errors include an `error` field.
Read live status with server-sent events, one JSON sample per poll.

```sh
curl -N --unix-socket "$HOME/.ink/print/api.sock" http://localhost/v1/events/bench
```

An unavailable sample means contact failed. Discard stale readings and
wait for a fresh sample before enabling controls.

### Bridge for other programs

`ink print-bridge` (or standalone `ink-slicer print-bridge`) drives printers
for a client application that keeps its own list of them. It has the server's
drivers, G-code check and
rules for telling prints apart, but no queue, slicer, socket or files of its
own. Keep one process running. Write one JSON request per line to its stdin and
read one JSON answer per line from its stdout. Requests run side by side, so
match answers by the `id` you gave. Once stdin closes it finishes what was
asked and exits.

Credentials go in requests only. The program takes no arguments and writes nothing
to disk. Names from a printer that hold a credential have it replaced by `[redacted]`.

```json
{"id":1,"op":"discover"}
{"id":2,"op":"certificate","host":"bambu.local","serial":"20P9AJ000000001"}
{"id":3,"op":"vet_gcode","model":"Voron Trident 300","file":"/abs/part.gcode"}
{"id":4,"op":"status","printer":{"kind":"moonraker","model":"Voron Trident 300","host":"voron.local","port":7125,"secret":"KEY"}}
{"id":5,"op":"upload_and_start","printer":{},"file":"/abs/part.gcode","name":"part-1a2b.gcode","confirm":true}
{"id":6,"op":"control","printer":{},"action":"pause","run_token":"TOKEN","confirm":true}
```

An answer has `"ok":true` and its fields, or `"ok":false` with an `error` to
show people and a `code`: `access` (credential refused), `certificate`,
`unreachable`, `refused` or `internal`.

| `printer` field | Meaning |
|---|---|
| `kind` | `bambu`, `prusalink`, `moonraker` or `octoprint`. |
| `model` | Printer model name, such as `X1C` or `Voron 2.4 350`, or a built-in profile. `Klipper` is any other Klipper printer: watched and controlled, never started. |
| `host`, `port` | An address or name on a private network. `port` defaults to 7125 for Moonraker and 80 for the others. A Bambu has its own. |
| `secret` | The access code, PrusaLink password or API key. Moonraker may need none. |
| `username` | PrusaLink only. Defaults to `maker`. |
| `serial`, `certificate` | Required for a Bambu. `certificate` is PEM text. On the others it means HTTPS. |

**A Bambu's certificate must be saved once.** Ask with `certificate` when someone
adds the printer, keep the answer, and send it from then on. The access code goes
only to a machine that proves it holds that certificate. The first look trusts the
network, as pairing does, and checks that the certificate's name is exactly the serial.
Give one certificate. Only a machine that holds that very one counts as the printer.

`status` gives a `state` of `connecting`, `idle`, `preparing`, `printing`,
`paused`, `attention`, `finished`, `failed` or `unknown`, and whatever the
printer reports of the rest, else null: `job`, `job_id`, `progress_pct`,
`remaining_s`, `elapsed_s`, `layer`, `total_layers`, `nozzle_c`,
`nozzle_target_c`, `bed_c`, `bed_target_c`, `chamber_c`, and `hold`, why nothing
may start though the printer is idle. Klipper adds `klipper` (`ready`, `starting`,
`down`), `still_paused`, `gantry_leveled`, `leveling_configured`,
`leveling_command` and `leveling_section`. Bambu adds `spools`, `tray_now` and
`nozzles`. Every status of a Bambu is a new connection and a full report, so ask
one every few seconds at most, and P1 and A1 models less often.

`run_token` stands for the print now running. It is null when the printer
cannot say for certain which that is, and then nothing can control it from here.
`control` asks the printer again and acts only on that same run: a reprint of the
same file is another. Use the token of the status someone was looking at. A token
is dead for good once the bridge has seen the printer idle, stopped, failed or in
a state it does not know, or a print clock that went back or gained more time than
passed. It also dies with the bridge, and is no use for another address, credential or
certificate. The next status then has a new one.

`upload_and_start` makes every check the queue makes, uploads, makes them all
again and starts. Give each file a `name` of its own: `.gcode`, or `.gcode.3mf` for a Bambu, whose
package must be for that model. A Bambu also takes a `title` for its screen and a
`spool` (`ams`, `tray`, `material` and `color`, the first of its `colors`), which must
still be loaded. An X2D, H2D or H2C takes no `spool`, since each nozzle has units and a holder
of its own: leave it out to feed as the printer is set up. The answer's `run_token` is null if the start was sent but the print could not be
told for certain from another. A failure says what had been sent: `nothing`, the `file`,
which starts nothing, or the `command`, after which the print may be running. Never
retry that one before looking at the printer. The bridge itself starts nothing else on a printer
until that shows a print running or a minute has passed, however its address is written: that a
file is there or selected shows no print. It also starts nothing while Moonraker keeps a history that
cannot be read or does not say that every run has ended. The bridge cannot tell whether
G-code for a Prusa was sliced for that model, so send only what was.
