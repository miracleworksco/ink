//! Seam placement strategies for closed wall loops (classic, aligned corner/fillet, fixed back).

use crate::contour::{ContourLoop, hypot2, signed_turn_rad, turn_angle_rad};
use crate::motion_quality::SeamPosition;
use crate::plan::{PathSegment, ToolPath};
use crate::sdf::SdfField;

/// How far along the contour (mm, each way) a vertex's turning is summed to measure a sharp corner.
const CORNER_WINDOW_MM: f64 = 0.3;
/// Windowed turn (degrees) from which a vertex counts as a sharp corner.
const CORNER_MIN_DEG: f64 = 30.0;
/// Wider arc window (mm, each way) used as Tier 2 on smooth/filleted loops (e.g. rounded
/// enclosures with 3–30 mm corner radii) so the seam tucks into a rear rounded corner instead of
/// landing dead-center on a flat wall. Clamped to `0.45 * perimeter` on small holes/pins.
const FILLET_WINDOW_MM: f64 = 2.0;
/// Minimum arc-length-normalized mean curvature (rad/mm, corresponding to R <= ~66 mm) to
/// distinguish a filleted corner from a flat wall.
const FILLET_MIN_CURVATURE: f64 = 0.015;
/// Forward runway checked for overhangs when placing a seam (mm): keeps a scarf ramp off
/// overhanging ribs and thin arch walls where Z-ramping over air starves the bead.
const OVERHANG_RUNWAY_MM: f64 = 6.0;
/// Minimum SDF increase between `z_sample` and `z_below` (mm) that marks a surface as
/// overhanging (~16.7 deg at 0.20 mm layers).
const SEAM_OVERHANG_DELTA_MM: f64 = 0.06;

/// Rotate a closed loop so it starts (and ends) at the seam `seam` asks for. `Nearest` is
/// decided later, once the nozzle's position is known (see [`super::travel::insert_smart_travels`]),
/// and keeps the classic choice until then.
pub(super) fn align_seam(
    lp: &mut ContourLoop,
    bed_cx: f64,
    seam: SeamPosition,
    overhang_probe: Option<(&SdfField, f64, f64)>,
) {
    match seam {
        SeamPosition::Classic | SeamPosition::Nearest => align_loop_seam(lp, bed_cx),
        SeamPosition::Aligned => align_seam_to_corner(lp, bed_cx, overhang_probe),
        SeamPosition::FixedBack => {
            let i = rear_point(lp, bed_cx);
            rotate_loop(lp, i);
        }
    }
}

/// True when vertex `i` or its forward runway (`[0, OVERHANG_RUNWAY_MM]`, clamped to half the
/// loop perimeter) sits over an overhanging surface relative to the layer below.
fn runway_overhangs(
    lp: &ContourLoop,
    seg: &[f64],
    perimeter: f64,
    i: usize,
    sdf: &SdfField,
    z_sample: f64,
    z_below: f64,
) -> bool {
    let is_ov = |p: [f64; 2]| {
        sdf.eval([p[0], p[1], z_below]) - sdf.eval([p[0], p[1], z_sample]) > SEAM_OVERHANG_DELTA_MM
    };
    if is_ov(lp.pts[i]) {
        return true;
    }
    let runway = OVERHANG_RUNWAY_MM.min(0.5 * perimeter);
    if runway <= 1e-6 {
        return false;
    }
    let n = lp.pts.len();
    let targets = [0.25 * runway, 0.5 * runway, 0.75 * runway, runway];
    let mut ti = 0usize;
    let mut dist = 0.0;
    for k in 0..n {
        let e_idx = (i + k) % n;
        let s = seg[e_idx];
        let a = lp.pts[e_idx];
        let b = lp.pts[(e_idx + 1) % n];
        while ti < targets.len() && dist + s >= targets[ti] {
            let frac = if s > 1e-9 {
                ((targets[ti] - dist) / s).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let q = [a[0] + frac * (b[0] - a[0]), a[1] + frac * (b[1] - a[1])];
            if is_ov(q) {
                return true;
            }
            ti += 1;
        }
        dist += s;
        if ti >= targets.len() {
            break;
        }
    }
    false
}

/// The `SeamPosition::Aligned` seam: sharpest supported corner first (concave preferred, rearmost
/// among equals, overhanging corners penalized so seams and scarf ramps stay on supported walls),
/// then highest-curvature filleted corner plateau on rounded loops, falling back to the rearmost
/// meridian on uniform-curvature circles.
fn align_seam_to_corner(
    lp: &mut ContourLoop,
    bed_cx: f64,
    overhang_probe: Option<(&SdfField, f64, f64)>,
) {
    let n = lp.pts.len();
    if n < 3 {
        return;
    }
    let turn: Vec<f64> = (0..n)
        .map(|i| signed_turn_rad(lp.pts[(i + n - 1) % n], lp.pts[i], lp.pts[(i + 1) % n]))
        .collect();
    let seg: Vec<f64> = (0..n)
        .map(|i| hypot2(lp.pts[i], lp.pts[(i + 1) % n]))
        .collect();
    let perimeter: f64 = seg.iter().sum();
    if perimeter < 1e-6 {
        return;
    }
    let half_perim = 0.45 * perimeter;

    // Exact arc-length-bounded turn sum (returns `(signed_turn_rad, actual_arc_len_mm)`):
    // clamps `radius_mm <= 0.45 * perimeter` so small loops never wrap around and double-count
    // vertices, and linearly interpolates the boundary turn when a step crosses `radius_mm`.
    let windowed_arc = |i: usize, radius_mm: f64| -> (f64, f64) {
        let r = radius_mm.min(half_perim);
        let mut sum = turn[i];
        let mut walk = |fwd: bool| -> f64 {
            let mut d = 0.0;
            for k in 1..n {
                let (e_idx, v_idx) = if fwd {
                    ((i + k - 1) % n, (i + k) % n)
                } else {
                    ((i + n - k) % n, (i + n - k) % n)
                };
                let s = seg[e_idx];
                if d + s >= r {
                    if s > 1e-9 {
                        sum += ((r - d) / s).clamp(0.0, 1.0) * turn[v_idx];
                    }
                    return r;
                }
                d += s;
                sum += turn[v_idx];
            }
            d
        };
        let d_back = walk(false);
        let d_fwd = walk(true);
        (sum, (d_back + d_fwd).max(1e-6))
    };

    let sharp: Vec<f64> = (0..n)
        .map(|i| windowed_arc(i, CORNER_WINDOW_MM).0)
        .collect();
    let is_hole = lp.is_hole();
    let mut best: Option<(f64, usize)> = None;
    for i in 0..n {
        let deg = sharp[i].abs().to_degrees();
        let apex = turn[i].abs() >= turn[(i + n - 1) % n].abs()
            && turn[i].abs() >= turn[(i + 1) % n].abs();
        if !apex || !(lp.corners[i] || deg >= CORNER_MIN_DEG) {
            continue;
        }
        // Concave: a right turn on a CCW outer loop, a left turn on a CW hole loop.
        let concave = if is_hole {
            sharp[i] > 0.0
        } else {
            sharp[i] < 0.0
        };
        let overhanging = overhang_probe.is_some_and(|(sdf, z_s, z_below)| {
            runway_overhangs(lp, &seg, perimeter, i, sdf, z_s, z_below)
        });
        let cur = lp.pts[i];
        let rear_bias = cur[1] - 0.05 * (cur[0] - bed_cx).abs() + 1e-3 * (cur[0] - bed_cx);
        // Smooth sharpness weighting + strong rear preference + overhang disqualification:
        // avoids 10-degree quantization cliffs that previously yanked seams from the hidden rear
        // into overhanging front features every few layers.
        let score = if overhanging { -2e6 } else { 0.0 }
            + if concave { 1e6 } else { 0.0 }
            + 10.0 * deg.min(135.0)
            + 5.0 * rear_bias;
        if best.is_none_or(|(s, _)| score > s) {
            best = Some((score, i));
        }
    }
    if best.is_none() {
        // Tier 2: on smooth/filleted contours without sharp vertices (e.g. rounded rectangles,
        // stadiums), compute arc-length-normalized signed mean curvature `kappa = dtheta / ds`.
        // Dividing by exact interpolated arc length makes circles invariant to tessellation
        // chord spacing, and selecting the best `rear_bias` over the top curvature plateau
        // (`|kappa| >= 0.85 * max_k`) keeps capsule/fillet seams rock-steady across layers.
        let curv: Vec<f64> = (0..n)
            .map(|i| {
                let (dth, ds) = windowed_arc(i, FILLET_WINDOW_MM);
                dth / ds
            })
            .collect();
        let mut min_k = f64::INFINITY;
        let mut max_k = 0.0f64;
        for &k in &curv {
            let ak = k.abs();
            min_k = min_k.min(ak);
            max_k = max_k.max(ak);
        }
        let has_flat_wall = seg.iter().any(|&s| s >= 2.0 * FILLET_WINDOW_MM);
        let has_contrast = has_flat_wall || min_k < 0.50 * max_k;
        if max_k >= FILLET_MIN_CURVATURE && has_contrast {
            let plateau = (0.85 * max_k).max(FILLET_MIN_CURVATURE);
            for i in 0..n {
                let ak = curv[i].abs();
                if ak < plateau {
                    continue;
                }
                let concave = if is_hole {
                    curv[i] > 0.0
                } else {
                    curv[i] < 0.0
                };
                let overhanging = overhang_probe.is_some_and(|(sdf, z_s, z_below)| {
                    runway_overhangs(lp, &seg, perimeter, i, sdf, z_s, z_below)
                });
                let cur = lp.pts[i];
                let rear_bias = cur[1] - 0.05 * (cur[0] - bed_cx).abs() + 1e-3 * (cur[0] - bed_cx);
                let score = if overhanging { -2e6 } else { 0.0 }
                    + if concave { 1e6 } else { 0.0 }
                    + rear_bias;
                if best.is_none_or(|(s, _)| score > s) {
                    best = Some((score, i));
                }
            }
        }
    }
    // On uniform-curvature loops (cylinders, circular bores) place inner-hole seams diametrically
    // opposite (+Y vs -Y) from outer-wall seams so concentric print-in-place bearings and tight
    // clearance fits never align two opposing seams face-to-face across a narrow gap.
    let i = best.map_or_else(
        || {
            if is_hole {
                front_point(lp, bed_cx)
            } else {
                rear_point(lp, bed_cx)
            }
        },
        |(_, i)| i,
    );
    rotate_loop(lp, i);
}

/// Index of the loop's rearmost point (+Y, nearest the bed's centre line `x = bed_cx` among
/// equals), inserting it as a vertex when it falls inside an edge: a straight rear face traced
/// as one edge between two corners still gets its seam in the middle, not on a corner.
fn rear_point(lp: &mut ContourLoop, bed_cx: f64) -> usize {
    meridian_point(lp, bed_cx, 1.0)
}

/// Index of the loop's frontmost point (-Y, nearest `x = bed_cx`), diametrically opposite
/// [`rear_point`] so concentric hole and pin seams never face each other across a clearance gap.
fn front_point(lp: &mut ContourLoop, bed_cx: f64) -> usize {
    meridian_point(lp, bed_cx, -1.0)
}

fn meridian_point(lp: &mut ContourLoop, bed_cx: f64, y_sign: f64) -> usize {
    let bias = |p: [f64; 2]| y_sign * p[1] - 0.05 * (p[0] - bed_cx).abs() + 1e-3 * (p[0] - bed_cx);
    let n = lp.pts.len();
    let mut best = (f64::NEG_INFINITY, 0usize, None);
    for i in 0..n {
        let (a, b) = (lp.pts[i], lp.pts[(i + 1) % n]);
        if bias(a) > best.0 + 1e-9 {
            best = (bias(a), i, None);
        }
        // The bias is linear along an edge except where it crosses the centre line.
        if (a[0] - bed_cx) * (b[0] - bed_cx) < 0.0 {
            let t = (bed_cx - a[0]) / (b[0] - a[0]);
            let p = [bed_cx, a[1] + t * (b[1] - a[1])];
            if bias(p) > best.0 + 1e-9 && hypot2(p, a).min(hypot2(p, b)) > 1e-6 {
                best = (bias(p), i, Some(p));
            }
        }
    }
    match best {
        (_, i, Some(p)) => {
            lp.pts.insert(i + 1, p);
            lp.corners.insert(i + 1, false);
            i + 1
        }
        (_, i, None) => i,
    }
}

fn rotate_loop(lp: &mut ContourLoop, i: usize) {
    if i != 0 && i < lp.pts.len() {
        lp.pts.rotate_left(i);
        lp.corners.rotate_left(i);
    }
}

/// Deterministically rotate a closed loop so its start/end seam lands at the best vertex:
/// 1. Concave sharp corner (hidden inside a nook)
/// 2. Sharp convex corner nearest rear (+Y)
/// 3. Smooth rear-aligned meridian (+Y, centered X)
fn align_loop_seam(lp: &mut ContourLoop, bed_cx: f64) {
    let n = lp.pts.len();
    if n < 3 {
        return;
    }
    let is_hole = lp.is_hole();
    let mut best_idx = 0usize;
    let mut best_score = f64::NEG_INFINITY;

    for i in 0..n {
        let prev = lp.pts[(i + n - 1) % n];
        let cur = lp.pts[i];
        let next = lp.pts[(i + 1) % n];
        let sturn = signed_turn_rad(prev, cur, next);
        let aturn_deg = turn_angle_rad(prev, cur, next).to_degrees();

        // Concave corner: right turn on CCW outer loop, left turn on CW hole loop.
        let is_concave = if is_hole {
            sturn > 15.0_f64.to_radians()
        } else {
            sturn < -15.0_f64.to_radians()
        };

        let rear_bias = cur[1] - 0.05 * (cur[0] - bed_cx).abs() + 1e-3 * (cur[0] - bed_cx);
        let score = if is_concave {
            10_000.0 + aturn_deg * 2.0 + 0.1 * rear_bias
        } else if lp.corners[i] || aturn_deg > 35.0 {
            1_000.0 + aturn_deg + 0.5 * rear_bias
        } else {
            rear_bias
        };

        if score > best_score {
            best_score = score;
            best_idx = i;
        }
    }

    rotate_loop(lp, best_idx);
}

/// Nominal deposited beads, including sparse infill. Chord errors are subtracted
/// from the available radius so an arc approximation cannot invent backing.
pub(crate) struct Footprint(Vec<([f64; 2], [f64; 2], f64)>);

fn chords(seg: &PathSegment) -> (usize, f64, f64) {
    match *seg {
        PathSegment::Line { width_mm, .. } => (1, width_mm, 0.),
        PathSegment::Arc {
            radius_mm,
            width_mm,
            ..
        } => {
            // Sagitta <= arc_length² / (8r).
            let n = (seg.length_mm() / (8. * radius_mm * super::WALL_TOL_MM).sqrt()).ceil();
            (n.max(1.) as usize, width_mm, super::WALL_TOL_MM)
        }
        PathSegment::Travel { .. } => unreachable!(),
    }
}

impl Footprint {
    pub(super) fn new(paths: &[ToolPath]) -> Self {
        Self::from_paths(paths.iter(), 0.0)
    }

    /// `squash` (mm) is how far each side of a bead spreads past its nominal width: a first layer
    /// pulled in by the elephant-foot compensation is laid back out by as much.
    pub(super) fn from_paths<'a>(
        paths: impl IntoIterator<Item = &'a ToolPath>,
        squash: f64,
    ) -> Self {
        let mut beads = Vec::new();
        for seg in paths
            .into_iter()
            .filter(|p| p.role != crate::plan::PathRole::Travel)
            .flat_map(|p| &p.segments)
        {
            let (n, width, error) = chords(seg);
            let mut a = seg.start();
            for i in 1..=n {
                let b = if i == n {
                    seg.end()
                } else {
                    seg.point_along(seg.length_mm() * i as f64 / n as f64)
                };
                beads.push((a, b, 0.5 * width + squash - error));
                a = b;
            }
        }
        Self(beads)
    }

    /// Test the starting bead against this footprint. A negative margin allows
    /// a gap between bead edges, for measuring proximity rather than support.
    pub(super) fn near(&self, seg: &PathSegment, margin: f64) -> bool {
        let p = seg.start();
        let extension = 0.5 * chords(seg).1 - margin;
        self.0.iter().any(|&(a, b, r)| {
            let r = r + extension;
            (0..2).all(|k| p[k] >= a[k].min(b[k]) - r && p[k] <= a[k].max(b[k]) + r)
                && crate::contour::point_to_segment_distance(p, a, b) <= r
        })
    }

    /// Apply support last, after even Nearest has chosen its preferred seam and before
    /// travel is routed. Keep fitted primitives intact whenever a vertex is supported.
    pub(super) fn anchor_wall(
        &self,
        path: &mut ToolPath,
        may_move: impl FnOnce(&PathSegment) -> bool,
    ) -> bool {
        // A compensated first layer or sloping wall can support a seam by bead
        // overlap even when the nozzle axis falls just outside its footprint.
        let margin = crate::supports::ANCHOR_PLAN_MARGIN_MM;
        let supported = |seg: &PathSegment| self.near(seg, margin);
        let Some(first) = path.segments.first() else {
            return false;
        };
        if supported(first) {
            return true;
        }
        if !may_move(first) {
            return false;
        }
        if let Some(i) = path.segments.iter().skip(1).position(supported) {
            let i = i + 1;
            path.segments.rotate_left(i);
            return true;
        }
        // A bridge can cross a pier entirely between vertices. Intersect its
        // chords with the prior beads, then split the original line or arc.
        for (i, seg) in path.segments.iter().enumerate() {
            let (n, width, error) = chords(seg);
            let step = seg.length_mm() / n as f64;
            let mut a = seg.start();
            for j in 0..n {
                let b = seg.point_along(step * (j + 1) as f64);
                let interval = self
                    .0
                    .iter()
                    .filter_map(|&(c, d, r)| {
                        crate::supports::segment_capsule_interval(
                            a,
                            b,
                            c,
                            d,
                            r + 0.5 * width - margin - error,
                        )
                    })
                    .max_by(|x, y| (x.1 - x.0).total_cmp(&(y.1 - y.0)));
                a = b;
                let Some((lo, hi)) = interval else { continue };
                let p = seg.point_along(step * (j as f64 + (lo + hi) * 0.5));
                let mut tail = seg.clone();
                match &mut tail {
                    PathSegment::Line { start, .. } | PathSegment::Arc { start, .. } => *start = p,
                    PathSegment::Travel { .. } => unreachable!(),
                }
                match &mut path.segments[i] {
                    PathSegment::Line { end, .. } | PathSegment::Arc { end, .. } => *end = p,
                    PathSegment::Travel { .. } => unreachable!(),
                }
                path.segments.insert(i + 1, tail);
                path.segments.rotate_left(i + 1);
                return true;
            }
        }
        false
    }
}

#[test]
fn wall_anchor_between_vertices_keeps_the_fitted_loop() {
    use crate::plan::PathRole;
    let mut wall = ToolPath {
        role: PathRole::InnerWall,
        closed: true,
        target_iso_level_mm: None,
        segments: vec![
            PathSegment::Line {
                start: [-5., 0.],
                end: [5., 0.],
                width_mm: 0.4,
                feed_mm_s: 30.,
            },
            PathSegment::Arc {
                start: [5., 0.],
                end: [-5., 0.],
                center: [0., 0.],
                radius_mm: 5.,
                ccw: true,
                width_mm: 0.4,
                feed_mm_s: 30.,
            },
        ],
    };
    let original = wall.clone();
    // A sparse layer may have no bead anywhere below the wall.
    assert!(!Footprint(vec![([0., 2.], [0., 3.], 0.2)]).anchor_wall(&mut wall, |_| true));
    assert_eq!(wall, original);
    for y in [0., 5.] {
        let mut wall = original.clone();
        let pier = Footprint(vec![([0., y - 1.], [0., y + 1.], 0.2)]);
        assert!(pier.anchor_wall(&mut wall, |_| true));
        let start = wall.segments[0].start();
        assert!(hypot2(start, [0., y]) <= 0.2);
        assert_eq!(start, wall.segments.last().unwrap().end());
        let length: f64 = wall.segments.iter().map(PathSegment::length_mm).sum();
        assert!((length - 10. - 5. * std::f64::consts::PI).abs() < 1e-9);
    }
}
