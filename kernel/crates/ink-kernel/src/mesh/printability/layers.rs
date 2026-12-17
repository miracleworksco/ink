use super::contour::{Contour, between_segments2, slice, to_segment2, wind};
use super::solid::Solid;
use super::{FloatingIsland, FloatingRing, MAX_CELLS, PrintCheckOpts};
use rayon::prelude::*;

/// A hole is a floating ring when more of its rim than this is over air.
const RING_FREE: f64 = 0.75;
/// Bridges are parallel within this sine of the angle between them.
const PARALLEL: f64 = 0.1;
const MAX_LAYERS: f64 = 100_000.0;
const MAX_BANDS: f64 = 1024.0;

struct Floor<'a> {
    cs: &'a [Contour],
    edges: Vec<([f64; 2], [f64; 2])>,
    y0: f64,
    dy: f64,
    bands: f64,
    filed: Vec<(u32, u32)>,
    grow: f64,
}

impl<'a> Floor<'a> {
    fn new(cs: &'a [Contour], grow: f64) -> Floor<'a> {
        let edges: Vec<_> = cs.iter().flat_map(|c| c.edges()).collect();
        let (ya, yb) = cs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), c| (a.min(c.lo[1]), b.max(c.hi[1])));
        let mut f = Floor { cs, edges, y0: 0.0, dy: 1.0, bands: 1.0, filed: vec![], grow };
        if ya > yb {
            return f;
        }
        let span = yb - ya + 2.0 * grow;
        f.bands = (span / grow).ceil().clamp(1.0, MAX_BANDS);
        (f.y0, f.dy) = (ya - grow, span / f.bands);
        for (e, (p, q)) in f.edges.iter().enumerate() {
            for b in f.band(p[1].min(q[1]) - grow)..=f.band(p[1].max(q[1]) + grow) {
                f.filed.push((b, e as u32));
            }
        }
        f.filed.sort_unstable();
        f
    }
    fn band(&self, y: f64) -> u32 {
        ((y - self.y0) / self.dy).floor().clamp(0.0, self.bands - 1.0) as u32
    }
    fn near(&self, a: f64, b: f64) -> impl Iterator<Item = ([f64; 2], [f64; 2])> + '_ {
        let (lo, hi) = (self.band(a), self.band(b));
        let from = self.filed.partition_point(|f| f.0 < lo);
        self.filed[from..].iter().take_while(move |f| f.0 <= hi).map(|f| self.edges[f.1 as usize])
    }
    fn inside(&self, p: [f64; 2]) -> bool {
        self.near(p[1], p[1]).map(|(a, b)| wind(a, b, p)).sum::<i32>() != 0
    }
    fn holds(&self, p: [f64; 2]) -> bool {
        self.inside(p) || self.near(p[1], p[1]).any(|(a, b)| to_segment2(a, b, p) <= self.grow * self.grow)
    }
    fn supports(&self, c: &Contour, holes: &[&Contour]) -> bool {
        let outline = || std::iter::once(c).chain(holes.iter().copied());
        let g2 = self.grow * self.grow;
        self.inside(c.pts[0])
            || outline().flat_map(|c| c.edges()).any(|(p, q)| {
                let (x0, x1) = (p[0].min(q[0]) - self.grow, p[0].max(q[0]) + self.grow);
                self.near(p[1].min(q[1]), p[1].max(q[1])).any(|(a, b)| a[0].max(b[0]) >= x0 && a[0].min(b[0]) <= x1 && between_segments2(a, b, p, q) <= g2)
            })
            || self.cs.iter().any(|b| b.area > 0.0 && b.boxed_in(c) && outline().map(|c| c.winding(b.pts[0])).sum::<i32>() != 0)
    }
}

pub(super) struct Rim {
    pub(super) pts: Vec<[f64; 2]>,
    pub(super) along: Vec<f64>,
    pub(super) len: f64,
}

pub(super) fn samples(c: &Contour, step: f64) -> Rim {
    let len: f64 = c.edges().map(|(p, q)| (q[0] - p[0]).hypot(q[1] - p[1])).sum();
    let n = ((len / step).ceil() as usize).clamp(c.pts.len().min(8192), 8192);
    let (mut out, mut along, mut e, mut walked) = (Vec::with_capacity(n), Vec::with_capacity(n), c.edges(), 0.0);
    let (mut p, mut q) = e.next().unwrap();
    for i in 0..n {
        let want = len * i as f64 / n as f64;
        let at = loop {
            let l = (q[0] - p[0]).hypot(q[1] - p[1]);
            if want <= walked + l {
                break if l > 0.0 { (want - walked) / l } else { 0.0 };
            }
            match e.next() {
                Some(next) => {
                    walked += l;
                    (p, q) = next;
                }
                None => break 1.0,
            }
        };
        out.push([p[0] + at * (q[0] - p[0]), p[1] + at * (q[1] - p[1])]);
        along.push(want);
    }
    Rim { pts: out, along, len }
}

pub(super) fn bridged(rim: &Rim, free: &[bool], o: &PrintCheckOpts) -> bool {
    let (pts, n) = (&rim.pts, rim.pts.len());
    let Some(s) = free.iter().position(|f| !f) else { return false };
    let at = |i: usize| pts[(s + i) % n];
    let dist = |p: [f64; 2], q: [f64; 2]| (q[0] - p[0]).hypot(q[1] - p[1]);
    let tol = 0.5 * o.nozzle_w.max(o.layer_h);
    let (mut dir, mut i) = (None::<[f64; 2]>, 0);
    while i < n {
        if !free[(s + i) % n] {
            i += 1;
            continue;
        }
        let start = i;
        while i < n && free[(s + i) % n] {
            i += 1;
        }
        let (a, b) = ((s + start - 1) % n, (s + i) % n);
        let walked = rim.along[b] - rim.along[a] + if b <= a { rim.len } else { 0.0 };
        if walked <= o.nozzle_w {
            continue;
        }
        let (p0, p1) = (at(start - 1), at(i));
        let l = dist(p0, p1);
        if l <= 0.0 {
            return false;
        }
        let u = [(p1[0] - p0[0]) / l, (p1[1] - p0[1]) / l];
        let off = |p: [f64; 2]| (u[0] * (p[1] - p0[1]) - u[1] * (p[0] - p0[0])).abs();
        if walked > l + tol || (start..i).any(|k| off(at(k)) > tol) || dir.is_some_and(|d| (d[0] * u[1] - d[1] * u[0]).abs() > PARALLEL) {
            return false;
        }
        dir.get_or_insert(u);
    }
    dir.is_some()
}

type Found = (Vec<FloatingIsland>, Vec<FloatingRing>);

pub(super) fn layers(s: &Solid, z_min: f64, z_max: f64, o: &PrintCheckOpts) -> Result<Found, String> {
    let h = o.layer_h;
    let n = ((z_max - z_min) / h).ceil().max(1.0);
    if n > MAX_LAYERS {
        return Err(format!("{:.3e} mm tall is {n:.3e} layers, past the {MAX_LAYERS} sliced; islands and rings not read", z_max - z_min));
    }
    let count = n as usize;
    let z = |k: usize| z_min + (k as f64 + 0.5) * h;
    let reach = |t: &[u32; 3]| {
        let (zlo, zhi) = s.z_range(t);
        let k0 = ((zlo - z_min) / h - 0.5).floor().clamp(0.0, n) as usize;
        let k1 = (((zhi - z_min) / h - 0.5).ceil().max(0.0) as usize).min(count - 1);
        k0..k1 + 1
    };
    let cells: usize = s.tris.iter().map(|t| reach(t).len()).sum();
    if cells > MAX_CELLS {
        return Err(format!("{cells} triangle layers, past the {MAX_CELLS} sliced; islands and rings not read"));
    }
    let mut buckets = vec![vec![]; count];
    for (i, t) in s.tris.iter().enumerate() {
        reach(t).for_each(|k| buckets[k].push(i as u32));
    }
    let outlines: Vec<Vec<Contour>> = buckets.par_iter().enumerate().map(|(k, ts)| slice(s, ts, z(k))).collect();
    let grow = 0.5 * o.nozzle_w;
    let step = 0.25 * o.nozzle_w.max(h);
    let found: Vec<Found> = (1..count)
        .into_par_iter()
        .map(|k| {
            let below = Floor::new(&outlines[k - 1], grow);
            let bottom = z_min + k as f64 * h;
            let cs = &outlines[k];
            let mut holes: Vec<Vec<&Contour>> = cs.iter().map(|_| vec![]).collect();
            let mut owner = vec![None; cs.len()];
            for (i, c) in cs.iter().enumerate().filter(|(_, c)| c.area < 0.0) {
                owner[i] = (0..cs.len()).filter(|&j| cs[j].area > 0.0 && c.inside(&cs[j])).min_by(|&a, &b| cs[a].area.total_cmp(&cs[b].area));
                if let Some(j) = owner[i] {
                    holes[j].push(c);
                }
            }
            let floats: Vec<bool> = cs.iter().enumerate().map(|(i, c)| c.area > 0.0 && !below.supports(c, &holes[i])).collect();
            let islands = (0..cs.len()).filter(|&i| floats[i]).map(|i| {
                let parts = std::iter::once(&cs[i]).chain(holes[i].iter().copied());
                let area: f64 = parts.clone().map(|c| c.area).sum();
                let m = parts.fold([0.0; 2], |m, c| [m[0] + c.area * c.centroid[0], m[1] + c.area * c.centroid[1]]);
                FloatingIsland { z: bottom, area, centroid: if area > 0.0 { m.map(|x| x / area) } else { cs[i].centroid } }
            });
            let mut rings = vec![];
            for (c, _) in cs.iter().zip(&owner).filter(|(c, w)| c.area < 0.0 && !w.is_some_and(|j| floats[j])) {
                let rim = samples(c, step);
                let free: Vec<bool> = rim.pts.iter().map(|&p| !below.holds(p)).collect();
                let frac = free.iter().filter(|&&f| f).count() as f64 / rim.pts.len() as f64;
                if frac > RING_FREE && !bridged(&rim, &free, o) {
                    rings.push(FloatingRing { z: bottom, center: c.centroid, diameter: (-4.0 * c.area / std::f64::consts::PI).sqrt(), unsupported_pct: 100.0 * frac });
                }
            }
            (islands.collect(), rings)
        })
        .collect();
    let (mut islands, mut rings, mut last): (Vec<FloatingIsland>, Vec<FloatingRing>, Vec<[f64; 2]>) = (vec![], vec![], vec![]);
    for (i, r) in found {
        islands.extend(i);
        let fresh: Vec<FloatingRing> = r.iter().filter(|r| !last.iter().any(|c| (c[0] - r.center[0]).hypot(c[1] - r.center[1]) <= o.nozzle_w)).cloned().collect();
        last = r.iter().map(|r| r.center).collect();
        rings.extend(fresh);
    }
    islands.truncate(10);
    rings.truncate(10);
    Ok((islands, rings))
}
