use super::face::Pen;
use super::region;
use crate::v2::{P, add, cross, dot, mul, norm, sub};

#[derive(Default)]
pub(super) struct Outline {
    pub(super) contours: Vec<Vec<Vec<P>>>,
    at: P,
}

impl Pen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.contours.push(Vec::new());
        self.at = [x as f64, y as f64];
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.seg(&[[x as f64, y as f64]]);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        self.seg(&[[x1 as f64, y1 as f64], [x as f64, y as f64]]);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        self.seg(&[[x1 as f64, y1 as f64], [x2 as f64, y2 as f64], [x as f64, y as f64]]);
    }
    fn close(&mut self) {
        let start = self.contours.last().and_then(|c| c.first()).map(|s| s[0]);
        if let Some(s) = start
            && s != self.at
        {
            self.seg(&[s]);
        }
    }
}

impl Outline {
    fn seg(&mut self, pts: &[P]) {
        let mut c = vec![self.at];
        c.extend_from_slice(pts);
        self.at = *pts.last().expect("a point");
        if let Some(k) = self.contours.last_mut() {
            k.push(c);
        }
    }
}

pub(super) struct Glyph {
    pub(super) loops: Vec<Vec<[f64; 3]>>,
    pub(super) advance: f64,
}

pub(super) fn lerp(a: P, b: P, t: f64) -> P {
    add(a, mul(sub(b, a), t))
}

fn bez(c: &[P], t: f64) -> P {
    let mut v = c.to_vec();
    while v.len() > 1 {
        v = v.windows(2).map(|w| lerp(w[0], w[1], t)).collect();
    }
    v[0]
}

fn halve(c: &[P]) -> (Vec<P>, Vec<P>) {
    let (mut l, mut r) = (vec![c[0]], vec![*c.last().expect("a point")]);
    let mut v = c.to_vec();
    while v.len() > 1 {
        v = v.windows(2).map(|w| lerp(w[0], w[1], 0.5)).collect();
        l.push(v[0]);
        r.push(*v.last().expect("a point"));
    }
    r.reverse();
    (l, r)
}

fn edge_distance(p: P, a: P, b: P, bu: f64) -> f64 {
    let c = sub(b, a);
    let l = norm(c);
    if bu.abs() < 1e-12 || l == 0.0 {
        let t = if l == 0.0 { 0.0 } else { (dot(sub(p, a), c) / (l * l)).clamp(0.0, 1.0) };
        return norm(sub(p, add(a, mul(c, t))));
    }
    let (centre, r, th) = arc(a, b, bu);
    let (u, v) = (sub(a, centre), sub(p, centre));
    if swept(u, v, th) { (norm(v) - r).abs() } else { norm(sub(p, a)).min(norm(sub(p, b))) }
}

pub(super) fn arc(a: P, b: P, bu: f64) -> (P, f64, f64) {
    let c = sub(b, a);
    let l = norm(c);
    let th = 4.0 * bu.atan();
    let n = [-c[1] / l, c[0] / l];
    let centre = add(mul(add(a, b), 0.5), mul(n, l / (2.0 * (th / 2.0).tan())));
    (centre, norm(sub(a, centre)), th)
}

fn swept(u: P, v: P, th: f64) -> bool {
    let mut phi = cross(u, v).atan2(dot(u, v));
    if th > 0.0 && phi < 0.0 {
        phi += std::f64::consts::TAU;
    } else if th < 0.0 && phi > 0.0 {
        phi -= std::f64::consts::TAU;
    }
    phi.abs() <= th.abs()
}

fn edge_mid(a: P, b: P, bu: f64) -> P {
    let c = sub(b, a);
    let m = mul(add(a, b), 0.5);
    // The sagitta: tan(sweep / 4) of half the chord, right of it.
    add(m, mul([c[1], -c[0]], bu / 2.0))
}

pub(super) fn fit(c: &[P], tol: f64, depth: u32, out: &mut Vec<[f64; 3]>) {
    let (p0, p1) = (c[0], *c.last().expect("a point"));
    let chord = sub(p1, p0);
    let l = norm(chord);
    let off = |q: P| if l == 0.0 { norm(sub(q, p0)) } else { cross(chord, sub(q, p0)).abs() / l };
    if c.iter().all(|&q| off(q) <= tol / 4.0) && c.iter().all(|&q| l == 0.0 || (-tol..=l * l + tol).contains(&dot(sub(q, p0), chord))) {
        if l > 0.0 {
            out.push([p0[0], p0[1], 0.0]);
        }
        return;
    }
    let split = |out: &mut Vec<[f64; 3]>| {
        let (a, b) = halve(c);
        fit(&a, tol, depth + 1, out);
        fit(&b, tol, depth + 1, out);
    };
    let t0 = c.iter().skip(1).map(|&q| sub(q, p0)).find(|d| norm(*d) > 1e-12 * (1.0 + l));
    let t1 = c.iter().rev().skip(1).map(|&q| sub(p1, q)).find(|d| norm(*d) > 1e-12 * (1.0 + l));
    let (Some(t0), Some(t1)) = (t0, t1) else {
        if l > 0.0 {
            out.push([p0[0], p0[1], 0.0]);
        }
        return;
    };
    let (t0, t1) = (mul(t0, 1.0 / norm(t0)), mul(t1, 1.0 / norm(t1)));
    // Equal-reach biarc: |q1 - q2| = 2d, q1 = p0 + d t0, q2 = p1 - d t1.
    let t = add(t0, t1);
    let den = 2.0 * (1.0 - dot(t0, t1));
    let vt = dot(chord, t);
    let d = if den.abs() > 1e-12 {
        (-vt + (vt * vt + den * dot(chord, chord)).sqrt()) / den
    } else if dot(chord, t1).abs() > 1e-12 {
        dot(chord, chord) / (4.0 * dot(chord, t1))
    } else {
        f64::NAN
    };
    if !(d.is_finite() && d > 0.0) || depth > 18 {
        if depth > 18 {
            out.push([p0[0], p0[1], 0.0]);
            return;
        }
        return split(out);
    }
    let pm = mul(add(add(p0, mul(t0, d)), sub(p1, mul(t1, d))), 0.5);
    let (c0, c1) = (sub(pm, p0), sub(p1, pm));
    let (b0, b1) = ((cross(t0, c0).atan2(dot(t0, c0)) / 2.0).tan(), (cross(c1, t1).atan2(dot(c1, t1)) / 2.0).tan());
    let near_arcs = |q: P| edge_distance(q, p0, pm, b0).min(edge_distance(q, pm, p1, b1));
    let poly: Vec<P> = (0..=64).map(|k| bez(c, k as f64 / 64.0)).collect();
    let near_curve = |q: P| poly.windows(2).map(|w| edge_distance(q, w[0], w[1], 0.0)).fold(f64::MAX, f64::min);
    let ok = (1..16).all(|k| near_arcs(bez(c, k as f64 / 16.0)) <= tol)
        && [pm, edge_mid(p0, pm, b0), edge_mid(pm, p1, b1)].into_iter().all(|q| near_curve(q) <= tol)
        && b0.abs() < 1.0
        && b1.abs() < 1.0;
    if !ok {
        return split(out);
    }
    out.push([p0[0], p0[1], b0]);
    out.push([pm[0], pm[1], b1]);
}

pub(super) fn area(lp: &[[f64; 3]]) -> f64 {
    let mut s = 0.0;
    for (i, p) in lp.iter().enumerate() {
        let q = lp[(i + 1) % lp.len()];
        s += cross([p[0], p[1]], [q[0], q[1]]) / 2.0;
        if p[2] != 0.0 {
            let th = 4.0 * p[2].atan();
            let l = norm(sub([q[0], q[1]], [p[0], p[1]]));
            let r = l / (2.0 * (th / 2.0).sin()).abs();
            s += th.signum() * r * r / 2.0 * (th.abs() - th.abs().sin());
        }
    }
    s
}

pub(super) fn inside(p: P, lp: &[[f64; 3]]) -> bool {
    let mut odd = false;
    for (i, a) in lp.iter().enumerate() {
        let b = lp[(i + 1) % lp.len()];
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]) {
            odd = !odd;
        }
    }
    odd
}

pub(super) fn interior(lp: &[[f64; 3]]) -> P {
    let (lo, hi) = lp.iter().fold((f64::MAX, f64::MIN), |(l, h), p| (l.min(p[1]), h.max(p[1])));
    let y = (lo + hi) / 2.0;
    let mut xs: Vec<f64> = Vec::new();
    for (i, a) in lp.iter().enumerate() {
        let b = lp[(i + 1) % lp.len()];
        if (a[1] > y) != (b[1] > y) {
            xs.push(a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]));
        }
    }
    xs.sort_by(f64::total_cmp);
    let best = xs.chunks(2).filter(|c| c.len() == 2).max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])));
    best.map_or([lp[0][0], lp[0][1]], |c| [(c[0] + c[1]) / 2.0, y])
}

pub(super) fn edge_box(a: P, b: P, bu: f64) -> (P, P) {
    let (mut lo, mut hi) = ([a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]);
    let c = sub(b, a);
    let l = norm(c);
    if bu.abs() < 1e-12 || l == 0.0 {
        return (lo, hi);
    }
    let (centre, r, th) = arc(a, b, bu);
    let u = sub(a, centre);
    for (k, d) in [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]].into_iter().enumerate() {
        if swept(u, d, th) {
            let e = add(centre, mul(d, r));
            if k < 2 {
                hi[k] = hi[k].max(e[k]);
            } else {
                lo[k - 2] = lo[k - 2].min(e[k - 2]);
            }
        }
    }
    (lo, hi)
}

pub(super) fn edges(lp: &[[f64; 3]]) -> Vec<region::Edge> {
    (0..lp.len())
        .map(|i| {
            let q = lp[(i + 1) % lp.len()];
            region::Edge { a: [lp[i][0], lp[i][1]], b: [q[0], q[1]], bu: lp[i][2] }
        })
        .collect()
}

pub(super) fn starts(l: &[region::Edge]) -> Vec<[f64; 3]> {
    l.iter().map(|e| [e.a[0], e.a[1], e.bu]).collect()
}

pub(super) fn widen(lo: &mut P, hi: &mut P, a: P, b: P) {
    for k in 0..2 {
        lo[k] = lo[k].min(a[k]);
        hi[k] = hi[k].max(b[k]);
    }
}
