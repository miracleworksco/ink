//! Freeform `loft-z` (`export --freeform`): Ink's blend of two profile fields, fitted by the
//! shared section skin where the analytic replay refuses.
//!
//! `(loft-z g0 g1 z0 z1)` is `max(mix(g0, g1, k), slab-z z0 z1)` with `k = clamp((z - z0) /
//! (z1 - z0), 0, 1)`; read at level `L` its solid is `{mix ≤ L}` over `z0 - L ≤ z ≤ z1 + L`
//! (a plain `max`, so the slab stays a sharp cut). Each section is found the same way: a ray
//! from a point inside it, at an angle, out to the one place the blended field crosses `L`.
//! The point moves with the blend, from the deepest point of g0's outer loop to g1's, so
//! off-centre sections stay inside their own rays. Holes are found from their own deepest
//! points and cut. Anything else a ray meets (a second crossing, a centre outside its
//! section, a section past the profiles' bounds) is a change in topology, and refuses.
//!
//! Above zero, the ends grow into straight prisms of g0's and g1's own `L` sets, and a
//! sharp edge joins each to the loft (`k` stops at the slab's planes): three pieces, each its
//! own skin, united. A join that fails refuses.

use std::f64::consts::TAU;

use cad_values::{Loop2, Region2, Seg2};
use solidcore_ops::Body;
use solidcore_ops::boolean::BooleanOp;

use super::{EvalError, OFFSET_GONE, OFFSET_ROUTE, Profile2D, Refusal, SolidVal, Val, as_num};
use crate::brep_ops as ops;
use crate::region::Field;

const OP: &str = "loft-z";
const CATEGORY: &str = "freeform-loft";
const ROUTE: &str = "Loft sections that keep one star-shaped outline (and the same holes) from end to end, or export mesh via `ink mesh`.";

/// Samples along a ray before its crossings are bracketed: a pair of crossings closer than
/// `max_radius / RAY_SAMPLES` can hide between them (sampled evidence, not a proof).
const RAY_SAMPLES: usize = 128;

/// The one radius in `[0, max_radius]` where `f` goes from inside (`f < 0` at 0) to outside
/// (`f > 0` at `max_radius`), crossing once. A ray that starts outside, ends inside or crosses
/// more than once refuses: its section is not star-shaped about the ray's origin, or has
/// changed topology.
pub(super) fn root(f: impl Fn(f64) -> f64, max_radius: f64) -> Result<f64, String> {
    let (inside, brackets, outside) = crossings(&f, max_radius, None)?;
    if !inside {
        return Err("the ray starts outside its section".into());
    }
    if !outside {
        return Err(format!("the section reaches past {max_radius} mm from its centre"));
    }
    match brackets.as_slice() {
        [b] => Ok(refine(&f, *b)),
        bs => Err(format!("a ray crosses the section boundary {} times, not once (not star-shaped about its centre, or a change in topology)", bs.len())),
    }
}

/// Whether `f` is inside at 0, each bracketing interval where its sign changes on a
/// sampled ray, and whether it is outside at `max_radius`.
fn crossings(f: &impl Fn(f64) -> f64, max_radius: f64, lipschitz: Option<f64>) -> Result<(bool, Vec<(f64, f64)>, bool), String> {
    if !(max_radius > 0.0 && max_radius.is_finite()) {
        return Err(format!("a ray needs a finite positive reach, not {max_radius}"));
    }
    let mut brackets = Vec::new();
    let first = sample(f, 0.0)?;
    let last = sample(f, max_radius)?;
    let mut stack = vec![(0., first, max_radius, last)];
    let mut budget = 8192;
    while let Some((a, fa, b, fb)) = stack.pop() {
        let width = b - a;
        let changes = (fa > 0.) != (fb > 0.);
        // A zero between same-sign endpoints requires |fa| + |fb| <= L * width.
        // For loft fields this lets us resolve thin gaps without a dense uniform scan.
        if !changes && lipschitz.is_some_and(|l| fa.abs() + fb.abs() > l * width) {
            continue;
        }
        if width <= if lipschitz.is_some() { 0.0005 } else { max_radius / RAY_SAMPLES as f64 } {
            if changes {
                brackets.push((a, b));
            }
            continue;
        }
        let m = (a + b) * 0.5;
        if budget == 0 || m <= a || m >= b {
            return Err("unresolved crossings along a section ray".into());
        }
        budget -= 1;
        let fm = sample(f, m)?;
        stack.push((m, fm, b, fb));
        stack.push((a, fa, m, fm));
    }
    Ok((first < 0., brackets, last > 0.))
}

fn sample(f: &impl Fn(f64) -> f64, r: f64) -> Result<f64, String> {
    let v = f(r);
    if !v.is_finite() {
        return Err(format!("the field is undefined {r} mm along a ray"));
    }
    Ok(v)
}

/// The crossing inside a bracket `(a, b)` whose ends differ in sign, by bisection to rounding.
fn refine(f: &impl Fn(f64) -> f64, (mut a, mut b): (f64, f64)) -> f64 {
    let a_out = f(a) > 0.0;
    for _ in 0..200 {
        let m = 0.5 * (a + b);
        if m <= a || m >= b || (b - a) <= 1e-13 * b.abs().max(1.0) {
            break;
        }
        if (f(m) > 0.0) == a_out {
            a = m;
        } else {
            b = m;
        }
    }
    0.5 * (a + b)
}

// ---------------------------------------------------------------- the loft

/// `(loft-z g0 g1 z0 z1)` read at `level`, the two profiles read at level 0: fitted sections
/// of Ink's own blend of their fields, or a refusal saying which section stops it.
pub(super) fn loft(args: &[Val], level: f64) -> Result<Val, EvalError> {
    if let Some(r) = args.iter().find_map(|v| match v {
        Val::Opaque(r) => Some(r.clone()),
        _ => None,
    }) {
        return Ok(Val::Opaque(r));
    }
    let refuse = |why: String| Ok(Val::Opaque(Refusal::new(OP, CATEGORY, why, ROUTE)));
    let (Some(Val::Profile(g0)), Some(Val::Profile(g1)), Some(z0), Some(z1), None) = (args.first(), args.get(1), args.get(2), args.get(3), args.get(4)) else {
        return refuse("freeform loft-z takes (loft-z g0 g1 z0 z1) with two 2D profiles".into());
    };
    let (z0, z1) = (as_num(z0)?, as_num(z1)?);
    if !(z1 > z0) || !level.is_finite() {
        return refuse(format!("loft-z needs z0 < z1 (Ink's slab-z {z0} {z1} is empty)"));
    }
    let ends = match (Section::of(g0), Section::of(g1)) {
        (Ok(a), Ok(b)) => [a, b],
        (Err(e), _) => return refuse(format!("its first section: {e}")),
        (_, Err(e)) => return refuse(format!("its second section: {e}")),
    };
    let holes = match pair_holes(&ends[0].holes, &ends[1].holes) {
        Ok(h) => h,
        Err(e) => return refuse(e),
    };
    let blend = Blend { ends, holes, level, reach: 0.0 };
    let blend = Blend { reach: blend.reach(), ..blend };

    let pieces: Vec<Piece> = if level > 0.0 {
        vec![
            Piece { z: [z0 - level, z0], k: [0.0, 0.0], straight: true },
            Piece { z: [z0, z1], k: [0.0, 1.0], straight: false },
            Piece { z: [z1, z1 + level], k: [1.0, 1.0], straight: true },
        ]
    } else {
        let (za, zb) = (z0 - level, z1 + level);
        if zb - za <= 1e-9 * (z1 - z0) {
            return Ok(Val::Opaque(Refusal::new(OP, OFFSET_GONE, format!("an offset of {level} mm consumes the whole loft"), OFFSET_ROUTE)));
        }
        let k = |z: f64| (z - z0) / (z1 - z0);
        vec![Piece { z: [za, zb], k: [k(za), k(zb)], straight: false }]
    };

    let mut body: Option<Body> = None;
    for piece in &pieces {
        let b = match piece.body(&blend) {
            Ok(b) => b,
            Err(e) => return refuse(e),
        };
        body = Some(match body {
            None => b,
            Some(acc) => match ops::boolean_past_rims(&acc, &b, BooleanOp::Union) {
                Ok(Some(u)) => u,
                Ok(None) => return refuse("joining a grown end to the loft left nothing".into()),
                Err(e) => return refuse(format!("joining a grown end to the loft failed: {e}")),
            },
        });
    }
    let body = body.ok_or_else(|| EvalError::Runtime("loft-z built no piece".into()))?;
    let mut provenance = g0.provenance.clone();
    provenance.extend(g1.provenance.iter().cloned());
    provenance.extend(["freeform".to_string(), OP.to_string()]);
    Ok(Val::Solid(SolidVal::single(body, provenance, vec![])))
}

/// One stretch of height fitted as one skin: `z` and the blend `k` both run linearly from
/// the first value to the second along the station.
struct Piece {
    z: [f64; 2],
    k: [f64; 2],
    straight: bool,
}

impl Piece {
    /// Its outer skin less each hole's.
    fn body(&self, blend: &Blend) -> Result<Body, String> {
        let at = |s: f64| (lerp(self.z[0], self.z[1], s), lerp(self.k[0], self.k[1], s));
        let mut body = super::skin::skin(
            |theta, s| {
                let (z, k) = at(s);
                let o = blend.centre(k);
                let d = [theta.cos(), theta.sin()];
                let f = |r: f64| blend.value([o[0] + r * d[0], o[1] + r * d[1]], k) - blend.level;
                let r = blend.outer_root(&f, o, k).map_err(|e| format!("at z = {z:.6}, {:.3} rad: {e}", theta))?;
                Ok([o[0] + r * d[0], o[1] + r * d[1], z])
            },
            self.straight,
        )?;
        // Each hole runs a little past both ends, so its cut leaves no skin on the caps; a
        // loft's blend carries on smoothly past them (cut away), a prism's is constant.
        let reach = 0.02 * (self.z[1] - self.z[0]);
        let dk = if self.straight { 0.0 } else { (self.k[1] - self.k[0]) * 0.02 };
        for (i, hole) in blend.holes.iter().enumerate() {
            let tool = super::skin::skin(
                |theta, s| {
                    let z = lerp(self.z[0] - reach, self.z[1] + reach, s);
                    let k = lerp(self.k[0] - dk, self.k[1] + dk, s);
                    let o = lerp2(hole[0], hole[1], k);
                    let d = [theta.cos(), theta.sin()];
                    // Inside the hole is outside the solid: the ray leaves it into material.
                    let f = |r: f64| blend.level - blend.value([o[0] + r * d[0], o[1] + r * d[1]], k);
                    let r = hole_root(&f, blend.reach_from(o), blend.lipschitz(k)).map_err(|e| format!("hole {} at z = {z:.6}, {:.3} rad: {e}", i + 1, theta))?;
                    Ok([o[0] + r * d[0], o[1] + r * d[1], z])
                },
                self.straight,
            )?;
            body = match ops::boolean_past_rims(&body, &tool, BooleanOp::Subtract)? {
                Some(b) => b,
                None => return Err(format!("cutting hole {} left nothing", i + 1)),
            };
        }
        Ok(body)
    }
}

/// The blended field of the two end sections, read at a level.
struct Blend {
    ends: [Section; 2],
    /// Each hole's deepest point in g0 and in g1.
    holes: Vec<[[f64; 2]; 2]>,
    level: f64,
    /// The diagonal of a box round both sections and their growth (a ray's margin scales with it).
    reach: f64,
}

impl Blend {
    fn value(&self, p: [f64; 2], k: f64) -> f64 {
        lerp(self.ends[0].ink.at(p), self.ends[1].ink.at(p), k)
    }

    fn lipschitz(&self, k: f64) -> f64 {
        let [a, b] = self.ends.each_ref().map(|e| match &e.ink {
            Ink::Atoms(f) => f.lipschitz(),
            Ink::Distance(_) => 1.,
        });
        (1. - k).abs() * a + k.abs() * b
    }

    fn centre(&self, k: f64) -> [f64; 2] {
        lerp2(self.ends[0].centre, self.ends[1].centre, k)
    }

    fn reach(&self) -> f64 {
        let b = |i: usize| self.ends.iter().map(move |e| e.bounds[i]);
        let lo = [b(0).fold(f64::INFINITY, f64::min), b(1).fold(f64::INFINITY, f64::min)];
        let hi = [b(2).fold(f64::NEG_INFINITY, f64::max), b(3).fold(f64::NEG_INFINITY, f64::max)];
        (hi[0] - lo[0]).hypot(hi[1] - lo[1]) + 2.0 * self.level.max(0.0)
    }

    /// From `o`, past every point of either section grown by the level (a 1-Lipschitz field
    /// is above the level beyond them), with a margin.
    fn reach_from(&self, o: [f64; 2]) -> f64 {
        let b = |i: usize| self.ends.iter().map(move |e| e.bounds[i]);
        let g = self.level.max(0.0);
        let lo = [b(0).fold(f64::INFINITY, f64::min) - g, b(1).fold(f64::INFINITY, f64::min) - g];
        let hi = [b(2).fold(f64::NEG_INFINITY, f64::max) + g, b(3).fold(f64::NEG_INFINITY, f64::max) + g];
        let far = [(o[0] - lo[0]).abs().max((hi[0] - o[0]).abs()), (o[1] - lo[1]).abs().max((hi[1] - o[1]).abs())];
        far[0].hypot(far[1]) + 0.01 * self.reach + 1e-3
    }

    /// The outer wall along a ray from `o`: its one crossing, or with holes, where the ray
    /// starts in a hole, the second of exactly two (out of the hole, then out of the solid).
    fn outer_root(&self, f: &impl Fn(f64) -> f64, o: [f64; 2], k: f64) -> Result<f64, String> {
        let reach = self.reach_from(o);
        let (inside, brackets, outside) = crossings(f, reach, Some(self.lipschitz(k)))?;
        if !outside {
            return Err(format!("the section reaches past {reach} mm from its centre"));
        }
        match (inside, brackets.as_slice()) {
            (true, [b]) => Ok(refine(f, *b)),
            (false, [_, b]) if self.holes.iter().any(|h| lerp2(h[0], h[1], k) == o) => Ok(refine(f, *b)),
            (false, _) if self.holes.is_empty() => Err("the blended section no longer holds its centre (the sections pinch apart)".into()),
            (_, bs) => Err(format!("a ray crosses the section boundary {} times (not star-shaped about its centre, or a change in topology)", bs.len())),
        }
    }
}

/// A hole's wall along a ray from inside it: the first crossing, into material, followed at
/// most by the solid's outer wall.
fn hole_root(f: &impl Fn(f64) -> f64, reach: f64, lipschitz: f64) -> Result<f64, String> {
    let (inside, brackets, _) = crossings(f, reach, Some(lipschitz))?;
    if !inside {
        return Err("the hole no longer holds its centre (it closed or moved off its line)".into());
    }
    match brackets.as_slice() {
        [b] | [b, _] => Ok(refine(f, *b)),
        bs => Err(format!("a ray from the hole crosses {} walls (another hole, or a change in topology)", bs.len())),
    }
}

/// Holes matched end to end, nearest first; a hole at one end only is a change in topology.
fn pair_holes(a: &[[f64; 2]], b: &[[f64; 2]]) -> Result<Vec<[[f64; 2]; 2]>, String> {
    if a.len() != b.len() {
        return Err(format!("its sections have {} and {} holes: a hole that opens or closes along a loft is a change in topology", a.len(), b.len()));
    }
    let mut left: Vec<[f64; 2]> = b.to_vec();
    let mut out = Vec::with_capacity(a.len());
    for &p in a {
        let (j, _) = left.iter().enumerate().map(|(j, q)| (j, (q[0] - p[0]).hypot(q[1] - p[1]))).min_by(|x, y| x.1.total_cmp(&y.1)).ok_or("unmatched hole")?;
        out.push([p, left.swap_remove(j)]);
    }
    Ok(out)
}

// ---------------------------------------------------------------- one end's section

/// A profile as a loft end: Ink's field of it, the deepest point of its outer loop and of
/// each hole, and its outer loop's box `[x0, y0, x1, y1]`.
struct Section {
    ink: Ink,
    centre: [f64; 2],
    holes: Vec<[f64; 2]>,
    bounds: [f64; 4],
}

/// Ink's field of a profile: its exact cone and plane atoms, or the signed distance to its
/// region where Ink's field is that distance.
enum Ink {
    Atoms(Field),
    Distance(Region2),
}

impl Section {
    fn of(g: &Profile2D) -> Result<Section, String> {
        if g.deferred_blend.is_some() || !g.threads.is_empty() || g.thread_base.is_some() {
            return Err("a blended or threaded profile is not lofted".into());
        }
        let [region] = g.regions.as_slice() else {
            return Err(format!("{} separate regions: a loft keeps one outline (a union splitting or joining along it is a change in topology)", g.regions.len()));
        };
        for seg in region.loops().flat_map(|l| &l.segs) {
            if !matches!(seg, Seg2::Line { .. } | Seg2::Arc { .. }) {
                return Err("its outline has a curve other than lines and arcs".into());
            }
        }
        let ink = match Field::of_profile(g) {
            Some(f) if f.is_planar() => Ink::Atoms(f),
            Some(_) => return Err("its field reads z or is placed out of its plane".into()),
            None if g.exact == (true, true) => Ink::Distance(region.clone()),
            None => return Err("its Ink field is neither an exact distance nor known cone and plane atoms".into()),
        };
        let bounds = loop_bounds(&region.outer);
        Ok(Section { ink, centre: deepest(&region.outer, bounds)?, holes: region.holes.iter().map(|h| deepest(h, loop_bounds(h))).collect::<Result<_, _>>()?, bounds })
    }
}

impl Ink {
    fn at(&self, p: [f64; 2]) -> f64 {
        match self {
            Ink::Atoms(f) => f.at(p),
            Ink::Distance(r) => {
                let d = r.loops().flat_map(|l| &l.segs).map(|s| seg_distance(s, p)).fold(f64::INFINITY, f64::min);
                if r.loops().map(|l| loop_crossings(l, p)).sum::<usize>() % 2 == 1 { -d } else { d }
            }
        }
    }
}

/// Distance from `p` to a line or arc.
fn seg_distance(s: &Seg2, p: [f64; 2]) -> f64 {
    match *s {
        Seg2::Line { a, b } => {
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let len2 = dx * dx + dy * dy;
            let t = if len2 > 0.0 { (((p[0] - a.x) * dx + (p[1] - a.y) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
            (p[0] - a.x - t * dx).hypot(p[1] - a.y - t * dy)
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let (vx, vy) = (p[0] - center.x, p[1] - center.y);
            if on_arc(vy.atan2(vx), start, sweep) {
                return (vx.hypot(vy) - radius).abs();
            }
            let end = |a: f64| (p[0] - center.x - radius * a.cos()).hypot(p[1] - center.y - radius * a.sin());
            end(start).min(end(start + sweep))
        }
        _ => f64::NAN,
    }
}

/// Whether angle `a` lies on the arc from `start` sweeping `sweep` (either sense), its end
/// excluded.
fn on_arc(a: f64, start: f64, sweep: f64) -> bool {
    if sweep.abs() >= TAU {
        return true;
    }
    let t = if sweep >= 0.0 { (a - start).rem_euclid(TAU) } else { (start - a).rem_euclid(TAU) };
    t < sweep.abs()
}

/// Crossings of a loop with the ray from `p` toward +x (odd: `p` is inside it).
fn loop_crossings(l: &Loop2, p: [f64; 2]) -> usize {
    l.segs
        .iter()
        .map(|s| match *s {
            Seg2::Line { a, b } => {
                let crosses = (a.y > p[1]) != (b.y > p[1]) && {
                    let x = a.x + (p[1] - a.y) / (b.y - a.y) * (b.x - a.x);
                    x > p[0]
                };
                usize::from(crosses)
            }
            Seg2::Arc { center, radius, start, sweep } => {
                let dy = p[1] - center.y;
                if dy.abs() >= radius {
                    // Missed, or touched at the top or bottom: no change of side.
                    return 0;
                }
                let dx = (radius * radius - dy * dy).sqrt();
                [-dx, dx].into_iter().filter(|&ox| center.x + ox > p[0] && on_arc(dy.atan2(ox), start, sweep)).count()
            }
            _ => 0,
        })
        .sum()
}

fn loop_bounds(l: &Loop2) -> [f64; 4] {
    let region = Region2 { outer: l.clone(), holes: vec![] };
    let Some(([a, b], [c, d])) = super::profile_2d_bounds(&[region]) else { return [f64::NAN; 4] };
    [a, b, c, d]
}

/// The point inside a loop furthest from it (a circle's centre, a rectangle's middle): a ray
/// origin that stays inside the loop's section and, for a star-shaped loop, sees all of it.
fn deepest(l: &Loop2, bounds: [f64; 4]) -> Result<[f64; 2], String> {
    let depth = |p: [f64; 2]| {
        if loop_crossings(l, p) % 2 == 1 { l.segs.iter().map(|s| seg_distance(s, p)).fold(f64::INFINITY, f64::min) } else { f64::NEG_INFINITY }
    };
    const N: usize = 40;
    let (mut lo, mut hi) = ([bounds[0], bounds[1]], [bounds[2], bounds[3]]);
    let middle = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
    let mut best = (middle, depth(middle));
    for _ in 0..4 {
        for i in 0..=N {
            for j in 0..=N {
                let p = [lerp(lo[0], hi[0], i as f64 / N as f64), lerp(lo[1], hi[1], j as f64 / N as f64)];
                let d = depth(p);
                if d > best.1 {
                    best = (p, d);
                }
            }
        }
        // Zoom in to a few cells round the best so far.
        let h = [4.0 * (hi[0] - lo[0]) / N as f64, 4.0 * (hi[1] - lo[1]) / N as f64];
        lo = [best.0[0] - h[0], best.0[1] - h[1]];
        hi = [best.0[0] + h[0], best.0[1] + h[1]];
    }
    if !(best.1 > 0.0) {
        return Err("no point lies inside its outline".into());
    }
    Ok(best.0)
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn lerp2(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_scan_finds_a_thin_gap_on_a_long_ray() {
        let f = |r: f64| (r - 80.).max(0.012 - (r - 12.345).abs());
        let (_, brackets, _) = crossings(&f, 100., Some(1.)).unwrap();
        assert_eq!(brackets.len(), 3);
    }

    #[test]
    fn root_finds_the_one_crossing() {
        let r = root(|r| r - 2.5, 10.0).unwrap();
        assert!((r - 2.5).abs() < 1e-12, "{r}");
    }

    #[test]
    fn root_refuses_outside_start_two_crossings_and_short_reach() {
        assert!(root(|r| r + 1.0, 10.0).is_err());
        assert!(root(|r| (r - 3.0).abs() - 1.0, 10.0).is_err());
        assert!(root(|r| r - 20.0, 10.0).is_err());
    }

    fn profile(regions: Vec<Region2>) -> Profile2D {
        Profile2D { regions, exact: (true, true), ..Default::default() }
    }

    #[test]
    fn rect_and_ring_distances_are_signed_euclidean() {
        let rect = Section::of(&profile(ops::rect_2d(4.0, 2.0).unwrap())).unwrap();
        assert!(rect.centre[0].abs() < 1e-6 && rect.centre[1].abs() < 1e-6, "{:?}", rect.centre);
        assert!((rect.ink.at([0.0, 0.0]) + 1.0).abs() < 1e-12);
        assert!((rect.ink.at([3.0, 2.0]) - 2f64.sqrt()).abs() < 1e-12);
        let ring = Section::of(&profile(ops::ring_2d(1.0, 3.0).unwrap())).unwrap();
        assert_eq!(ring.holes.len(), 1);
        assert!((ring.ink.at([0.0, 0.0]) - 1.0).abs() < 1e-9);
        assert!((ring.ink.at([2.0, 0.0]) + 1.0).abs() < 1e-9);
        assert!((ring.ink.at([0.0, 4.0]) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn off_centre_circles_blend_round_a_moving_centre() {
        let circle = |c: [f64; 2], r: f64| Section::of(&Profile2D::circle(c, r).unwrap()).unwrap();
        let ends = [circle([0.0, 0.0], 2.0), circle([1.0, 0.5], 1.0)];
        assert!((ends[1].centre[0] - 1.0).abs() < 1e-6 && (ends[1].centre[1] - 0.5).abs() < 1e-6);
        let blend = Blend { ends, holes: vec![], level: 0.0, reach: 0.0 };
        let blend = Blend { reach: blend.reach(), ..blend };
        for k in [0.0, 0.3, 1.0] {
            let o = blend.centre(k);
            let r = blend.outer_root(&|r: f64| blend.value([o[0] + r, o[1]], k), o, k).unwrap();
            assert!(blend.value([o[0] + r, o[1]], k).abs() < 1e-9);
        }
    }
}
