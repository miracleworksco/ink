//! Whether a construction is the solid, however thin the difference.
//!
//! A sampled point falls in a layer 0.02 mm thick about never, so no choice that could leave a
//! slit or a web, and no finished import, rests on samples. Along every direction the solid or
//! the construction is laid out on, the heights where either starts, stops or turns are the only
//! places the two can part. Between neighbouring heights both are the same all through, so one
//! point answers for a layer of any thickness. The points are taken on straight lines, one
//! through the middle of every cell the critical heights across the line make; where a line goes
//! into and out of the solid, and of each piece of the construction, is worked out on the exact
//! surfaces, so a sliver under a slanted or a curved face is met wherever a line goes through it.
//! Lines to spare split the widest cells.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use super::faces::{Face, Solid, Surf, V3};
use super::solve::{Model, Prim};
use crate::bvh::TriBvh;
use crate::math::{add3, cross3, dot3, norm3, normalize3, scale3, sub3};

/// Heights nearer than this are one: the rounding in a file's own numbers.
const SAME_HEIGHT: f64 = 1e-5;
/// A point this near the solid's surface is on it: what an exact construction may be off by.
const ON_SURFACE: f64 = 3e-3;
/// How many directions, by area, are compared at every height either is drawn at.
const MAIN: usize = 3;
/// Heights each way across a line are split until there are this many.
const CUTS: usize = 36;
/// The same, asked about one piece's own box.
const CUTS_IN_BOX: usize = 8;
/// The most lines along one direction. Past it every layer still gets some, not every cell.
const MAX_LINES: usize = 6000;

/// A place where the two differ: a point of it, whether the solid is there, and how thick the
/// layer is.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    pub at: V3,
    pub solid: bool,
    pub thick: f64,
}

/// A place to ask the written text at too.
#[derive(Clone, Copy, Debug)]
pub struct Asked {
    pub at: V3,
    pub solid: bool,
    /// How thick the layer there is.
    pub thick: f64,
    /// Whether it is `CLEAR` of every face, so that a text right to that much has it right.
    pub clear: bool,
}

/// How far off the solid's surface the written text is asked at all over it, mm.
const BESIDE: f64 = 0.012;
const CLEAR: f64 = 0.01;

pub struct Compared {
    pub spots: Vec<Spot>,
    /// Some places where two pieces only touch: a film between them is in neither, and has no
    /// thickness. Poor drawing, not a difference, so however many there are they stop nothing.
    pub touches: Vec<V3>,
    /// A few points of every layer along every direction, and beside the surface all over it, to ask
    /// the written text at too.
    pub asked: Vec<Asked>,
    /// Whether every direction was gone through to the end: neither time nor `most` stopped it.
    pub complete: bool,
}

/// Whether the solid itself, not its triangles, is at a point; `None` on its surface.
pub type Exact<'a> = &'a dyn Fn(V3) -> Option<bool>;

/// A box in space.
pub type Bounds = (V3, V3);

/// The solid's side of the comparison, made once.
pub struct Layers<'a> {
    solid: &'a Solid,
    bvh: &'a TriBvh,
    exact: Exact<'a>,
    /// Which face each triangle of `bvh` is of.
    face_of: Vec<u32>,
    /// The directions the solid's faces lie along, by the area that does.
    dirs: Vec<V3>,
    /// The solid's own heights along each direction asked for.
    known: RefCell<Vec<(V3, Vec<f64>)>>,
}

impl<'a> Layers<'a> {
    pub fn new(solid: &'a Solid, bvh: &'a TriBvh, exact: Exact<'a>, dirs: Vec<V3>) -> Self {
        let face_of = solid.faces.iter().enumerate().flat_map(|(i, f)| std::iter::repeat_n(i as u32, f.tris.len())).collect();
        Self { solid, bvh, exact, face_of, dirs, known: RefCell::default() }
    }

    /// Where `m` differs from the solid (inside `only`, if given), by layers along every
    /// direction in use. Stops at `most` places, and is then not complete.
    pub fn compare(&self, m: &Model, only: Option<Bounds>, most: usize, until: Instant) -> Compared {
        let mut dirs = self.dirs.clone();
        let apart = |(lo, hi): Bounds| only.is_some_and(|(a, b)| (0..3).any(|k| hi[k] < a[k] || lo[k] > b[k]));
        for w in m.ops.iter().flat_map(|o| &o.prims).filter(|p| !apart(p.bounds())).flat_map(Prim::directions) {
            if !dirs.iter().any(|d| norm3(cross3(*d, w)) < 1e-4) {
                dirs.push(w);
            }
        }
        let mut out = Compared { spots: Vec::new(), touches: Vec::new(), asked: Vec::new(), complete: true };
        for &d in &dirs {
            let mut taken = HashMap::new();
            // Across it, by every pair of directions in use: a layer thin along one of them has
            // cells of its own only where the cells are cut by that one.
            let mut pairs: Vec<[V3; 2]> = Vec::new();
            for u in dirs.iter().copied().filter(|a| dot3(*a, d).abs() < 1e-6) {
                if !pairs.iter().flatten().any(|p| norm3(cross3(*p, u)) < 1e-4) {
                    pairs.push([u, cross3(d, u)]);
                }
            }
            if pairs.is_empty() {
                let u = normalize3(cross3(d, if d[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] }));
                pairs.push([u, cross3(d, u)]);
            }
            for [u, v] in pairs {
                if !self.along(m, [u, v, d], only, most, until, &mut taken, &mut out) {
                    out.complete = false;
                    return out;
                }
            }
        }
        out
    }

    /// The critical heights of both along `d`, inside `only`.
    fn heights(&self, m: &Model, d: V3, only: Option<Bounds>) -> Vec<f64> {
        // Along the few directions it is mostly laid out on, everything; along the rest, what faces
        // that way: the edges of all the other faces would cut the lines there so fine that none
        // were left for the layers.
        let all = self.dirs.len() <= MAIN || self.dirs[..MAIN].iter().any(|a| norm3(cross3(*a, d)) < 1e-6);
        let mut v = {
            let mut known = self.known.borrow_mut();
            let at = known.iter().position(|k| k.0 == d).unwrap_or_else(|| {
                let ends = |f: &Face| {
                    let h = f.tris.iter().flatten().map(|&p| dot3(p, d));
                    [h.clone().fold(f64::INFINITY, f64::min), h.fold(f64::NEG_INFINITY, f64::max)]
                };
                let faces = self.solid.faces.iter().filter(|f| {
                    all || match f.surf {
                        Surf::Plane { n, .. } => norm3(cross3(n, d)) < 1e-6,
                        s => s.axis().is_none_or(|a| dot3(a.1, d).abs() < 1e-6),
                    }
                });
                let whole = [self.solid.lo, self.solid.hi];
                let corners = (0..8).map(|i| dot3([0, 1, 2].map(|k| whole[i >> k & 1][k]), d));
                let mut own: Vec<f64> = faces.flat_map(ends).chain(corners).collect();
                own.sort_by(f64::total_cmp);
                own.dedup_by(|a, b| *a - *b < SAME_HEIGHT);
                known.push((d, own));
                known.len() - 1
            });
            known[at].1.clone()
        };
        m.ops.iter().flat_map(|o| &o.prims).for_each(|p| p.heights(d, all, &mut v));
        if let Some(b) = only {
            let (lo, hi) = span(b, d);
            v.retain(|h| *h > lo && *h < hi);
            v.extend([lo, hi]);
        } else {
            // Past the ends too, where neither should be.
            let ends = [v.iter().copied().fold(f64::INFINITY, f64::min) - 0.5, v.iter().copied().fold(f64::NEG_INFINITY, f64::max) + 0.5];
            v.extend(ends);
        }
        v.retain(|h| h.is_finite());
        v.sort_by(f64::total_cmp);
        v.dedup_by(|a, b| *a - *b < SAME_HEIGHT);
        v
    }

    /// Every line along `d` through the cells `u` and `v` make of the plane across it. `false`
    /// where it stopped before the last of them.
    fn along(&self, m: &Model, [u, v, d]: [V3; 3], only: Option<Bounds>, most: usize, until: Instant, taken: &mut HashMap<i64, u8>, out: &mut Compared) -> bool {
        let mids = |a: V3| {
            // Each with how far apart its two heights are, whatever it is split into.
            let mut cells: Vec<(f64, f64, f64)> = self.heights(m, a, only).windows(2).map(|w| (w[0], w[1], w[1] - w[0])).collect();
            while cells.len() < if only.is_some() { CUTS_IN_BOX } else { CUTS } {
                let Some(i) = (0..cells.len()).max_by(|&i, &j| (cells[i].1 - cells[i].0).total_cmp(&(cells[j].1 - cells[j].0))) else { break };
                let (lo, hi, wide) = cells[i];
                if hi - lo < 0.02 {
                    break;
                }
                // Not at its middle, which is where a part is symmetric.
                let at = lo + 0.47 * (hi - lo);
                cells[i] = (lo, at, wide);
                cells.push((at, hi, wide));
            }
            cells.into_iter().map(|c| (0.5 * (c.0 + c.1), c.2)).collect::<Vec<_>>()
        };
        let (us, vs, hs) = (mids(u), mids(v), self.heights(m, d, only));
        if us.is_empty() || vs.is_empty() || hs.len() < 2 {
            return true;
        }
        let boxes: Vec<Vec<(Bounds, &Prim)>> = m.ops.iter().map(|o| o.prims.iter().map(|p| (p.bounds(), p)).collect()).collect();
        let boxes: Vec<Vec<([f64; 4], &Prim)>> =
            boxes.into_iter().map(|l| l.into_iter().map(|(b, p)| (span(b, u), span(b, v), p)).map(|(a, b, p)| ([a.0, a.1, b.0, b.1], p)).collect()).collect();
        // Every layer across gets its share where there are more cells than lines.
        let each = vs.len().min((MAX_LINES / us.len()).max(vs.len().div_ceil(us.len())).max(3));
        for (i, &(x, wide)) in us.iter().enumerate() {
            for k in 0..each {
                if Instant::now() > until {
                    return false;
                }
                let (y, deep) = vs[if each == vs.len() { k } else { (k * vs.len() / each + i) % vs.len() }];
                // What of the model this line can meet.
                let near: Vec<(bool, Vec<&Prim>)> = m
                    .ops
                    .iter()
                    .zip(&boxes)
                    .map(|(o, l)| (o.add, l.iter().filter(|(b, _)| b[0] <= x && x <= b[1] && b[2] <= y && y <= b[3]).map(|l| l.1).collect::<Vec<_>>()))
                    .filter(|o| !o.1.is_empty())
                    .collect();
                let found = out.spots.len();
                if let Some(at) = self.line(&near, add3(scale3(u, x), scale3(v, y)), d, &hs, taken, out)
                    && out.touches.len() < most
                {
                    out.touches.push(at);
                }
                if out.spots.len() > found {
                    let s = &mut out.spots[found];
                    s.thick = s.thick.min(wide).min(deep);
                }
                if out.spots.len() >= most {
                    return false;
                }
            }
        }
        true
    }

    /// One line, from layer to layer, as far as the first difference. Where two pieces only touch
    /// on it, if they do, is what it returns.
    fn line(&self, near: &[(bool, Vec<&Prim>)], foot: V3, d: V3, hs: &[f64], taken: &mut HashMap<i64, u8>, out: &mut Compared) -> Option<V3> {
        let (lo, hi) = (hs[0], hs[hs.len() - 1]);
        let hits = self.crossings(foot, d)?;
        let mut ts: Vec<f64> = hs.iter().copied().chain(hits.iter().map(|h| h.0).filter(|t| *t > lo && *t < hi)).collect();
        // Either side of each crossing: a curved or slanted face the model has a little off.
        ts.extend(hits.iter().flat_map(|&(t, slant)| [t - 2.0 * ON_SURFACE / slant, t + 2.0 * ON_SURFACE / slant]).filter(|t| *t > lo && *t < hi));
        let mut own = Vec::new();
        near.iter().flat_map(|o| &o.1).for_each(|q| q.crossings(foot, d, &mut own));
        ts.extend(own.into_iter().filter(|t| *t > lo && *t < hi));
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|a, b| *a - *b < SAME_HEIGHT);
        let at = |t: f64| add3(foot, scale3(d, t));
        let has = |t: f64| near.iter().rev().find(|o| o.1.iter().any(|q| q.inside(at(t)))).is_some_and(|o| o.0);
        let solid = |t: f64| hits.partition_point(|h| h.0 < t) % 2 == 1;
        // Every few lines, either side of where this one goes through the surface.
        let lines = taken.entry(i64::MAX).or_insert(0);
        *lines = lines.wrapping_add(1);
        if lines.is_multiple_of(5) {
            for t in hits.iter().filter(|h| h.1 > 0.3).flat_map(|h| [h.0 - BESIDE / h.1, h.0 + BESIDE / h.1]).filter(|t| *t > lo && *t < hi) {
                if out.asked.len() < 9000 && solid(t) == has(t) && !self.by_a_face(at(t), CLEAR) {
                    out.asked.push(Asked { at: at(t), solid: solid(t), thick: BESIDE, clear: true });
                }
            }
        }
        let mut before: Option<bool> = None;
        let mut touch = None;
        for w in ts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let mut agreed = None;
            let t = 0.5 * (a + b);
            let (want, got) = (solid(t), has(t));
            if want == got {
                agreed = Some(want);
                // Known by where it starts.
                let n = taken.entry((a * 1e5).round() as i64).or_insert(0);
                if *n < 3 && b - a > 2.0 * ON_SURFACE && out.asked.len() < 9000 && !self.by_a_face(at(t), ON_SURFACE) {
                    *n += 1;
                    out.asked.push(Asked { at: at(t), solid: want, thick: b - a, clear: !self.by_a_face(at(t), CLEAR) });
                }
            } else if !self.on_surface(at(t), &hits, a, b) && (self.exact)(at(t)).is_some_and(|w| w != got) {
                // Beside a round edge the solid's triangles are off by their chord, so the solid
                // itself has the last word.
                let on = |t: f64| solid(t) == want && has(t) == got;
                let end = ts.windows(2).map(|w| (w[1], 0.5 * (w[0] + w[1]))).skip_while(|w| w.1 < t).take_while(|w| on(w.1)).last().map_or(b, |w| w.0);
                out.spots.push(Spot { at: at(t), solid: want, thick: end - a });
                return touch;
            }
            // Two pieces that only touch leave a film between them that is in neither.
            if let (Some(x), Some(y)) = (before, agreed)
                && x == y
                && touch.is_none()
                && film(near, at(a - 2e-6), at(a + 2e-6))
            {
                touch = Some(at(a));
            }
            before = agreed;
        }
        touch
    }

    /// Where the line goes through the solid's surface, each on the exact face, with how squarely
    /// (the cosine to its normal). `None` where it grazes an edge and cannot be told.
    fn crossings(&self, foot: V3, d: V3) -> Option<Vec<(f64, f64)>> {
        let start = dot3(self.solid.lo, d).min(dot3(self.solid.hi, d)) - 2.0 * norm3(sub3(self.solid.hi, self.solid.lo)) - 1.0;
        // Off the line by a hair, if need be: an edge between two triangles counts once or twice.
        let side = normalize3(cross3(d, if d[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] }));
        for off in [0.0, 1.7e-6, -2.3e-6, 5.1e-6] {
            let o = add3(add3(foot, scale3(d, start)), scale3(side, off));
            let mut hits: Vec<(f64, f64, f64)> = self
                .bvh
                .ray_hits(o, d)
                .into_iter()
                .map(|(mut t, tri)| {
                    let f = &self.solid.faces[self.face_of[tri] as usize];
                    let rough = t;
                    let mut slope = 0.0;
                    for _ in 0..4 {
                        let p = add3(o, scale3(d, t));
                        let Some((q, n)) = f.surf.foot(p) else { break };
                        slope = dot3(n, d) * f.convex;
                        if slope.abs() < 0.05 {
                            break;
                        }
                        t += dot3(sub3(q, p), scale3(n, f.convex)) / slope;
                    }
                    // A step that ran off to another sheet of the surface is no step.
                    if (t - rough).abs() > 0.1 { (rough + start, slope, 0.05) } else { (t + start, slope, slope.abs().max(0.05)) }
                })
                .collect();
            hits.sort_by(|a, b| a.0.total_cmp(&b.0));
            // In, out, in, out.
            if hits.len().is_multiple_of(2) && hits.iter().enumerate().all(|(i, h)| (h.1 < 0.0) == i.is_multiple_of(2) || h.1 == 0.0) {
                return Some(hits.into_iter().map(|h| (h.0, h.2)).collect());
            }
        }
        None
    }

    /// Whether a difference at `p` is only where the solid's surface stands to a few microns: by
    /// it, and not a layer of the solid's own (`a` to `b`, met squarely) that the model lacks.
    fn on_surface(&self, p: V3, hits: &[(f64, f64)], a: f64, b: f64) -> bool {
        let ends = |t: f64| hits.iter().any(|h| (h.0 - t).abs() < 2.0 * SAME_HEIGHT && h.1 > 0.5);
        if ends(a) && ends(b) && b - a > 1e-4 {
            return false;
        }
        self.by_a_face(p, ON_SURFACE)
    }

    /// Whether `p` is `within` that much of one of the solid's faces.
    fn by_a_face(&self, p: V3, within: f64) -> bool {
        self.solid
            .faces
            .iter()
            .any(|f| f.surf.foot(p).is_some_and(|(q, _)| norm3(sub3(p, q)) < within) && f.tris.iter().any(|t| crate::bvh::point_to_tri_dist_sq(p, *t) < 0.012f64.powi(2)))
    }
}

/// The heights a box reaches along `d`.
fn span((lo, hi): Bounds, d: V3) -> (f64, f64) {
    (0..3).fold((0.0, 0.0), |(a, b), k| {
        // An open side stays open, whatever the direction makes of infinity.
        if d[k].abs() < 1e-12 {
            return (a, b);
        }
        let (x, y) = (lo[k] * d[k], hi[k] * d[k]);
        (a + x.min(y), b + x.max(y))
    })
}

/// Whether the pieces on the two sides of a height only touch there: each side is in one or in
/// the open, and nothing is on both.
fn film(near: &[(bool, Vec<&Prim>)], below: V3, above: V3) -> bool {
    let mut state = Some(false);
    for (add, prims) in near {
        let (mut both, mut one) = (false, false);
        for q in prims {
            let (x, y) = (q.inside(below), q.inside(above));
            both |= x && y;
            one |= x != y;
        }
        if both {
            state = Some(*add);
        } else if one && state != Some(*add) {
            state = None;
        }
    }
    state.is_none()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use solidcore_ops::measure::PointClass;

    use super::super::faces;
    use super::super::geom2::{Region, Seg};
    use super::super::solve::{Frame, Op, Rim, Shape, solve};
    use super::*;
    use crate::step_io::{LoadedStep, read_step};

    /// `shape`, written in Ink, as the solid its exported STEP reads back as.
    fn step_solid(name: &str, shape: &str) -> Option<LoadedStep> {
        let dir = std::env::temp_dir().join(format!("ink-step-layers-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (ink, step) = (dir.join("p.ink"), dir.join("p.step"));
        std::fs::write(&ink, format!("(import \"std\")\n(body p (shape {shape}))\n")).unwrap();
        let scene = crate::ink_eval::InkEvaluator::new("refuse", &[]).unwrap().evaluate_file(&ink, None).ok();
        let read = scene.and_then(|s| crate::export::scene_step_text(&s, "AP242DIS", "p.step").ok()).and_then(|text| {
            std::fs::write(&step, text).unwrap();
            read_step(&step, None, 0.005).ok()
        });
        let _ = std::fs::remove_dir_all(&dir);
        read.filter(|r| r.bodies.len() == 1 && r.valid && r.all_closed)
    }

    fn is_in(step: &LoadedStep, p: V3) -> Option<bool> {
        match step.bodies[0].classify_points(&[p])[0]? {
            PointClass::Inside => Some(true),
            PointClass::Outside => Some(false),
            _ => None,
        }
    }

    const Z: Frame = Frame { o: [0.0; 3], u: [1., 0., 0.], v: [0., 1., 0.], w: [0., 0., 1.] };

    fn region(p: &[[f64; 2]]) -> Region {
        Region { loops: vec![(0..p.len()).map(|i| Seg::line(p[i], p[(i + 1) % p.len()])).collect()] }
    }

    fn prism(p: &[[f64; 2]], z0: f64, z1: f64) -> Prim {
        Prim::new(Z, Shape::Prism { region: region(p), z0, z1, rims: [Rim::Sharp; 2] })
    }

    fn block(x: [f64; 2], y: [f64; 2], z: [f64; 2]) -> Prim {
        prism(&[[x[0], y[0]], [x[1], y[0]], [x[1], y[1]], [x[0], y[1]]], z[0], z[1])
    }

    fn spots(step: &LoadedStep, ops: Vec<Op>) -> Vec<Spot> {
        let c = compared(step, ops, 5);
        assert!(c.complete != (c.spots.len() == 5));
        c.spots
    }

    fn compared(step: &LoadedStep, ops: Vec<Op>, most: usize) -> Compared {
        let solid = faces::read(step, 0).unwrap();
        let bvh = TriBvh::build(solid.faces.iter().flat_map(|f| f.tris.iter().copied()).collect());
        let exact = |p| is_in(step, p);
        Layers::new(&solid, &bvh, &exact, Vec::new()).compare(&Model { ops }, None, most, Instant::now() + Duration::from_secs(20))
    }

    #[test]
    fn a_slit_a_web_and_a_film_are_seen_however_thin() {
        let step = step_solid("block", "(box-bounds 0 40 0 20 0 10)").unwrap();
        let halves = |gap: f64| vec![Op { add: true, prims: vec![block([0., 17.], [0., 20.], [0., 10.]), block([17. + gap, 40.], [0., 20.], [0., 10.])] }];
        assert!(spots(&step, vec![Op { add: true, prims: vec![block([0., 40.], [0., 20.], [0., 10.])] }]).is_empty());
        for gap in [0.1, 0.02, 0.001] {
            let s = spots(&step, halves(gap));
            assert!(s.iter().all(|s| s.solid && (s.thick - gap).abs() < 1e-6) && !s.is_empty(), "{gap}: {s:?}");
        }
        let c = compared(&step, halves(0.0), 5);
        assert!(c.complete && c.spots.is_empty() && c.touches.len() == 5);
        // Stopped by what it found, it has not seen the rest.
        assert!(!compared(&step, halves(0.1), 5).complete);
        // Pieces that touch in every cell but the last few, and there one floats 0.1 mm over the other.
        let bar = |y, z| block([17., 40.], y, z);
        let floats = vec![block([0., 17.], [0., 20.], [0., 10.]), bar([0., 19.], [0., 10.]), bar([19., 20.], [0., 5.]), bar([19., 20.], [5.1, 10.])];
        let c = compared(&step, vec![Op { add: true, prims: floats }], 20);
        assert!(c.spots.iter().any(|s| s.solid && (s.thick - 0.1).abs() < 1e-6), "{:?}", c.spots);

        // A slot opening through a slanted rim, r 14.6 rising to 15 at mid height. A cutter that
        // stops at 14.93, or 14.99, leaves a sliver there, all of it between the heights either is drawn at.
        let rim = "(revolve-z (polygon (vec (vec 0 0) (vec 14.6 0) (vec 15 3) (vec 14.6 6) (vec 0 6))))";
        let step = step_solid(
            "slot",
            &format!("(subtract {rim} (extrude-z (polygon (vec (vec 11 -1) (vec 17 -2.2) (vec 17 2.2) (vec 11 1))) -1 7) (rotate-z (box-bounds 9 17 -1 1 -1 7) 77))"),
        )
        .unwrap();
        // A second slot, out of line with it, whose walls are directions in use too.
        let (sin, cos) = 77f64.to_radians().sin_cos();
        let at = |x: f64, y: f64| [cos * x - sin * y, sin * x + cos * y];
        let other = prism(&[at(9., -1.), at(17., -1.), at(17., 1.), at(9., 1.)], -1., 7.);
        let cut_to = |x: f64| {
            let h = 1.0 + 0.2 * (x - 11.0);
            let disc = Shape::Turned { region: region(&[[0., 0.], [14.6, 0.], [15., 3.], [14.6, 6.], [0., 6.]]) };
            vec![Op { add: true, prims: vec![Prim::new(Z, disc)] }, Op { add: false, prims: vec![other.clone(), prism(&[[11., -1.], [x, -h], [x, h], [11., 1.]], -1., 7.)] }]
        };
        assert!(spots(&step, cut_to(16.0)).is_empty());
        for x in [14.93, 14.99] {
            let s = spots(&step, cut_to(x));
            assert!(s.iter().any(|s| !s.solid && s.at[0] > x), "{x}: {s:?}");
        }
    }

    /// A rib whose foot is under a 0.1 mm relief: every piece of the plate touches the next, and
    /// those touches must not end the comparison before it comes to where the rib floats.
    #[test]
    fn a_rib_over_a_shallow_relief_stands_on_its_plate() {
        let shape = "(subtract (min
            (subtract (min (box-bounds 0 24.1 0 23.01 0 7.6) (box-bounds 0 4.9 0 23.01 0 16.53))
                (box-bounds 2.17 23.57 16.21 18.761 7.5 99) (box-bounds 9.9 99 9.347 14.107 5.87 99))
            (box-bounds 6 8.954 17.3 18.4 6 14.29)) (rod-z 0.6 4.7 99 14.8 6.881))";
        let step = step_solid("rib", shape).unwrap();
        let exact = |p| is_in(&step, p);
        let found = solve(&faces::read(&step, 0).unwrap(), &exact, Duration::from_secs(12));
        assert!(found.missed.is_empty() && found.spots.is_empty() && found.compared, "{:?}", found.spots);
        assert!(found.model.inside([7.0, 17.8, 7.55]), "the rib floats over the relief");
    }

    /// Blocks on a 5 mm grid with steps, pockets and bosses that end 0.02 to 0.1 mm from each
    /// other's faces: what a sample falls between. Every one called right is, in every cell its
    /// own faces divide it into, as the STEP solid itself says.
    #[test]
    fn blocks_that_end_a_clearance_apart_are_right_or_refused() {
        // Samples alone leave a slit in three of these.
        const SEEDS: u64 = 120;
        let checked = std::sync::Mutex::new([0, 0, 0]);
        crate::step_io::run_workers(4, |w| {
            for seed in (0..SEEDS).filter(|s| *s as usize % 4 == w) {
                let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ 0x5851_f42d_4c95_7f2d;
                let mut roll = |n: u64| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    state % n
                };
                let mut grid = |lo: u64, hi: u64| 5.0 * (lo + roll(hi - lo + 1)) as f64 + [0.0, 0.0, 0.0, 0.02, 0.05, 0.1, -0.05, -0.02][roll(8) as usize];
                let size = [grid(6, 12), grid(5, 8), grid(2, 4)];
                let mut shape = format!("(box-bounds 0 {} 0 {} 0 {})", size[0], size[1], size[2]);
                let mut at = size.map(|s| vec![-1.0, 0.0, s, s + 12.0]);
                for _ in 0..2 + seed % 3 {
                    let (x, y, d) = (grid(1, 4), grid(1, 3), grid(1, 2).min(size[2] - 1.0));
                    let (x2, y2) = (x + grid(1, 4), y + grid(1, 3));
                    let (op, b) = match (x * 100.0 + y * 7.0) as u64 % 4 {
                        0 => ("subtract", [x, x2, y, y2, size[2] - d, 99.0]),
                        1 => ("subtract", [-9.0, x, y, y2, size[2] - d, 99.0]),
                        2 => ("subtract", [x, 199.0, y, 199.0, size[2] - d, 99.0]),
                        _ => ("min", [x, x2.min(size[0]), y, y2.min(size[1]), size[2] - 1.0, size[2] + d]),
                    };
                    shape = format!("({op} {shape} (box-bounds {} {} {} {} {} {}))", b[0], b[1], b[2], b[3], b[4], b[5]);
                    (0..6).for_each(|k| at[k / 2].push(b[k]));
                }
                let Some(step) = step_solid(&format!("b{seed}"), &shape) else { continue };
                let solid = faces::read(&step, 0).unwrap();
                let exact = |p| is_in(&step, p);
                let found = solve(&solid, &exact, Duration::from_secs(12));
                let mut n = checked.lock().unwrap();
                n[0] += 1;
                if !(found.missed.is_empty() && found.spots.is_empty() && found.compared) {
                    n[1] += 1;
                    continue;
                }
                drop(n);
                let mids = at.map(|mut v| {
                    v.sort_by(f64::total_cmp);
                    v.windows(2).filter(|w| w[1] - w[0] > 1e-6).map(|w| 0.5 * (w[0] + w[1])).collect::<Vec<_>>()
                });
                let cells: Vec<V3> = mids[0].iter().flat_map(|&x| mids[1].iter().map(move |&y| (x, y))).flat_map(|(x, y)| mids[2].iter().map(move |&z| [x, y, z])).collect();
                for (p, c) in cells.iter().zip(step.bodies[0].classify_points(&cells)) {
                    let want = match c {
                        Some(PointClass::Inside) => true,
                        Some(PointClass::Outside) => false,
                        _ => continue,
                    };
                    assert_eq!(found.model.inside(*p), want, "seed {seed} at {p:?}: {shape}");
                }
                checked.lock().unwrap()[2] += cells.len();
            }
        });
        let [made, refused, cells] = *checked.lock().unwrap();
        assert!(made >= 20 && refused * 10 <= made && cells > 2000, "{made} made, {refused} refused, {cells} cells");
    }
}
