//! Exact B-rep adapters for Ink's Class 2 field operators (`ink step export`).
//!
//! Ink defines `(offset-shape f d)` and `(- f d)` as the level set `f <= d`, and `(shell f t)` as
//! `f <= t/2` minus `f < -t/2`. Both distribute through `min` / `max` / `neg`, so the evaluator
//! re-derives a shape at a shifted level (`ink_eval`'s offset mode) and asks this module only for
//! the level sets of the leaves Ink defines as exact distances, each as analytic geometry:
//!
//! - `box`, `rounded-box`: grown boxes round every edge at the level (`rounded-box`), shrunk ones
//!   stay sharp; cylinders and cones grow and shrink as the revolved level set of their axial
//!   section (planes, cylinders, cones and tori, never NURBS).
//! - 2D leaves: circles, rectangles, rounded rectangles, rings and hexagons (true distances:
//!   corners round when grown) and straight-edged `polygon` profiles. Axis-aligned rectangles
//!   round under distance growth. A raw shift of their half-planes keeps the corners mitred.
//!
//! Also here: concentric `loft-z` (cone frusta and hollow frusta: Ink blends the two fields
//! linearly, which is a straight generator only when the same radial term is active in both
//! sections). Path solids (`sweep`, `tube`, `pipe`) are in `crate::sweep`.

pub(crate) mod growth;

use std::f64::consts::FRAC_PI_2;

use cad_values::Region2;
use solidcore_ops::Body;
use solidcore_ops::blend::{self, Blend, BlendOptions, Corners, Turn};
use solidcore_ops::boolean::BooleanOp;

use crate::brep_ops::{self as ops, Mat4};
pub(crate) use crate::sweep::{frame_matrix, tube};

/// Far enough to stand in for infinity for any part the exporter replays (10 m).
const FAR: f64 = 10_000.0;
const FAR_BOX: [[f64; 2]; 2] = [[-FAR; 2], [FAR; 2]];
/// Smallest size a level set keeps before it counts as vanished.
const TINY: f64 = 1e-9;

fn clip_polygon_region(region: Vec<Region2>, term: &crate::ink_cli::PolygonRegion, reach: f64) -> Result<Vec<Region2>, String> {
    use crate::ink_cli::PolygonRegion::*;
    use cad_values::{Loop2, Vec2};
    if region.is_empty() {
        return Ok(region);
    }
    match term {
        &HalfPlane { normal: [x, y], offset } => {
            let cutter = ops::halfspace_2d_with_reach(x, y, offset, reach)?;
            ops::bool_2d(&region, &cutter, BooleanOp::Intersect)
        }
        &Disc { center: [x, y], radius } => {
            if radius <= 0.0 {
                return Ok(vec![]);
            }
            let circle = Region2 { outer: Loop2::circle(Vec2::new(x, y), radius), holes: vec![] };
            ops::bool_2d(&region, &[circle], BooleanOp::Intersect)
        }
        All(terms) => terms.iter().try_fold(region, |r, t| clip_polygon_region(r, t, reach)),
        Any(terms) => terms.iter().try_fold(vec![], |acc, t| {
            let part = clip_polygon_region(region.clone(), t, reach)?;
            ops::bool_2d(&acc, &part, BooleanOp::Union)
        }),
        Not(tool) => {
            let cut = clip_polygon_region(region.clone(), tool, reach)?;
            ops::bool_2d(&region, &cut, BooleanOp::Subtract)
        }
    }
}

fn region_axis_mask(term: &crate::ink_cli::PolygonRegion) -> u8 {
    use crate::ink_cli::PolygonRegion::*;
    match term {
        HalfPlane { normal: [x, y], .. } => u8::from(*x != 0.0) | (u8::from(*y != 0.0) << 1),
        Disc { .. } => 3,
        All(v) | Any(v) => v.iter().fold(0, |m, t| m | region_axis_mask(t)),
        Not(t) => region_axis_mask(t),
    }
}

/// True when any negated `All` (a concave pocket read at positive level `-lvl`) has
/// independent-axis operand groups that `ink_core::distance::exact` rewrites to `emax`.
fn has_neg_independent_axes(term: &crate::ink_cli::PolygonRegion, under_neg: bool) -> bool {
    use crate::ink_cli::PolygonRegion::*;
    match term {
        HalfPlane { .. } | Disc { .. } => false,
        Not(inner) => has_neg_independent_axes(inner, !under_neg),
        Any(terms) => terms.iter().any(|t| has_neg_independent_axes(t, under_neg)),
        All(terms) => {
            if under_neg {
                let mut ops_masks = Vec::new();
                let mut stack: Vec<&crate::ink_cli::PolygonRegion> = terms.iter().collect();
                while let Some(node) = stack.pop() {
                    if let All(inner) = node {
                        stack.extend(inner.iter());
                    } else {
                        ops_masks.push(region_axis_mask(node));
                    }
                }
                let mut groups: Vec<u8> = Vec::new();
                for mask in ops_masks {
                    let mut combined = mask;
                    groups.retain(|&g| {
                        if g & combined != 0 {
                            combined |= g;
                            false
                        } else {
                            true
                        }
                    });
                    groups.push(combined);
                }
                if groups.iter().filter(|&&g| g != 0).count() > 1 {
                    return true;
                }
            }
            terms.iter().any(|t| has_neg_independent_axes(t, under_neg))
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum AxisSide {
    Below,
    Above,
}

/// Mirror `ink-lang`'s `OffAxis::rewrite` for `revolve-z` on a `PolygonRegion` tree:
/// drop half-planes active only at `x < 0` (`Side::Below` in `All`, `Side::Above` in `Any`).
fn drop_off_axis(term: crate::ink_cli::PolygonRegion, cur_level: f64) -> Result<crate::ink_cli::PolygonRegion, AxisSide> {
    use crate::ink_cli::PolygonRegion::*;
    match term {
        HalfPlane { normal: [nx, ny], offset } if ny == 0.0 => {
            let c = cur_level - offset;
            if nx < 0.0 && c <= 1e-12 {
                Err(AxisSide::Below)
            } else if nx > 0.0 && c >= -1e-12 {
                Err(AxisSide::Above)
            } else {
                Ok(HalfPlane { normal: [nx, ny], offset })
            }
        }
        All(terms) => {
            let mut kept = Vec::with_capacity(terms.len());
            for t in terms {
                match drop_off_axis(t, cur_level) {
                    Ok(k) => kept.push(k),
                    Err(AxisSide::Below) => {}
                    Err(AxisSide::Above) => return Err(AxisSide::Above),
                }
            }
            if kept.is_empty() { Err(AxisSide::Below) } else { Ok(All(kept)) }
        }
        Any(terms) => {
            let mut kept = Vec::with_capacity(terms.len());
            for t in terms {
                match drop_off_axis(t, cur_level) {
                    Ok(k) => kept.push(k),
                    Err(AxisSide::Above) => {}
                    Err(AxisSide::Below) => return Err(AxisSide::Below),
                }
            }
            if kept.is_empty() { Err(AxisSide::Above) } else { Ok(Any(kept)) }
        }
        Not(inner) => match drop_off_axis(*inner, -cur_level) {
            Ok(k) => Ok(Not(Box::new(k))),
            Err(AxisSide::Below) => Err(AxisSide::Above),
            Err(AxisSide::Above) => Err(AxisSide::Below),
        },
        other => Ok(other),
    }
}

/// Clip within Ink's own shifted bounds. Arc terms include their chords:
/// neither shrinking the circles alone nor growing the outline as a rolling
/// disc gives the level of this field, even at a smooth arc join.
pub fn arc_level(vertices: &[[f64; 3]], level: f64) -> Result<Vec<Region2>, String> {
    use crate::ink_cli::PolygonLevel;
    use cad_values::{Loop2, Vec2};

    let PolygonLevel { bounds: [[x0, y0], [x1, y1]], region: tree } = crate::ink_cli::polygon_level(vertices, level)?;
    if x0 >= x1 || y0 >= y1 {
        return Err("the shift consumes the polygon bounds".into());
    }
    let bounds = [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
    let reach = x0.abs().max(x1.abs()).hypot(y0.abs().max(y1.abs())) + 1.0;
    let result = clip_polygon_region(vec![Region2 { outer: Loop2::polygon(&bounds), holes: vec![] }], &tree, reach)?;
    if result.is_empty() {
        return Err("no closed region at the shifted polygon level".into());
    }
    Ok(result)
}

/// Exact inset of a flat straight-edged non-convex polygon via Ink's own
/// half-plane tree, preserving pocket caps, inner corners and neck splits.
pub fn nonconvex_inset(vertices: &[[f64; 3]], level: f64, drop_axis: bool, check_exact_neg: bool) -> Result<Option<Vec<Region2>>, String> {
    use crate::ink_cli::{PolygonLevel, PolygonRegion};
    use cad_values::{Loop2, Vec2};

    let PolygonLevel { bounds: [[mut x0, y0], [x1, y1]], region: mut tree } = crate::ink_cli::polygon_level(vertices, level)?;
    if check_exact_neg && has_neg_independent_axes(&tree, false) {
        return Err("insetting this non-convex polygon under offset-shape/shell rounds its orthogonal pocket corners; use a raw field shift instead".into());
    }
    if drop_axis {
        if x0 + level <= 1e-12 {
            x0 = 0.0;
        }
        tree = match drop_off_axis(tree, level) {
            Ok(t) => t,
            Err(AxisSide::Below) => PolygonRegion::All(vec![]),
            Err(AxisSide::Above) => return Ok(None),
        };
    }
    if x0 >= x1 || y0 >= y1 {
        return Ok(None);
    }
    let bounds = [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
    let reach = x0.abs().max(x1.abs()).hypot(y0.abs().max(y1.abs())) + 1.0;
    let result = clip_polygon_region(vec![Region2 { outer: Loop2::polygon(&bounds), holes: vec![] }], &tree, reach)?;
    Ok((!result.is_empty()).then_some(result))
}

/// A polygon vertex: (x, y, bulge of the edge to the next vertex).
pub type PolyV = (f64, f64, f64);

fn signed_area(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (a, b) = (pts[i], pts[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        * 0.5
}

/// Counter-clockwise copy of `pts`, with repeated and collinear-in-place points dropped.
pub fn ccw(pts: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut v: Vec<[f64; 2]> = Vec::with_capacity(pts.len());
    for &p in pts {
        if v.last().is_none_or(|q: &[f64; 2]| (q[0] - p[0]).hypot(q[1] - p[1]) > TINY) {
            v.push(p);
        }
    }
    while v.len() > 1 && (v[0][0] - v[v.len() - 1][0]).hypot(v[0][1] - v[v.len() - 1][1]) <= TINY {
        v.pop();
    }
    if signed_area(&v) < 0.0 {
        v.reverse();
    }
    v
}

fn cross2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn unit2(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l = dx.hypot(dy);
    [dx / l, dy / l]
}

/// Whether the counter-clockwise polygon `pts` turns left (or goes straight) at every corner.
pub fn is_convex(pts: &[[f64; 2]]) -> bool {
    let n = pts.len();
    (0..n).all(|i| {
        let d0 = unit2(pts[(i + n - 1) % n], pts[i]);
        let d1 = unit2(pts[i], pts[(i + 1) % n]);
        cross2(d0, d1) >= -1e-12
    })
}

/// Clip a rectangle by the half-planes `n . p <= c` (n unit).
fn halfplanes_polygon(bounds: [[f64; 2]; 2], planes: &[([f64; 2], f64)]) -> Option<Vec<[f64; 2]>> {
    let [[x0, y0], [x1, y1]] = bounds;
    let mut poly = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    for &(n, c) in planes {
        let side = |p: [f64; 2]| n[0] * p[0] + n[1] * p[1] - c;
        let mut out = Vec::with_capacity(poly.len() + 1);
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            let (sa, sb) = (side(a), side(b));
            if sa <= 0.0 {
                out.push(a);
            }
            if (sa < 0.0 && sb > 0.0) || (sa > 0.0 && sb < 0.0) {
                let t = sa / (sa - sb);
                out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            }
        }
        poly = out;
        if poly.len() < 3 {
            return None;
        }
    }
    let poly = ccw(&poly);
    (poly.len() >= 3 && signed_area(&poly) > TINY).then_some(poly)
}

/// Outward edge half-planes `n . p <= c` of a counter-clockwise polygon.
fn edge_halfplanes(pts: &[[f64; 2]]) -> Vec<([f64; 2], f64)> {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let d = unit2(pts[i], pts[(i + 1) % n]);
            let nn = [d[1], -d[0]];
            (nn, nn[0] * pts[i][0] + nn[1] * pts[i][1])
        })
        .collect()
}

/// The level set `d <= e` of the exact (Euclidean) distance to the convex counter-clockwise
/// polygon `pts`: grown (`e > 0`) its corners round to radius `e`; shrunk (`e < 0`) it is the
/// intersection of its edges' half-planes moved in, corners sharp. `None` when it vanishes.
pub fn convex_level(pts: &[[f64; 2]], e: f64) -> Option<Vec<PolyV>> {
    if e <= 0.0 {
        let planes: Vec<_> = edge_halfplanes(pts).into_iter().map(|(n, c)| (n, c + e)).collect();
        return halfplanes_polygon(FAR_BOX, &planes).map(|p| p.into_iter().map(|q| (q[0], q[1], 0.0)).collect());
    }
    let n = pts.len();
    let mut out = Vec::with_capacity(2 * n);
    for i in 0..n {
        let d0 = unit2(pts[(i + n - 1) % n], pts[i]);
        let d1 = unit2(pts[i], pts[(i + 1) % n]);
        let (n0, n1) = ([d0[1], -d0[0]], [d1[1], -d1[0]]);
        let turn = cross2(d0, d1).atan2(d0[0] * d1[0] + d0[1] * d1[1]);
        let v = pts[i];
        if turn.abs() < 1e-12 {
            out.push((v[0] + e * n0[0], v[1] + e * n0[1], 0.0));
        } else {
            out.push((v[0] + e * n0[0], v[1] + e * n0[1], (turn / 4.0).tan()));
            out.push((v[0] + e * n1[0], v[1] + e * n1[1], 0.0));
        }
    }
    Some(out)
}

/// Ink intersects the polygon's edge field with its bounding box. A growing mitre
/// can reach the shifted box first, leaving a short flat across the corner.
fn grown_polygon_box(pts: &[[f64; 2]], e: f64) -> [[f64; 2]; 2] {
    let lo = [0, 1].map(|k| pts.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min));
    let hi = [0, 1].map(|k| pts.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max));
    // Match ink-lang's Loop::extent: 100 times the polygon allowance, rounded
    // outwards before shifting the four planes by the requested level.
    let pad = 100.0 * (1e-9 * (hi[0] - lo[0]).hypot(hi[1] - lo[1]).max(1e-300));
    let upper = |x: f64| {
        let sum = x + pad;
        let err = if x.abs() >= pad { pad - (sum - x) } else { x - (sum - pad) };
        if err > 0.0 { sum.next_up() } else { sum }
    };
    [lo.map(|x| -upper(-x) - e), hi.map(|x| upper(x) + e)]
}

/// Level set of a straight-edged counter-clockwise polygon. `drop[i]` omits an
/// edge on the axis for `revolve-z`, where it bounds only at negative radius.
pub fn mitred_level(pts: &[[f64; 2]], e: f64, drop: &[bool]) -> Result<Option<Vec<[f64; 2]>>, String> {
    let n = pts.len();
    if is_convex(pts) {
        let planes: Vec<_> = edge_halfplanes(pts)
            .into_iter()
            .enumerate()
            // At a positive level an axis wall is already outside the swept
            // half-plane. Keep all the lines, including slopes crossing it.
            .filter(|(i, _)| e > 0.0 || !drop[*i])
            .map(|(_, (nn, c))| (nn, c + e))
            .collect();
        let bounds = if e > 0.0 { grown_polygon_box(pts, e) } else { FAR_BOX };
        return Ok(halfplanes_polygon(bounds, &planes));
    }
    // A non-convex polygon: its half-plane tree mitres each corner while no edge vanishes.
    let mut src = pts.to_vec();
    for i in 0..n {
        if drop[i] {
            // Carry a dropped edge's ends far out along their horizontal neighbours.
            let (a, b) = (i, (i + 1) % n);
            let horizontal = |k: usize, l: usize| (src[k][1] - src[l][1]).abs() < TINY;
            if !(horizontal((a + n - 1) % n, a) && horizontal(b, (b + 1) % n)) {
                return Err("a non-convex profile's axis edge must meet horizontal edges to be offset".into());
            }
            src[a][0] = -FAR;
            src[b][0] = -FAR;
        }
    }
    let lines: Vec<([f64; 2], f64)> = edge_halfplanes(&src).into_iter().map(|(nn, c)| (nn, c + e)).collect();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let (p, q) = (lines[(i + n - 1) % n], lines[i]);
        let det = cross2(p.0, q.0);
        if det.abs() < 1e-12 {
            out.push([src[i][0] + e * q.0[0], src[i][1] + e * q.0[1]]);
        } else {
            out.push([(p.1 * q.0[1] - q.1 * p.0[1]) / det, (p.0[0] * q.1 - q.0[0] * p.1) / det]);
        }
    }
    for i in 0..n {
        let (a0, b0) = (src[i], src[(i + 1) % n]);
        let (a1, b1) = (out[i], out[(i + 1) % n]);
        let dot = (b0[0] - a0[0]) * (b1[0] - a1[0]) + (b0[1] - a0[1]) * (b1[1] - a1[1]);
        if dot <= TINY {
            return Err(format!("an offset of {e} mm collapses edge {i} of a non-convex polygon"));
        }
    }
    if signed_area(&out) <= TINY {
        return Err(format!("an offset of {e} mm inverts or collapses a non-convex polygon"));
    }
    for i in 0..n {
        let (a, b) = (out[i], out[(i + 1) % n]);
        for j in (i + 2)..n {
            if i == 0 && j + 1 == n {
                continue;
            }
            if segs_distance(a, b, out[j], out[(j + 1) % n]) <= TINY {
                return Err(format!("an offset of {e} mm causes a non-convex polygon to self-intersect"));
            }
        }
    }
    if e < 0.0 {
        let inset = -e;
        let tol = 1e-6 * inset.max(1.0);
        for i in 0..n {
            let dropped_vert = drop[i] || drop[(i + n - 1) % n];
            if !dropped_vert && !point_in_polygon(out[i], &src) {
                return Err(format!("an offset of {e} mm moves a non-convex polygon outside itself"));
            }
            if drop[i] {
                continue;
            }
            let (a, b) = (out[i], out[(i + 1) % n]);
            for j in 0..n {
                if drop[j] {
                    continue;
                }
                if segs_distance(a, b, src[j], src[(j + 1) % n]) < inset - tol {
                    return Err(format!("an offset of {e} mm closes a neck or crosses an opposing wall of a non-convex polygon"));
                }
            }
        }
    }
    Ok(Some(out))
}

fn point_seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (abx, aby) = (b[0] - a[0], b[1] - a[1]);
    let l2 = abx * abx + aby * aby;
    let t = if l2 <= 1e-24 { 0.0 } else { (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / l2).clamp(0.0, 1.0) };
    (p[0] - (a[0] + t * abx)).hypot(p[1] - (a[1] + t * aby))
}

fn segs_distance(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let sub = |u: [f64; 2], v: [f64; 2]| [u[0] - v[0], u[1] - v[1]];
    let (o1, o2) = (cross2(sub(b, a), sub(c, a)), cross2(sub(b, a), sub(d, a)));
    let (o3, o4) = (cross2(sub(d, c), sub(a, c)), cross2(sub(d, c), sub(b, c)));
    if ((o1 > 0.0 && o2 < 0.0) || (o1 < 0.0 && o2 > 0.0)) && ((o3 > 0.0 && o4 < 0.0) || (o3 < 0.0 && o4 > 0.0)) {
        return 0.0;
    }
    point_seg_dist(a, c, d).min(point_seg_dist(b, c, d)).min(point_seg_dist(c, a, b)).min(point_seg_dist(d, a, b))
}

fn point_in_polygon(p: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x_cross = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if p[0] < x_cross {
                inside = !inside;
            }
        }
    }
    inside
}

pub fn regions_of(verts: &[PolyV]) -> Result<Vec<Region2>, String> {
    ops::polygon_2d(verts)
}

/// The region kept at `x >= 0` (the half-plane a revolve sweeps).
pub fn clip_right(regs: &[Region2]) -> Result<Vec<Region2>, String> {
    if regs.is_empty() {
        return Ok(Vec::new());
    }
    // The ordinary halfspace proxy has a fixed reach. The only boundary
    // allowed to touch this profile is the axis, even far from the origin.
    let (lo, hi) = crate::ink_eval::profile_2d_bounds(regs).ok_or("revolve-z: no finite profile bounds")?;
    let pad = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1.0);
    let (x, y0, y1) = (hi[0].max(0.0) + pad, lo[1] - pad, hi[1] + pad);
    let side = ops::polygon_2d(&[(0.0, y0, 0.0), (x, y0, 0.0), (x, y1, 0.0), (0.0, y1, 0.0)])?;
    ops::bool_2d(regs, &side, BooleanOp::Intersect)
}

/// A solid of revolution about z from a section given on both sides of the axis.
fn revolve_section(verts: &[PolyV]) -> Result<Body, String> {
    let half = clip_right(&regions_of(verts)?)?;
    if half.is_empty() {
        return Err("level set vanishes".into());
    }
    ops::revolve_z_regions(&half)
}

fn vanished(what: &str, e: f64) -> String {
    format!("an offset of {e} mm consumes the whole {what}")
}

/// Level `e` of `(box sx sy sz)` (exact): grown, every edge rounds to `e`; shrunk, sharp.
pub fn box_level(s: [f64; 3], e: f64) -> Result<Body, String> {
    let g = [s[0] + 2.0 * e, s[1] + 2.0 * e, s[2] + 2.0 * e];
    if g.iter().any(|v| *v <= TINY) {
        return Err(vanished("box", e));
    }
    if e > TINY { ops::prim_rounded_box(g[0], g[1], g[2], e) } else { ops::prim_box(g[0], g[1], g[2]) }
}

/// Level `e` of `(rounded-box sx sy sz r)` = the box `s - 2r` at level `r + e`.
pub fn rounded_box_level(s: [f64; 3], r: f64, e: f64) -> Result<Body, String> {
    let inner = [s[0] - 2.0 * r, s[1] - 2.0 * r, s[2] - 2.0 * r];
    if inner.iter().any(|v| *v <= TINY) {
        return Err("rounded-box with radius reaching half its size has no exact offset adapter".into());
    }
    box_level(inner, r + e)
}

pub fn sphere_level(r: f64, e: f64) -> Result<Body, String> {
    if r + e <= TINY {
        return Err(vanished("sphere", e));
    }
    ops::prim_sphere(r + e)
}

pub fn torus_level(major: f64, minor: f64, e: f64) -> Result<Body, String> {
    if minor + e <= TINY {
        return Err(vanished("torus", e));
    }
    if minor + e >= major - TINY {
        return Err("an offset that closes the torus's hole has no exact adapter".into());
    }
    ops::prim_torus_z(major, minor + e)
}

/// Ink's `(capsule-z h r)` runs from z = 0 to z = h.
pub fn capsule_z(h: f64, r: f64) -> Result<Body, String> {
    if r <= TINY {
        return Err(format!("capsule-z radius must be positive, got {r}"));
    }
    if h.abs() <= TINY {
        return ops::prim_sphere(r);
    }
    let b = ops::prim_capsule_z(h.abs(), r)?;
    b.transform(&ops::mat_translate(0.0, 0.0, 0.5 * h)).map_err(|e| e.to_string())?;
    Ok(b)
}

/// Level `e` of a cylinder or cone about z: its axial section (both sides of the axis) grown or
/// shrunk as an exact convex distance, then revolved.
fn revolved_convex_level(section: &[[f64; 2]], e: f64, what: &str) -> Result<Body, String> {
    let sec = ccw(section);
    let lvl = convex_level(&sec, e).ok_or_else(|| vanished(what, e))?;
    revolve_section(&lvl)
}

pub fn cylinder_level(axis: char, r: f64, h: f64, e: f64) -> Result<Body, String> {
    let (hr, hh) = (r, 0.5 * h);
    let b = revolved_convex_level(&[[-hr, -hh], [hr, -hh], [hr, hh], [-hr, hh]], e, "cylinder")?;
    let m = match axis {
        'x' => Some(solidcore_ops::affine::rotation([0.0; 3], [0.0, 1.0, 0.0], FRAC_PI_2)),
        'y' => Some(solidcore_ops::affine::rotation([0.0; 3], [1.0, 0.0, 0.0], -FRAC_PI_2)),
        _ => None,
    };
    if let Some(m) = m {
        b.transform(&m.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    }
    Ok(b)
}

pub fn cone_level(r0: f64, r1: f64, z0: f64, z1: f64, e: f64) -> Result<Body, String> {
    let mut sec = vec![[-r0, z0], [r0, z0], [r1, z1], [-r1, z1]];
    sec.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) <= TINY);
    revolved_convex_level(&sec, e, "cone")
}

/// The z-axis edges whose every sample lies at `coord[axis] == at`.
fn rim_edges(body: &Body, order: &solidcore_ops::Order, axis: usize, at: f64) -> Vec<usize> {
    (0..order.edges.len()).filter(|&ei| body.edge_points(order, ei, 5).is_ok_and(|pts| !pts.is_empty() && pts.iter().all(|p| (p[axis] - at).abs() < 1e-6))).collect()
}

/// Extrude a profile between two planes and round both rims, including holes.
pub fn extrude_rounded(profile: &[Region2], axis: char, lo: f64, hi: f64, e: f64) -> Result<Body, String> {
    let b = ops::extrude_regions(profile, axis, lo, hi)?;
    let k = match axis {
        'x' => 0,
        'y' => 1,
        _ => 2,
    };
    let (_, order) = b.to_record().map_err(|e| format!("to_record: {e}"))?;
    let mut edges = rim_edges(&b, &order, k, lo);
    let top = rim_edges(&b, &order, k, hi);
    if edges.is_empty() || edges.len() != top.len() {
        return Err("extrusion lacks matching rims to round".into());
    }
    edges.extend(top);
    let sizes = vec![e; edges.len()];
    let opts = BlendOptions { turn: Turn::Auto, ..Default::default() };
    blend::blend_ordered(&b, &order, Blend::Round, &edges, &sizes, &[], Corners::Filled, opts)
        .map_err(|err| format!("rounding an extrusion's rims to {} mm failed: {}", ops::mm(e), ops::blend_error(&err)))?;
    Ok(b)
}

// ---------------------------------------------------------------- loft-z

/// A radial 2D leaf: the field is a convex piecewise-linear function of the distance to `c`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Radial {
    Circle { c: [f64; 2], r: f64 },
    Ring { c: [f64; 2], ri: f64, ro: f64 },
}

impl Radial {
    pub fn centre(&self) -> [f64; 2] {
        match *self {
            Radial::Circle { c, .. } | Radial::Ring { c, .. } => c,
        }
    }
    pub fn moved(self, m: &Mat4, scale: f64) -> Radial {
        let c = self.centre();
        let p = ops::apply_point(m, [c[0], c[1], 0.0]);
        match self {
            Radial::Circle { r, .. } => Radial::Circle { c: [p[0], p[1]], r: r * scale },
            Radial::Ring { ri, ro, .. } => Radial::Ring { c: [p[0], p[1]], ri: ri * scale, ro: ro * scale },
        }
    }
    /// (inner radius or None, outer radius) at level 0.
    fn radii(&self) -> (Option<f64>, f64) {
        match *self {
            Radial::Circle { r, .. } => (None, r),
            Radial::Ring { ri, ro, .. } => (Some(ri), ro),
        }
    }
}

/// `(loft-z g0 g1 z0 z1)` = `max(mix(g0, g1, k), slab)` for concentric radial sections: the
/// outer wall is the cone through both outer radii, the inner the cone through both inner radii,
/// as long as each wall's term is the active one in both sections all the way up (else the
/// blended field curves the wall: a hyperboloid, refused).
pub fn loft_radial(a: Radial, b: Radial, z0: f64, z1: f64) -> Result<Body, String> {
    let (ca, cb) = (a.centre(), b.centre());
    if (ca[0] - cb[0]).hypot(ca[1] - cb[1]) > 1e-9 {
        return Err("loft-z between off-centre sections blends fields into a non-analytic surface (sections pinch, Ink's own caveat)".into());
    }
    let (lo, hi) = (z0.min(z1), z0.max(z1));
    if hi - lo <= TINY {
        return Err("loft-z needs z1 != z0".into());
    }
    let (ra, rb) = if z0 <= z1 { (a.radii(), b.radii()) } else { (b.radii(), a.radii()) };
    let sec: Vec<[f64; 2]> = match (ra, rb) {
        ((None, r0), (None, r1)) => vec![[0.0, lo], [r0, lo], [r1, hi], [0.0, hi]],
        ((Some(i0), o0), (Some(i1), o1)) => {
            let (m0, m1) = (0.5 * (i0 + o0), 0.5 * (i1 + o1));
            if o0 < m1 || o1 < m0 || i0 > m1 || i1 > m0 {
                return Err("loft-z between rings whose walls overlap less than half their thickness curves the walls (non-analytic)".into());
            }
            vec![[i0, lo], [o0, lo], [o1, hi], [i1, hi]]
        }
        _ => return Err("loft-z from a disc to a ring opens its bore along a hyperboloid (non-analytic)".into()),
    };
    let verts: Vec<PolyV> = sec.iter().map(|p| (p[0], p[1], 0.0)).collect();
    let b = ops::revolve_z_regions(&regions_of(&verts)?)?;
    b.transform(&ops::mat_translate(ca[0], ca[1], 0.0)).map_err(|e| e.to_string())?;
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn convex_levels_round_grown_corners_and_clip_shrunk_ones() {
        let sq = ccw(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let grown = convex_level(&sq, 1.0).unwrap();
        assert_eq!(grown.len(), 8);
        let arcs = grown.iter().filter(|v| (v.2 - (FRAC_PI_2 / 4.0).tan()).abs() < 1e-12).count();
        assert_eq!(arcs, 4, "{grown:?}");
        let shrunk = convex_level(&sq, -2.0).unwrap();
        let xs: Vec<f64> = shrunk.iter().map(|v| v.0).collect();
        assert!(xs.iter().all(|x| (x - 2.0).abs() < 1e-9 || (x - 8.0).abs() < 1e-9), "{shrunk:?}");
        assert!(convex_level(&sq, -5.0).is_none());
    }

    #[test]
    fn growing_a_diamond_clips_all_four_mitres() {
        let diamond = [[0.0, -4.0], [3.0, 0.0], [0.0, 4.0], [-3.0, 0.0]];
        let grown = mitred_level(&diamond, 1.0, &[false; 4]).unwrap().unwrap();
        // Diagonal of the bounding box is 10 mm, so Ink pads it by 1e-6 mm.
        assert_eq!(grown.len(), 8);
        for (k, limit) in [(0, 4.000001), (1, 5.000001)] {
            for side in [-limit, limit] {
                assert_eq!(grown.iter().filter(|p| (p[k] - side).abs() < 1e-12).count(), 2, "{grown:?}");
            }
        }
    }

    #[test]
    fn mitred_levels_keep_corners_sharp_and_refuse_collapsing_edges() {
        let ell = ccw(&[[0.0, 0.0], [30.0, 0.0], [30.0, 10.0], [10.0, 10.0], [10.0, 30.0], [0.0, 30.0]]);
        let none = vec![false; ell.len()];
        let g = mitred_level(&ell, 1.0, &none).unwrap().unwrap();
        assert!(g.iter().any(|p| (p[0] - 31.0).abs() < 1e-9 && (p[1] - 11.0).abs() < 1e-9), "{g:?}");
        assert!(g.iter().any(|p| (p[0] - 11.0).abs() < 1e-9 && (p[1] - 11.0).abs() < 1e-9), "{g:?}");
        assert!(mitred_level(&ell, -6.0, &none).is_err());
        // The axis edge of a turned profile is dropped: shrinking leaves the axis solid.
        let rect = ccw(&[[0.0, -10.0], [10.0, -10.0], [10.0, 10.0], [0.0, 10.0]]);
        let drop: Vec<bool> = (0..4).map(|i| rect[i][0].abs() < 1e-9 && rect[(i + 1) % 4][0].abs() < 1e-9).collect();
        let s = mitred_level(&rect, -1.0, &drop).unwrap().unwrap();
        assert!(s.iter().any(|p| p[0] < -100.0), "{s:?}");
    }

    #[test]
    fn mitred_level_refuses_dumbbell_inset_closing_its_neck() {
        // Two 8x10 lobes joined by a 2 mm tall neck (y in [-1, 1], x in [-2, 2]).
        let dumbbell =
            ccw(&[[-10.0, -5.0], [-2.0, -5.0], [-2.0, -1.0], [2.0, -1.0], [2.0, -5.0], [10.0, -5.0], [10.0, 5.0], [2.0, 5.0], [2.0, 1.0], [-2.0, 1.0], [-2.0, 5.0], [-10.0, 5.0]]);
        let none = vec![false; dumbbell.len()];
        assert!(mitred_level(&dumbbell, -0.5, &none).unwrap().is_some());
        assert!(mitred_level(&dumbbell, -1.0, &none).is_err());
        assert!(mitred_level(&dumbbell, -1.5, &none).is_err());
    }
}
