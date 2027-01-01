//! Planar geometry helpers: distances, turns, areas and point-in-loop.

#[inline]
pub(super) fn closest_point_on_segment_sq(
    p: [f64; 2],
    a: [f64; 2],
    b: [f64; 2],
) -> (f64, [f64; 2]) {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let l2 = abx * abx + aby * aby;
    let t = if l2 > 1e-18 {
        (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let q = [a[0] + t * abx, a[1] + t * aby];
    let dx = p[0] - q[0];
    let dy = p[1] - q[1];
    (dx * dx + dy * dy, q)
}

#[inline]
pub(super) fn closest_point_on_arc_sq(
    p: [f64; 2],
    start: [f64; 2],
    end: [f64; 2],
    center: [f64; 2],
    radius: f64,
    a0: f64,
    sweep: f64,
    ccw: bool,
) -> (f64, [f64; 2]) {
    let vx = p[0] - center[0];
    let vy = p[1] - center[1];
    let d = vx.hypot(vy);
    if d > 1e-12 {
        let ang = vy.atan2(vx);
        let mut rel = if ccw { ang - a0 } else { a0 - ang };
        rel = rel.rem_euclid(std::f64::consts::TAU);
        if rel <= sweep + 1e-9 {
            let q = [center[0] + vx * (radius / d), center[1] + vy * (radius / d)];
            let dr = d - radius;
            return (dr * dr, q);
        }
    }
    let ds = (p[0] - start[0]).powi(2) + (p[1] - start[1]).powi(2);
    let de = (p[0] - end[0]).powi(2) + (p[1] - end[1]).powi(2);
    if ds <= de { (ds, start) } else { (de, end) }
}

/// The representative of `i`'s set in a union-find forest (`parent[r] == r` at a root), halving
/// the path on the way.
#[inline]
pub(crate) fn union_root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Join `a`'s and `b`'s sets, keeping the smaller root (so a set's root is its first member).
#[inline]
pub(crate) fn union_join(parent: &mut [usize], a: usize, b: usize) {
    let (ra, rb) = (union_root(parent, a), union_root(parent, b));
    parent[ra.max(rb)] = ra.min(rb);
}

#[inline]
pub fn hypot2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

pub fn turn_angle_rad(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    let v1 = [b[0] - a[0], b[1] - a[1]];
    let v2 = [c[0] - b[0], c[1] - b[1]];
    let l1 = v1[0].hypot(v1[1]);
    let l2 = v2[0].hypot(v2[1]);
    if l1 < 1e-12 || l2 < 1e-12 {
        return 0.0;
    }
    let dot = ((v1[0] * v2[0] + v1[1] * v2[1]) / (l1 * l2)).clamp(-1.0, 1.0);
    dot.acos()
}

pub fn signed_turn_rad(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    let v1 = [b[0] - a[0], b[1] - a[1]];
    let v2 = [c[0] - b[0], c[1] - b[1]];
    let cross = v1[0] * v2[1] - v1[1] * v2[0];
    let dot = v1[0] * v2[0] + v1[1] * v2[1];
    cross.atan2(dot)
}

pub fn point_to_segment_distance(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let l2 = ab[0] * ab[0] + ab[1] * ab[1];
    if l2 < 1e-18 {
        return hypot2(p, a);
    }
    let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / l2).clamp(0.0, 1.0);
    let proj = [a[0] + t * ab[0], a[1] + t * ab[1]];
    hypot2(p, proj)
}

pub fn shoelace_area(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..n {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * sum
}

pub fn loop_perimeter(pts: &[[f64; 2]]) -> f64 {
    let n = pts.len();
    if n < 2 {
        return 0.0;
    }
    let mut total = 0.0;
    for i in 0..n {
        total += hypot2(pts[i], pts[(i + 1) % n]);
    }
    total
}

pub fn point_in_loop(p: [f64; 2], pts: &[[f64; 2]]) -> bool {
    let n = pts.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let pi = pts[i];
        let pj = pts[j];
        if (pi[1] > p[1]) != (pj[1] > p[1]) {
            let x_cross = (pj[0] - pi[0]) * (p[1] - pi[1]) / (pj[1] - pi[1]) + pi[0];
            if p[0] < x_cross {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}
