//! Local cut locus of the reconstructed boundary. Sweep the inward normals of
//! each finite site (including the fan of a reflex vertex). A site pair owns
//! one bisector interval, even though either site could generate it.
use super::{PrimGeom, SliceField2D, Which};
use crate::contour::hypot2;
use std::collections::HashMap;

type P = [f64; 2];
fn at(p: P, d: P, t: f64) -> P {
    [p[0] + d[0] * t, p[1] + d[1] * t]
}
fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Contact {
    pub p: P,
    pub r: f64,
    /// The boundary point the disk was grown from, and the one that stopped it.
    pub foot: P,
    pub opposite: P,
    pub cos: f64,
    site: usize,
}

impl PrimGeom {
    fn normal(self, t: f64) -> (P, P) {
        match self {
            Self::Line { a, b } => {
                let d = sub(b, a);
                let l = hypot2(a, b);
                (at(a, d, t), [-d[1] / l, d[0] / l])
            }
            Self::Arc {
                center,
                radius,
                a0,
                sweep,
                ccw,
                ..
            } => {
                let sign = if ccw { 1. } else { -1. };
                let (s, c) = (a0 + sign * t * sweep).sin_cos();
                (at(center, [c, s], radius), [-sign * c, -sign * s])
            }
        }
    }

    // Solve dist(q + r*n, site) = r. Line interiors have a linear
    // bisector. For a finite endpoint the squared terms cancel too.
    // A clipped arc or change of nearest feature always has a bracket:
    // the expanding tangent disks are nested, so d(r)-r never increases.
    fn contact(self, q: P, n: P, hi: f64, foot: P) -> f64 {
        let valid =
            |r: f64| r > 0. && r <= hi && (self.closest_sq(at(q, n, r)).0.sqrt() - r).abs() < 1e-9;
        if let Self::Line { a, .. } = self {
            let m = self.normal(0.).1;
            let r = dot(sub(q, a), m) / (1. - dot(m, n));
            if valid(r) {
                return r;
            }
        }
        let v = sub(foot, q);
        let r = dot(v, v) / (2. * dot(v, n));
        if valid(r) {
            return r;
        }
        let (mut lo, mut hi) = (0., hi);
        while hi - lo > 1e-8 {
            let m = (hi + lo) * 0.5;
            if self.closest_sq(at(q, n, m)).0 >= m * m {
                lo = m
            } else {
                hi = m
            }
        }
        lo
    }

    fn endpoint(self, p: P) -> bool {
        let (a, b) = match self {
            Self::Line { a, b } => (a, b),
            Self::Arc { start, end, .. } => (start, end),
        };
        hypot2(p, a) < 1e-7 || hypot2(p, b) < 1e-7
    }
}

impl SliceField2D {
    // Two different loops never form a convex corner. Keep following
    // their bisector as the holes diverge, until the feet cease to oppose.
    pub(crate) fn central_contact(&self, q: P, c: Contact, cos: f64) -> bool {
        if c.cos >= cos {
            return true;
        }
        if c.cos < -1e-6 {
            return false;
        }
        self.prims[c.site].prim.endpoint(c.opposite)
            || self
                .bvh
                .nearest(&self.prims, q, Which::Any, &|_| true, 1e-10)
                .is_some_and(|(_, _, id)| self.prims[id].loop_id != self.prims[c.site].loop_id)
    }

    /// Shrink the tangent disk against whichever site currently blocks it.
    /// Accept only after an independent nearest-site query certifies the
    /// open disk empty to 0.1 nm. No search outside the wall band.
    pub(crate) fn contact(&self, q: P, n: P, cap: f64) -> Option<Contact> {
        let mut r = cap;
        let mut found = None;
        loop {
            let p = at(q, n, r);
            let Some((_, f, i)) =
                self.bvh
                    .nearest(&self.prims, p, Which::Any, &|_| true, (r - 1e-7).powi(2))
            else {
                return found;
            };
            let geom = self.prims[i].prim;
            let next = geom.contact(q, n, r, f);
            if next < 1e-5 || next >= r - 1e-9 {
                return None;
            }
            r = next;
            let p = at(q, n, r);
            let (_, opposite) = geom.closest_sq(p);
            let cos = dot(sub(opposite, p), n) / r;
            found = Some(Contact {
                p,
                r,
                foot: q,
                opposite,
                site: i,
                cos,
            });
        }
    }
}

#[derive(Default)]
pub(crate) struct MedialGraph {
    pub nodes: Vec<Contact>,
    pub edges: Vec<[usize; 2]>,
    pub incident: Vec<Vec<usize>>,
}

impl MedialGraph {
    pub fn build(field: &SliceField2D, cap: f64, step: f64, central_cos: f64) -> Self {
        let mut graph = Self::default();
        // Only coincident ends of bisector intervals are welded. The hash
        // accelerates identity lookup, never defines the geometry or pitch.
        let mut ends: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        let mut node = |c: Contact| {
            let eps = 0.001;
            let (x, y) = ((c.p[0] / eps).floor() as i64, (c.p[1] / eps).floor() as i64);
            for i in x - 1..=x + 1 {
                for j in y - 1..=y + 1 {
                    if let Some(list) = ends.get(&(i, j)) {
                        for &k in list {
                            if hypot2(graph.nodes[k].p, c.p) < eps {
                                return k;
                            }
                        }
                    }
                }
            }
            let k = graph.nodes.len();
            graph.nodes.push(c);
            ends.entry((x, y)).or_default().push(k);
            graph.incident.push(Vec::new());
            k
        };
        let mut segment = |a: Contact, b: Contact| {
            let (i, j) = (node(a), node(b));
            if i != j {
                graph.edges.push([i, j]);
            }
        };
        let mut sweep = |id: usize, fan: bool, len: f64, ray: &dyn Fn(f64) -> (P, P)| {
            if len < 1e-7 {
                return;
            }
            let sample = |t: f64| {
                let (q, n) = ray(t);
                let c = field.contact(q, n, cap)?;
                let endpoint = field.prims[c.site].prim.endpoint(c.opposite);
                // Interior sites own site/vertex branches. A reflex fan
                // owns only vertex/vertex branches, once in boundary order.
                if fan && !endpoint || fan == endpoint && id >= c.site {
                    return None;
                }
                if !field.central_contact(q, c, central_cos) {
                    return None;
                }
                if !field.is_inside(c.p) {
                    return None;
                }
                Some(c)
            };
            let count = (len / step).ceil() as usize;
            let mut stack = Vec::new();
            let mut prev = sample(1e-8);
            for k in 1..=count {
                let end = (k as f64 / count as f64).min(1. - 1e-8);
                let cur = sample(end);
                let start = ((k - 1) as f64 / count as f64).max(1e-8);
                stack.push((start, prev, end, cur));
                while let Some((u, a, v, b)) = stack.pop() {
                    if a.is_none() && b.is_none() {
                        continue;
                    }
                    // Resolve site switches (including trivalent junctions)
                    // along the generator, never link by nearest neighbour.
                    if (v - u) * len > 1e-5
                        && (a.map(|c| c.site) != b.map(|c| c.site)
                            || a.zip(b).is_some_and(|(x, y)| hypot2(x.p, y.p) > 1.5 * step))
                    {
                        let m = (u + v) * 0.5;
                        let c = sample(m);
                        stack.push((m, c, v, b));
                        stack.push((u, a, m, c));
                    } else if let (Some(a), Some(b)) = (a, b)
                        && hypot2(a.p, b.p) <= 1.5 * step
                    {
                        segment(a, b);
                    }
                }
                prev = cur;
            }
        };
        let mut first = 0;
        for (id, site) in field.prims.iter().enumerate() {
            let g = site.prim;
            let len = match g {
                PrimGeom::Line { a, b } => hypot2(a, b),
                PrimGeom::Arc { radius, sweep, .. } => (radius + cap) * sweep,
            };
            sweep(id, false, len, &|t| g.normal(t));
            let next = if field
                .prims
                .get(id + 1)
                .is_some_and(|s| s.loop_id == site.loop_id)
            {
                id + 1
            } else {
                let start = first;
                first = id + 1;
                start
            };
            let (q, a) = g.normal(1.);
            let b = field.prims[next].prim.normal(0.).1;
            let turn = (a[0] * b[1] - a[1] * b[0]).atan2(dot(a, b));
            if turn < -1e-5 {
                let angle = a[1].atan2(a[0]);
                sweep(id, true, -turn * cap, &|t| {
                    let (s, c) = (angle + turn * t).sin_cos();
                    (q, [c, s])
                });
            }
        }
        for (k, &[a, b]) in graph.edges.iter().enumerate() {
            graph.incident[a].push(k);
            graph.incident[b].push(k);
        }
        graph
    }
}
