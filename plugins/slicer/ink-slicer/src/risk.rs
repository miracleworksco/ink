use crate::contour::{ContourLoop, SliceField2D, hypot2, point_in_loop, union_join, union_root};
use crate::profile::{DerivedSettings, MaterialSpec};
use crate::sdf::SdfField;
use crate::thin_wall::ThinWallLayerResult;
use ink_core::eval::{eval_grads, eval_point};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, hash_map::Entry};

/// AI-readable diagnostic risk report generated directly from the 3D SDF and `PrintPlan`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RiskReport {
    pub overhang_threshold_deg: f64,
    pub overhangs: Vec<OverhangZone>,
    pub floating_islands: Vec<FloatingIsland>,
    /// Closed walls starting without bead overlap on the preceding layer.
    #[serde(default)]
    pub unanchored_walls: usize,
    /// Bed height of the lowest layer with an unanchored wall.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_unanchored_wall_z_mm: Option<f64>,
    pub thin_walls: Vec<ThinWallWarning>,
    pub thermal_hotspots: Vec<ThermalHotspot>,
    pub summary: PrintSummary,
    /// Flat undersides that cannot print without supports: ledges reaching too far over air
    /// from what holds them up, and bridges longer than the slicer strings, lowest first.
    #[serde(default)]
    pub unsupported_ledges: Vec<UnsupportedLedge>,
}

impl RiskReport {
    /// What to tell someone printing this without supports when material starts over air:
    /// how many floating islands, their area, and where the first one starts. `None` when
    /// every layer rests on the one below.
    pub fn unsupported_island_advice(&self) -> Option<String> {
        let first = self.floating_islands.first()?;
        let place = format!(
            "layer {} (z={:.2} mm) near bed X{:.1} Y{:.1}",
            first.layer_index, first.z_mm, first.centroid_xy_mm[0], first.centroid_xy_mm[1]
        );
        let what = match self.floating_islands.len() {
            1 => format!(
                "1 floating island ({:.1} mm2) starts over air with no support on {place}",
                first.area_mm2
            ),
            n => format!(
                "{n} floating islands ({:.1} mm2 in all) start over air with no support; the first, {:.1} mm2, is on {place}",
                self.floating_islands
                    .iter()
                    .map(|i| i.area_mm2)
                    .sum::<f64>(),
                first.area_mm2
            ),
        };
        Some(format!("{what}. Pass --supports or reorient the part."))
    }

    /// Why this part cannot print without supports: closed walls or whole islands that start
    /// over air (`print-check`'s "not printable" for the same pose), and ledges that hang
    /// farther over air than the slicer prints ([`Self::unsupported_ledges`]). `None` when every
    /// layer rests on the one below, within those limits.
    pub fn unsupported_starts(&self) -> Option<String> {
        match (self.starts_over_air(), self.ledge_reasons()) {
            (None, None) => None,
            (Some(s), None) | (None, Some(s)) => Some(s),
            (Some(s), Some(l)) => Some(format!("{s}; {l}")),
        }
    }

    /// The ledges of [`Self::unsupported_ledges`] in words: how many, and how far and where the
    /// one reaching farthest past its limit hangs.
    fn ledge_reasons(&self) -> Option<String> {
        let w = self
            .unsupported_ledges
            .iter()
            .max_by(|a, b| (a.reach_mm / a.limit_mm).total_cmp(&(b.reach_mm / b.limit_mm)))?;
        let n = self.unsupported_ledges.len();
        let what = if n == 1 {
            "1 ledge overhangs air with nothing under it".to_string()
        } else {
            format!("{n} ledges overhang air with nothing under them")
        };
        let place = format!(
            "at z={:.2} mm near bed X{:.1} Y{:.1}",
            w.z_mm, w.xy_mm[0], w.xy_mm[1]
        );
        let how = if w.bridge {
            format!(
                "bridges {:.1} mm between its supports {place}, past the {:.0} mm the slicer bridges",
                w.reach_mm, w.limit_mm
            )
        } else {
            format!(
                "reaches {:.1} mm from what holds it up {place}, past the {:.2} mm a ledge prints without supports",
                w.reach_mm, w.limit_mm
            )
        };
        let which = if n == 1 { "it" } else { "the widest" };
        Some(format!("{what} ({which} {how})"))
    }

    /// Closed walls or whole islands that start over air, in words.
    fn starts_over_air(&self) -> Option<String> {
        let walls = self.unanchored_walls;
        let islands = self.floating_islands.len();
        if walls == 0 && islands == 0 {
            return None;
        }
        let z = self
            .floating_islands
            .iter()
            .map(|i| i.z_mm)
            .chain(self.first_unanchored_wall_z_mm)
            .fold(f64::INFINITY, f64::min);
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let what = match (walls, islands) {
            (_, 0) => plural(walls, "closed wall starts", "closed walls start"),
            (0, _) => plural(islands, "floating island starts", "floating islands start"),
            _ => format!(
                "{} and {} start",
                plural(walls, "closed wall", "closed walls"),
                plural(islands, "floating island", "floating islands")
            ),
        };
        Some(format!(
            "{what} over air with no support (the lowest at z={z:.2} mm)"
        ))
    }
}

/// A ledge that cannot print without supports: one region of one layer that is solid over air
/// and either is no bridge and reaches too far from what holds it up, or bridges farther than
/// the slicer strings a bridge (see [`crate::bridge::BridgeRegionReport::needs_support`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnsupportedLedge {
    pub layer_index: usize,
    /// Nozzle Z of the layer.
    pub z_mm: f64,
    /// Where it most needs support, in bed coordinates: the point reaching farthest over air,
    /// or one well inside a bridge too long to string.
    pub xy_mm: [f64; 2],
    pub area_mm2: f64,
    /// A bridge too long to string, rather than material reaching too far from what holds it
    /// up (a cantilever, or a finger hanging off a bridge's strands).
    pub bridge: bool,
    /// How far it hangs over air (mm): from supported material for a cantilever, anchor to
    /// anchor for a bridge.
    pub reach_mm: f64,
    /// The most the slicer prints that way without supports (mm).
    pub limit_mm: f64,
}

/// One overhanging feature: the probes over the threshold that touch from layer to layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverhangZone {
    pub z_min_mm: f64,
    pub z_max_mm: f64,
    pub max_angle_deg: f64,
    pub affected_samples: usize,
    pub estimated_area_mm2: f64,
    /// Where the steepest probe is, in bed coordinates.
    pub sample_xy_mm: [f64; 2],
    /// The feature's plan-view extent over all its layers, in bed coordinates.
    #[serde(default)]
    pub bbox_xy_mm: ([f64; 2], [f64; 2]),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloatingIsland {
    pub layer_index: usize,
    pub z_mm: f64,
    pub centroid_xy_mm: [f64; 2],
    pub area_mm2: f64,
    pub bbox_xy_mm: ([f64; 2], [f64; 2]),
}

/// One thin feature: medial points under the warning thickness that touch from layer to layer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThinWallWarning {
    pub z_min_mm: f64,
    pub z_max_mm: f64,
    pub min_thickness_mm: f64,
    pub nozzle_diameter_mm: f64,
    /// Where it is thinnest, in bed coordinates.
    pub sample_xy_mm: [f64; 2],
    pub centerline_beads_emitted: usize,
    /// The feature's plan-view extent over all its layers, in bed coordinates.
    #[serde(default)]
    pub bbox_xy_mm: ([f64; 2], [f64; 2]),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThermalHotspot {
    pub layer_index: usize,
    pub z_mm: f64,
    pub raw_time_s: f64,
    pub throttled_time_s: f64,
    pub speed_scale: f64,
    pub fan_percent: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintSummary {
    pub layer_count: usize,
    pub estimated_time_s: f64,
    pub filament_length_mm: f64,
    pub filament_volume_mm3: f64,
    pub filament_mass_g: f64,
    pub total_arc_count: usize,
    pub total_line_count: usize,
    pub total_travel_count: usize,
    pub retract_count: usize,
    pub max_volumetric_flow_mm3_s: f64,
    pub graded_infill_segments: usize,
    pub thin_wall_segments: usize,
}

/// Raw per-layer risk observations collected in parallel before merging into `RiskReport`.
#[derive(Clone, Debug, Default)]
pub(crate) struct LayerRiskSample {
    pub z_gcode_mm: f64,
    /// One patch per overhanging feature on this layer (`worst` is its steepest angle).
    pub overhangs: Vec<Patch>,
    pub floating_islands: Vec<FloatingIsland>,
    pub unanchored_walls: usize,
    /// One patch per thin feature on this layer (`worst` is its least thickness, negated, and
    /// `count` the centerline beads laid in it).
    pub thin_walls: Vec<Patch>,
}

/// Readings of one layer closer than [`PATCH_GAP_MM`] to each other: one feature's footprint
/// there. The report's zones chain patches that overlap from layer to layer, so two features in
/// the same Z band (a wedge beside a cavity roof) stay two zones that each say where they are.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Patch {
    points: Vec<[f64; 2]>,
    pub bbox: ([f64; 2], [f64; 2]),
    /// The worst reading (larger is worse) and where it was taken.
    pub worst: f64,
    pub worst_xy: [f64; 2],
    pub count: usize,
    pub area_mm2: f64,
}

/// Readings this close belong to one feature (mm): wider than the perimeter probes' 0.6 mm
/// spacing and a sloped face's drift per layer, narrower than the gap between two features
/// worth naming apart.
const PATCH_GAP_MM: f64 = 2.0;

fn bbox_union(a: ([f64; 2], [f64; 2]), b: ([f64; 2], [f64; 2])) -> ([f64; 2], [f64; 2]) {
    (
        [a.0[0].min(b.0[0]), a.0[1].min(b.0[1])],
        [a.1[0].max(b.1[0]), a.1[1].max(b.1[1])],
    )
}

fn bbox_near(a: ([f64; 2], [f64; 2]), b: ([f64; 2], [f64; 2]), gap: f64) -> bool {
    a.0[0] <= b.1[0] + gap
        && b.0[0] <= a.1[0] + gap
        && a.0[1] <= b.1[1] + gap
        && b.0[1] <= a.1[1] + gap
}

/// Spatial index shared by within-layer clustering and adjacent-layer joins.
#[derive(Default)]
struct ReadingGrid(HashMap<(i64, i64), Vec<(usize, [f64; 2])>>);

impl ReadingGrid {
    fn cell(xy: [f64; 2], gap: f64) -> (i64, i64) {
        ((xy[0] / gap).floor() as i64, (xy[1] / gap).floor() as i64)
    }

    fn insert(&mut self, i: usize, xy: [f64; 2], gap: f64) {
        self.0.entry(Self::cell(xy, gap)).or_default().push((i, xy));
    }

    fn join(&self, parent: &mut [usize], i: usize, xy: [f64; 2], gap: f64) {
        let (x, y) = Self::cell(xy, gap);
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(points) = self.0.get(&(x + dx, y + dy)) {
                    for &(j, other) in points {
                        if hypot2(xy, other) <= gap {
                            union_join(parent, i, j);
                        }
                    }
                }
            }
        }
    }
}

/// Group one layer's readings `(xy, worst, area)` into patches: readings within `gap` of a
/// reading of the patch join it (single linkage, through a grid of `gap` cells).
fn patches(readings: &[([f64; 2], f64, f64)], gap: f64) -> Vec<Patch> {
    let mut parent: Vec<usize> = (0..readings.len()).collect();
    let mut grid = ReadingGrid::default();
    for (i, &(xy, _, _)) in readings.iter().enumerate() {
        grid.join(&mut parent, i, xy, gap);
        grid.insert(i, xy, gap);
    }
    let mut out: Vec<Patch> = Vec::new();
    let mut slot: HashMap<usize, usize> = HashMap::new();
    for (i, &(xy, worst, area_mm2)) in readings.iter().enumerate() {
        let one = Patch {
            points: Vec::new(),
            bbox: (xy, xy),
            worst,
            worst_xy: xy,
            count: 1,
            area_mm2,
        };
        match slot.entry(union_root(&mut parent, i)) {
            Entry::Occupied(k) => {
                let p = &mut out[*k.get()];
                p.absorb(&one);
                p.points.push(xy);
            }
            Entry::Vacant(k) => {
                k.insert(out.len());
                out.push(Patch {
                    points: vec![xy],
                    ..one
                });
            }
        }
    }
    out
}

impl Patch {
    fn absorb(&mut self, p: &Patch) {
        self.bbox = bbox_union(self.bbox, p.bbox);
        if p.worst > self.worst {
            self.worst = p.worst;
            self.worst_xy = p.worst_xy;
        }
        self.count += p.count;
        self.area_mm2 += p.area_mm2;
    }
}

/// A feature through consecutive layers: the patches chained into it.
struct Band {
    z_min: f64,
    z_max: f64,
    patch: Patch,
}

/// Connect actual readings on adjacent layers. A bounding box alone fills holes in
/// rings and the space between branches of a feature that has split.
fn bands<'a>(layers: impl Iterator<Item = (f64, &'a [Patch])>, lh: f64) -> Vec<Band> {
    let mut all = Vec::new();
    let mut parent = Vec::new();
    let mut previous = ReadingGrid::default();
    let mut last_z = f64::NEG_INFINITY;
    for (z, layer) in layers {
        let mut next = ReadingGrid::default();
        for p in layer {
            let i = all.len();
            all.push((z, p));
            parent.push(i);
            for &xy in &p.points {
                if z - last_z <= 1.5 * lh + 1e-4 {
                    previous.join(&mut parent, i, xy, PATCH_GAP_MM);
                }
                next.insert(i, xy, PATCH_GAP_MM);
            }
        }
        previous = next;
        last_z = z;
    }
    let mut out: Vec<Band> = Vec::new();
    let mut slots = HashMap::new();
    for (i, (z, p)) in all.into_iter().enumerate() {
        let root = union_root(&mut parent, i);
        if let Some(&k) = slots.get(&root) {
            let band: &mut Band = &mut out[k];
            band.z_max = z;
            band.patch.absorb(p);
        } else {
            slots.insert(root, out.len());
            out.push(Band {
                z_min: z,
                z_max: z,
                patch: p.clone(),
            });
        }
    }
    out
}

/// How far a face of outward gradient `g` leans out over the air: 0 for a wall, 90 for a ceiling
/// (degrees).
pub(crate) fn overhang_deg(g: [f64; 3]) -> f64 {
    (-g[2]).max(0.0).atan2(g[0].hypot(g[1])).to_degrees()
}

/// Inward rays (degrees off the straight-in `-n2`) the step-out check tries when the straight-in
/// ray finds no solid below.
const STEP_OUT_FAN_DEG: [f64; 6] = [30.0, -30.0, 60.0, -60.0, 85.0, -85.0];

/// Analyze a single layer directly against the exact 3D SDF for:
/// 1. Overhangs exceeding `overhang_threshold_deg` (both angled slopes via exact 3D unit normal
///    `∇f / |∇f|` AND flat horizontal overhang undersides where layer `i` steps out over air).
/// 2. Unsupported floating islands (connected outer loops on layer `i > 0` with zero solid overlap
///    on layer `i - 1`).
/// 3. Thin walls thinner than `1.2 * nozzle_diameter`.
pub(crate) fn analyze_layer_risks(
    sdf: &SdfField,
    field2d: &SliceField2D,
    layer_index: usize,
    z_sample_mm: f64,
    z_below: f64,
    z_gcode_mm: f64,
    outer_loops: &[ContourLoop],
    hole_loops: &[ContourLoop],
    thin_wall_res: &ThinWallLayerResult,
    settings: &DerivedSettings,
    overhang_threshold_deg: f64,
) -> LayerRiskSample {
    let mut sample = LayerRiskSample {
        z_gcode_mm,
        thin_walls: thin_wall_patches(thin_wall_res),
        ..LayerRiskSample::default()
    };

    if layer_index == 0 {
        // Layer 0 rests directly on the build plate: no overhangs or floating islands.
        return sample;
    }

    let lh = settings.layer_height_mm;
    // Angles span the two slice planes. Area still uses this layer’s thickness.
    let dz = z_sample_mm - z_below;
    let off = sdf.bed_offset();
    let z_model = z_sample_mm - off[2];
    let max_stepout = dz * overhang_threshold_deg.to_radians().tan();
    let limit_deg = sdf.overhang_limit_deg(overhang_threshold_deg, lh);

    // 1. Floating island detection: check each C_0 outer loop for any solid support on layer i - 1.
    let island_loops: Vec<&ContourLoop> =
        field2d.c0_loops.iter().filter(|l| !l.is_hole()).collect();
    let c0_holes: Vec<&ContourLoop> = field2d.c0_loops.iter().filter(|l| l.is_hole()).collect();
    for lp in island_loops {
        if !has_support_below(
            sdf,
            field2d,
            lp,
            &c0_holes,
            z_below,
            settings.outer_wall_width_mm,
            max_stepout,
        ) {
            sample.floating_islands.push(FloatingIsland {
                layer_index,
                z_mm: z_gcode_mm,
                centroid_xy_mm: lp.centroid(),
                area_mm2: lp.signed_area.abs(),
                bbox_xy_mm: lp.bbox(),
            });
        }
    }

    // 2. Overhang detection on all layer outer & hole perimeters (both C_0 surface points for
    // exact 3D unit normals AND horizontal step-out check over layer i - 1).
    let mut probe_pts_bed: Vec<[f64; 3]> = Vec::new();
    let mut probe_normals_2d: Vec<[f64; 2]> = Vec::new();
    let mut probe_seg_len: Vec<f64> = Vec::new();
    let mut over: Vec<([f64; 2], f64, f64)> = Vec::new();
    let perimeter_loops: Vec<&ContourLoop> = if !field2d.c0_loops.is_empty() {
        field2d.c0_loops.iter().collect()
    } else {
        outer_loops.iter().chain(hole_loops.iter()).collect()
    };
    for lp in perimeter_loops {
        let n = lp.pts.len();
        for i in 0..n {
            let a = lp.pts[i];
            let b = lp.pts[(i + 1) % n];
            let len = hypot2(a, b);
            if len < 1e-6 {
                continue;
            }
            // Right-hand normal of oriented loop points outward into air.
            let n_out = [(b[1] - a[1]) / len, -(b[0] - a[0]) / len];
            let steps = ((len / 0.6).ceil() as usize).max(1);
            let sub_len = len / steps as f64;
            for s in 0..steps {
                let t = (s as f64 + 0.5) / steps as f64;
                let p = [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
                probe_pts_bed.push([p[0], p[1], z_sample_mm]);
                probe_normals_2d.push(n_out);
                probe_seg_len.push(sub_len);
            }
        }
    }

    if !probe_pts_bed.is_empty() {
        let model_pts: Vec<[f64; 3]> = probe_pts_bed
            .iter()
            .map(|&p| [p[0] - off[0], p[1] - off[1], z_model])
            .collect();
        let grads = eval_grads(sdf.tape(), sdf.ctx(), &model_pts);
        for (idx, g) in grads.iter().enumerate() {
            let p_bed = probe_pts_bed[idx];
            let n2 = probe_normals_2d[idx];
            let seg_len = probe_seg_len[idx];

            // (a) Direct 3D unit outward normal overhang angle:
            let nx = g[1];
            let ny = g[2];
            let nz = g[3];
            let nlen = (nx * nx + ny * ny + nz * nz).sqrt();
            let mut angle_deg = if nlen > 1e-8 {
                overhang_deg([nx, ny, nz])
            } else {
                0.0
            };

            // (b) Horizontal underside step-out check directly on layer i - 1: is there solid
            // below within `step_limit` of `p`? Each probe ray marches only within the current
            // layer's solid footprint so thin vertical walls are never probed past their far side
            // into air. The first ray runs straight inward along `-n2`; when it finds nothing, a
            // fan of inward rays looks again, because beside a corner whose neighbouring face steps
            // in (within threshold) the nearest solid below lies across that face, while the `-n2`
            // ray runs parallel to it over air the whole way.
            let step_limit = max_stepout + 0.08;
            let probe_steps = ((step_limit / 0.05).ceil() as usize).clamp(4, 16);
            let march = |dir: [f64; 2]| -> (bool, f64) {
                let mut depth = 0.0f64;
                for ps in 0..=probe_steps {
                    let d = if ps == 0 {
                        0.02_f64.min(step_limit)
                    } else {
                        step_limit * (ps as f64 / probe_steps as f64)
                    };
                    let p_cur_2d = [p_bed[0] + d * dir[0], p_bed[1] + d * dir[1]];
                    if !field2d.is_inside(p_cur_2d) {
                        break;
                    }
                    depth = d;
                    let p_below_model =
                        [p_cur_2d[0] - off[0], p_cur_2d[1] - off[1], z_below - off[2]];
                    if eval_point(sdf.tape(), sdf.ctx(), p_below_model) <= 0.0 {
                        return (true, depth);
                    }
                }
                (false, depth)
            };
            let inward = [-n2[0], -n2[1]];
            let (mut supported_within_limit, footprint_depth) = march(inward);
            if !supported_within_limit && footprint_depth > 1e-4 {
                supported_within_limit = STEP_OUT_FAN_DEG.iter().any(|deg| {
                    let (s, c) = deg.to_radians().sin_cos();
                    march([inward[0] * c - inward[1] * s, inward[0] * s + inward[1] * c]).0
                });
            }
            if !supported_within_limit && footprint_depth > 1e-4 {
                // Check deeper inward (still inside the current layer footprint) to classify 90-deg ledges.
                let deep_d = 1.8 * dz;
                let p_deep_2d = [p_bed[0] - deep_d * n2[0], p_bed[1] - deep_d * n2[1]];
                let p_deep = [
                    p_deep_2d[0] - off[0],
                    p_deep_2d[1] - off[1],
                    z_below - off[2],
                ];
                let step_angle = if !field2d.is_inside(p_deep_2d)
                    || eval_point(sdf.tape(), sdf.ctx(), p_deep) > 0.0
                {
                    90.0
                } else {
                    (step_limit / dz).atan().to_degrees().min(90.0)
                };
                angle_deg = angle_deg.max(step_angle);
            }

            if angle_deg > limit_deg {
                over.push(([p_bed[0], p_bed[1]], angle_deg, seg_len * lh));
            }
        }
    }
    sample.overhangs = patches(&over, PATCH_GAP_MM);

    sample
}

/// A layer's thin features: its medial points under the warning thickness grouped into patches,
/// each counting the centerline beads that start inside it.
fn thin_wall_patches(res: &ThinWallLayerResult) -> Vec<Patch> {
    let spots: Vec<([f64; 2], f64, f64)> = res
        .thin_spots
        .iter()
        .map(|&(t, xy)| (xy, -t, 0.0))
        .collect();
    let mut out = patches(&spots, PATCH_GAP_MM);
    for p in &mut out {
        p.count = 0;
    }
    for path in &res.centerline_paths {
        let Some(&start) = path.pts.first() else {
            continue;
        };
        let nearest = out
            .iter()
            .enumerate()
            .filter(|(_, p)| bbox_near(p.bbox, (start, start), PATCH_GAP_MM))
            .flat_map(|(i, p)| p.points.iter().map(move |&xy| (i, hypot2(start, xy))))
            .filter(|&(_, d)| d <= PATCH_GAP_MM)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, _)) = nearest {
            out[i].count += 1;
        }
    }
    out
}

/// True when some point `q` within `reach` (horizontally) of `xy` at height `z` is solid at least
/// `inset` deep (`f(q) <= -inset`) and passes `accept`. Newton steps down the horizontal SDF
/// gradient find the nearest face; a fan of rays then catches solid the gradient does not point
/// at. Every candidate is a real evaluated point, never an SDF bound; the only shortcut is the
/// field's sound Lipschitz bound proving no solid lies within reach at all.
pub(crate) fn solid_near(
    sdf: &SdfField,
    xy: [f64; 2],
    z: f64,
    reach: f64,
    inset: f64,
    accept: impl Fn([f64; 2]) -> bool,
) -> bool {
    let v0 = sdf.eval([xy[0], xy[1], z]);
    if v0 > reach * sdf.lipschitz() {
        return false;
    }
    let mut q = xy;
    for _ in 0..12 {
        let (v, g) = sdf.eval_grad([q[0], q[1], z]);
        if v <= -inset {
            if hypot2(q, xy) <= reach && accept(q) {
                return true;
            }
            break;
        }
        let gh2 = g[0] * g[0] + g[1] * g[1];
        if gh2 < 1e-6 {
            break;
        }
        let s = (v + inset + 1e-6) / gh2;
        q = [q[0] - s * g[0], q[1] - s * g[1]];
        if hypot2(q, xy) > reach {
            break;
        }
    }
    (1..=4).any(|ring| {
        let r = reach * ring as f64 / 4.0;
        (0..16).any(|k| {
            let a = std::f64::consts::TAU * k as f64 / 16.0;
            let q = [xy[0] + r * a.cos(), xy[1] + r * a.sin()];
            sdf.eval([q[0], q[1], z]) <= -inset && accept(q)
        })
    })
}

/// Check if an outer loop on layer `i` has ANY solid support (`f <= 0` on BOTH this loop's own
/// solid region on layer `i` and layer `i - 1`). Besides the centroid, vertices and grid, a
/// search seeded at the perimeter looks for that overlap, so a web that thins to a knife edge
/// between two holes is still found resting on its own thinner part below, however much
/// narrower than the grid. Solid beside the loop but outside it (across a gap) never counts.
#[allow(clippy::too_many_arguments)]
fn has_support_below(
    sdf: &SdfField,
    field2d: &SliceField2D,
    lp: &ContourLoop,
    c0_holes: &[&ContourLoop],
    z_below: f64,
    wall_w: f64,
    max_stepout: f64,
) -> bool {
    let lp_area = lp.signed_area.abs();
    // Holes directly belonging to this outer loop (contained inside `lp` with smaller area).
    let child_holes: Vec<&ContourLoop> = c0_holes
        .iter()
        .copied()
        .filter(|h| {
            h.signed_area.abs() < lp_area
                && h.pts.first().is_some_and(|&hp| point_in_loop(hp, &lp.pts))
        })
        .collect();

    let in_own_solid = |p: [f64; 2]| -> bool {
        point_in_loop(p, &lp.pts)
            && !child_holes.iter().any(|h| point_in_loop(p, &h.pts))
            && field2d.is_inside(p)
    };

    // 1. Check centroid and perimeter vertices first (fast path).
    let c = lp.centroid();
    if in_own_solid(c) && sdf.eval([c[0], c[1], z_below]) <= 0.0 {
        return true;
    }
    let stride = (lp.pts.len() / 24).max(1);
    for &p in lp.pts.iter().step_by(stride) {
        if sdf.eval([p[0], p[1], z_below]) <= 0.0 {
            return true;
        }
    }

    // 2. Grid sample inside the loop's bounding box for non-convex shapes (e.g. C-shapes, rings).
    let (lo, hi) = lp.bbox();
    let step = ((hi[0] - lo[0]).max(hi[1] - lo[1]) / 10.0).clamp(wall_w, 2.5);
    let mut y = lo[1] + 0.5 * step;
    while y < hi[1] {
        let mut x = lo[0] + 0.5 * step;
        while x < hi[0] {
            let p = [x, y];
            if in_own_solid(p) && sdf.eval([x, y, z_below]) <= 0.0 {
                return true;
            }
            x += step;
        }
        y += step;
    }

    // 3. Overlap narrower than the grid, searched for from the perimeter.
    let stride = (lp.pts.len() / 256).max(1);
    lp.pts
        .iter()
        .step_by(stride)
        .any(|&p| solid_near(sdf, p, z_below, max_stepout, 0.0, in_own_solid))
}

/// Merge per-layer risk samples into contiguous Z-band zones in the final `RiskReport`.
pub(crate) fn assemble_risk_report(
    samples: &[LayerRiskSample],
    thermal_hotspots: Vec<ThermalHotspot>,
    summary: PrintSummary,
    nozzle_diameter_mm: f64,
    overhang_threshold_deg: f64,
    layer_height_mm: f64,
) -> RiskReport {
    let overhangs = bands(
        samples
            .iter()
            .map(|s| (s.z_gcode_mm, s.overhangs.as_slice())),
        layer_height_mm,
    )
    .into_iter()
    .map(|b| OverhangZone {
        z_min_mm: b.z_min,
        z_max_mm: b.z_max,
        max_angle_deg: b.patch.worst,
        affected_samples: b.patch.count,
        estimated_area_mm2: b.patch.area_mm2,
        sample_xy_mm: b.patch.worst_xy,
        bbox_xy_mm: b.patch.bbox,
    })
    .collect();

    // Collect floating islands (reporting every unsupported island layer onset).
    let mut floating_islands: Vec<FloatingIsland> = Vec::new();
    for s in samples {
        floating_islands.extend(s.floating_islands.iter().cloned());
    }

    let thin_walls = bands(
        samples
            .iter()
            .map(|s| (s.z_gcode_mm, s.thin_walls.as_slice())),
        layer_height_mm,
    )
    .into_iter()
    .map(|b| ThinWallWarning {
        z_min_mm: b.z_min,
        z_max_mm: b.z_max,
        min_thickness_mm: -b.patch.worst,
        nozzle_diameter_mm,
        sample_xy_mm: b.patch.worst_xy,
        centerline_beads_emitted: b.patch.count,
        bbox_xy_mm: b.patch.bbox,
    })
    .collect();

    RiskReport {
        overhang_threshold_deg,
        overhangs,
        floating_islands,
        unanchored_walls: samples.iter().map(|s| s.unanchored_walls).sum(),
        first_unanchored_wall_z_mm: samples
            .iter()
            .filter(|s| s.unanchored_walls > 0)
            .map(|s| s.z_gcode_mm)
            .reduce(f64::min),
        thin_walls,
        thermal_hotspots,
        summary,
        unsupported_ledges: Vec::new(),
    }
}

/// Compute exact filament mass in grams from volume in mm^3 and material density in g/cm^3.
pub fn filament_mass_g(volume_mm3: f64, material: &MaterialSpec) -> f64 {
    // 1 cm^3 = 1000 mm^3.
    (volume_mm3 / 1000.0) * material.density_g_cm3
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Readings 0.6 mm apart along two edges 10 mm apart are two patches; two features that
    /// merge higher up (a Y) end as one zone from the lower of their starts; one drifting 0.35 mm
    /// a layer (a 60 degree face) stays one zone; a layer's gap ends a zone.
    #[test]
    fn patches_split_by_gap_and_bands_follow_them_up() {
        let edge = |x: f64| -> Vec<([f64; 2], f64, f64)> {
            (0..10)
                .map(|i| ([x, 0.6 * i as f64], 50.0 + i as f64, 0.1))
                .collect()
        };
        let two = patches(&[edge(0.0), edge(10.0)].concat(), PATCH_GAP_MM);
        assert_eq!(two.len(), 2, "{two:?}");
        assert_eq!(
            (two[0].count, two[0].worst, two[0].worst_xy),
            (10, 59.0, [0.0, 0.6 * 9.0])
        );

        let joined = patches(
            &(0..18)
                .map(|i| ([0.6 * i as f64, 0.0], 60.0, 0.1))
                .collect::<Vec<_>>(),
            PATCH_GAP_MM,
        );
        assert_eq!(joined.len(), 1);
        let drift = |z: f64| patches(&edge(30.0 + 0.35 * z / 0.2), PATCH_GAP_MM);
        let layers = [
            (0.2, two.clone()),
            (0.4, joined.clone()),
            (0.6, drift(0.6)),
            (0.8, drift(0.8)),
            (1.0, drift(1.0)),
            (1.6, joined),
        ];
        let b = bands(layers.iter().map(|(z, p)| (*z, p.as_slice())), 0.2);
        let spans: Vec<(f64, f64, usize)> = b
            .iter()
            .map(|b| (b.z_min, b.z_max, b.patch.count))
            .collect();
        assert_eq!(
            spans,
            vec![(0.2, 0.4, 38), (0.6, 1.0, 30), (1.6, 1.6, 18)],
            "{spans:?}"
        );
    }

    #[test]
    fn nested_features_stay_separate_across_layers() {
        let mut readings = vec![([0., 0.], 90., 1.)];
        for i in -5..=5 {
            for side in [-5., 5.] {
                readings.push(([side, i as f64], 60., 1.));
                readings.push(([i as f64, side], 60., 1.));
            }
        }
        let layer = patches(&readings, PATCH_GAP_MM);
        let zones = bands([0.2, 0.4].into_iter().map(|z| (z, layer.as_slice())), 0.2);
        assert_eq!(zones.len(), 2);
        assert_eq!(zones[0].patch.bbox, ([0.; 2], [0.; 2]));
        assert_eq!(zones[1].patch.count, 88);
    }
}
