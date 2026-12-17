//! Convex solids for brake clearance: prisms that collide by separating
//! axes, and ear clipping to cut a concave outline into convex pieces.
//!
//! Every answer errs toward contact. A gap is the separation along the best
//! of a finite set of unit axes, which can only undershoot the true signed
//! distance (which is the best over all axes): exact for penetration, a lower
//! bound for clearance when the closest features are corners. A shortfall in
//! the axis set, a skipped near-parallel pair, or a concave base (treated as
//! its hull) all shrink the answer, never grow it. Rounding is paid for with
//! an explicit slack, and a non-finite input reads as infinitely deep.

use crate::v2::{P, cross as wedge};
use ink_core::{
    V3 as V,
    v3::{add, cross, dot, scale, sub},
};

/// Past this a gap only has to prove the solids clear, not measure them.
const FAR: f64 = 5.0;

#[derive(Clone, Debug)]
pub(super) struct Solid {
    points: Vec<V>,
    /// Unit face normals and edge directions, one per line through the origin.
    faces: Vec<V>,
    edges: Vec<V>,
    lo: V,
    hi: V,
    /// Largest coordinate magnitude, infinite if any is not finite.
    size: f64,
}

impl Solid {
    /// The convex planar polygon `base` swept by `offset`.
    pub fn prism(base: &[[f64; 3]], offset: [f64; 3]) -> Self {
        let n = base.len();
        let mut points = Vec::with_capacity(2 * n);
        points.extend_from_slice(base);
        points.extend(base.iter().map(|&p| add(p, offset)));
        let (mut faces, mut edges) = (Vec::with_capacity(n + 1), Vec::with_capacity(n + 1));
        let mut normal = [0.0; 3];
        for i in 0..n {
            let (a, b) = (base[i], base[(i + 1) % n]);
            // Newell's normal stays sound on a slightly warped or collinear-start outline.
            normal = add(normal, cross(a, b));
            let e = sub(b, a);
            line(&mut edges, e);
            line(&mut faces, cross(e, offset));
        }
        line(&mut faces, normal);
        line(&mut edges, offset);
        let (mut lo, mut hi, mut size) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3], 0.0f64);
        for p in &points {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
                size = if p[k].is_finite() { size.max(p[k].abs()) } else { f64::INFINITY };
            }
        }
        Self { points, faces, edges, lo, hi, size }
    }

    /// Signed clearance in mm, negative when the solids overlap by that much.
    /// Never more than the truth; anything over 5 mm only proves them clear.
    pub fn gap(&self, other: &Self) -> f64 {
        // Each projection rounds by at most 3u·|x|∞·|n|₁ ≤ 5.2u·size, a unit axis
        // is long by at most 2u, and the difference rounds once more: 16 ε covers it.
        let slack = 16.0 * f64::EPSILON * (self.size.max(other.size) + 1.0);
        if !slack.is_finite() {
            return f64::NEG_INFINITY;
        }
        let mut best = (0..3).map(|k| (other.lo[k] - self.hi[k]).max(self.lo[k] - other.hi[k])).fold(f64::NEG_INFINITY, f64::max);
        if best > FAR || self.points.is_empty() || other.points.is_empty() {
            return best;
        }
        for &n in self.faces.iter().chain(&other.faces) {
            best = best.max(self.split(other, n));
            if best - slack > FAR {
                return best - slack;
            }
        }
        for &e in &self.edges {
            for &f in &other.edges {
                let c = cross(e, f);
                let len = dot(c, c).sqrt();
                // Parallel edges leave no axis of their own; dropping one only shrinks the answer.
                if len < 1e-9 {
                    continue;
                }
                best = best.max(self.split(other, scale(c, 1.0 / len)));
                if best - slack > FAR {
                    return best - slack;
                }
            }
        }
        best - slack
    }

    /// Axis-aligned box as (min, max).
    pub fn bounds(&self) -> [[f64; 3]; 2] {
        [self.lo, self.hi]
    }

    /// Separation of the two shadows on axis `n`.
    fn split(&self, other: &Self, n: V) -> f64 {
        let (a0, a1) = span(&self.points, n);
        let (b0, b1) = span(&other.points, n);
        (b0 - a1).max(a0 - b1)
    }
}

fn span(points: &[V], n: V) -> (f64, f64) {
    points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &p| {
        let d = dot(p, n);
        (lo.min(d), hi.max(d))
    })
}

/// Adds the unit direction of `v` unless it is zero or already present either way round.
fn line(set: &mut Vec<V>, v: V) {
    let len = dot(v, v).sqrt();
    if !(len > 0.0 && len.is_finite()) {
        return;
    }
    let u = scale(v, 1.0 / len);
    if !set.iter().any(|&w| {
        let c = cross(w, u);
        dot(c, c) < 1e-18
    }) {
        set.push(u);
    }
}

/// Cuts a simple polygon, either winding, open or closed, into counterclockwise
/// triangles covering it, none of them flat. Repeated points are dropped. None when it
/// has no area, crosses or touches itself, or holds a non-finite coordinate.
pub(super) fn triangulate(points: &[[f64; 2]]) -> Option<Vec<[[f64; 2]; 3]>> {
    let mut ring: Vec<P> = Vec::with_capacity(points.len());
    for &p in points {
        if !(p[0].is_finite() && p[1].is_finite()) {
            return None;
        }
        if ring.last() != Some(&p) {
            ring.push(p);
        }
    }
    while ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    if ring.len() < 3 {
        return None;
    }
    let (lo, hi) = ring.iter().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), p| ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])]));
    let reach = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    // Turns are twice-areas, so the tolerance scales with the square of the part.
    let eps = 1e-12 * reach * reach;
    let n = ring.len();
    let area: f64 = (0..n).map(|i| wedge(ring[i], ring[(i + 1) % n])).sum();
    if area.abs() <= eps {
        return None;
    }
    if area < 0.0 {
        ring.reverse();
    }
    if !simple(&ring, eps) {
        return None;
    }
    let mut idx: Vec<usize> = (0..n).collect();
    let mut out = Vec::with_capacity(n - 2);
    while idx.len() > 3 {
        let m = idx.len();
        let ear = (0..m).find_map(|i| {
            let (a, b, c) = (ring[idx[(i + m - 1) % m]], ring[idx[i]], ring[idx[(i + 1) % m]]);
            let t = turn(a, b, c);
            if t.abs() <= eps {
                // Straight through: no area to cut, just drop the point.
                return Some((i, None));
            }
            let blocked = t < 0.0
                || idx.iter().any(|&j| {
                    let p = ring[j];
                    p != a && p != b && p != c && turn(a, b, p) >= -eps && turn(b, c, p) >= -eps && turn(c, a, p) >= -eps
                });
            (!blocked).then_some((i, Some([a, b, c])))
        })?;
        out.extend(ear.1);
        idx.remove(ear.0);
    }
    let last = [ring[idx[0]], ring[idx[1]], ring[idx[2]]];
    if turn(last[0], last[1], last[2]) > eps {
        out.push(last);
    }
    Some(out)
}

/// No edge meets another except its neighbours at their shared end, and no
/// neighbour folds straight back over it.
fn simple(ring: &[P], eps: f64) -> bool {
    let n = ring.len();
    for i in 0..n {
        let (a, b, c) = (ring[i], ring[(i + 1) % n], ring[(i + 2) % n]);
        if turn(a, b, c).abs() <= eps && (a[0] - b[0]) * (c[0] - b[0]) + (a[1] - b[1]) * (c[1] - b[1]) > 0.0 {
            return false;
        }
        for j in i + 2..n {
            if (j + 1) % n == i {
                continue;
            }
            if meet(a, b, ring[j], ring[(j + 1) % n], eps) {
                return false;
            }
        }
    }
    true
}

fn meet(p: P, q: P, r: P, s: P, eps: f64) -> bool {
    let (d1, d2, d3, d4) = (turn(p, q, r), turn(p, q, s), turn(r, s, p), turn(r, s, q));
    let apart = |x: f64, y: f64| (x > eps && y < -eps) || (x < -eps && y > eps);
    (apart(d1, d2) && apart(d3, d4)) || on(p, q, r, d1, eps) || on(p, q, s, d2, eps) || on(r, s, p, d3, eps) || on(r, s, q, d4, eps)
}

/// Point `r`, with turn `t` off line pq, lies on segment pq.
fn on(p: P, q: P, r: P, t: f64, eps: f64) -> bool {
    let len2 = (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2);
    let along = (r[0] - p[0]) * (q[0] - p[0]) + (r[1] - p[1]) * (q[1] - p[1]);
    t.abs() <= eps && along >= -eps && along <= len2 + eps
}

/// Twice the signed area of abc, positive turning left.
fn turn(a: P, b: P, c: P) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cuboid(lo: V, hi: V) -> Solid {
        Solid::prism(&[[lo[0], lo[1], lo[2]], [hi[0], lo[1], lo[2]], [hi[0], hi[1], lo[2]], [lo[0], hi[1], lo[2]]], [0.0, 0.0, hi[2] - lo[2]])
    }

    /// Rotation about a fixed oblique axis so nothing lines up with x, y or z.
    fn turned(p: V) -> V {
        let (a, b) = (0.7f64, 1.1f64);
        let p = [p[0] * a.cos() - p[1] * a.sin(), p[0] * a.sin() + p[1] * a.cos(), p[2]];
        [p[0], p[1] * b.cos() - p[2] * b.sin(), p[1] * b.sin() + p[2] * b.cos()]
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    #[test]
    fn boxes_measure_face_to_face() {
        let a = cuboid([0.0; 3], [1.0; 3]);
        let near = cuboid([2.0, 0.0, 0.0], [3.0, 1.0, 1.0]);
        let g = a.gap(&near);
        assert!(g <= 1.0 && g > 1.0 - 1e-12, "{g}");
        let into = cuboid([0.75, 0.5, -2.0], [3.0, 3.0, 3.0]);
        let g = into.gap(&a);
        assert!(g <= -0.25 && g > -0.25 - 1e-12, "{g}");
        let touch = cuboid([1.0, 0.0, 0.0], [2.0, 1.0, 1.0]);
        assert!(a.gap(&touch) <= 0.0 && a.gap(&touch) > -1e-12);
        assert!(a.gap(&cuboid([100.0; 3], [101.0; 3])) > FAR);
        assert_eq!(near.bounds(), [[2.0, 0.0, 0.0], [3.0, 1.0, 1.0]]);
    }

    #[test]
    fn crossed_edges_find_their_own_axis() {
        // A vertical edge at x = 1 passes a horizontal one at x = 1 + d; no face sees it.
        let d = 0.3;
        let a = Solid::prism(&[[1.0, 0.0, -5.0], [0.0, 1.0, -5.0], [-1.0, 0.0, -5.0], [0.0, -1.0, -5.0]].map(turned), turned([0.0, 0.0, 10.0]));
        let b = Solid::prism(&[[1.0 + d, -5.0, 0.0], [2.0 + d, -5.0, 1.0], [3.0 + d, -5.0, 0.0], [2.0 + d, -5.0, -1.0]].map(turned), turned([0.0, 10.0, 0.0]));
        let g = a.gap(&b);
        assert!(g <= d && g > d - 1e-12, "{g}");
        for n in a.faces.iter().chain(&b.faces) {
            assert!(a.split(&b, *n) < 0.0, "a face axis separates");
        }
        // Pushed through each other the same axis gives the depth.
        let shift = turned([-2.0 * d, 0.0, 0.0]);
        let b = Solid::prism(&b.points[..4].iter().map(|&p| add(p, shift)).collect::<Vec<_>>(), turned([0.0, 10.0, 0.0]));
        let g = a.gap(&b);
        assert!(g <= -d && g > -d - 1e-12, "{g}");
    }

    #[test]
    fn random_prisms_never_overstate() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut dirs = Vec::new();
        while dirs.len() < 4000 {
            let v = [rng.next() * 2.0 - 1.0, rng.next() * 2.0 - 1.0, rng.next() * 2.0 - 1.0];
            let l = dot(v, v).sqrt();
            if l > 0.1 && l <= 1.0 {
                dirs.push(scale(v, 1.0 / l));
            }
        }
        let solid = |rng: &mut Rng, at: V| {
            let sides = 3 + (rng.next() * 6.0) as usize;
            let (r, phase) = (1.0 + 3.0 * rng.next(), rng.next());
            let (u, v) = (turned([1.0, 0.0, 0.0]), [rng.next() - 0.5, 1.0, rng.next() - 0.5]);
            let w = cross(u, v);
            let v = cross(w, u);
            let (v, w) = (scale(v, 1.0 / dot(v, v).sqrt()), scale(w, 1.0 / dot(w, w).sqrt()));
            let base: Vec<V> = (0..sides)
                .map(|i| {
                    let t = (i as f64 + phase) / sides as f64 * std::f64::consts::TAU;
                    add(at, add(scale(u, r * t.cos()), scale(v, r * t.sin())))
                })
                .collect();
            let h = add(scale(w, 1.0 + 4.0 * rng.next()), [rng.next(), rng.next(), rng.next()]);
            Solid::prism(&base, h)
        };
        let (mut over, mut apart) = (0, 0);
        for _ in 0..400 {
            let a = solid(&mut rng, [0.0; 3]);
            let at = [rng.next() * 10.0 - 5.0, rng.next() * 10.0 - 5.0, rng.next() * 10.0 - 5.0];
            let b = solid(&mut rng, at);
            let g = a.gap(&b);
            assert!((g - b.gap(&a)).abs() < 1e-12 || g.min(b.gap(&a)) > FAR, "asymmetric");
            // The signed distance is the best separation over every unit axis.
            let sampled = dirs.iter().map(|&n| a.split(&b, n)).fold(f64::NEG_INFINITY, f64::max);
            // Closest pair over corner points bounds the distance from above.
            let corner = a.points.iter().flat_map(|&p| b.points.iter().map(move |&q| dot(sub(p, q), sub(p, q)).sqrt())).fold(f64::INFINITY, f64::min);
            assert!(g <= corner, "{g} past a corner pair {corner}");
            if g < 0.0 {
                over += 1;
                // Penetration is exact: no axis does better.
                assert!(g >= sampled - 1e-9, "{g} below sampled {sampled}");
            } else if g <= FAR {
                apart += 1;
            }
        }
        assert!(over > 50 && apart > 50, "{over} overlapping, {apart} apart");
    }

    #[test]
    fn bad_numbers_read_as_contact() {
        let a = cuboid([0.0; 3], [1.0; 3]);
        let b = cuboid([2.0, 0.0, 0.0], [3.0, f64::NAN, 1.0]);
        assert_eq!(a.gap(&b), f64::NEG_INFINITY);
        assert_eq!(b.gap(&a), f64::NEG_INFINITY);
        assert_eq!(a.gap(&Solid::prism(&[], [0.0, 0.0, 1.0])), f64::INFINITY);
    }

    fn area(t: &[[f64; 2]; 3]) -> f64 {
        turn(t[0], t[1], t[2]) / 2.0
    }

    fn inside(poly: &[P], p: P) -> bool {
        let mut hit = false;
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
                hit = !hit;
            }
        }
        hit
    }

    fn covers(poly: &[P], expect: f64) {
        let tris = triangulate(poly).unwrap_or_else(|| panic!("{poly:?}"));
        let sum: f64 = tris.iter().map(area).sum();
        assert!((sum - expect).abs() < 1e-9, "area {sum} vs {expect}");
        for t in &tris {
            assert!(area(t) > 1e-9, "{t:?} flat or clockwise");
            let mid = [(t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][1] + t[1][1] + t[2][1]) / 3.0];
            assert!(inside(poly, mid), "{t:?} outside");
        }
    }

    #[test]
    fn concave_outlines_cut_into_triangles() {
        let l = [[0.0, 0.0], [40.0, 0.0], [40.0, 10.0], [10.0, 10.0], [10.0, 30.0], [0.0, 30.0]];
        covers(&l, 600.0);
        let mut cw = l.to_vec();
        cw.reverse();
        covers(&cw, 600.0);
        // A comb: notches leave every other vertex reflex.
        let mut comb = vec![[0.0, 0.0], [50.0, 0.0]];
        for i in (0..5).rev() {
            let x = i as f64 * 10.0;
            comb.extend([[x + 10.0, 20.0], [x + 7.0, 20.0], [x + 5.0, 5.0], [x + 3.0, 20.0]]);
        }
        comb.push([0.0, 20.0]);
        let expect: f64 = (0..comb.len()).map(|i| wedge(comb[i], comb[(i + 1) % comb.len()])).sum::<f64>() / 2.0;
        covers(&comb, expect);
        // Closed, with repeats and points along an edge.
        let square = [[0.0, 0.0], [5.0, 0.0], [5.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 5.0], [0.0, 0.0]];
        covers(&square, 100.0);
    }

    #[test]
    fn broken_outlines_are_refused() {
        assert!(triangulate(&[[0.0, 0.0], [1.0, 0.0]]).is_none());
        assert!(triangulate(&[[0.0, 0.0], [1.0, 1.0], [2.0, 2.0]]).is_none());
        assert!(triangulate(&[[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0]]).is_none(), "bow tie");
        assert!(triangulate(&[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [2.0, 0.0], [0.0, 4.0]]).is_none(), "touches itself");
        assert!(triangulate(&[[0.0, 0.0], [4.0, 0.0], [2.0, 0.0], [2.0, 3.0]]).is_none(), "folds back");
        assert!(triangulate(&[[0.0, 0.0], [1.0, f64::INFINITY], [1.0, 0.0]]).is_none());
    }
}
