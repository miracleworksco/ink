//! Planar regions bounded by lines and arcs: the arrangement of a set of curves, its cells, and
//! the outline of any selection of them.

use std::collections::HashMap;
use std::f64::consts::TAU;

pub use crate::math::v2::P;
use crate::math::v2::{add, cross, dot, left, mul, norm, sub, unit};

/// Points nearer than this are one vertex, mm.
pub const VERTEX_TOL: f64 = 5e-4;

#[derive(Clone, Copy, Debug)]
pub struct Arc2 {
    pub c: P,
    pub r: f64,
    /// Signed angle from start to end, positive counter-clockwise, at most a full turn.
    pub sweep: f64,
}

/// A directed line or arc from `a` to `b`.
#[derive(Clone, Copy, Debug)]
pub struct Seg {
    pub a: P,
    pub b: P,
    pub arc: Option<Arc2>,
}

pub fn dist(a: P, b: P) -> f64 {
    norm(sub(a, b))
}

impl Seg {
    pub fn line(a: P, b: P) -> Self {
        Self { a, b, arc: None }
    }

    /// The arc of centre `c` and radius `r` from angle `a0` through `sweep`.
    pub fn arc(c: P, r: f64, a0: f64, sweep: f64) -> Self {
        let at = |t: f64| [c[0] + r * t.cos(), c[1] + r * t.sin()];
        Self { a: at(a0), b: at(a0 + sweep), arc: Some(Arc2 { c, r, sweep }) }
    }

    pub fn len(&self) -> f64 {
        self.arc.map_or_else(|| dist(self.a, self.b), |k| k.r * k.sweep.abs())
    }

    fn a0(&self, k: &Arc2) -> f64 {
        (self.a[1] - k.c[1]).atan2(self.a[0] - k.c[0])
    }

    pub fn at(&self, t: f64) -> P {
        match &self.arc {
            None => add(self.a, mul(sub(self.b, self.a), t)),
            Some(_) if t == 0.0 => self.a,
            Some(_) if t == 1.0 => self.b,
            Some(k) => {
                let th = self.a0(k) + t * k.sweep;
                [k.c[0] + k.r * th.cos(), k.c[1] + k.r * th.sin()]
            }
        }
    }

    /// Unit direction of travel at `t`.
    pub fn dir(&self, t: f64) -> P {
        match &self.arc {
            None => unit(sub(self.b, self.a)),
            Some(k) => {
                let th = self.a0(k) + t * k.sweep;
                mul([-th.sin(), th.cos()], k.sweep.signum())
            }
        }
    }

    pub fn rev(&self) -> Self {
        Self { a: self.b, b: self.a, arc: self.arc.map(|k| Arc2 { sweep: -k.sweep, ..k }) }
    }

    /// DXF bulge, tan(sweep / 4).
    pub fn bulge(&self) -> f64 {
        self.arc.map_or(0.0, |k| (k.sweep / 4.0).tan())
    }

    /// The parameter of the point of this curve nearest `p`, and its distance.
    pub fn nearest(&self, p: P) -> (f64, f64) {
        let t = match &self.arc {
            None => {
                let d = sub(self.b, self.a);
                (dot(sub(p, self.a), d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0)
            }
            Some(k) => {
                let rel = ((p[1] - k.c[1]).atan2(p[0] - k.c[0]) - self.a0(k)) * k.sweep.signum();
                let rel = rel.rem_euclid(TAU);
                let s = k.sweep.abs();
                if rel <= s {
                    rel / s
                } else if rel - s < TAU - rel {
                    1.0
                } else {
                    0.0
                }
            }
        };
        (t, dist(p, self.at(t)))
    }

    /// Distance from `p` to the line or circle this lies on, carried past its end at `t`.
    fn beside(&self, p: P, t: f64) -> f64 {
        self.arc.map_or_else(|| cross(self.dir(t), sub(p, self.at(t))).abs(), |k| (dist(p, k.c) - k.r).abs())
    }

    pub fn part(&self, t0: f64, t1: f64) -> Self {
        Self { a: self.at(t0), b: self.at(t1), arc: self.arc.map(|k| Arc2 { sweep: k.sweep * (t1 - t0), ..k }) }
    }

    /// How far along `p + t d` the line or circle this lies on is met.
    pub fn met(&self, p: P, d: P) -> impl Iterator<Item = f64> {
        let l = norm(d);
        let far = Seg::line(p, add(p, d));
        let hits = if l < 1e-12 { Vec::new() } else { far.carrier_hits(self) };
        hits.into_iter().map(move |q| dot(sub(q, p), d) / (l * l))
    }

    /// Points where the unbounded carriers of the two cross.
    fn carrier_hits(&self, o: &Seg) -> Vec<P> {
        match (&self.arc, &o.arc) {
            (None, None) => {
                let (d, e) = (sub(self.b, self.a), sub(o.b, o.a));
                let k = cross(d, e);
                if k.abs() <= 1e-9 * norm(d) * norm(e) { Vec::new() } else { vec![add(self.a, mul(d, cross(sub(o.a, self.a), e) / k))] }
            }
            (None, Some(k)) => line_circle(self.a, unit(sub(self.b, self.a)), k.c, k.r),
            (Some(k), None) => line_circle(o.a, unit(sub(o.b, o.a)), k.c, k.r),
            (Some(k), Some(l)) => {
                let d = sub(l.c, k.c);
                let n = norm(d);
                if n < 1e-9 || n > k.r + l.r + VERTEX_TOL || n < (k.r - l.r).abs() - VERTEX_TOL {
                    return Vec::new();
                }
                let x = (n * n + k.r * k.r - l.r * l.r) / (2.0 * n);
                let h = (k.r * k.r - x * x).max(0.0).sqrt();
                let u = unit(d);
                let m = add(k.c, mul(u, x));
                if h < 1e-6 { vec![m] } else { vec![add(m, mul(left(u), h)), sub(m, mul(left(u), h))] }
            }
        }
    }
}

fn line_circle(p: P, u: P, c: P, r: f64) -> Vec<P> {
    let foot = add(p, mul(u, dot(sub(c, p), u)));
    let off = dist(foot, c);
    if off > r + VERTEX_TOL {
        return Vec::new();
    }
    let h = (r * r - off * off).max(0.0).sqrt();
    if h < 1e-6 { vec![foot] } else { vec![add(foot, mul(u, h)), sub(foot, mul(u, h))] }
}

/// A region: closed loops, material on the left of each (outer loops counter-clockwise).
#[derive(Clone, Debug, Default)]
pub struct Region {
    pub loops: Vec<Vec<Seg>>,
}

fn loop_area(l: &[Seg]) -> f64 {
    l.iter().map(|s| 0.5 * cross(s.a, s.b) + s.arc.map_or(0.0, |k| 0.5 * k.r * k.r * (k.sweep - k.sweep.sin()))).sum()
}

/// Whether `p` is inside the closed loop: how often a ray to its right leaves it.
fn in_loop(l: &[Seg], p: P) -> bool {
    let mut odd = false;
    for s in l {
        let Some(k) = s.arc else {
            odd ^= ray_hits(s.a, s.b, p);
            continue;
        };
        // In pieces that only rise or only fall, each wholly on one side of the centre: the ray
        // meets one where its ends are above and below, at the circle's own x.
        let quarter = TAU / 4.0;
        let (a0, up) = (s.a0(&k), k.sweep.signum());
        let first = if up > 0.0 { ((a0 - quarter) / (2.0 * quarter)).floor() + 1.0 } else { ((a0 - quarter) / (2.0 * quarter)).ceil() - 1.0 };
        let turns = (0..3).map(|i| first + up * i as f64).map(|n| (n * 2.0 * quarter + quarter - a0) * up).take_while(|t| *t < k.sweep.abs());
        let mut from = (0.0, s.a[1]);
        for t in turns.chain([k.sweep.abs()]) {
            // The ends keep their own heights, which the pieces beside them share.
            let y = if t == k.sweep.abs() { s.b[1] } else { k.c[1] + k.r * (a0 + up * t).sin().signum() };
            if (from.1 > p[1]) != (y > p[1]) {
                let side = (a0 + up * 0.5 * (from.0 + t)).cos().signum();
                let h = p[1] - k.c[1];
                odd ^= p[0] < k.c[0] + side * (k.r * k.r - h * h).max(0.0).sqrt();
            }
            from = (t, y);
        }
    }
    odd
}

fn ray_hits(a: P, b: P, p: P) -> bool {
    (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
}

impl Region {
    pub fn inside(&self, p: P) -> bool {
        self.loops.iter().fold(false, |odd, l| odd ^ in_loop(l, p))
    }

    pub fn segs(&self) -> impl Iterator<Item = &Seg> {
        self.loops.iter().flatten()
    }

    pub fn edge_dist(&self, p: P) -> f64 {
        self.segs().map(|s| s.nearest(p).1).fold(f64::INFINITY, f64::min)
    }

    /// How far `p` is in from the outline as parallel edges are drawn: at a sharp inside corner,
    /// where they meet in a mitre rather than round it, the farther of its two edges.
    pub fn inset(&self, p: P) -> f64 {
        let mut best = (f64::INFINITY, f64::INFINITY);
        for l in &self.loops {
            for (i, s) in l.iter().enumerate() {
                let (t, d) = s.nearest(p);
                let n = &l[(i + 1) % l.len()];
                let mitred = if t == 1.0 && n.nearest(p).0 == 0.0 { s.beside(p, 1.0).max(n.beside(p, 0.0)) } else { d };
                if d < best.0 {
                    best = (d, mitred);
                }
            }
        }
        best.1
    }

    /// Whether some inside corner of the outline is sharp.
    pub fn has_sharp_inside_corner(&self) -> bool {
        self.loops.iter().any(|l| l.len() > 1 && (0..l.len()).any(|i| cross(l[i].dir(1.0), l[(i + 1) % l.len()].dir(0.0)) < -1e-3))
    }

    /// Distance from `p` to the region, 0 inside it.
    pub fn near(&self, p: P) -> f64 {
        if self.inside(p) { 0.0 } else { self.edge_dist(p) }
    }

    pub fn area(&self) -> f64 {
        self.loops.iter().map(|l| loop_area(l)).sum()
    }

    /// The outer loops, holes filled, one region each.
    pub fn outlines(&self) -> Vec<Region> {
        self.loops.iter().filter(|l| loop_area(l) > 0.0).map(|l| Region { loops: vec![l.clone()] }).collect()
    }

    /// The holes, each a region of its own.
    pub fn holes(&self) -> Vec<Region> {
        self.loops.iter().filter(|l| loop_area(l) < 0.0).map(|l| Region { loops: vec![l.iter().rev().map(Seg::rev).collect()] }).collect()
    }

    pub fn bounds(&self) -> (P, P) {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for s in self.segs() {
            let mut add = |p: P| {
                for k in 0..2 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            };
            add(s.a);
            add(s.b);
            if let Some(k) = s.arc {
                for q in [[k.r, 0.0], [0.0, k.r], [-k.r, 0.0], [0.0, -k.r]] {
                    let q = crate::math::v2::add(k.c, q);
                    if s.nearest(q).1 < 1e-7 {
                        add(q);
                    }
                }
            }
        }
        (lo, hi)
    }

    /// Points well inside, spread over the region: the middles of what rows across it meet.
    pub fn samples(&self, rows: usize) -> Vec<P> {
        let (lo, hi) = self.bounds();
        let mut ys: Vec<f64> = self.segs().flat_map(|s| [s.a[1], s.b[1]]).chain([lo[1], hi[1]]).collect();
        ys.sort_by(f64::total_cmp);
        ys.dedup_by(|a, b| (*a - *b).abs() < 4e-3);
        let per = (rows / ys.len().max(1)).max(1);
        // Between every two vertex heights when they are few, else rows spread over them all.
        let mut at: Vec<f64> = ys.windows(2).flat_map(|w| (0..per).map(move |i| w[0] + (w[1] - w[0]) * (i as f64 + 0.5) / per as f64)).collect();
        let step = (at.len() / (2 * rows).max(1)).max(1);
        at = at.into_iter().step_by(step).collect();
        let mut out = Vec::new();
        for y in at {
            let row = Seg::line([lo[0] - 1.0, y], [hi[0] + 1.0, y]);
            let mut xs: Vec<f64> = self.segs().flat_map(|s| row.carrier_hits(s).into_iter().filter(|p| s.nearest(*p).1 < 1e-7).map(|p| p[0]).collect::<Vec<_>>()).collect();
            xs.sort_by(f64::total_cmp);
            for w in xs.windows(2) {
                for f in [0.5, 0.12, 0.88] {
                    let p = [w[0] + f * (w[1] - w[0]), y];
                    if w[1] - w[0] > 4e-3 && self.inside(p) {
                        out.push(p);
                    }
                }
            }
        }
        out
    }

    /// Points just inside every edge, `n` or so to each.
    pub fn along(&self, n: usize, inset: f64) -> Vec<P> {
        let on = |s: &Seg| (0..n).map(|i| (i as f64 + 0.5) / n as f64).map(|t| (s.at(t), s.dir(t))).map(|(p, d)| [p[0] - inset * d[1], p[1] + inset * d[0]]).collect::<Vec<_>>();
        self.segs().flat_map(on).filter(|&p| self.inside(p)).collect()
    }

    /// Joins consecutive pieces of one line or circle.
    fn tidy(mut self) -> Self {
        for l in &mut self.loops {
            let mut i = 0;
            while l.len() > 1 && i < l.len() {
                let j = (i + 1) % l.len();
                let (s, n) = (l[i], l[j]);
                let joined = match (&s.arc, &n.arc) {
                    (None, None) => {
                        let whole = Seg::line(s.a, n.b);
                        (l.len() > 2 && whole.nearest(s.b).1 < 2e-5 && dot(s.dir(0.5), n.dir(0.5)) > 0.0).then_some(whole)
                    }
                    (Some(k), Some(m)) if dist(k.c, m.c) < 1e-4 && (k.r - m.r).abs() < 1e-4 && k.sweep * m.sweep > 0.0 => {
                        Some(Seg { a: s.a, b: n.b, arc: Some(Arc2 { sweep: (k.sweep + m.sweep).clamp(-TAU, TAU), ..*k }) })
                    }
                    _ => None,
                };
                match joined {
                    Some(w) => {
                        l[i] = w;
                        l.remove(j);
                        if j < i {
                            i -= 1;
                        }
                    }
                    None => i += 1,
                }
            }
        }
        self
    }

    /// The circle this region is, if it is one.
    pub fn circle(&self) -> Option<(P, f64)> {
        match self.loops.as_slice() {
            [l] => match l.as_slice() {
                [Seg { arc: Some(k), .. }] if k.sweep > TAU - 1e-6 => Some((k.c, k.r)),
                _ => None,
            },
            _ => None,
        }
    }
}

/// One cell of an arrangement, with the edges around it.
pub struct Cell {
    pub region: Region,
    halves: Vec<usize>,
}

/// The planar subdivision a set of curves makes.
pub struct Arrangement {
    edges: Vec<Seg>,
    /// The input curve each edge is a piece of.
    pub source: Vec<usize>,
    ends: Vec<[usize; 2]>,
    /// The cell on the left of each half-edge (edge `e` forward is `2e`, backward `2e + 1`).
    left: Vec<Option<usize>>,
    pub cells: Vec<Cell>,
}

struct Verts {
    pts: Vec<P>,
    grid: HashMap<(i64, i64), Vec<usize>>,
}

impl Verts {
    fn id(&mut self, p: P) -> usize {
        let key = |v: f64| (v / (4.0 * VERTEX_TOL)).floor() as i64;
        let (i, j) = (key(p[0]), key(p[1]));
        for di in -1..=1 {
            for dj in -1..=1 {
                if let Some(&v) = self.grid.get(&(i + di, j + dj)).and_then(|l| l.iter().find(|&&v| dist(self.pts[v], p) < VERTEX_TOL)) {
                    return v;
                }
            }
        }
        self.pts.push(p);
        self.grid.entry((i, j)).or_default().push(self.pts.len() - 1);
        self.pts.len() - 1
    }
}

/// Lines that carry each loose end of `segs` on, the way `aim(end, tangent)` says, to the first
/// other curve it meets within `reach`; an end that meets nothing stays loose.
pub fn close_ends(segs: &[Seg], reach: f64, aim: &dyn Fn(P, P) -> P) -> Vec<Seg> {
    let loose = |p: P, me: usize| segs.iter().enumerate().all(|(i, s)| i == me || s.nearest(p).1 > VERTEX_TOL);
    let mut rays: Vec<Seg> = Vec::new();
    for (i, s) in segs.iter().enumerate() {
        if s.arc.is_some_and(|k| k.sweep.abs() > TAU - 1e-6) {
            continue;
        }
        for (p, d) in [(s.a, mul(s.dir(0.0), -1.0)), (s.b, s.dir(1.0))] {
            if loose(p, i) {
                rays.push(Seg::line(p, add(p, mul(aim(p, d), reach))));
            }
        }
    }
    let hits = |r: &Seg, others: &[Seg]| {
        others
            .iter()
            .flat_map(|o| r.carrier_hits(o).into_iter().filter(|&p| o.nearest(p).1 < VERTEX_TOL && r.nearest(p).1 < VERTEX_TOL).collect::<Vec<_>>())
            .map(|p| dist(r.a, p))
            .filter(|&d| d > VERTEX_TOL)
            .fold(f64::INFINITY, f64::min)
    };
    let mut out = Vec::new();
    for (i, r) in rays.iter().enumerate() {
        let rest: Vec<Seg> = rays.iter().enumerate().filter(|&(j, _)| j != i).map(|(_, s)| *s).collect();
        let d = hits(r, segs).min(hits(r, &rest));
        if d.is_finite() {
            out.push(Seg::line(r.a, r.at(d / reach)));
        }
    }
    out
}

impl Arrangement {
    pub fn new(segs: &[Seg]) -> Self {
        // Cut every curve where another meets it.
        let boxes: Vec<(P, P)> = segs.iter().map(|s| Region { loops: vec![vec![*s]] }.bounds()).collect();
        let mut verts = Verts { pts: Vec::new(), grid: HashMap::new() };
        let mut edges: Vec<Seg> = Vec::new();
        let mut source = Vec::new();
        let mut ends: Vec<[usize; 2]> = Vec::new();
        let mut seen: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
        for s in segs {
            verts.id(s.a);
            verts.id(s.b);
        }
        for (i, s) in segs.iter().enumerate() {
            let full = s.arc.is_some_and(|k| k.sweep.abs() > TAU - 1e-6);
            let mut cuts = vec![0.0, 1.0];
            if s.arc.is_some_and(|k| k.sweep.abs() > 3.0) {
                cuts.extend([1.0 / 3.0, 2.0 / 3.0]);
            }
            for (j, o) in segs.iter().enumerate() {
                let far = (0..2).any(|k| boxes[i].0[k] > boxes[j].1[k] + VERTEX_TOL || boxes[j].0[k] > boxes[i].1[k] + VERTEX_TOL);
                if i == j || far {
                    continue;
                }
                let on = s.carrier_hits(o).into_iter().filter(|&p| o.nearest(p).1 < VERTEX_TOL).chain([o.a, o.b]);
                for p in on {
                    let (t, d) = s.nearest(p);
                    if d < VERTEX_TOL {
                        cuts.push(t);
                    }
                }
            }
            cuts.sort_by(f64::total_cmp);
            let gap = 0.5 * VERTEX_TOL / s.len().max(1e-9);
            cuts.dedup_by(|a, b| *a - *b < gap);
            if let Some(last) = cuts.last_mut() {
                *last = 1.0;
            }
            for w in cuts.windows(2) {
                let q = s.part(w[0], w[1]);
                let e = [verts.id(q.a), verts.id(q.b)];
                if e[0] == e[1] && !(full && w[1] - w[0] > 0.9) {
                    continue;
                }
                let known = seen.entry((e[0].min(e[1]), e[0].max(e[1]))).or_default();
                if known.iter().any(|&k: &usize| edges[k].nearest(q.at(0.5)).1 < VERTEX_TOL) {
                    continue;
                }
                known.push(edges.len());
                edges.push(Seg { a: verts.pts[e[0]], b: verts.pts[e[1]], arc: q.arc });
                source.push(i);
                ends.push(e);
            }
        }
        // Drop what bounds nothing: edges with a loose end, until none is left.
        loop {
            let mut deg = vec![0usize; verts.pts.len()];
            ends.iter().flatten().for_each(|&v| deg[v] += 1);
            let keep: Vec<bool> = ends.iter().map(|e| deg[e[0]] > 1 && deg[e[1]] > 1).collect();
            if keep.iter().all(|&k| k) {
                break;
            }
            let mut it = keep.iter();
            edges.retain(|_| *it.next().unwrap_or(&true));
            let mut it = keep.iter();
            source.retain(|_| *it.next().unwrap_or(&true));
            let mut it = keep.iter();
            ends.retain(|_| *it.next().unwrap_or(&true));
        }
        // Around each vertex, the half-edges leaving it by angle, read a little way out so that
        // curves tangent there still sort by which side they bend to.
        let n = edges.len();
        let half = |h: usize| if h.is_multiple_of(2) { edges[h / 2] } else { edges[h / 2].rev() };
        let from = |h: usize| ends[h / 2][h % 2];
        let mut out: Vec<Vec<usize>> = vec![Vec::new(); verts.pts.len()];
        (0..2 * n).for_each(|h| out[from(h)].push(h));
        let mut slot = vec![0usize; 2 * n];
        for l in &mut out {
            let rho = l.iter().map(|&h| edges[h / 2].len()).fold(f64::INFINITY, f64::min) * 0.25;
            let ang = |h: usize| {
                let s = half(h);
                let d = sub(s.at((rho / s.len()).min(0.5)), s.a);
                d[1].atan2(d[0])
            };
            l.sort_by(|&a, &b| ang(a).total_cmp(&ang(b)));
            l.iter().enumerate().for_each(|(i, &h)| slot[h] = i);
        }
        // Walk each cell's boundary with the cell on the left.
        let next = |h: usize| {
            let twin = h ^ 1;
            let around = &out[from(twin)];
            around[(slot[twin] + around.len() - 1) % around.len()]
        };
        let mut done = vec![false; 2 * n];
        let mut outer: Vec<(f64, Vec<usize>)> = Vec::new();
        let mut inner: Vec<Vec<usize>> = Vec::new();
        for h0 in 0..2 * n {
            if done[h0] {
                continue;
            }
            let mut walk = Vec::new();
            let mut h = h0;
            while !done[h] {
                done[h] = true;
                walk.push(h);
                h = next(h);
            }
            let l: Vec<Seg> = walk.iter().map(|&h| half(h)).collect();
            let a = loop_area(&l);
            if a > 1e-7 { outer.push((a, walk)) } else { inner.push(walk) }
        }
        outer.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cells: Vec<Cell> = outer.into_iter().map(|(_, walk)| Cell { region: Region { loops: vec![walk.iter().map(|&h| half(h)).collect()] }, halves: walk }).collect();
        for walk in inner {
            let probe = half(walk[0]).at(0.5);
            let own: Vec<usize> = walk.iter().map(|h| h ^ 1).collect();
            if let Some(c) = cells.iter_mut().find(|c| !c.halves.iter().any(|h| own.contains(h)) && in_loop(&c.region.loops[0], probe)) {
                c.region.loops.push(walk.iter().map(|&h| half(h)).collect());
                c.halves.extend(walk);
            }
        }
        let mut left = vec![None; 2 * n];
        for (i, c) in cells.iter().enumerate() {
            c.halves.iter().for_each(|&h| left[h] = Some(i));
        }
        Self { edges, source, ends, left, cells }
    }

    /// For each edge around cell `c`: its input curve, whether the cell is on that curve's left,
    /// and the cell across it.
    pub fn around(&self, c: usize) -> impl Iterator<Item = (usize, bool, Option<usize>)> + '_ {
        self.cells[c].halves.iter().map(|&h| (self.source[h / 2], h % 2 == 0, self.left[h ^ 1]))
    }

    /// The outline of the union of the cells `keep` picks.
    pub fn union(&self, keep: &[bool]) -> Region {
        let kept = |h: usize| self.left[h].is_some_and(|c| keep[c]);
        let mut from: HashMap<usize, Vec<usize>> = HashMap::new();
        for h in (0..2 * self.edges.len()).filter(|&h| kept(h) && !kept(h ^ 1)) {
            from.entry(self.ends[h / 2][h % 2]).or_default().push(h);
        }
        let half = |h: usize| if h.is_multiple_of(2) { self.edges[h / 2] } else { self.edges[h / 2].rev() };
        let mut loops = Vec::new();
        let mut starts: Vec<usize> = from.keys().copied().collect();
        starts.sort_unstable();
        for v0 in starts {
            while let Some(h0) = from.get_mut(&v0).and_then(Vec::pop) {
                let mut l = vec![half(h0)];
                let mut v = self.ends[h0 / 2][1 - h0 % 2];
                while v != v0 {
                    let Some(list) = from.get_mut(&v).filter(|l| !l.is_empty()) else { break };
                    // Where loops touch, turn hardest left: each stays a simple loop of its own.
                    let d = l[l.len() - 1].dir(1.0);
                    let turn = |h: usize| {
                        let e = half(h).dir(0.0);
                        cross(d, e).atan2(dot(d, e))
                    };
                    let k = (0..list.len()).max_by(|&a, &b| turn(list[a]).total_cmp(&turn(list[b]))).unwrap_or(0);
                    let h = list.swap_remove(k);
                    l.push(half(h));
                    v = self.ends[h / 2][1 - h % 2];
                }
                if v == v0 {
                    loops.push(l);
                }
            }
        }
        Region { loops }.tidy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Seg> {
        let p = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        (0..4).map(|i| Seg::line(p[i], p[(i + 1) % 4])).collect()
    }

    #[test]
    fn a_plate_with_a_hole_and_a_tangent_slot_splits_into_its_cells() {
        let mut segs = rect(0., 0., 20., 10.);
        segs.push(Seg::arc([5., 5.], 2., 0.3, TAU));
        // A stadium: two lines tangent to two half circles.
        segs.extend([Seg::line([12., 3.], [16., 3.]), Seg::arc([16., 5.], 2., -TAU / 4., TAU / 2.), Seg::line([16., 7.], [12., 7.]), Seg::arc([12., 5.], 2., TAU / 4., TAU / 2.)]);
        let a = Arrangement::new(&segs);
        assert_eq!(a.cells.len(), 3);
        let keep: Vec<bool> = a.cells.iter().map(|c| c.region.inside([1., 1.])).collect();
        let plate = a.union(&keep);
        assert_eq!((plate.outlines().len(), plate.holes().len()), (1, 2));
        let pi = TAU / 2.;
        assert!((plate.area() - (200. - 4. * pi - (16. + 4. * pi))).abs() < 1e-9, "{}", plate.area());
        let holes = plate.holes();
        assert!(holes.iter().any(|h| h.circle().is_some_and(|(c, r)| dist(c, [5., 5.]) < 1e-9 && (r - 2.).abs() < 1e-12)));
        assert!(holes.iter().any(|h| h.loops[0].len() == 4 && h.inside([10.1, 5.]) && !h.inside([9.9, 5.])));
        assert!(plate.samples(8).iter().all(|&p| plate.inside(p)));
    }

    #[test]
    fn a_point_on_an_arcs_chord_is_inside_the_fillet_it_is_in() {
        // A square with rounded corners, asked at the middle of each round's chord, just either
        // side of its arc, and level with its ends.
        let r = 0.25;
        let q = TAU / 4.0;
        let mut l = Vec::new();
        for (i, c) in [[0.75, 0.75], [-0.75, 0.75], [-0.75, -0.75], [0.75, -0.75]].into_iter().enumerate() {
            let s = Seg::arc(c, r, i as f64 * q, q);
            l.extend([s, Seg::line(s.b, s.b)]);
        }
        (0..8).filter(|i| i % 2 == 1).for_each(|i| l[i].b = l[(i + 1) % 8].a);
        let square = Region { loops: vec![l.clone()] };
        for s in l.iter().filter(|s| s.arc.is_some()) {
            let k = s.arc.unwrap();
            let chord = mul(add(s.a, s.b), 0.5);
            let out = mul(sub(chord, k.c), 1.0 / dist(chord, k.c));
            assert!(square.inside(chord) && square.inside(add(k.c, mul(out, r - 1e-6))) && !square.inside(add(k.c, mul(out, r + 1e-6))), "{chord:?}");
            for end in [s.a, s.b] {
                assert!(square.inside(mul(end, 0.999)) && !square.inside(mul(end, 1.001)), "{end:?}");
            }
        }
        for sweep in [TAU, -TAU, 5.0, -5.0, 3.5] {
            let arc = Seg::arc([1., 2.], 3., 1.1, sweep);
            let whole = Region { loops: vec![vec![arc, Seg::line(arc.b, arc.a)]] };
            for i in 0..400 {
                let p = [1.0 + 3.4 * (i as f64 * 0.7548).fract() * 2.0 - 3.4, 2.0 + 3.4 * (i as f64 * 0.5698).fract() * 2.0 - 3.4];
                // Its polygon of many short chords is the plain way to say the same.
                let pts: Vec<P> = (0..4000).map(|i| arc.at(i as f64 / 4000.0)).collect();
                let poly = Region { loops: vec![(0..4000).map(|i| Seg::line(pts[i], pts[(i + 1) % 4000])).collect()] };
                assert!(whole.edge_dist(p) < 1e-3 || whole.inside(p) == poly.inside(p), "{sweep} {p:?}");
            }
        }
    }

    #[test]
    fn loose_ends_run_on_to_the_corner_they_would_make() {
        let segs = [Seg::line([0., 0.], [8., 0.]), Seg::line([10., 2.], [10., 10.]), Seg::line([10., 10.], [0., 10.]), Seg::line([0., 10.], [0., 0.])];
        let mut all = segs.to_vec();
        all.extend(close_ends(&segs, 50., &|_, d| d));
        let a = Arrangement::new(&all);
        assert_eq!(a.cells.len(), 1);
        let r = a.union(&[true]);
        assert_eq!(r.loops[0].len(), 4);
        assert!((r.area() - 100.).abs() < 1e-9);
    }
}
