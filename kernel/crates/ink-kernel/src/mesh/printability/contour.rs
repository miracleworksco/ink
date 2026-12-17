use super::footprint::crossing;
use super::solid::{Solid, key};

pub(super) fn wind(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> i32 {
    match crossing(a, b, p[1]) {
        Some(x) if x > p[0] => {
            if b[1] > a[1] {
                1
            } else {
                -1
            }
        }
        _ => 0,
    }
}

pub(super) fn to_segment2(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> f64 {
    let (d, e) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let l = d[0] * d[0] + d[1] * d[1];
    let t = if l > 0.0 { ((d[0] * e[0] + d[1] * e[1]) / l).clamp(0.0, 1.0) } else { 0.0 };
    (e[0] - t * d[0]).powi(2) + (e[1] - t * d[1]).powi(2)
}

pub(super) fn between_segments2(a: [f64; 2], b: [f64; 2], p: [f64; 2], q: [f64; 2]) -> f64 {
    let side = |o: [f64; 2], u: [f64; 2], v: [f64; 2]| (u[0] - o[0]) * (v[1] - o[1]) - (u[1] - o[1]) * (v[0] - o[0]);
    let apart = |x: f64, y: f64| (x > 0.0 && y < 0.0) || (x < 0.0 && y > 0.0);
    let boxes = (0..2).all(|k| a[k].max(b[k]) >= p[k].min(q[k]) && p[k].max(q[k]) >= a[k].min(b[k]));
    if boxes && apart(side(a, b, p), side(a, b, q)) && apart(side(p, q, a), side(p, q, b)) {
        return 0.0;
    }
    to_segment2(a, b, p).min(to_segment2(a, b, q)).min(to_segment2(p, q, a)).min(to_segment2(p, q, b))
}

pub(super) struct Contour {
    pub(super) pts: Vec<[f64; 2]>,
    pub(super) area: f64,
    pub(super) centroid: [f64; 2],
    pub(super) lo: [f64; 2],
    pub(super) hi: [f64; 2],
}

impl Contour {
    pub(super) fn new(pts: Vec<[f64; 2]>) -> Contour {
        let o = pts[0];
        let (mut a, mut c) = (0.0, [0.0; 2]);
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for (i, p) in pts.iter().enumerate() {
            let q = pts[(i + 1) % pts.len()];
            let (u, v) = ([p[0] - o[0], p[1] - o[1]], [q[0] - o[0], q[1] - o[1]]);
            let w = u[0] * v[1] - v[0] * u[1];
            a += w;
            c = [c[0] + (u[0] + v[0]) * w, c[1] + (u[1] + v[1]) * w];
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        let centroid = if a != 0.0 { [o[0] + c[0] / (3.0 * a), o[1] + c[1] / (3.0 * a)] } else { [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0] };
        Contour { pts, area: a / 2.0, centroid, lo, hi }
    }
    pub(super) fn edges(&self) -> impl Iterator<Item = ([f64; 2], [f64; 2])> + '_ {
        self.pts.iter().enumerate().map(|(i, &p)| (p, self.pts[(i + 1) % self.pts.len()]))
    }
    pub(super) fn winding(&self, p: [f64; 2]) -> i32 {
        self.edges().map(|(a, b)| wind(a, b, p)).sum()
    }
    pub(super) fn boxed_in(&self, o: &Contour) -> bool {
        o.lo[0] <= self.lo[0] && o.lo[1] <= self.lo[1] && self.hi[0] <= o.hi[0] && self.hi[1] <= o.hi[1]
    }
    pub(super) fn inside(&self, o: &Contour) -> bool {
        self.boxed_in(o) && o.winding(self.pts[0]) != 0
    }
}

pub(super) fn slice(s: &Solid, ts: &[u32], z: f64) -> Vec<Contour> {
    let cut = |a: u32, b: u32| {
        let (p, q) = (s.p(a.min(b)), s.p(a.max(b)));
        let t = (z - p[2]) / (q[2] - p[2]);
        [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])]
    };
    let mut segs = vec![];
    for &t in ts {
        let v = s.tris[t as usize];
        let up = v.map(|i| s.p(i)[2] >= z);
        let n = up.iter().filter(|&&u| u).count();
        if n == 0 || n == 3 {
            continue;
        }
        let i = (0..3).find(|&i| up[i] == (n == 1)).unwrap();
        let (a, b, c) = (v[i], v[(i + 1) % 3], v[(i + 2) % 3]);
        let ((e0, p0), e1) = if n == 1 { ((key(a, b), cut(a, b)), key(c, a)) } else { ((key(c, a), cut(c, a)), key(a, b)) };
        segs.push((e0, e1, p0));
    }
    let mut order: Vec<usize> = (0..segs.len()).collect();
    order.sort_unstable_by_key(|&i| segs[i].0);
    let mut used = vec![false; segs.len()];
    let mut out = vec![];
    for first in 0..segs.len() {
        if used[first] {
            continue;
        }
        let (mut pts, mut cur) = (vec![], first);
        let closed = loop {
            used[cur] = true;
            pts.push(segs[cur].2);
            let want = segs[cur].1;
            if want == segs[first].0 {
                break true;
            }
            let at = order.partition_point(|&i| segs[i].0 < want);
            match order[at..].iter().take_while(|&&i| segs[i].0 == want).find(|&&i| !used[i]) {
                Some(&i) => cur = i,
                None => break false,
            }
        };
        if closed && pts.len() >= 3 {
            out.push(Contour::new(pts));
        }
    }
    out
}
