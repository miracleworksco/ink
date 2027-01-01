//! From faces to a construction: a base (stacked outlines along one axis, or a turned profile)
//! and the features cut into and added to it, until every face of the solid is a face of the
//! model or nothing found explains the rest.
//!
//! One idea does all of it. A set of faces read along an axis gives curves in a plane: the walls
//! seen end on, or the half profile of what turns about the axis. Those curves divide the plane
//! into cells, asking the solid which cells it fills gives an outline, and the outline carried
//! along or around the axis is a primitive. The base is that for the whole solid; a hole, a
//! pocket, a boss, a chamfer or a fillet is that for the faces the model still gets wrong.

use std::time::{Duration, Instant};

use super::faces::{Solid, Surf, V3, along};
use super::geom2::{Arrangement, P, Region, Seg, close_ends};
use super::layers::{Asked, Exact, Layers, Spot};
use crate::bvh::TriBvh;
use crate::math::{add3, cross3, dot3, norm3, normalize3, scale3, sub3};

/// A face is explained where the model is solid this far under it and empty this far over it, mm.
/// So a success is within this of every face it was read from, before `ink step verify` measures.
const SKIN: f64 = 2e-3;
/// Two directions, or two axes, are one within this (radians, and mm).
const SAME: f64 = 2e-5;
/// How far inside or outside its surface a primitive is asked what is there, mm.
const IN: f64 = 0.012;
/// How much of a cell the solid must fill for a base to: a cell a feature will be cut from is
/// taken as full by the first, one a feature will be added to as empty by the second.
const FILLS: [f64; 2] = [0.15, 0.6];
const LEVEL_TOL: f64 = 2e-4;

/// A right-handed local frame.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub o: V3,
    pub u: V3,
    pub v: V3,
    pub w: V3,
}

impl Frame {
    pub fn local(&self, p: V3) -> V3 {
        let d = sub3(p, self.o);
        [dot3(d, self.u), dot3(d, self.v), dot3(d, self.w)]
    }

    pub fn world(&self, q: V3) -> V3 {
        add3(self.o, add3(scale3(self.u, q[0]), add3(scale3(self.v, q[1]), scale3(self.w, q[2]))))
    }

    fn turned(&self, r: f64, z: f64, az: f64) -> V3 {
        self.world([r * az.cos(), r * az.sin(), z])
    }
}

/// How the edge at one end of a prism is broken.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rim {
    Sharp,
    /// Bevelled over this height, and in by this much at the end.
    Bevel(f64, f64),
    Round(f64),
}

impl Rim {
    /// How far from the end, and from the outline, it reaches.
    fn size(self) -> (f64, f64) {
        match self {
            Rim::Sharp => (0.0, 0.0),
            Rim::Bevel(h, e) => (h, e),
            Rim::Round(r) => (r, r),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Shape {
    /// The region carried from z0 to z1, its edges there broken by `rims`.
    Prism { region: Region, z0: f64, z1: f64, rims: [Rim; 2] },
    /// The region, x the radius and y the height, turned about z.
    Turned { region: Region },
    /// What breaking the edge `keep` has at height `level` leaves out: the box `lo`..`hi` less
    /// `keep` brought up (or, where not `top`, down) to `level` with that end's edge broken.
    Rim { keep: Region, level: f64, top: bool, rim: Rim, lo: V3, hi: V3 },
    /// Everything past the plane.
    Beyond { n: V3, d: f64 },
    /// What all of them have: a pocket whose floor is a drill's cone, a rib with a slanted top.
    Common(Vec<Prim>),
}

/// Whether `p`, `h` in from an end of what `region` outlines and inside it, is inside that end's
/// broken edge.
fn within(rim: Rim, region: &Region, h: f64, p: P) -> bool {
    match rim {
        Rim::Sharp => true,
        Rim::Bevel(height, run) => h > height || h / height + region.inset(p) / run > 1.0,
        Rim::Round(r) => {
            let e = region.edge_dist(p);
            h > r || e > r || (r - e).hypot(r - h) < r
        }
    }
}

#[derive(Clone, Debug)]
pub struct Prim {
    pub frame: Frame,
    pub shape: Shape,
    lo: V3,
    hi: V3,
}

impl Prim {
    pub fn new(frame: Frame, shape: Shape) -> Self {
        let (lo, hi) = match &shape {
            Shape::Prism { region, z0, z1, .. } => {
                let (a, b) = region.bounds();
                ([a[0], a[1], *z0], [b[0], b[1], *z1])
            }
            Shape::Turned { region } => {
                let (a, b) = region.bounds();
                ([-b[0], -b[0], a[1]], [b[0], b[0], b[1]])
            }
            Shape::Rim { lo, hi, .. } => (*lo, *hi),
            Shape::Beyond { .. } | Shape::Common(_) => ([f64::NEG_INFINITY; 3], [f64::INFINITY; 3]),
        };
        Self { frame, shape, lo, hi }
    }

    pub fn inside(&self, p: V3) -> bool {
        match &self.shape {
            Shape::Beyond { n, d } => return dot3(*n, p) > *d,
            Shape::Common(all) => return all.iter().all(|q| q.inside(p)),
            _ => {}
        }
        let q = self.frame.local(p);
        if (0..3).any(|k| q[k] < self.lo[k] || q[k] > self.hi[k]) {
            return false;
        }
        match &self.shape {
            Shape::Prism { region, z0, z1, rims } => {
                let flat = [q[0], q[1]];
                region.inside(flat) && [q[2] - z0, z1 - q[2]].iter().zip(rims).all(|(&h, &rim)| within(rim, region, h, flat))
            }
            Shape::Rim { keep, level, top, rim, .. } => {
                let (h, flat) = (if *top { level - q[2] } else { q[2] - level }, [q[0], q[1]]);
                h < 0.0 || !keep.inside(flat) || !within(*rim, keep, h, flat)
            }
            Shape::Turned { region } => region.inside([q[0].hypot(q[1]), q[2]]),
            Shape::Beyond { .. } | Shape::Common(_) => false,
        }
    }

    /// The directions it is drawn along, that it can end or be stepped at.
    pub fn directions(&self) -> Vec<V3> {
        let f = &self.frame;
        match &self.shape {
            Shape::Beyond { n, .. } => vec![*n],
            Shape::Common(all) => all.iter().flat_map(Prim::directions).collect(),
            Shape::Turned { .. } => vec![f.w],
            Shape::Prism { region, .. } | Shape::Rim { keep: region, .. } => {
                // Along it, and square to each straight wall.
                let mut out = vec![f.w];
                for s in region.segs().filter(|s| s.arc.is_none()) {
                    let d = s.dir(0.5);
                    out.push(facing_up(sub3(scale3(f.u, d[1]), scale3(f.v, d[0]))));
                }
                out
            }
        }
    }

    /// The box it lies in; open where it is.
    pub fn bounds(&self) -> (V3, V3) {
        match &self.shape {
            Shape::Beyond { .. } => ([f64::NEG_INFINITY; 3], [f64::INFINITY; 3]),
            Shape::Common(all) => all
                .iter()
                .map(Prim::bounds)
                .fold(([f64::NEG_INFINITY; 3], [f64::INFINITY; 3]), |(a, b), (c, d)| (std::array::from_fn(|k| a[k].max(c[k])), std::array::from_fn(|k| b[k].min(d[k])))),
            _ => {
                let corners = (0..8).map(|i| self.frame.world(std::array::from_fn(|k| if i >> k & 1 == 0 { self.lo[k] } else { self.hi[k] })));
                corners.fold(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]), |(a, b), p| (std::array::from_fn(|k| a[k].min(p[k])), std::array::from_fn(|k| b[k].max(p[k]))))
            }
        }
    }

    /// How far along the line from `p` along unit `d` it may go in or out: every place it does,
    /// and some it does not.
    pub fn crossings(&self, p: V3, d: V3, out: &mut Vec<f64>) {
        let q = self.frame.local(p);
        let e = [dot3(d, self.frame.u), dot3(d, self.frame.v), dot3(d, self.frame.w)];
        let flat = |z: f64, out: &mut Vec<f64>| {
            if e[2].abs() > 1e-9 {
                out.push((z - q[2]) / e[2]);
            }
        };
        // The stretch of the line at heights between `l` and `h`, if it is not all one height.
        let band = |l: f64, h: f64, (a, b): (f64, f64)| {
            if e[2].abs() < 1e-9 {
                return if q[2] >= l && q[2] <= h { (a, b) } else { (a, a) };
            }
            let (x, y) = ((l - q[2]) / e[2], (h - q[2]) / e[2]);
            (a.max(x.min(y)), b.min(x.max(y)))
        };
        // Where `g` changes sign between `a` and `b`, asked at `n` steps: for what has no short
        // formula (a tube, a broken edge).
        let search = |g: &dyn Fn(V3) -> f64, a: f64, b: f64, n: usize, out: &mut Vec<f64>| {
            if b <= a {
                return;
            }
            let f = |t: f64| g([q[0] + t * e[0], q[1] + t * e[1], q[2] + t * e[2]]);
            let at = |i: usize| a + (b - a) * i as f64 / n as f64;
            for i in 0..n {
                let (mut l, mut h) = (at(i), at(i + 1));
                let (fl, fh) = (f(l), f(h));
                if (fl > 0.0) != (fh > 0.0) {
                    for _ in 0..40 {
                        let m = 0.5 * (l + h);
                        if (f(m) > 0.0) == (fl > 0.0) { l = m } else { h = m }
                    }
                    out.push(0.5 * (l + h));
                }
            }
        };
        let spread = |c: V3, r: f64| {
            let mid = dot3(sub3(c, q), e);
            (mid - r, mid + r)
        };
        match &self.shape {
            Shape::Beyond { n, d: at } => {
                let rate = dot3(*n, d);
                if rate.abs() > 1e-9 {
                    out.push((at - dot3(*n, p)) / rate);
                }
            }
            Shape::Common(all) => all.iter().for_each(|c| c.crossings(p, d, out)),
            Shape::Prism { region, z0, z1, rims } => {
                [*z0, *z1].into_iter().for_each(|z| flat(z, out));
                region.segs().for_each(|s| out.extend(s.met([q[0], q[1]], [e[0], e[1]])));
                for (rim, z, up) in [(rims[0], *z0, 1.0), (rims[1], *z1, -1.0)].into_iter().filter(|r| r.0 != Rim::Sharp) {
                    flat(z + up * rim.size().0, out);
                    let edge = |l: V3| if within(rim, region, up * (l[2] - z), [l[0], l[1]]) { 1.0 } else { -1.0 };
                    let far = z + up * rim.size().0;
                    let (a, b) = band(z.min(far), z.max(far), spread(scale3(add3(self.lo, self.hi), 0.5), 0.5 * norm3(sub3(self.hi, self.lo))));
                    search(&edge, a, b, if e[2].abs() > 0.5 { 4 } else { 120 }, out);
                }
            }
            Shape::Rim { keep, level, top, rim, .. } => {
                (0..3).filter(|&k| e[k].abs() > 1e-9).for_each(|k| out.extend([(self.lo[k] - q[k]) / e[k], (self.hi[k] - q[k]) / e[k]]));
                flat(*level, out);
                keep.segs().for_each(|s| out.extend(s.met([q[0], q[1]], [e[0], e[1]])));
                let sign = if *top { -1.0 } else { 1.0 };
                let edge = |l: V3| if keep.inside([l[0], l[1]]) && within(*rim, keep, sign * (l[2] - level), [l[0], l[1]]) { 1.0 } else { -1.0 };
                let far = level + sign * rim.size().0;
                let (a, b) = band(level.min(far), level.max(far), spread(scale3(add3(self.lo, self.hi), 0.5), 0.5 * norm3(sub3(self.hi, self.lo))));
                search(&edge, a, b, if e[2].abs() > 0.5 { 4 } else { 120 }, out);
            }
            Shape::Turned { region } => {
                for s in region.segs() {
                    if let Some(k) = s.arc {
                        let tube = |l: V3| (l[0].hypot(l[1]) - k.c[0]).hypot(l[2] - k.c[1]) - k.r;
                        let (a, b) = spread([0.0, 0.0, k.c[1]], k.c[0].abs() + k.r);
                        search(&tube, a, b, 64, out);
                        continue;
                    }
                    let (dr, dz) = (s.b[0] - s.a[0], s.b[1] - s.a[1]);
                    if dz.abs() < 1e-9 {
                        flat(s.a[1], out);
                        continue;
                    }
                    // r = r0 + k z against x^2 + y^2, both along the line.
                    let k = dr / dz;
                    let (r0, rate) = (s.a[0] + k * (q[2] - s.a[1]), k * e[2]);
                    let (a, b, c) = (e[0] * e[0] + e[1] * e[1] - rate * rate, q[0] * e[0] + q[1] * e[1] - r0 * rate, q[0] * q[0] + q[1] * q[1] - r0 * r0);
                    if a.abs() < 1e-12 {
                        if b.abs() > 1e-12 {
                            out.push(-0.5 * c / b);
                        }
                    } else if b * b >= a * c {
                        let root = (b * b - a * c).sqrt();
                        out.extend([(-b - root) / a, (-b + root) / a]);
                    }
                }
            }
        }
    }

    /// The heights along `d` where it starts, stops or has a corner.
    /// Not `all`: only those a layer square to `d` can lie between, its flats and rounds that way.
    pub fn heights(&self, d: V3, all: bool, out: &mut Vec<f64>) {
        let f = &self.frame;
        let (o, x, y, z) = (dot3(f.o, d), dot3(f.u, d), dot3(f.v, d), dot3(f.w, d));
        // An outline carried between `ends`: its corners and its arcs' farthest points.
        let mut carried = |region: &Region, ends: &[f64]| {
            if !all && z.abs() > 1e-6 {
                if x.hypot(y) < 1e-6 {
                    out.extend(ends.iter().map(|h| o + h * z));
                }
                return;
            }
            let far = |s: &Seg| s.arc.map(|k| (k, x.hypot(y))).filter(|k| k.1 > 1e-9).map(|(k, l)| [1.0, -1.0].map(|q| [k.c[0] + q * k.r * x / l, k.c[1] + q * k.r * y / l]));
            for s in region.segs().filter(|s| all || s.arc.is_some() || (s.dir(0.5)[0] * x + s.dir(0.5)[1] * y).abs() < 1e-6) {
                for p in [s.a, s.b].into_iter().chain(far(s).into_iter().flatten().filter(|p| s.nearest(*p).1 < 1e-7)) {
                    out.extend(ends.iter().map(|h| o + p[0] * x + p[1] * y + h * z));
                }
            }
        };
        match &self.shape {
            Shape::Prism { region, z0, z1, rims } => carried(region, &[*z0, *z1, z0 + rims[0].size().0, z1 - rims[1].size().0]),
            Shape::Rim { keep, level, top, rim, lo, hi } => {
                carried(keep, &[*level, if *top { level - rim.size().0 } else { level + rim.size().0 }]);
                out.extend((0..8).map(|i| [0, 1, 2].map(|k| if i >> k & 1 == 0 { lo[k] } else { hi[k] })).map(|q| dot3(f.world(q), d)));
            }
            Shape::Turned { region } => {
                // Each corner of the profile goes round in a circle.
                let wide = (1.0 - z * z).max(0.0).sqrt();
                // What is left under a round rim is widest over the axis: a cell of its own there.
                if wide > 1e-6 {
                    out.extend([o - 0.01, o + 0.01]);
                }
                for s in region.segs() {
                    let far = s
                        .arc
                        .into_iter()
                        .flat_map(|k| [[k.r, 0.0], [-k.r, 0.0], [0.0, k.r], [0.0, -k.r]].map(|q| [k.c[0] + q[0], k.c[1] + q[1]]))
                        .filter(|p| s.nearest(*p).1 < 1e-7);
                    for p in [s.a, s.b].into_iter().chain(far) {
                        out.extend([o + p[1] * z + p[0] * wide, o + p[1] * z - p[0] * wide]);
                    }
                }
            }
            Shape::Beyond { n, d: at } if norm3(cross3(*n, d)) < 1e-6 => out.push(at * dot3(*n, d)),
            Shape::Beyond { .. } => {}
            Shape::Common(parts) => parts.iter().for_each(|q| q.heights(d, all, out)),
        }
    }

    /// Points `off` inside its own surface, or outside it where negative.
    fn skin(&self, off: f64) -> Vec<V3> {
        if let Shape::Common(all) = &self.shape {
            let near = |p: &V3| all.iter().filter(|q| !q.inside(*p)).count() == usize::from(off < 0.0);
            return all.iter().flat_map(|q| q.skin(off)).filter(near).collect();
        }
        let edge = |r: &Region| -> Vec<P> {
            let step = |s: &Seg| (1.0 / s.len().max(1e-6)).clamp(0.02, 0.25);
            let on = |s: &Seg| {
                let k = step(s);
                let n = (1.0 / k) as usize;
                (0..n).map(|i| (i as f64 + 0.5) / n as f64).map(|t| (s.at(t), s.dir(t))).map(|(p, d)| [p[0] - off * d[1], p[1] + off * d[0]]).collect::<Vec<_>>()
            };
            r.segs().flat_map(on).filter(|&p| r.inside(p) == (off > 0.0) && r.edge_dist(p) > 0.8 * off.abs()).collect()
        };
        let out: Vec<V3> = match &self.shape {
            Shape::Prism { region, z0, z1, .. } => {
                let walls = edge(region);
                let caps = region.samples(12);
                let h = z1 - z0;
                walls
                    .iter()
                    .flat_map(|p| [IN, 0.2 * h, 0.5 * h, 0.8 * h, h - IN].map(|z| [p[0], p[1], z0 + z]))
                    .chain(caps.iter().chain(&walls).flat_map(|p| [IN, h - IN].map(|z| [p[0], p[1], z0 + z])))
                    .collect()
            }
            Shape::Turned { region } => {
                edge(region).into_iter().flat_map(|p| (0..9).map(move |k| (p, k as f64 * 0.698 + 0.11))).map(|(p, a)| [p[0] * a.cos(), p[0] * a.sin(), p[1]]).collect()
            }
            Shape::Rim { keep, rim, level, top, .. } => {
                let (c, run) = rim.size();
                let z = |h: f64| if *top { level - h } else { level + h };
                let many = |s: &Seg| (s.len() / 0.5).clamp(6.0, 40.0) as usize;
                keep.segs()
                    .flat_map(|s| (0..many(s)).map(|i| (i as f64 + 0.5) / many(s) as f64).map(|t| (s.at(t), s.dir(t))))
                    .flat_map(|(p, d)| [(-0.5, 0.5), (-0.5, -0.4), (-IN, c - 2.0 * IN), (0.1 * run, IN)].map(|(e, h)| [p[0] - e * d[1], p[1] + e * d[0], z(h)]))
                    .collect()
            }
            _ => Vec::new(),
        };
        out.into_iter().map(|q| self.frame.world(q)).filter(|&p| self.inside(p) == (off > 0.0)).collect()
    }

    /// Roughly how much there is to read in it.
    fn cost(&self) -> f64 {
        match &self.shape {
            Shape::Prism { region, .. } | Shape::Turned { region } => 1.0 + 0.25 * region.segs().count() as f64,
            Shape::Rim { keep, .. } => 2.0 + 0.25 * keep.segs().count() as f64,
            Shape::Beyond { .. } => 1.0,
            Shape::Common(all) => all.iter().map(Prim::cost).sum(),
        }
    }
}

/// Primitives cut from (or added to) all before them.
#[derive(Clone, Debug)]
pub struct Op {
    pub add: bool,
    pub prims: Vec<Prim>,
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub ops: Vec<Op>,
}

impl Model {
    pub fn inside(&self, p: V3) -> bool {
        self.ops.iter().rev().find(|op| op.prims.iter().any(|q| q.inside(p))).is_some_and(|op| op.add)
    }

    fn cost(&self) -> f64 {
        self.ops.iter().flat_map(|o| &o.prims).map(Prim::cost).sum()
    }
}

pub struct Solution {
    pub model: Model,
    /// The faces the model does not have, by index in the solid.
    pub missed: Vec<usize>,
    /// Where it differs from the solid though every face is there: a slit, a web.
    pub spots: Vec<Spot>,
    /// Points in every layer, and what the solid is there.
    pub asked: Vec<Asked>,
    /// Whether every layer of it was compared. Without that it is no import.
    pub compared: bool,
}

/// What a point is to a feature being read: part of it, against it, or neither (air past a hole's
/// mouth, material under a boss's foot), where the feature may run on freely.
#[derive(Clone, Copy, PartialEq)]
enum Is {
    In,
    Out,
    Free,
}

/// A point beside a face, `SKIN` off it or deeper, and whether the solid is there.
struct Probe {
    face: usize,
    at: V3,
    solid: bool,
    /// The area it stands for; the deep ones, which only keep a feature from doing damage where
    /// no face would show it, stand for less.
    area: f64,
    deep: bool,
    /// Put where a try went wrong and no other probe saw: its face is missed while it is wrong.
    told: bool,
}

struct Solver<'a> {
    solid: &'a Solid,
    bvh: &'a TriBvh,
    layers: Layers<'a>,
    probes: Vec<Probe>,
    size: f64,
    /// The directions the solid is laid out along, most first.
    axes: Axes,
    /// Those a fair share of it is.
    main: Vec<V3>,
    /// Whether a feature may take what is not its own for a later one to give back.
    strict: std::cell::Cell<bool>,
    until: Instant,
}

/// Whether the model is solid at every probe.
type State = Vec<bool>;

/// One slab of a section stack.
struct Slab {
    z0: f64,
    z1: f64,
    region: Region,
}

/// A construction for `solid` (`exact` says what is in it), searched for until `limit`, and how far it can be vouched for. The
/// comparison that vouches has `limit` again at most.
pub fn solve(solid: &Solid, exact: Exact<'_>, limit: Duration) -> Solution {
    let started = Instant::now();
    let bvh = TriBvh::build(solid.faces.iter().flat_map(|f| f.tris.iter().copied()).collect());
    let axes = Axes::of(solid);
    let all: f64 = axes.0.iter().map(|a| a.1).sum();
    let mut s = Solver {
        solid,
        probes: probes(solid, &bvh),
        layers: Layers::new(solid, &bvh, exact, axes.0.iter().map(|a| a.0).collect()),
        bvh: &bvh,
        size: norm3(sub3(solid.hi, solid.lo)).max(1e-3),
        main: axes.0.iter().filter(|a| a.1 > 0.03 * all).map(|a| a.0).collect(),
        axes,
        strict: false.into(),
        until: started + limit,
    };
    // A plate of thousands of holes leaves time for a base; what holes are not found first are
    // holes in its outline.
    let holes = s.holes(started + limit / 3);
    let mut bases = s.bases(&holes);
    bases.truncate(if solid.faces.len() < 150 { 6 } else { 3 });
    let mut best: Option<((bool, f64), Solution)> = None;
    // Where a try goes wrong and no face shows it, the next try looks.
    'tries: for _ in 0..3 {
        let mut learnt: Vec<Spot> = Vec::new();
        for m in &bases {
            let (score, found) = s.tried(m.clone());
            let whole = found.missed.is_empty() && found.spots.is_empty() && found.compared;
            learnt.extend(&found.spots);
            // Right beats any score: a later try is judged by more than an earlier one was.
            let rank = (!whole, score);
            if best.as_ref().is_none_or(|b| rank < b.0) {
                best = Some((rank, found));
            }
            // The first that has everything will do: the bases come best first.
            if whole || s.late() {
                break 'tries;
            }
        }
        if learnt.is_empty() {
            break;
        }
        s.learn(&learnt);
    }
    let Some((_, mut found)) = best else {
        return Solution { model: Model::default(), missed: (0..solid.faces.len()).collect(), spots: Vec::new(), asked: Vec::new(), compared: false };
    };
    if found.missed.is_empty() && found.spots.is_empty() && !found.compared {
        let c = s.layers.compare(&found.model, None, 20, Instant::now() + limit);
        (found.spots, found.asked, found.compared) = (c.spots, c.asked, c.complete);
    }
    found
}

/// Points spread over each face, put on its exact surface.
fn probes(solid: &Solid, bvh: &TriBvh) -> Vec<Probe> {
    let mut out = Vec::new();
    for (face, f) in solid.faces.iter().enumerate() {
        let areas: Vec<f64> = f.tris.iter().map(|t| 0.5 * norm3(cross3(sub3(t[1], t[0]), sub3(t[2], t[0])))).collect();
        let total: f64 = areas.iter().sum();
        let n = ((total.sqrt() * 2.0) as usize).clamp(12, 60);
        let (mut i, mut acc) = (0, 0.0);
        for k in 0..n {
            let want = (k as f64 + 0.5) / n as f64 * total;
            while i + 1 < areas.len() && acc + areas[i] < want {
                acc += areas[i];
                i += 1;
            }
            let Some(t) = f.tris.get(i) else { break };
            // A low-discrepancy pair inside the triangle.
            let (mut a, mut b) = ((0.31 + k as f64 * 0.754_877_67).fract(), (0.17 + k as f64 * 0.569_840_29).fract());
            if a + b > 1.0 {
                (a, b) = (1.0 - a, 1.0 - b);
            }
            (a, b) = (0.02 + 0.94 * a, 0.02 + 0.94 * b);
            let p = add3(t[0], add3(scale3(sub3(t[1], t[0]), a), scale3(sub3(t[2], t[0]), b)));
            let (p, nrm) = f.surf.foot(p).map_or((p, f.normals[i]), |(q, u)| (q, scale3(u, f.convex)));
            let area = 0.5 * total / n as f64;
            for (side, solid) in [(-SKIN, true), (SKIN, false)] {
                out.push(Probe { face, at: add3(p, scale3(nrm, side)), solid, area, deep: false, told: false });
            }
            for side in [-0.12, 0.12, -0.8, 0.8] {
                let at = add3(p, scale3(nrm, side));
                out.push(Probe { face, at, solid: bvh.point_inside(at), area: 0.25 * area, deep: true, told: false });
            }
        }
    }
    out
}

/// Directions, each with what speaks for it.
#[derive(Default)]
struct Axes(Vec<(V3, f64)>);

impl Axes {
    fn vote(&mut self, d: V3, weight: f64) {
        match self.0.iter_mut().find(|(a, _)| parallel(*a, d)) {
            Some(a) => a.1 += weight,
            None => self.0.push((d, weight)),
        }
    }

    /// The directions the solid's flats face and its round faces turn about, by area.
    fn of(solid: &Solid) -> Self {
        let mut axes = Self::default();
        for f in &solid.faces {
            let dir = if let Surf::Plane { n, .. } = f.surf { Some(n) } else { f.surf.axis().map(|a| a.1) };
            if let Some(d) = dir {
                axes.vote(d, f.area);
            }
        }
        axes.ranked()
    }

    /// Best first.
    fn ranked(mut self) -> Self {
        self.0.sort_by(|a, b| b.1.total_cmp(&a.1));
        self
    }
}

fn parallel(a: V3, b: V3) -> bool {
    norm3(cross3(a, b)) < SAME
}

fn square(a: V3, b: V3) -> bool {
    dot3(a, b).abs() < SAME
}

/// `a`, or its reverse where that points along the world axes' positive sides.
fn facing_up(a: V3) -> V3 {
    let k = (0..3).max_by(|&i, &j| a[i].abs().total_cmp(&(a[j].abs() + 1e-6))).unwrap_or(2);
    let a = std::array::from_fn(|i| if a[i].abs() < 1e-9 { 0.0 } else { a[i] });
    if a[k] < 0.0 { scale3(a, -1.0) } else { a }
}

/// A frame looking down `w`: the world's own axes, turned the way `extrude-x`, `-y` and `-z` turn
/// them, where `w` is one of them; else with `along` (where it is square to `w`) as its x.
fn frame(w: V3, o: V3, across: Option<V3>) -> Frame {
    let w = facing_up(w);
    let world = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    for k in 0..3 {
        if parallel(w, world[k]) {
            return Frame { o: [0.0; 3], u: world[(k + 1) % 3], v: world[(k + 2) % 3], w: world[k] };
        }
    }
    let u = across.filter(|a| square(*a, w)).unwrap_or_else(|| cross3(if square(w, world[2]) { world[2] } else { [w[1], -w[0], 0.0] }, w));
    let u = facing_up(normalize3(u));
    Frame { o, u, v: cross3(w, u), w }
}

/// Unions the intervals that touch.
fn joined(mut v: Vec<[f64; 2]>, tol: f64) -> Vec<[f64; 2]> {
    v.sort_by(|a, b| a[0].total_cmp(&b[0]));
    let mut out: Vec<[f64; 2]> = Vec::new();
    for i in v {
        match out.last_mut() {
            Some(l) if i[0] <= l[1] + tol => l[1] = l[1].max(i[1]),
            _ => out.push(i),
        }
    }
    out
}

fn levels(mut v: Vec<f64>) -> Vec<f64> {
    v.sort_by(f64::total_cmp);
    v.dedup_by(|a, b| *a - *b < LEVEL_TOL);
    v
}

/// The part of triangle `t` (in local coordinates) with z in [z0, z1], as its corners.
fn clip(t: [V3; 3], z0: f64, z1: f64) -> Vec<V3> {
    let mut poly = t.to_vec();
    for (sign, at) in [(1.0, z0), (-1.0, z1)] {
        let h = |p: &V3| sign * (p[2] - at);
        let mut next = Vec::new();
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            if h(&a) >= 0.0 {
                next.push(a);
            }
            if (h(&a) > 0.0 && h(&b) < 0.0) || (h(&a) < 0.0 && h(&b) > 0.0) {
                next.push(add3(a, scale3(sub3(b, a), h(&a) / (h(&a) - h(&b)))));
            }
        }
        poly = next;
    }
    poly
}

impl Solver<'_> {
    fn late(&self) -> bool {
        Instant::now() > self.until
    }

    /// The best construction from base `m`, and its score, least best.
    fn tried(&self, m: Model) -> (f64, Solution) {
        let total: f64 = self.probes.iter().map(|p| p.area).sum();
        self.strict.set(false);
        let (m, st) = self.finish(m);
        let (mut m, mut st) = self.pruned(m, st);
        // Surface the solid does not have, where no face shows it: take out what made it, and
        // go on from there taking nothing that is not wholly a feature's own.
        if self.missed(&st).len() < 6 && self.phantom(&m) > 0.0 && !self.late() {
            let mut n = m.clone();
            for i in 1..n.ops.len() {
                let (head, tail) = (Model { ops: n.ops[..=i].to_vec() }, n.ops[i + 1..].to_vec());
                let add = n.ops[i].add;
                let shows = |p: V3| head.inside(p) == add && !tail.iter().any(|o| o.prims.iter().any(|q| q.inside(p)));
                n.ops[i].prims.retain(|q| !q.skin(IN).into_iter().any(|p| shows(p) && self.solid_at(p) != add));
            }
            n.ops.retain(|o| !o.prims.is_empty());
            self.strict.set(true);
            let (n, sn) = self.finish(n);
            let (n, sn) = self.pruned(n, sn);
            if self.wrong(&sn) / total + self.phantom(&n) < self.wrong(&st) / total + self.phantom(&m) {
                (m, st) = (n, sn);
            }
        }
        let missed: Vec<usize> = self.missed(&st).into_iter().map(|(f, _)| f).collect();
        let (mut spots, mut asked, mut compared, mut touching) = (Vec::new(), Vec::new(), false, 0);
        if missed.is_empty() {
            let mut c = self.layers.compare(&m, None, 20, self.until);
            if !c.touches.is_empty() && self.lapped(&mut m, &c.touches) {
                c = self.layers.compare(&m, None, 20, self.until);
            }
            // Pieces that still only touch are poor drawing, not another shape: no volume parts them.
            touching = c.touches.len();
            (spots, asked, compared) = (c.spots, c.asked, c.complete);
        }
        // Every face and every layer right beats a shorter text, and then the shortest text wins.
        let error = self.wrong(&st) / total + self.phantom(&m) + 0.001 * spots.len() as f64;
        (error * 1e4 + m.cost() + 0.5 * touching as f64, Solution { model: m, missed, spots, asked, compared })
    }

    /// Runs pieces that only touch over each other, where that changes nothing else; whether it did.
    fn lapped(&self, m: &mut Model, touches: &[V3]) -> bool {
        let mut any = false;
        for &at in touches {
            'pieces: for i in 0..m.ops.len() {
                for j in 0..m.ops[i].prims.len() {
                    let q = m.ops[i].prims[j].clone();
                    let Shape::Prism { region, z0, z1, rims } = &q.shape else { continue };
                    let l = q.frame.local(at);
                    if !region.inside([l[0], l[1]]) {
                        continue;
                    }
                    for (end, z) in [*z0, *z1].into_iter().enumerate().filter(|e| (e.1 - l[2]).abs() < 1e-4 && rims[e.0] == Rim::Sharp) {
                        for by in [1.0, 0.3, 0.1, 0.02] {
                            if self.late() {
                                return any;
                            }
                            let mut ends = [*z0, *z1];
                            ends[end] = if end == 0 { z - by } else { z + by };
                            let longer = Prim::new(q.frame, Shape::Prism { region: region.clone(), z0: ends[0], z1: ends[1], rims: *rims });
                            let (lo, hi) = longer.bounds();
                            m.ops[i].prims[j] = longer;
                            let c = self.layers.compare(m, Some((lo.map(|v| v - 0.01), hi.map(|v| v + 0.01))), 40, self.until);
                            if c.complete && c.spots.is_empty() {
                                any = true;
                                break 'pieces;
                            }
                            m.ops[i].prims[j] = q.clone();
                        }
                    }
                }
            }
        }
        any
    }

    /// Puts a probe where a try was wrong, for the next to be judged by.
    fn learn(&mut self, spots: &[Spot]) {
        let area = 0.002 * self.probes.iter().map(|p| p.area).sum::<f64>();
        let near = |p: V3| {
            let to = |f: &super::faces::Face| f.tris.iter().map(|t| crate::bvh::point_to_tri_dist_sq(p, *t)).fold(f64::INFINITY, f64::min);
            (0..self.solid.faces.len()).map(|i| (i, to(&self.solid.faces[i]))).min_by(|a, b| a.1.total_cmp(&b.1)).map_or(0, |f| f.0)
        };
        let new: Vec<Probe> = spots.iter().map(|s| Probe { face: near(s.at), at: s.at, solid: s.solid, area, deep: true, told: true }).collect();
        self.probes.extend(new);
    }

    fn solid_at(&self, p: V3) -> bool {
        self.bvh.point_inside(p)
    }

    fn state(&self, m: &Model) -> State {
        self.probes.iter().map(|p| m.inside(p.at)).collect()
    }

    fn wrong(&self, st: &State) -> f64 {
        self.probes.iter().zip(st).filter(|(p, s)| **s != p.solid).map(|(p, _)| p.area).sum()
    }

    /// The faces the model gets wrong, and for each whether it has too much there (or too little).
    fn missed(&self, st: &State) -> Vec<(usize, bool)> {
        // Total, too much, too little, and how many probes say so: one alone sits by an edge.
        let mut bad = vec![[0.0; 4]; self.solid.faces.len()];
        for (p, &s) in self.probes.iter().zip(st).filter(|(p, _)| !p.deep) {
            bad[p.face][0] += p.area;
            if s != p.solid {
                bad[p.face][if s { 1 } else { 2 }] += p.area;
                bad[p.face][3] += 1.0;
            }
        }
        let mut out: Vec<(usize, bool)> = bad.iter().enumerate().filter(|(_, b)| b[3] > 1.0 && b[1] + b[2] > 0.02 * b[0]).map(|(f, b)| (f, b[1] >= b[2])).collect();
        for (p, &s) in self.probes.iter().zip(st).filter(|(p, s)| p.told && **s != p.solid) {
            if !out.iter().any(|o| o.0 == p.face) {
                out.push((p.face, s));
            }
        }
        out
    }

    /// The share of the model's own surface that is no surface of the solid.
    fn phantom(&self, m: &Model) -> f64 {
        let mut n = [0.0; 2];
        for (i, op) in m.ops.iter().enumerate() {
            let rest = Model { ops: m.ops[i + 1..].to_vec() };
            for p in op.prims.iter().flat_map(|q| q.skin(IN)) {
                // Judged where it still shows: nothing later covers or cuts it.
                if m.inside(p) == op.add && !rest.ops.iter().any(|o| o.prims.iter().any(|q| q.inside(p))) {
                    n[0] += 1.0;
                    n[1] += f64::from(self.solid_at(p) != op.add);
                }
            }
        }
        if n[0] > 0.0 { n[1] / n[0] } else { 0.0 }
    }

    /// What `op` would do: the area it puts right less the area it puts wrong.
    fn gain(&self, st: &State, op: &Op) -> f64 {
        let mut g = 0.0;
        for (p, &s) in self.probes.iter().zip(st).filter(|(_, s)| **s != op.add) {
            if op.prims.iter().any(|r| r.inside(p.at)) {
                g += if s == p.solid { -p.area } else { p.area };
            }
        }
        2.0 * g
    }

    // ---------------------------------------------------------------- walls to curves

    /// Face `f` seen end on along `fr`'s z between two heights, material on each curve's left.
    fn wall(&self, f: usize, fr: &Frame, z0: f64, z1: f64) -> Vec<Seg> {
        let face = &self.solid.faces[f];
        let pieces = || face.tris.iter().map(|t| clip(t.map(|p| fr.local(p)), z0, z1)).filter(|p| !p.is_empty());
        match face.surf {
            Surf::Plane { n, d } if square(n, fr.w) => {
                // Travelling along dir, the material (against the outward normal) is on the left.
                let m = [dot3(n, fr.u), dot3(n, fr.v)];
                let dir = [-m[1], m[0]];
                let foot = d - dot3(n, fr.o);
                let base = [m[0] * foot, m[1] * foot];
                let spans = pieces().map(|p| p.iter().map(|q| q[0] * dir[0] + q[1] * dir[1]).fold([f64::INFINITY, f64::NEG_INFINITY], |s, v| [s[0].min(v), s[1].max(v)])).collect();
                let at = |s: f64| [base[0] + dir[0] * s, base[1] + dir[1] * s];
                joined(spans, 1e-4).into_iter().filter(|s| s[1] - s[0] > 1e-4).map(|s| Seg::line(at(s[0]), at(s[1]))).collect()
            }
            Surf::Cylinder { o, a, r } if parallel(a, fr.w) => {
                let c = fr.local(o);
                self.arcs([c[0], c[1]], r, face.convex, pieces().map(|p| p.iter().map(|q| [q[0], q[1]]).collect()))
            }
            _ => Vec::new(),
        }
    }

    /// The arcs of the circle that `pieces`, sets of points on it, cover between them.
    fn arcs(&self, c: P, r: f64, convex: f64, pieces: impl Iterator<Item = Vec<P>>) -> Vec<Seg> {
        use std::f64::consts::TAU;
        let mut spans = Vec::new();
        for p in pieces {
            let th: Vec<f64> = p.iter().map(|q| (q[1] - c[1]).atan2(q[0] - c[0])).collect();
            let rel: Vec<f64> = th.iter().map(|t| (t - th[0] + 1.5 * TAU).rem_euclid(TAU) - 0.5 * TAU).collect();
            let lo = th[0] + rel.iter().copied().fold(0.0, f64::min);
            let hi = th[0] + rel.iter().copied().fold(0.0, f64::max);
            let base = lo.rem_euclid(TAU);
            spans.push([base, base + hi - lo]);
        }
        let mut spans = joined(spans, 1e-4 / r.max(1e-3));
        // The last may run past a turn into the first.
        while spans.len() > 1 && spans[spans.len() - 1][1] >= spans[0][0] + TAU - 1e-4 / r.max(1e-3) {
            let first = spans.remove(0);
            if let Some(l) = spans.last_mut() {
                l[1] = l[1].max(first[1] + TAU);
            }
        }
        spans
            .into_iter()
            .filter(|s| (s[1] - s[0]) * r > 1e-4)
            .map(|s| if s[1] - s[0] >= TAU - 1e-4 / r.max(1e-3) { Seg::arc(c, r, 0.0, TAU) } else { Seg::arc(c, r, s[0], s[1] - s[0]) })
            .map(|s| if convex > 0.0 { s } else { s.rev() })
            .collect()
    }

    /// Whether `f` turns about the line (`o`, `a`): 2 as a wall of the profile, 1 as a flat across it.
    fn turns(&self, f: usize, o: V3, a: V3) -> u8 {
        let on = |c: V3| norm3(along(o, a, c).1) < 1e-3;
        match self.solid.faces[f].surf {
            Surf::Plane { n, .. } => u8::from(parallel(n, a)),
            Surf::Sphere { o: c, .. } => 2 * u8::from(on(c)),
            s => 2 * u8::from(s.axis().is_some_and(|(p, b)| parallel(a, b) && on(p))),
        }
    }

    /// Face `f`'s half profile about `fr`'s z, x the radius, material on the left.
    fn profile(&self, f: usize, fr: &Frame) -> Vec<Seg> {
        let face = &self.solid.faces[f];
        let pts = || face.tris.iter().flatten().map(|&p| fr.local(p)).map(|q| [q[0].hypot(q[1]), q[2]]);
        let span = |g: &dyn Fn(P) -> f64| pts().map(g).fold([f64::INFINITY, f64::NEG_INFINITY], |s, v| [s[0].min(v), s[1].max(v)]);
        let z = |p: V3| fr.local(p)[2];
        let up = |s: Seg, keep: bool| if keep { s } else { s.rev() };
        let line = |a: P, b: P, keep: bool| if super::geom2::dist(a, b) > 1e-4 { vec![up(Seg::line(a, b), keep)] } else { Vec::new() };
        match face.surf {
            Surf::Cylinder { r, .. } => {
                let s = span(&|q| q[1]);
                line([r, s[0]], [r, s[1]], face.convex > 0.0)
            }
            Surf::Cone { o, a, r, k } => {
                let (s, k) = (span(&|q| q[1]), k * dot3(a, fr.w).signum());
                let at = |t: f64| [(r + k * (t - z(o))).max(0.0), t];
                line(at(s[0]), at(s[1]), face.convex > 0.0)
            }
            Surf::Torus { o, big, r, .. } => self.arcs([big, z(o)], r, face.convex, face.tris.iter().map(|t| t.map(|p| fr.local(p)).map(|q| [q[0].hypot(q[1]), q[2]]).to_vec())),
            Surf::Sphere { o, r } => self.arcs([0.0, z(o)], r, face.convex, face.tris.iter().map(|t| t.map(|p| fr.local(p)).map(|q| [q[0].hypot(q[1]), q[2]]).to_vec())),
            Surf::Plane { n, d } => {
                let h = (d - dot3(n, fr.o)) * dot3(n, fr.w).signum();
                let mut lo = f64::INFINITY;
                for t in &face.tris {
                    let q = t.map(|p| fr.local(p)).map(|q| [q[0], q[1]]);
                    lo = lo.min(Region { loops: vec![(0..3).map(|i| Seg::line(q[i], q[(i + 1) % 3])).collect()] }.near([0.0; 2]));
                }
                line([lo, h], [span(&|q| q[0])[1], h], dot3(n, fr.w) < 0.0)
            }
            Surf::Free => Vec::new(),
        }
    }

    // ---------------------------------------------------------------- curves to regions

    /// The region the cells of `walls` make: of a base, every cell `fill` or more full; of a
    /// feature (`margin` given), the cells its own walls face and what runs on from them, inside a
    /// box that far past the walls. `turned`: a half profile, which x = 0, its axis, closes.
    fn region(&self, walls: &[Seg], margin: Option<f64>, turned: bool, at: &dyn Fn(P) -> Vec<Is>, fill: f64) -> Region {
        let mut segs = walls.to_vec();
        if walls.is_empty() {
            return Region::default();
        }
        let own = walls.len();
        let all = Region { loops: vec![walls.to_vec()] };
        let (mut lo, mut hi) = all.bounds();
        match margin {
            Some(m) => {
                lo = [lo[0] - m, lo[1] - m];
                hi = [hi[0] + m, hi[1] + m];
                if turned {
                    lo[0] = 0.0;
                }
                let c = [lo, [hi[0], lo[1]], hi, [lo[0], hi[1]]];
                segs.extend((0..4).map(|i| Seg::line(c[i], c[(i + 1) % 4])));
            }
            None if turned => segs.push(Seg::line([0.0, hi[1]], [0.0, lo[1]])),
            None => {}
        }
        // A wall's loose end runs straight on, unless that is along a surface it is tangent to
        // (a fillet's end): then square off that surface, into the open.
        let side = |p: P| {
            let v = at(p);
            let n = |w: Is| v.iter().filter(|&&k| k == w).count();
            if n(Is::Out) * 2 > v.len() {
                Is::Out
            } else if n(Is::In) >= n(Is::Free) {
                Is::In
            } else {
                Is::Free
            }
        };
        let aim = |p: P, d: P| {
            if margin.is_none() {
                return d;
            }
            let (s, c) = 0.2f64.sin_cos();
            let step = |t: P| [p[0] + 0.05 * t[0], p[1] + 0.05 * t[1]];
            let (l, r) = (side(step([d[0] * c - d[1] * s, d[1] * c + d[0] * s])), side(step([d[0] * c + d[1] * s, d[1] * c - d[0] * s])));
            match (l, r) {
                (Is::Out, Is::Free) => [d[1], -d[0]],
                (Is::Free, Is::Out) => [-d[1], d[0]],
                _ => d,
            }
        };
        let rays = close_ends(&segs, 4.0 * self.size, &aim);
        segs.extend(rays);
        let arr = Arrangement::new(&segs);
        // The share of a cell that is in, as far as it takes to tell it from `fill`; NaN where
        // nothing is for or against it: no sample fell in the sliver that is its reason.
        let share = |c: usize| {
            let cell = &arr.cells[c].region;
            let pts = cell.samples(6);
            let near = |lim: f64| pts.iter().filter(|p| cell.edge_dist(**p) > lim).copied().collect::<Vec<_>>();
            let deep = [0.02, 0.006, 0.0].into_iter().map(near).find(|v| !v.is_empty()).unwrap_or_default();
            let deep: Vec<P> = deep.iter().step_by((deep.len() / 24).max(1)).copied().collect();
            let (mut inside, mut against, mut most) = (0.0, 0.0, deep.len() as f64 * 10.0);
            for &p in &deep {
                let seen = at(p);
                inside += seen.iter().filter(|&&k| k == Is::In).count() as f64;
                against += seen.iter().filter(|&&k| k == Is::Out).count() as f64;
                most = f64::min(most, (deep.len() * seen.len()) as f64);
                if against > (1.0 - fill) * most {
                    return 0.0;
                }
            }
            if inside + against == 0.0 { f64::NAN } else { inside / (inside + against) }
        };
        if margin.is_none() {
            return arr.union(&(0..arr.cells.len()).map(|c| share(c) >= fill).collect::<Vec<_>>());
        }
        let mut keep: Vec<bool> = (0..arr.cells.len())
            .map(|c| {
                let ours = arr.around(c).any(|(s, left, _)| s < own && left);
                ours && !(share(c) < fill)
            })
            .collect();
        let mut asked = keep.clone();
        let mut stack: Vec<usize> = (0..keep.len()).filter(|&c| keep[c]).collect();
        while let Some(c) = stack.pop() {
            for (s, _, over) in arr.around(c) {
                if let Some(o) = over
                    && s >= own
                    && !asked[o]
                {
                    asked[o] = true;
                    keep[o] = share(o) >= fill;
                    if keep[o] {
                        stack.push(o);
                    }
                }
            }
        }
        arr.union(&keep)
    }

    // ---------------------------------------------------------------- regions to primitives

    /// The half profiles of `faces` about (`o`, `a`), material (or, flipped, air) on their left.
    /// Of a feature, the flats past its walls are not its own: they are what it opens through.
    fn profiles(&self, faces: &[usize], o: V3, a: V3, feature: bool, flip: bool) -> (Frame, Vec<Seg>) {
        let mut fr = frame(a, o, None);
        // On the axis, at the world origin's height so that heights read as the file's own.
        fr.o = along(o, fr.w, [0.0; 3]).1;
        fr.o = scale3(fr.o, -1.0);
        let (mut walls, mut flats) = (Vec::new(), Vec::new());
        for &f in faces {
            let segs = || self.profile(f, &fr).into_iter().map(|s| if flip { s.rev() } else { s });
            match self.turns(f, o, a) {
                2 => walls.extend(segs()),
                1 => flats.extend(segs()),
                _ => {}
            }
        }
        let reach = walls.iter().map(|s| s.a[0].max(s.b[0])).fold(0.0, f64::max) + 1e-3;
        walls.extend(flats.into_iter().filter(|s| !feature || s.a[0].max(s.b[0]) <= reach));
        (fr, walls)
    }

    /// The region those profiles bound, turned.
    fn turned(&self, (fr, walls): &(Frame, Vec<Seg>), margin: Option<f64>, fill: f64, is: &dyn Fn(V3) -> Is) -> Option<Prim> {
        let at = |p: P| (0..10).map(|k| is(fr.turned(p[0], p[1], 0.37 + k as f64 * std::f64::consts::TAU / 10.0))).collect();
        let region = self.region(walls, margin, true, &at, fill);
        (!region.loops.is_empty()).then(|| Prim::new(*fr, Shape::Turned { region }))
    }

    /// The curves `faces` make along `fr`'s z, for each slab between the levels their flats lie at
    /// and (of a feature) their walls end at.
    fn sections(&self, faces: &[usize], fr: &Frame, feature: bool, flip: bool) -> Vec<(f64, f64, Vec<Seg>)> {
        let mut lv = Vec::new();
        for &f in faces {
            let face = &self.solid.faces[f];
            match face.surf {
                Surf::Plane { n, d } if parallel(n, fr.w) => lv.push((d - dot3(n, fr.o)) * dot3(n, fr.w).signum()),
                Surf::Plane { n, .. } if !square(n, fr.w) => {}
                Surf::Cylinder { a, .. } if !parallel(a, fr.w) => {}
                Surf::Plane { .. } | Surf::Cylinder { .. } if feature => {
                    let z = face.tris.iter().flatten().map(|&p| fr.local(p)[2]);
                    lv.extend([z.clone().fold(f64::INFINITY, f64::min), z.fold(f64::NEG_INFINITY, f64::max)]);
                }
                _ => {}
            }
        }
        if !feature {
            // The ends of the solid, where no flat closes it.
            let z = self.solid.faces.iter().flat_map(|f| f.tris.iter().flatten()).map(|&p| fr.local(p)[2]);
            lv.extend([z.clone().fold(f64::INFINITY, f64::min), z.fold(f64::NEG_INFINITY, f64::max)]);
        }
        let lv = levels(lv);
        if lv.len() > 80 {
            return Vec::new();
        }
        lv.windows(2)
            .map(|w| {
                let e = (1e-3 * (w[1] - w[0])).min(1e-3);
                (w[0], w[1], faces.iter().flat_map(|&f| self.wall(f, fr, w[0] + e, w[1] - e)).map(|s| if flip { s.rev() } else { s }).collect())
            })
            .collect()
    }

    /// The regions those curves bound.
    fn slabs(&self, sections: &[(f64, f64, Vec<Seg>)], fr: &Frame, margin: Option<f64>, fill: f64, is: &dyn Fn(V3) -> Is) -> Vec<Slab> {
        let mut out = Vec::new();
        for (z0, z1, walls) in sections {
            if self.late() {
                return Vec::new();
            }
            let at = |p: P| [0.06, 0.28, 0.5, 0.72, 0.94].iter().map(|t| is(fr.world([p[0], p[1], z0 + t * (z1 - z0)]))).collect();
            out.push(Slab { z0: *z0, z1: *z1, region: self.region(walls, margin, false, &at, fill) });
        }
        out
    }

    /// Slabs of the base as primitives: outer outlines added, holes cut, each carried on through
    /// the slabs that have it too, so that none meets another only at a face.
    fn stack(&self, fr: &Frame, slabs: &[Slab]) -> Vec<Op> {
        let n = slabs.len();
        let filled: Vec<Vec<Region>> = slabs.iter().map(|s| s.region.outlines()).collect();
        let holds = |rs: &[Region], r: &Region| rs.iter().any(|o| contains(o, r));
        let run = |k: usize, r: &Region, has: &dyn Fn(usize, &Region) -> bool| {
            let (mut a, mut b) = (k, k);
            while a > 0 && has(a - 1, r) {
                a -= 1;
            }
            while b + 1 < n && has(b + 1, r) {
                b += 1;
            }
            (a, b)
        };
        let place = |list: Vec<(usize, usize, Region)>, pad: &dyn Fn(usize, bool, &Region) -> f64| {
            // Largest first; one inside another adds nothing.
            let mut kept: Vec<(usize, usize, Region)> = Vec::new();
            let mut list = list;
            list.sort_by(|a, b| (b.1 - b.0).cmp(&(a.1 - a.0)).then(b.2.area().total_cmp(&a.2.area())));
            for (a, b, r) in list {
                if !kept.iter().any(|(c, d, q)| *c <= a && b <= *d && contains(q, &r)) {
                    kept.push((a, b, r));
                }
            }
            kept.into_iter()
                .map(|(a, b, region)| {
                    let (z0, z1) = (slabs[a].z0 - pad(a, false, &region), slabs[b].z1 + pad(b, true, &region));
                    Prim::new(*fr, Shape::Prism { region, z0, z1, rims: [Rim::Sharp; 2] })
                })
                .collect::<Vec<_>>()
        };
        let mut outer = Vec::new();
        let mut inner = Vec::new();
        for (k, s) in slabs.iter().enumerate() {
            for r in &filled[k] {
                let (a, b) = run(k, r, &|j, r| holds(&filled[j], r));
                outer.push((a, b, r.clone()));
            }
            // Two slabs that only overlap, neither holding the other, share a piece across both.
            if k + 1 < n && !filled[k].iter().all(|r| holds(&filled[k + 1], r)) && !filled[k + 1].iter().all(|r| holds(&filled[k], r)) {
                let segs: Vec<Seg> = filled[k].iter().chain(&filled[k + 1]).flat_map(|r| r.segs().copied()).collect();
                let arr = Arrangement::new(&segs);
                let both: Vec<bool> =
                    arr.cells.iter().map(|c| c.region.samples(4).first().is_some_and(|&p| [k, k + 1].iter().all(|&j| filled[j].iter().any(|r| r.inside(p))))).collect();
                for r in arr.union(&both).outlines() {
                    let (a, b) = run(k, &r, &|j, r| holds(&filled[j], r));
                    outer.push((a, b, r));
                }
            }
            for h in s.region.holes() {
                let open = |j: usize, r: &Region| !filled[j].is_empty() && void(&slabs[j].region, r);
                let (a, b) = run(k, &h, &open);
                inner.push((a, b, h));
            }
        }
        let empty = |j: Option<usize>, r: &Region| j.is_none_or(|j| j >= n || void(&slabs[j].region, r));
        let adds = place(outer, &|_, _, _| 0.0);
        let cuts = place(inner, &|k, top, r| if empty(if top { Some(k + 1) } else { k.checked_sub(1) }, r) { 1.0 } else { 0.0 });
        let mut ops = Vec::new();
        for (add, prims) in [(true, adds), (false, cuts)] {
            if !prims.is_empty() {
                ops.push(Op { add, prims });
            }
        }
        ops
    }

    /// Points to ask at over an outline: its middle, and all along its edge.
    fn asked(region: &Region) -> Vec<P> {
        let all = region.samples(8);
        let deep: Vec<P> = all.iter().copied().filter(|&p| region.edge_dist(p) > 0.01).collect();
        let v = if deep.is_empty() { all } else { deep };
        let k = (v.len() / 40).max(1);
        v.into_iter().step_by(k).chain(region.along(3, 0.015)).collect()
    }

    /// Whether nothing stands against an outline (asked at `pts`) from `z0` to `z1`.
    fn free(fr: &Frame, pts: &[P], z0: f64, z1: f64, is: &dyn Fn(V3) -> Is) -> bool {
        pts.iter().all(|p| (0..4).all(|i| is(fr.world([p[0], p[1], z0 + (z1 - z0) * (i as f64 + 0.5) / 4.0])) != Is::Out))
    }

    /// Where an outline that ends at `z` runs on to, `up` or down, past its open end.
    fn run_on(fr: &Frame, pts: &[P], z: f64, up: f64, is: &dyn Fn(V3) -> Is) -> f64 {
        let by = [1.0, 0.3, 0.1, 0.02].into_iter().find(|m| Self::free(fr, pts, z.min(z + up * m), z.max(z + up * m), is));
        z + up * by.unwrap_or(0.0)
    }

    /// Slabs of a feature as primitives, each carried on past its ends as far as nothing stops it.
    fn reach(&self, fr: &Frame, slabs: Vec<Slab>, is: &dyn Fn(V3) -> Is) -> Vec<Prim> {
        let mut out: Vec<Prim> = Vec::new();
        for s in slabs.iter().filter(|s| !s.region.loops.is_empty()) {
            let pts = Self::asked(&s.region);
            let free = |z0: f64, z1: f64| Self::free(fr, &pts, z0, z1, is);
            let (mut z0, mut z1) = (s.z0, s.z1);
            for o in slabs.iter().rev().filter(|o| o.z1 <= s.z0 + LEVEL_TOL) {
                if (o.z1 - z0).abs() < LEVEL_TOL && free(o.z0, o.z1) {
                    z0 = o.z0;
                }
            }
            for o in slabs.iter().filter(|o| o.z0 >= s.z1 - LEVEL_TOL) {
                if (o.z0 - z1).abs() < LEVEL_TOL && free(o.z0, o.z1) {
                    z1 = o.z1;
                }
            }
            (z0, z1) = (Self::run_on(fr, &pts, z0, -1.0, is), Self::run_on(fr, &pts, z1, 1.0, is));
            let known = |q: &Prim| matches!(&q.shape, Shape::Prism { region, z0: a, z1: b, .. } if *a <= z0 + 1e-6 && z1 <= *b + 1e-6 && contains(region, &s.region));
            if !out.iter().any(known) {
                out.push(Prim::new(*fr, Shape::Prism { region: s.region.clone(), z0, z1, rims: [Rim::Sharp; 2] }));
            }
        }
        out
    }

    // ---------------------------------------------------------------- the search

    /// Every round hole that goes all the way round: a turned cutter for each.
    fn holes(&self, until: Instant) -> Vec<(Vec<usize>, Prim)> {
        let fs = &self.solid.faces;
        let mut used = vec![false; fs.len()];
        let mut out = Vec::new();
        for i in 0..fs.len() {
            if Instant::now() > until {
                break;
            }
            if used[i] || fs[i].convex > 0.0 || !matches!(fs[i].surf, Surf::Cylinder { .. } | Surf::Cone { .. }) {
                continue;
            }
            let Some((o, a)) = fs[i].surf.axis() else { continue };
            let group: Vec<usize> = (0..fs.len()).filter(|&j| fs[j].convex < 0.0 && !used[j] && self.turns(j, o, a) == 2).collect();
            group.iter().for_each(|&j| used[j] = true);
            let fr = frame(a, o, None);
            let c = fr.local(o);
            let around: Vec<Vec<P>> = group.iter().flat_map(|&j| &fs[j].tris).map(|t| t.map(|p| fr.local(p)).map(|q| [q[0], q[1]]).to_vec()).collect();
            let spans = self.arcs([c[0], c[1]], 1.0, 1.0, around.into_iter().filter(|t| t.iter().all(|q| (q[0] - c[0]).hypot(q[1] - c[1]) > 1e-6)));
            if spans.iter().map(Seg::len).sum::<f64>() < 6.1 {
                continue;
            }
            let mut faces = group.clone();
            for &j in &group {
                faces.extend(fs[j].next_to.iter().copied().filter(|&k| self.turns(k, o, a) == 1));
            }
            faces.sort_unstable();
            faces.dedup();
            let is = |p: V3| if self.solid_at(p) { Is::Out } else { Is::In };
            let walls = self.profiles(&faces, o, a, true, true);
            let made = [1.0, 0.3, 0.1].into_iter().find_map(|m| self.turned(&walls, Some(m), 0.999, &is).filter(|p| !p.skin(IN).into_iter().any(|q| self.solid_at(q))));
            if let Some(prim) = made {
                out.push((group, prim));
            }
        }
        out
    }

    /// Bases worth trying, best first.
    fn bases(&self, holes: &[(Vec<usize>, Prim)]) -> Vec<Model> {
        let fs = &self.solid.faces;
        let axes = &self.axes.0;
        let mut lines: Vec<(V3, V3, f64)> = Vec::new();
        for f in fs {
            if let Some((o, a)) = f.surf.axis() {
                match lines.iter_mut().find(|(p, b, _)| parallel(*b, a) && norm3(along(*p, *b, o).1) < 1e-3) {
                    Some(l) => l.2 += f.area,
                    None => lines.push((o, a, f.area)),
                }
            } else if let (Surf::Sphere { o, .. }, true) = (f.surf, fs.len() == 1) {
                lines.push((o, [0., 0., 1.], f.area));
            }
        }
        lines.sort_by(|a, b| b.2.total_cmp(&a.2));
        let mut out: Vec<(f64, Model)> = Vec::new();
        let mut consider = |ops: Vec<Op>, cut: Vec<Prim>| {
            let mut m = Model { ops };
            if m.ops.is_empty() {
                return;
            }
            if !cut.is_empty() {
                m.ops.push(Op { add: false, prims: cut });
            }
            let total: f64 = self.probes.iter().map(|p| p.area).sum();
            let score = self.wrong(&self.state(&m)) / total * 200.0 + m.cost();
            // The two fills often agree.
            if !out.iter().any(|(s, o)| (s - score).abs() < 1e-9 && o.ops.len() == m.ops.len()) {
                out.push((score, m));
            }
        };
        for &(o, a, _) in lines.iter().take(2) {
            if self.late() {
                break;
            }
            // Holes on the axis are part of the profile; the rest are cut from it.
            let other: Vec<&(Vec<usize>, Prim)> = holes.iter().filter(|(g, _)| self.turns(g[0], o, a) == 0).collect();
            let is = |p: V3| if self.solid_at(p) || other.iter().any(|(_, h)| h.inside(p)) { Is::In } else { Is::Out };
            let faces: Vec<usize> = (0..fs.len()).filter(|f| !other.iter().any(|(g, _)| g.contains(f))).collect();
            let walls = self.profiles(&faces, o, a, false, false);
            for fill in FILLS {
                if let Some(p) = self.turned(&walls, None, fill, &is) {
                    consider(vec![Op { add: true, prims: vec![p] }], other.iter().map(|h| h.1.clone()).collect());
                }
            }
        }
        let is = |p: V3| if self.solid_at(p) || holes.iter().any(|(_, h)| h.inside(p)) { Is::In } else { Is::Out };
        let faces: Vec<usize> = (0..fs.len()).filter(|f| !holes.iter().any(|(g, _)| g.contains(f))).collect();
        for (i, &(a, _)) in axes.iter().take(5).enumerate() {
            if i > 0 && self.late() {
                break;
            }
            let across = axes.iter().map(|x| x.0).find(|b| square(a, *b));
            let fr = frame(a, scale3(add3(self.solid.lo, self.solid.hi), 0.5), across);
            let sections = self.sections(&faces, &fr, false, false);
            for fill in FILLS {
                let slabs = self.slabs(&sections, &fr, None, fill, &is);
                consider(self.stack(&fr, &slabs), holes.iter().map(|h| h.1.clone()).collect());
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|m| m.1).collect()
    }

    /// Adds and cuts features until every face is explained, nothing helps, or time is up.
    fn finish(&self, mut m: Model) -> (Model, State) {
        let mut st = self.state(&m);
        // Groups nothing was found for, with what the model was at their probes: not worth asking
        // about again until that changes.
        let mut failed: Vec<(Vec<usize>, Vec<bool>)> = Vec::new();
        for _ in 0..40 {
            let missed = self.missed(&st);
            if missed.is_empty() || self.late() {
                break;
            }
            let mut moved = false;
            if let Some((better, s)) = self.rims(&m, &st, &missed) {
                (m, st) = (better, s);
                continue;
            }
            let mut todo = self.clusters(&missed, true);
            todo.reverse();
            while let Some((group, cut)) = todo.pop() {
                if self.late() {
                    break;
                }
                let here: Vec<bool> = self.probes.iter().zip(&st).filter(|(p, _)| group.binary_search(&p.face).is_ok()).map(|(_, &s)| s).collect();
                if failed.iter().any(|(g, h)| *g == group && *h == here) {
                    continue;
                }
                let found = self.feature(&m, &st, &group, cut);
                if found.is_none() {
                    // Apart, if what joined them was only their plane.
                    let apart = self.clusters(&group.iter().map(|&f| (f, cut)).collect::<Vec<_>>(), false);
                    if apart.len() > 1 {
                        todo.extend(apart);
                    }
                    failed.push((group.clone(), here));
                }
                if let Some(op) = found {
                    for (p, s) in self.probes.iter().zip(&mut st) {
                        if *s != op.add && op.prims.iter().any(|r| r.inside(p.at)) {
                            *s = op.add;
                        }
                    }
                    match m.ops.last_mut() {
                        Some(last) if last.add == op.add => last.prims.extend(op.prims),
                        _ => m.ops.push(op),
                    }
                    moved = true;
                }
            }
            if !moved {
                break;
            }
        }
        (m, st)
    }

    /// The model less every primitive that changes nothing: what a later one took over, or a step
    /// on the way that the end did not need.
    fn pruned(&self, mut m: Model, mut st: State) -> (Model, State) {
        let mut left = self.wrong(&st) + 1e-9;
        // Tidying, which must leave time to compare what is left, and for another try.
        let until = Instant::now() + self.until.saturating_duration_since(Instant::now()) / 4;
        'all: for i in (0..m.ops.len()).rev() {
            for j in (0..m.ops[i].prims.len()).rev() {
                if Instant::now() > until || (i == 0 && m.ops[0].prims.len() == 1) {
                    break 'all;
                }
                let gone = m.ops[i].prims.remove(j);
                // Only where it was the last word can its going matter.
                let next: State = self.probes.iter().zip(&st).map(|(p, &s)| if s == m.ops[i].add && gone.inside(p.at) { m.inside(p.at) } else { s }).collect();
                let wrong = self.wrong(&next);
                let kept = |m: &Model| gone.skin(IN).iter().all(|&p| m.inside(p) == self.solid_at(p));
                if wrong <= left && kept(&m) && self.spare(&m, i, j, &gone) {
                    (left, st) = (wrong + 1e-9, next);
                } else {
                    m.ops[i].prims.insert(j, gone);
                }
            }
        }
        m.ops.retain(|o| !o.prims.is_empty());
        let mut ops: Vec<Op> = Vec::new();
        for o in m.ops {
            match ops.last_mut() {
                Some(l) if l.add == o.add => l.prims.extend(o.prims),
                _ => ops.push(o),
            }
        }
        (Model { ops }, st)
    }

    /// Whether the model is as right without `gone` (taken from `ops[i]` at `j`) as with it, in
    /// every layer of the box it filled.
    fn spare(&self, without: &Model, i: usize, j: usize, gone: &Prim) -> bool {
        let (lo, hi) = gone.bounds();
        let within = (std::array::from_fn(|k| lo[k].max(self.solid.lo[k] - 1.0) - 0.01), std::array::from_fn(|k| hi[k].min(self.solid.hi[k] + 1.0) + 0.01));
        let count = |m: &Model| {
            let c = self.layers.compare(m, Some(within), 40, self.until);
            c.complete.then_some(c.spots.len() + c.touches.len())
        };
        match count(without) {
            Some(0) => true,
            // Already wrong there: no worse will do.
            Some(n) => {
                let mut with = without.clone();
                with.ops[i].prims.insert(j, gone.clone());
                count(&with).is_some_and(|w| n <= w && n < 40)
            }
            None => false,
        }
    }

    /// Missed faces in touching groups, the ones with material to cut apart from the ones to add.
    /// Flats that lie in one plane, the floor of several pockets or of one a hole parts, go
    /// together where `level`.
    fn clusters(&self, missed: &[(usize, bool)], level: bool) -> Vec<(Vec<usize>, bool)> {
        let coplanar = |f: usize, g: usize| match (self.solid.faces[f].surf, self.solid.faces[g].surf) {
            (Surf::Plane { n, d }, Surf::Plane { n: m, d: e }) => level && parallel(n, m) && dot3(n, m) > 0.0 && (d - e).abs() < LEVEL_TOL,
            _ => false,
        };
        let mut left: Vec<(usize, bool)> = missed.to_vec();
        let mut out = Vec::new();
        while let Some((f, cut)) = left.pop() {
            let mut group = vec![f];
            let mut i = 0;
            while i < group.len() {
                let near = &self.solid.faces[group[i]].next_to;
                let mut found = Vec::new();
                left.retain(|&(g, c)| {
                    let joins = c == cut && (near.contains(&g) || coplanar(group[i], g));
                    if joins {
                        found.push(g);
                    }
                    !joins
                });
                group.extend(found);
                i += 1;
            }
            group.sort_unstable();
            out.push((group, cut));
        }
        let area = |g: &[usize]| g.iter().map(|&f| self.solid.faces[f].area).sum::<f64>();
        out.sort_by(|a, b| area(&b.0).total_cmp(&area(&a.0)));
        out
    }

    /// The feature that best explains `group`.
    fn feature(&self, m: &Model, st: &State, group: &[usize], cut: bool) -> Option<Op> {
        let fs = &self.solid.faces;
        let area: f64 = group.iter().map(|&f| fs[f].area).sum();
        let is = |p: V3| match (self.solid_at(p), cut) {
            (true, true) | (false, false) => Is::Out,
            (s, _) => {
                if m.inside(p) != s {
                    Is::In
                } else {
                    Is::Free
                }
            }
        };
        let mut best: Option<(f64, Op)> = None;
        let mut offer = |prims: Vec<Prim>| {
            if prims.is_empty() {
                return 0.0;
            }
            let cost: f64 = prims.iter().map(Prim::cost).sum();
            let op = Op { add: !cut, prims };
            let gain = self.gain(st, &op);
            if gain <= 0.02 * area.min(5.0) || best.as_ref().is_some_and(|b| gain / area < b.0) {
                return 0.0;
            }
            // How much of it lies where the solid says it must not, which no face may show.
            let skin: Vec<V3> = op.prims.iter().flat_map(|q| q.skin(IN)).collect();
            let spoilt = skin.iter().step_by((skin.len() / 1500).max(1)).filter(|&&p| is(p) == Is::Out).count() as f64 / (skin.len() as f64).clamp(1.0, 1500.0);
            if spoilt > 0.0 && self.strict.get() {
                return 0.0;
            }
            // And, once a try has left a sliver, whether it stops short: what it should take goes on
            // just past where it ends.
            let past: Vec<V3> = op.prims.iter().flat_map(|q| q.skin(-IN)).filter(|&p| !op.prims.iter().any(|q| q.inside(p))).collect();
            let short = self.probes.last().is_some_and(|p| p.told) && past.iter().step_by((past.len() / 1500).max(1)).any(|&p| is(p) == Is::In);
            let toll = if spoilt > 0.0 { 0.05 + 2.0 * spoilt } else { 0.0 } + if short { 0.04 } else { 0.0 };
            let gain = gain - toll * area;
            // One that lies askew to the part is a last resort, and one square to the axes it is
            // drawn in reads better than one that is not.
            let any = |odd: &dyn Fn(V3) -> bool| f64::from(op.prims.iter().any(|p| !matches!(p.shape, Shape::Beyond { .. }) && odd(p.frame.w)));
            let askew = any(&|w| !self.main.iter().any(|a| parallel(*a, w)));
            let slant = any(&|w| w.iter().all(|c| c.abs() < 0.999_999));
            let score = gain / area - 0.004 * cost - 0.1 * askew - 0.03 * slant;
            if gain > 0.02 * area.min(5.0) && best.as_ref().is_none_or(|b| score > b.0) {
                best = Some((score, op));
            }
            gain / area
        };
        if cut {
            for &f in group {
                if let Surf::Plane { n, d } = fs[f].surf
                    && fs.iter().flat_map(|g| g.tris.iter().flatten()).all(|&p| dot3(n, p) < d + 1e-4)
                {
                    offer(vec![Prim::new(frame([0., 0., 1.], [0.0; 3], None), Shape::Beyond { n, d })]);
                }
            }
        }
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in group.iter().flat_map(|&f| fs[f].tris.iter().flatten()) {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        let margins = [1.0, 0.6 * norm3(sub3(hi, lo)) + 0.1, 0.2, 0.4];
        let mut lines: Vec<(V3, V3, f64)> = Vec::new();
        let mut axes = Axes::default();
        let mut vote = |d: V3, w: f64| axes.vote(d, w);
        let mut flats: Vec<(V3, f64)> = Vec::new();
        for &f in group {
            let own = fs[f].area;
            match fs[f].surf {
                Surf::Plane { n, .. } => {
                    vote(n, 0.5 * own);
                    flats.push((n, own));
                }
                s => {
                    if let Some((o, a)) = s.axis() {
                        if !lines.iter().any(|(p, b, _)| parallel(*b, a) && norm3(along(*p, *b, o).1) < 1e-3) {
                            lines.push((o, a, own));
                        }
                        if matches!(s, Surf::Cylinder { .. }) {
                            vote(a, 2.0 * own);
                        }
                    }
                }
            }
        }
        // Two flats run along the line they would meet in; a lone one along those it meets.
        flats.sort_by(|a, b| b.1.total_cmp(&a.1));
        flats.dedup_by(|a, b| parallel(a.0, b.0));
        flats.truncate(6);
        let mut around: Vec<(V3, f64)> = flats.iter().map(|f| (f.0, f.1)).collect();
        for &g in group.iter().flat_map(|&f| &fs[f].next_to) {
            if let Surf::Plane { n, .. } = fs[g].surf
                && around.len() < 12
                && !around.iter().any(|a| parallel(a.0, n))
            {
                around.push((n, 0.2 * fs[g].area.min(area)));
            }
        }
        for (i, a) in flats.iter().enumerate() {
            for b in &around[(i + 1).min(around.len())..] {
                let x = cross3(a.0, b.0);
                if norm3(x) > 1e-3 {
                    vote(normalize3(x), a.1.min(b.1));
                }
            }
        }
        for a in &flats {
            // A narrow face runs along its own long side.
            for &f in group {
                if let Surf::Plane { n, .. } = fs[f].surf
                    && parallel(n, a.0)
                    && let Some(d) = long_side(&fs[f].tris)
                {
                    vote(d, a.1);
                }
            }
        }
        lines.sort_by(|a, b| b.2.total_cmp(&a.2));
        let axes = axes.ranked().0;
        for r in self.runs(group, cut, &around, &margins, &is) {
            offer(vec![r]);
        }
        // Its walls may include some the model has already: with those, when alone it does not close.
        let mut wide = group.to_vec();
        wide.extend(group.iter().flat_map(|&f| &fs[f].next_to));
        wide.sort_unstable();
        wide.dedup();
        let straight: Vec<Frame> = axes
            .iter()
            .take(6)
            .map(|&(a, _)| {
                let across = group.iter().filter_map(|&f| match fs[f].surf {
                    Surf::Plane { n, .. } if square(n, a) => Some((n, fs[f].area)),
                    _ => None,
                });
                let across = across.max_by(|x, y| x.1.total_cmp(&y.1)).map(|x| x.0);
                let o = group.iter().find_map(|&f| fs[f].surf.axis().filter(|x| parallel(x.1, a))).map_or(scale3(add3(lo, hi), 0.5), |x| x.0);
                frame(a, o, across)
            })
            .collect();
        let mut corners = lines.clone();
        for &f in group {
            if let Surf::Sphere { o, .. } = fs[f].surf {
                corners.extend(around.iter().take(3).map(|a| (o, a.0, fs[f].area)));
            }
        }
        for &(o, a, _) in corners.iter().take(6) {
            for m in margins {
                if let Some(p) = self.sector(group, o, a, m, cut, &is)
                    && offer(vec![p]) > 0.97
                {
                    break;
                }
            }
        }
        for fr in &straight {
            if let Some(p) = self.capped(group, fr, cut, &is) {
                offer(vec![p]);
            }
        }
        'fit: for faces in [group, &wide[..]] {
            let turned: Vec<_> = lines.iter().take(4).map(|&(o, a, _)| self.profiles(faces, o, a, true, cut)).collect();
            let stacked: Vec<_> = straight.iter().map(|fr| self.sections(faces, fr, true, cut)).collect();
            // Nothing against it first; then what is mostly right, for a later step to mend.
            let fills: &[f64] = if faces.len() == group.len() { &[0.995, 0.6] } else { &[0.995] };
            for &fill in fills {
                let mut top = 0.0f64;
                for walls in &turned {
                    for m in margins {
                        top = top.max(self.turned(walls, Some(m), fill, &is).map_or(0.0, |p| offer(vec![p])));
                        if top > 0.97 {
                            break 'fit;
                        }
                    }
                }
                for (fr, sections) in straight.iter().zip(&stacked).filter(|s| s.1.iter().any(|w| !w.2.is_empty())) {
                    for m in margins {
                        if self.late() {
                            break 'fit;
                        }
                        top = top.max(offer(self.reach(fr, self.slabs(sections, fr, Some(m), fill, &is), &is)));
                        if top > 0.97 {
                            break 'fit;
                        }
                    }
                }
                if top > 0.9 {
                    break 'fit;
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Part of a turn: the corner of a chamfer or round, between the straight runs either side.
    fn sector(&self, group: &[usize], o: V3, a: V3, margin: f64, cut: bool, is: &dyn Fn(V3) -> Is) -> Option<Prim> {
        let own: Vec<usize> = group.iter().copied().filter(|&f| self.turns(f, o, a) == 2).collect();
        let (fr, walls) = self.profiles(&own, o, a, true, cut);
        let tris = own.iter().flat_map(|&f| &self.solid.faces[f].tris).map(|t| t.map(|p| fr.local(p)));
        let reach = tris.clone().flatten().map(|q| q[0].hypot(q[1])).fold(0.0, f64::max) + 2.0 * margin;
        let round = tris.map(|t| t.iter().map(|q| [q[0], q[1]]).filter(|q| q[0].hypot(q[1]) > 1e-6).collect::<Vec<_>>()).filter(|t| t.len() > 1);
        let arcs = self.arcs([0.0; 2], reach, 1.0, round);
        let [arc] = arcs.as_slice() else { return None };
        let sweep = arc.arc?.sweep;
        if sweep > 5.5 {
            return None;
        }
        // Its corners stand clear of the turned part, whatever the sweep.
        let n = (sweep / 1.2).ceil() as usize;
        let out = 1.0 / (0.5 * sweep / n as f64).cos();
        let mut pts = vec![[0.0; 2]];
        pts.extend((0..=n).map(|i| arc.at(i as f64 / n as f64)).map(|p| [p[0] * out, p[1] * out]));
        let z = Region { loops: vec![walls.clone()] }.bounds();
        let region = Region { loops: vec![(0..pts.len()).map(|i| Seg::line(pts[i], pts[(i + 1) % pts.len()])).collect()] };
        let wedge = Prim::new(fr, Shape::Prism { region, z0: z.0[1] - 1.5 * margin, z1: z.1[1] + 1.5 * margin, rims: [Rim::Sharp; 2] });
        let within = |p: V3| if wedge.inside(p) { is(p) } else { Is::Free };
        let turned = self.turned(&(fr, walls), Some(margin), 0.99, &within)?;
        Some(Prim::new(fr, Shape::Common(vec![wedge, turned])))
    }

    /// An outline along `fr`'s z that ends on something other than a flat: a cone or ball about its
    /// direction, a slanted plane.
    fn capped(&self, group: &[usize], fr: &Frame, cut: bool, is: &dyn Fn(V3) -> Is) -> Option<Prim> {
        let fs = &self.solid.faces;
        let slanted = |n: V3| !parallel(n, fr.w) && !square(n, fr.w);
        let caps: Vec<usize> = group
            .iter()
            .copied()
            .filter(|&f| match fs[f].surf {
                Surf::Plane { n, .. } => slanted(n),
                Surf::Cone { a, .. } | Surf::Torus { a, .. } => parallel(a, fr.w),
                Surf::Sphere { .. } => true,
                _ => false,
            })
            .collect();
        if caps.is_empty() {
            return None;
        }
        let sections = self.sections(group, fr, true, cut);
        let span = |f: &[usize]| {
            let z = f.iter().flat_map(|&f| fs[f].tris.iter().flatten()).map(|&p| fr.local(p)[2]);
            (z.clone().fold(f64::INFINITY, f64::min), z.fold(f64::NEG_INFINITY, f64::max))
        };
        // The slab that has the most of the walls gives the outline.
        let (_, _, walls) =
            sections.iter().max_by(|a, b| a.2.iter().map(Seg::len).sum::<f64>().total_cmp(&b.2.iter().map(Seg::len).sum::<f64>()).then((a.1 - a.0).total_cmp(&(b.1 - b.0))))?;
        let slab = sections.iter().find(|s| std::ptr::eq(&s.2, walls))?;
        let region = self.slabs(std::slice::from_ref(slab), fr, Some(1.0), 0.6, is).pop()?.region;
        // Only what lies over the outline closes it.
        let over = |f: usize| {
            let t = &fs[f].tris;
            let in_it = t.iter().filter(|t| {
                let q = fr.local(scale3(add3(add3(t[0], t[1]), t[2]), 1.0 / 3.0));
                region.inside([q[0], q[1]])
            });
            2 * in_it.count() > t.len()
        };
        let caps: Vec<usize> = caps.into_iter().filter(|&f| over(f)).collect();
        if caps.is_empty() {
            return None;
        }
        let ((lo, hi), (clo, chi)) = (span(group), span(&caps));
        let pts = Self::asked(&region);
        // The caps close an end they reach; the other runs on as any feature does.
        let z0 = if clo < lo + 1e-6 { clo - 0.5 } else { Self::run_on(fr, &pts, lo, -1.0, is) };
        let z1 = if chi > hi - 1e-6 { chi + 0.5 } else { Self::run_on(fr, &pts, hi, 1.0, is) };
        let mut parts = vec![Prim::new(*fr, Shape::Prism { region, z0, z1, rims: [Rim::Sharp; 2] })];
        if parts[0].skin(IN).is_empty() {
            return None;
        }
        let whole = parts[0].clone();
        let side = if cut { 1.0 } else { -1.0 };
        for &f in &caps {
            let known = |parts: &[Prim]| {
                fs[f].tris.iter().flatten().take(6).all(|&p| {
                    parts[1..].iter().any(|q| match &q.shape {
                        Shape::Beyond { n, d } => (dot3(*n, p) - d).abs() < 1e-3,
                        Shape::Turned { region } => {
                            let l = q.frame.local(p);
                            region.edge_dist([l[0].hypot(l[1]), l[2]]) < 1e-3
                        }
                        _ => false,
                    })
                })
            };
            if known(&parts) {
                continue;
            }
            parts.push(match fs[f].surf {
                Surf::Plane { n, d } => Prim::new(*fr, Shape::Beyond { n: scale3(n, side), d: d * side }),
                s => {
                    let o = if let Surf::Sphere { o, .. } = s { o } else { s.axis()?.0 };
                    let same: Vec<usize> = caps.iter().copied().filter(|&g| self.turns(g, o, fr.w) == 2).collect();
                    let within = |p: V3| if whole.inside(p) { is(p) } else { Is::Free };
                    let reach = whole.hi.iter().zip(&whole.lo).map(|(a, b)| a - b).fold(0.0, f64::max) + 1.0;
                    self.turned(&self.profiles(&same, o, fr.w, true, cut), Some(reach), 0.99, &within)?
                }
            });
        }
        Some(Prim::new(*fr, Shape::Common(parts)))
    }

    /// Chamfers and rounds that follow an outline, or a part of one, at one height: the outline
    /// they were broken from, read off the edge they share with its walls.
    fn runs(&self, group: &[usize], cut: bool, around: &[(V3, f64)], margins: &[f64], is: &dyn Fn(V3) -> Is) -> Vec<Prim> {
        let fs = &self.solid.faces;
        let mut axes: Vec<V3> = Vec::new();
        let turning = group.iter().filter_map(|&f| if matches!(fs[f].surf, Surf::Cone { .. } | Surf::Torus { .. }) { fs[f].surf.axis().map(|a| a.1) } else { None });
        for a in turning.chain(around.iter().map(|a| a.0)) {
            if !axes.iter().any(|b| parallel(a, *b)) {
                axes.push(a);
            }
        }
        axes.truncate(4);
        let mut out = Vec::new();
        for w in axes {
            let fr = frame(w, scale3(add3(self.solid.lo, self.solid.hi), 0.5), None);
            let w = fr.w;
            let mut edges: Vec<(usize, bool, f64, Rim, Vec<Seg>)> = Vec::new();
            for (f, face) in fs.iter().enumerate() {
                let pts: Vec<V3> = face.tris.iter().flatten().map(|&p| fr.local(p)).collect();
                let z = pts.iter().fold([f64::INFINITY, f64::NEG_INFINITY], |s, p| [s[0].min(p[2]), s[1].max(p[2])]);
                // Out of what keeps its edge: the solid for a cut, the air for a fillet to add.
                let side = if cut { 1.0 } else { -1.0 };
                let mid = pts.first().copied().unwrap_or_default();
                let Some((_, n)) = face.surf.foot(fr.world(mid)) else { continue };
                let n = scale3(n, face.convex * side);
                let slant = slope(n, w);
                let bulging = face.convex * side > 0.0;
                let (rim, top) = match face.surf {
                    Surf::Plane { .. } if slant.is_some() => (Rim::Bevel(z[1] - z[0], (z[1] - z[0]) * slant.unwrap_or(1.0)), dot3(n, w) > 0.0),
                    Surf::Cone { a, .. } if slant.is_some() && parallel(a, w) => (Rim::Bevel(z[1] - z[0], (z[1] - z[0]) * slant.unwrap_or(1.0)), dot3(n, w) > 0.0),
                    Surf::Cylinder { o, a, r } if square(a, w) && bulging => (Rim::Round(r), 0.5 * (z[0] + z[1]) > fr.local(o)[2]),
                    Surf::Torus { o, a, r, .. } if parallel(a, w) && bulging => (Rim::Round(r), 0.5 * (z[0] + z[1]) > fr.local(o)[2]),
                    // A corner as tight as the round itself.
                    Surf::Sphere { o, r } if bulging => (Rim::Round(r), 0.5 * (z[0] + z[1]) > fr.local(o)[2]),
                    _ => continue,
                };
                let level = if top { z[1] } else { z[0] };
                let foot = if top { z[0] } else { z[1] };
                let low: Vec<P> = pts.iter().filter(|p| (p[2] - foot).abs() < 1e-3).map(|p| [p[0], p[1]]).collect();
                let segs = match face.surf {
                    Surf::Plane { .. } | Surf::Cylinder { .. } => {
                        let m = match face.surf {
                            Surf::Cylinder { a, .. } => {
                                let h = cross3(a, w);
                                if dot3(h, sub3(fr.world(mid), face.surf.axis().map_or([0.0; 3], |x| x.0))) * side * face.convex < 0.0 { scale3(h, -1.0) } else { h }
                            }
                            _ => n,
                        };
                        let m = crate::math::v2::unit([dot3(m, fr.u), dot3(m, fr.v)]);
                        let dir = [-m[1], m[0]];
                        let t = low.iter().map(|q| q[0] * dir[0] + q[1] * dir[1]).fold([f64::INFINITY, f64::NEG_INFINITY], |s, v| [s[0].min(v), s[1].max(v)]);
                        let Some(q) = low.first() else { continue };
                        let off = q[0] * m[0] + q[1] * m[1];
                        let at = |t: f64| [m[0] * off + dir[0] * t, m[1] * off + dir[1] * t];
                        if t[1] - t[0] < 1e-3 {
                            continue;
                        }
                        vec![Seg::line(at(t[0]), at(t[1]))]
                    }
                    _ => {
                        let o = if let Surf::Sphere { o, .. } = face.surf { o } else { face.surf.axis().map_or([0.0; 3], |x| x.0) };
                        let (o, Some(q)) = (fr.local(o), low.first()) else { continue };
                        let c = [o[0], o[1]];
                        let outward = dot3(n, sub3(fr.world(mid), fr.world([c[0], c[1], mid[2]])));
                        let tris = face.tris.iter().map(|t| t.map(|p| fr.local(p)).iter().filter(|p| (p[2] - foot).abs() < 1e-3).map(|p| [p[0], p[1]]).collect::<Vec<_>>());
                        self.arcs(c, super::geom2::dist(c, *q), outward, tris.filter(|t| t.len() > 1))
                    }
                };
                if !segs.is_empty() {
                    edges.push((f, top, level, rim, segs));
                }
            }
            // Runs of faces that touch and break the same edge alike, each with one of ours in it.
            while let Some(at) = edges.iter().position(|e| group.contains(&e.0)) {
                let (f, top, level, rim, mut segs) = edges.swap_remove(at);
                let mut run = vec![f];
                let mut i = 0;
                while i < run.len() {
                    let near = &fs[run[i]].next_to;
                    edges.retain(|e| {
                        let joins = near.contains(&e.0) && e.1 == top && (e.2 - level).abs() < 1e-3 && same_rim(e.3, rim);
                        if joins {
                            run.push(e.0);
                            segs.extend(e.4.iter().copied());
                        }
                        !joins
                    });
                    i += 1;
                }
                let (c, wide) = rim.size();
                if c.min(wide) < 1e-3 {
                    continue;
                }
                let made = margins.iter().find_map(|&m| {
                    let (lo, hi) = Region { loops: vec![segs.clone()] }.bounds();
                    let grow = |e: f64| ([lo[0] - e, lo[1] - e], [hi[0] + e, hi[1] + e]);
                    let (a, b) = grow(m + 2.0 * wide + 0.5);
                    let corner = [a, [b[0], a[1]], b, [a[0], b[1]]];
                    let mut all = segs.clone();
                    all.extend((0..4).map(|i| Seg::line(corner[i], corner[(i + 1) % 4])));
                    all.extend(close_ends(&all.clone(), 4.0 * self.size, &|_, d| d));
                    let arr = Arrangement::new(&all);
                    let on = |cell: usize, side: bool| arr.around(cell).any(|(s, left, _)| s < segs.len() && left == side);
                    let keep: Vec<bool> = (0..arr.cells.len()).map(|c| on(c, true)).collect();
                    if (0..arr.cells.len()).any(|c| keep[c] && on(c, false)) {
                        return None;
                    }
                    let keep = arr.union(&keep);
                    // Out past the run on each side, but not where the solid goes on: there the run
                    // stops flush.
                    let block = |e: [f64; 4], up: f64| {
                        let (z0, z1) = if top { (level - c, level + up) } else { (level - up, level + c) };
                        let (a, b) = ([lo[0] - e[0], lo[1] - e[1]], [hi[0] + e[2], hi[1] + e[3]]);
                        Prim::new(fr, Shape::Rim { keep: keep.clone(), level, top, rim, lo: [a[0], a[1], z0], hi: [b[0], b[1], z1] })
                    };
                    let sides: [f64; 4] = std::array::from_fn(|k| {
                        let mut p = block([m; 4], 0.0);
                        if k < 2 {
                            p.hi[k] = lo[k]
                        } else {
                            p.lo[k - 2] = hi[k - 2]
                        }
                        if self.box_free(&p, is) { m } else { 0.0 }
                    });
                    let up = [1.0, 0.1, 0.0].into_iter().find(|&up| {
                        let mut p = block(sides, up);
                        if top {
                            p.lo[2] = level
                        } else {
                            p.hi[2] = level
                        }
                        up == 0.0 || self.box_free(&p, is)
                    })?;
                    let p = block(sides, up);
                    let skin = p.skin(IN);
                    (!skin.is_empty() && skin.iter().filter(|&&q| is(q) == Is::Out).count() * 200 <= skin.len() && self.box_free(&p, is)).then_some(p)
                });
                out.extend(made);
            }
        }
        out
    }

    /// Whether nothing stands against `p` anywhere in its box.
    fn box_free(&self, p: &Prim, is: &dyn Fn(V3) -> Is) -> bool {
        const N: usize = 14;
        // From a hair in from each side to the other, where what stands against it would touch.
        let at = |i: usize, k: usize, n: usize| p.lo[k] + 0.01 + (p.hi[k] - p.lo[k] - 0.02) * i as f64 / (n - 1) as f64;
        (0..N * N * 5).map(|i| p.frame.world([at(i % N, 0, N), at(i / N % N, 1, N), at(i / (N * N), 2, 5)])).all(|q| !p.inside(q) || is(q) != Is::Out)
    }

    /// Edges broken all the way round the end of an outline: the prism takes the chamfer or round
    /// itself rather than a cutter for every side.
    fn rims(&self, m: &Model, st: &State, missed: &[(usize, bool)]) -> Option<(Model, State)> {
        let before = self.wrong(st);
        for (i, op) in m.ops.iter().enumerate() {
            for (j, p) in op.prims.iter().enumerate() {
                let Shape::Prism { z0, z1, rims, .. } = &p.shape else { continue };
                // A cut runs on past its open end: only a floor of the solid's has an edge to break.
                for end in 0..2 {
                    if rims[end] != Rim::Sharp {
                        continue;
                    }
                    let h = |q: V3| if end == 0 { p.frame.local(q)[2] - z0 } else { z1 - p.frame.local(q)[2] };
                    let mut tried: Vec<Rim> = Vec::new();
                    for &(f, cut) in missed {
                        let face = &self.solid.faces[f];
                        let span = face.tris.iter().flatten().map(|&q| h(q)).fold([f64::INFINITY, f64::NEG_INFINITY], |s, v| [s[0].min(v), s[1].max(v)]);
                        if cut != op.add || span[0].abs() > 1e-3 {
                            continue;
                        }
                        let up = p.frame.w;
                        let rim = match face.surf {
                            Surf::Plane { n, .. } if let Some(k) = slope(n, up) => Rim::Bevel(span[1], span[1] * k),
                            Surf::Cone { a, k, .. } if parallel(a, up) => Rim::Bevel(span[1], span[1] * k.abs()),
                            Surf::Cylinder { a, r, .. } if square(a, up) => Rim::Round(r),
                            Surf::Torus { a, r, .. } if parallel(a, up) => Rim::Round(r),
                            _ => continue,
                        };
                        if self.late() {
                            return None;
                        }
                        if tried.len() > 3 || tried.iter().any(|t| same_rim(*t, rim)) {
                            continue;
                        }
                        tried.push(rim);
                        let mut next = m.clone();
                        if let Shape::Prism { rims, .. } = &mut next.ops[i].prims[j].shape {
                            rims[end] = rim;
                        }
                        let s = self.state(&next);
                        // Worth it only when it mends the whole run, not one side of many.
                        let (fixed, broken) = self.probes.iter().zip(st.iter().zip(&s)).fold((0.0, 0.0), |(a, b), (p, (old, new))| match (*old == p.solid, *new == p.solid) {
                            (false, true) => (a + p.area, b),
                            (true, false) => (a, b + p.area),
                            _ => (a, b),
                        });
                        if fixed > 20.0 * broken && self.wrong(&s) < before {
                            return Some((next, s));
                        }
                    }
                }
            }
        }
        None
    }
}

fn same_rim(a: Rim, b: Rim) -> bool {
    match (a, b) {
        (Rim::Bevel(h, e), Rim::Bevel(i, f)) => (h - i).abs() < 1e-4 && (e - f).abs() < 1e-4,
        (Rim::Round(x), Rim::Round(y)) => (x - y).abs() < 1e-4,
        _ => a == b,
    }
}

/// How far a face of normal `n` leans in for each mm along `w`, if it is neither flat nor a wall.
fn slope(n: V3, w: V3) -> Option<f64> {
    let c = dot3(n, w).abs();
    (c > 0.05 && c < 0.999).then(|| c / (1.0 - c * c).sqrt())
}

/// The direction of a flat face's longest boundary run, by its longest triangle side.
fn long_side(tris: &[[V3; 3]]) -> Option<V3> {
    let sides = tris.iter().flat_map(|t| (0..3).map(move |i| sub3(t[(i + 1) % 3], t[i])));
    let d = sides.max_by(|a, b| norm3(*a).total_cmp(&norm3(*b)))?;
    (norm3(d) > 1e-6).then(|| normalize3(d))
}

/// Whether `a` holds all of `b` (their edges may run together).
fn contains(a: &Region, b: &Region) -> bool {
    let near = |p: P| a.edge_dist(p) < 1e-3;
    b.segs().all(|s| [0.0, 0.25, 0.5, 0.75].iter().map(|&t| s.at(t)).all(|p| near(p) || a.inside(p)))
        && a.segs().all(|s| [0.0, 0.5].iter().map(|&t| s.at(t)).all(|p| b.edge_dist(p) < 1e-3 || !b.inside(p)))
        && b.samples(3).iter().all(|&p| a.inside(p) || near(p))
}

/// Whether `r` lies wholly in what `a` leaves empty.
fn void(a: &Region, r: &Region) -> bool {
    let clear = |p: P| !a.inside(p) || a.edge_dist(p) < 1e-3;
    r.segs().all(|s| [0.0, 0.25, 0.5, 0.75].iter().map(|&t| s.at(t)).all(clear))
        && a.segs().all(|s| [0.0, 0.5].iter().map(|&t| s.at(t)).all(|p| !r.inside(p) || r.edge_dist(p) < 1e-3))
        && r.samples(3).iter().all(|&p| clear(p))
}
