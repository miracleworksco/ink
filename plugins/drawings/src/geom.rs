//! Plane geometry of a drawing: lines, arcs, circles and polylines, and where their carriers meet.

use std::f64::consts::TAU;

pub type P = [f64; 2];

/// Merge spans whose gap is at most `tol`, in the caller's linear or angular units.
pub(crate) fn union_spans(mut spans: Vec<(f64, f64)>, tol: f64) -> Vec<(f64, f64)> {
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    spans.dedup_by(|next, last| {
        if next.0 <= last.1 + tol {
            last.1 = last.1.max(next.1);
            true
        } else {
            false
        }
    });
    spans
}

pub fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
pub fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}
pub fn mul(a: P, s: f64) -> P {
    [a[0] * s, a[1] * s]
}
pub fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
pub fn cross(a: P, b: P) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
pub fn len(a: P) -> f64 {
    a[0].hypot(a[1])
}
pub fn dist(a: P, b: P) -> f64 {
    len(sub(a, b))
}
pub fn unit(a: P) -> P {
    let l = len(a);
    if l > 0.0 { mul(a, 1.0 / l) } else { [1.0, 0.0] }
}
pub fn perp(a: P) -> P {
    [-a[1], a[0]]
}
pub fn lerp(a: P, b: P, t: f64) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}
pub fn polar(c: P, r: f64, a: f64) -> P {
    [c[0] + r * a.cos(), c[1] + r * a.sin()]
}
pub fn angle_of(c: P, p: P) -> f64 {
    (p[1] - c[1]).atan2(p[0] - c[0])
}

/// `v` turned `deg` degrees counter-clockwise (clockwise on a sheet, whose y runs down).
pub(crate) fn turned(v: P, deg: f64) -> P {
    let (sin, cos) = deg.to_radians().sin_cos();
    [v[0] * cos - v[1] * sin, v[0] * sin + v[1] * cos]
}

/// A drawn curve.
#[derive(Clone, Debug, PartialEq)]
pub enum Prim {
    Line {
        a: P,
        b: P,
    },
    /// Counter-clockwise from angle `a0` to `a1`: `a0 < a1 <= a0 + 2 pi`.
    Arc {
        c: P,
        r: f64,
        a0: f64,
        a1: f64,
    },
    Circle {
        c: P,
        r: f64,
    },
    Poly {
        pts: Vec<P>,
        closed: bool,
    },
}

impl Prim {
    /// An arc from `from` to `to` on a circle, counter-clockwise or not.
    pub fn arc(c: P, r: f64, from: P, to: P, ccw: bool) -> Prim {
        let (s, e) = if ccw { (from, to) } else { (to, from) };
        let a0 = angle_of(c, s);
        let mut a1 = angle_of(c, e);
        while a1 <= a0 + 1e-12 {
            a1 += TAU;
        }
        Prim::Arc { c, r, a0, a1 }
    }

    pub fn ends(&self) -> Option<(P, P)> {
        match self {
            Prim::Line { a, b } => Some((*a, *b)),
            Prim::Arc { c, r, a0, a1 } => Some((polar(*c, *r, *a0), polar(*c, *r, *a1))),
            Prim::Circle { .. } => None,
            Prim::Poly { pts, closed } => (!closed && pts.len() >= 2).then(|| (pts[0], pts[pts.len() - 1])),
        }
    }

    pub fn length(&self) -> f64 {
        match self {
            Prim::Line { a, b } => dist(*a, *b),
            Prim::Arc { r, a0, a1, .. } => r * (a1 - a0),
            Prim::Circle { r, .. } => TAU * r,
            Prim::Poly { pts, closed } => {
                let open: f64 = pts.windows(2).map(|w| dist(w[0], w[1])).sum();
                open + if *closed && pts.len() > 2 { dist(pts[0], pts[pts.len() - 1]) } else { 0.0 }
            }
        }
    }

    pub fn bbox(&self) -> (P, P) {
        let mut b = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        let mut take = |p: P| {
            for k in 0..2 {
                b.0[k] = b.0[k].min(p[k]);
                b.1[k] = b.1[k].max(p[k]);
            }
        };
        match self {
            Prim::Line { a, b } => {
                take(*a);
                take(*b);
            }
            Prim::Arc { c, r, a0, a1 } => {
                take(polar(*c, *r, *a0));
                take(polar(*c, *r, *a1));
                // The quarter points the arc passes.
                let mut q = (a0 / (TAU / 4.0)).ceil() * (TAU / 4.0);
                while q < *a1 {
                    take(polar(*c, *r, q));
                    q += TAU / 4.0;
                }
            }
            Prim::Circle { c, r } => {
                take([c[0] - r, c[1] - r]);
                take([c[0] + r, c[1] + r]);
            }
            Prim::Poly { pts, .. } => pts.iter().for_each(|p| take(*p)),
        }
        b
    }

    /// The curve's carrier, where it has one.
    pub fn carrier(&self) -> Option<Carrier> {
        match self {
            Prim::Line { a, b } if dist(*a, *b) > 0.0 => Some(Carrier::Line { p: *a, d: unit(sub(*b, *a)) }),
            Prim::Arc { c, r, .. } | Prim::Circle { c, r } => Some(Carrier::Circle { c: *c, r: *r }),
            _ => None,
        }
    }

    /// Whether a point of the carrier lies on the curve, within `slack` along it.
    pub fn spans(&self, p: P, slack: f64) -> bool {
        match self {
            Prim::Line { a, b } => {
                let d = unit(sub(*b, *a));
                let t = dot(sub(p, *a), d);
                t >= -slack && t <= dist(*a, *b) + slack
            }
            Prim::Arc { c, r, a0, a1 } => {
                let s = slack / r.max(1e-12);
                let a = (angle_of(*c, p) - a0).rem_euclid(TAU);
                a <= a1 - a0 + s || a >= TAU - s
            }
            Prim::Circle { .. } => true,
            Prim::Poly { .. } => false,
        }
    }

    /// The least distance from a point to the curve.
    pub fn distance(&self, p: P) -> f64 {
        let seg = |a: P, b: P| {
            let ab = sub(b, a);
            let l2 = dot(ab, ab);
            let t = if l2 > 0.0 { (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
            dist(p, lerp(a, b, t))
        };
        match self {
            Prim::Line { a, b } => seg(*a, *b),
            Prim::Circle { c, r } => (dist(p, *c) - r).abs(),
            Prim::Arc { c, r, a0, a1 } => {
                if self.spans(p, 0.0) {
                    (dist(p, *c) - r).abs()
                } else {
                    dist(p, polar(*c, *r, *a0)).min(dist(p, polar(*c, *r, *a1)))
                }
            }
            Prim::Poly { pts, closed } => {
                let mut d = pts.windows(2).map(|w| seg(w[0], w[1])).fold(f64::INFINITY, f64::min);
                if *closed && pts.len() > 2 {
                    d = d.min(seg(pts[pts.len() - 1], pts[0]));
                }
                d
            }
        }
    }

    /// The curve scaled by `s` about the origin, its y turned over (a picture's up is a sheet's
    /// down), then moved by `off`.
    pub fn to_sheet(&self, s: f64, off: P) -> Prim {
        let f = |p: P| [off[0] + s * p[0], off[1] - s * p[1]];
        match self {
            Prim::Line { a, b } => Prim::Line { a: f(*a), b: f(*b) },
            Prim::Arc { c, r, a0, a1 } => Prim::Arc { c: f(*c), r: s * r, a0: -a1, a1: -a0 },
            Prim::Circle { c, r } => Prim::Circle { c: f(*c), r: s * r },
            Prim::Poly { pts, closed } => Prim::Poly { pts: pts.iter().map(|p| f(*p)).collect(), closed: *closed },
        }
    }

    /// Points along the curve no further than `step` apart (a line's ends only).
    pub fn sampled(&self, step: f64) -> Vec<P> {
        match self {
            Prim::Line { a, b } => vec![*a, *b],
            Prim::Arc { c, r, a0, a1 } => {
                let n = ((r * (a1 - a0) / step).ceil() as usize).clamp(2, 4096);
                (0..=n).map(|i| polar(*c, *r, a0 + (a1 - a0) * i as f64 / n as f64)).collect()
            }
            Prim::Circle { c, r } => {
                let n = ((TAU * r / step).ceil() as usize).clamp(8, 4096);
                (0..=n).map(|i| polar(*c, *r, TAU * i as f64 / n as f64)).collect()
            }
            Prim::Poly { pts, closed } => {
                let mut out = pts.clone();
                if *closed && !pts.is_empty() {
                    out.push(pts[0]);
                }
                out
            }
        }
    }

    /// The parts of the curve inside a circle.
    pub fn clipped_to_circle(&self, c: P, r: f64) -> Vec<Prim> {
        let inside = |p: P| dist(p, c) <= r;
        match self {
            Prim::Line { a, b } => {
                let d = sub(*b, *a);
                let l = len(d);
                if l == 0.0 {
                    return Vec::new();
                }
                // |a + t d - c|^2 = r^2
                let (w, qa) = (sub(*a, c), dot(d, d));
                let (qb, qc) = (2.0 * dot(w, d), dot(w, w) - r * r);
                let disc = qb * qb - 4.0 * qa * qc;
                if disc <= 0.0 {
                    return Vec::new();
                }
                let (t0, t1) = ((-qb - disc.sqrt()) / (2.0 * qa), (-qb + disc.sqrt()) / (2.0 * qa));
                let (t0, t1) = (t0.max(0.0), t1.min(1.0));
                if t0 < t1 { vec![Prim::Line { a: lerp(*a, *b, t0), b: lerp(*a, *b, t1) }] } else { Vec::new() }
            }
            Prim::Circle { c: o, r: q } if dist(*o, c) + q <= r => vec![self.clone()],
            Prim::Circle { c: o, r: q } => Prim::Arc { c: *o, r: *q, a0: 0.0, a1: TAU }.clipped_to_circle(c, r),
            Prim::Arc { c: o, r: q, a0, a1 } => {
                let d = dist(*o, c);
                if d + q <= r {
                    return vec![self.clone()];
                }
                if d >= r + q || d + r <= *q || d == 0.0 {
                    return Vec::new();
                }
                // The arc's circle is inside the clip between the two angles its circle meets it at.
                let along = angle_of(*o, c);
                let half = ((d * d + q * q - r * r) / (2.0 * d * q)).clamp(-1.0, 1.0).acos();
                let mut out = Vec::new();
                // The inside span is along - half .. along + half; intersect with a0..a1 for each turn.
                for turn in -2..=2 {
                    let (lo, hi) = (along - half + TAU * turn as f64, along + half + TAU * turn as f64);
                    let (s, e) = (lo.max(*a0), hi.min(*a1));
                    if e - s > 1e-9 {
                        out.push(Prim::Arc { c: *o, r: *q, a0: s, a1: e });
                    }
                }
                out
            }
            Prim::Poly { pts, closed } => {
                let mut pts = pts.clone();
                if *closed && !pts.is_empty() {
                    pts.push(pts[0]);
                }
                let (mut out, mut run): (Vec<Prim>, Vec<P>) = (Vec::new(), Vec::new());
                for w in pts.windows(2) {
                    match (Prim::Line { a: w[0], b: w[1] }).clipped_to_circle(c, r).first() {
                        Some(Prim::Line { a, b }) => {
                            if run.last().is_none_or(|l| dist(*l, *a) > 1e-9) {
                                if run.len() >= 2 {
                                    out.push(Prim::Poly { pts: std::mem::take(&mut run), closed: false });
                                }
                                run = vec![*a];
                            }
                            run.push(*b);
                            if !inside(w[1]) && run.len() >= 2 {
                                out.push(Prim::Poly { pts: std::mem::take(&mut run), closed: false });
                            }
                        }
                        _ => {
                            if run.len() >= 2 {
                                out.push(Prim::Poly { pts: std::mem::take(&mut run), closed: false });
                            }
                            run.clear();
                        }
                    }
                }
                if run.len() >= 2 {
                    out.push(Prim::Poly { pts: run, closed: false });
                }
                out
            }
        }
    }
}

/// What a line or an arc lies on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Carrier {
    Line { p: P, d: P },
    Circle { c: P, r: f64 },
}

impl Carrier {
    /// The nearest point of the carrier.
    pub fn foot(&self, q: P) -> P {
        match *self {
            Carrier::Line { p, d } => add(p, mul(d, dot(sub(q, p), d))),
            Carrier::Circle { c, r } => add(c, mul(unit(sub(q, c)), r)),
        }
    }

    pub fn distance(&self, q: P) -> f64 {
        dist(q, self.foot(q))
    }

    /// Where two carriers meet, nearest to `near`. Two that pass within `touch` without meeting
    /// (a line tangent to an arc, to rounding) meet where they are nearest.
    pub fn meet(&self, other: &Carrier, near: P, touch: f64) -> Option<P> {
        let nearest = |c: &[P]| c.iter().copied().min_by(|a, b| dist(*a, near).total_cmp(&dist(*b, near)));
        match (*self, *other) {
            (Carrier::Line { p, d }, Carrier::Line { p: q, d: e }) => {
                let den = cross(d, e);
                (den.abs() > 1e-9).then(|| add(p, mul(d, cross(sub(q, p), e) / den)))
            }
            (Carrier::Line { p, d }, Carrier::Circle { c, r }) | (Carrier::Circle { c, r }, Carrier::Line { p, d }) => {
                let foot = add(p, mul(d, dot(sub(c, p), d)));
                let off = dist(foot, c);
                if off > r {
                    return (off - r <= touch).then_some(foot);
                }
                let half = (r * r - off * off).sqrt();
                nearest(&[add(foot, mul(d, half)), sub(foot, mul(d, half))])
            }
            (Carrier::Circle { c, r }, Carrier::Circle { c: o, r: q }) => {
                let d = dist(c, o);
                if d < 1e-12 {
                    return None;
                }
                let along = unit(sub(o, c));
                let x = (d * d + r * r - q * q) / (2.0 * d);
                if x.abs() > r {
                    return (x.abs() - r <= touch).then(|| add(c, mul(along, r * x.signum())));
                }
                let half = (r * r - x * x).sqrt();
                let mid = add(c, mul(along, x));
                nearest(&[add(mid, mul(perp(along), half)), sub(mid, mul(perp(along), half))])
            }
        }
    }
}

/// The circle through three points, none where they are in line.
pub fn circle_through(a: P, b: P, c: P) -> Option<(P, f64)> {
    let (ab, ac) = (sub(b, a), sub(c, a));
    let den = 2.0 * cross(ab, ac);
    if den.abs() <= 1e-14 * (dot(ab, ab) * dot(ac, ac)).sqrt().max(1e-300) {
        return None;
    }
    let (lab, lac) = (dot(ab, ab), dot(ac, ac));
    let o = [(ac[1] * lab - ab[1] * lac) / den, (ab[0] * lac - ac[0] * lab) / den];
    Some((add(a, o), len(o)))
}

/// The least-squares circle of points (the algebraic fit, about their mean).
pub fn circle_fit(pts: &[P]) -> Option<(P, f64)> {
    let n = pts.len() as f64;
    if pts.len() < 3 {
        return None;
    }
    let mean = mul(pts.iter().fold([0.0; 2], |s, p| add(s, *p)), 1.0 / n);
    let (mut suu, mut suv, mut svv, mut suuu, mut svvv, mut suvv, mut svuu) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for p in pts {
        let [u, v] = sub(*p, mean);
        suu += u * u;
        suv += u * v;
        svv += v * v;
        suuu += u * u * u;
        svvv += v * v * v;
        suvv += u * v * v;
        svuu += v * u * u;
    }
    let det = suu * svv - suv * suv;
    if det.abs() <= 1e-12 * (suu * svv).max(1e-300) {
        return None;
    }
    let (bu, bv) = (0.5 * (suuu + suvv), 0.5 * (svvv + svuu));
    let (uc, vc) = ((bu * svv - bv * suv) / det, (bv * suu - bu * suv) / det);
    let r = (uc * uc + vc * vc + (suu + svv) / n).sqrt();
    Some((add(mean, [uc, vc]), r))
}

/// The indices a Ramer-Douglas-Peucker pass keeps of an open polyline, within `tol`.
pub fn thinned(pts: &[P], tol: f64) -> Vec<usize> {
    if pts.len() <= 2 {
        return (0..pts.len()).collect();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    keep[pts.len() - 1] = true;
    let mut stack = vec![(0, pts.len() - 1)];
    while let Some((lo, hi)) = stack.pop() {
        if hi <= lo + 1 {
            continue;
        }
        let line = Prim::Line { a: pts[lo], b: pts[hi] };
        let (far, d) = (lo + 1..hi).map(|i| (i, line.distance(pts[i]))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        if d > tol {
            keep[far] = true;
            stack.push((lo, far));
            stack.push((far, hi));
        }
    }
    (0..pts.len()).filter(|&i| keep[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circles_are_fitted_and_found_through_points() {
        let pts: Vec<P> = (0..40).map(|i| polar([3.0, -2.0], 7.5, 0.1 * i as f64)).collect();
        let (c, r) = circle_fit(&pts).unwrap();
        assert!(dist(c, [3.0, -2.0]) < 1e-12 && (r - 7.5).abs() < 1e-12);
        let (c, r) = circle_through(pts[0], pts[9], pts[30]).unwrap();
        assert!(dist(c, [3.0, -2.0]) < 1e-12 && (r - 7.5).abs() < 1e-12);
        assert!(circle_through([0.0, 0.0], [1.0, 1.0], [2.0, 2.0]).is_none());
    }

    #[test]
    fn carriers_meet_where_they_cross_or_touch() {
        let x = Carrier::Line { p: [0.0, 0.0], d: [1.0, 0.0] };
        let y = Carrier::Line { p: [2.0, -5.0], d: [0.0, 1.0] };
        assert_eq!(x.meet(&y, [0.0, 0.0], 0.0), Some([2.0, 0.0]));
        let c = Carrier::Circle { c: [0.0, 5.0], r: 5.0 };
        // Tangent, and a hair short of it.
        assert!(dist(x.meet(&c, [1.0, 0.0], 1e-6).unwrap(), [0.0, 0.0]) < 1e-7);
        let short = Carrier::Circle { c: [0.0, 5.0 + 1e-8], r: 5.0 };
        assert!(dist(x.meet(&short, [1.0, 0.0], 1e-6).unwrap(), [0.0, 0.0]) < 1e-7);
        assert!(x.meet(&short, [1.0, 0.0], 1e-9).is_none());
        let other = Carrier::Circle { c: [6.0, 5.0], r: 5.0 };
        assert!(dist(c.meet(&other, [3.0, 0.0], 0.0).unwrap(), [3.0, 1.0]) < 1e-12);
    }

    #[test]
    fn a_sheet_turns_arcs_over() {
        let arc = Prim::arc([0.0, 0.0], 2.0, [2.0, 0.0], [0.0, 2.0], true);
        let Prim::Arc { c, r, a0, a1 } = arc.to_sheet(3.0, [10.0, 20.0]) else { panic!() };
        assert_eq!((c, r), ([10.0, 20.0], 6.0));
        // From (16, 20) up the sheet (smaller y) to (10, 14): counter-clockwise from -90 to 0 degrees.
        assert!((a0 + TAU / 4.0).abs() < 1e-12 && a1.abs() < 1e-12);
        let (lo, hi) = arc.bbox();
        assert!(dist(lo, [0.0, 0.0]) < 1e-12 && dist(hi, [2.0, 2.0]) < 1e-12);
    }

    #[test]
    fn a_circle_clips_lines_arcs_and_polylines() {
        let cut = Prim::Line { a: [-10.0, 0.0], b: [10.0, 0.0] }.clipped_to_circle([0.0, 0.0], 5.0);
        assert_eq!(cut, [Prim::Line { a: [-5.0, 0.0], b: [5.0, 0.0] }]);
        let cut = Prim::Circle { c: [5.0, 0.0], r: 5.0 }.clipped_to_circle([0.0, 0.0], 5.0);
        let total: f64 = cut.iter().map(Prim::length).sum();
        // The lens of two equal circles through each other's centres: a third of the circle.
        assert!((total - TAU * 5.0 / 3.0).abs() < 1e-9, "{cut:?}");
        let zig = Prim::Poly { pts: vec![[-9.0, 1.0], [0.0, 1.0], [9.0, 1.0]], closed: false };
        let cut = zig.clipped_to_circle([0.0, 0.0], 5.0);
        assert_eq!(cut.len(), 1);
        assert!((cut[0].length() - 2.0 * 24f64.sqrt()).abs() < 1e-9);
    }

    #[test]
    fn thinning_keeps_corners() {
        let pts: Vec<P> = (0..=20).map(|i| if i <= 10 { [i as f64, 0.0] } else { [10.0, (i - 10) as f64] }).collect();
        assert_eq!(thinned(&pts, 1e-6), [0, 10, 20]);
    }
}
