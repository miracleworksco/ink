//! A region's rings triangulated in its plane: holes bridged, ears clipped, edges flipped toward Delaunay, on
//! exact orientation and incircle signs.

use ink_core::interval::I;
use std::collections::HashMap;

/// Edges flipped toward the Delaunay triangulation of `q`, `p` stretched (narrow across a bend) by a map keeping its
/// turn, keeping `fixed` (the rings'); each flip keeps both triangles turning `way` in `p`, so they still tile the rings.
pub(super) fn relax(p: &[[f64; 2]], q: &[[f64; 2]], mut tris: Vec<[usize; 3]>, fixed: &std::collections::HashSet<(usize, usize)>, way: f64) -> Vec<[usize; 3]> {
    let mut at: HashMap<(usize, usize), usize> = HashMap::new();
    for (k, t) in tris.iter().enumerate() {
        for e in 0..3 {
            if at.insert((t[e], t[(e + 1) % 3]), k).is_some() {
                return tris;
            }
        }
    }
    let mut todo: Vec<(usize, usize)> = at.keys().filter(|e| e.0 < e.1).copied().collect();
    todo.sort_unstable();
    let mut queued: std::collections::HashSet<(usize, usize)> = todo.iter().copied().collect();
    // Flips toward a Delaunay triangulation end within n² of them (each joins two points never joined since); a
    // region a few blocks long needs some 20 per triangle.
    let mut left = tris.len() * tris.len();
    while let Some((a, b)) = todo.pop() {
        queued.remove(&(a, b));
        if left == 0 {
            break;
        }
        if fixed.contains(&(a, b)) {
            continue;
        }
        let (Some(&t1), Some(&t2)) = (at.get(&(a, b)), at.get(&(b, a))) else { continue };
        let other = |t: [usize; 3], x: usize, y: usize| t.into_iter().find(|&k| k != x && k != y);
        let (Some(c), Some(d)) = (other(tris[t1], a, b), other(tris[t2], a, b)) else { continue };
        if !(incircle_sign(q[a], q[b], q[c], q[d]) * way > 0.0 && orient_sign(p[a], p[d], p[c]) * way > 0.0 && orient_sign(p[d], p[b], p[c]) * way > 0.0) {
            continue;
        }
        left -= 1;
        for e in [(a, b), (b, c), (c, a), (b, a), (a, d), (d, b)] {
            at.remove(&e);
        }
        (tris[t1], tris[t2]) = ([a, d, c], [d, b, c]);
        for (k, t) in [(t1, tris[t1]), (t2, tris[t2])] {
            for e in 0..3 {
                at.insert((t[e], t[(e + 1) % 3]), k);
            }
        }
        for (x, y) in [(a, c), (c, b), (b, d), (d, a)] {
            let e = (x.min(y), x.max(y));
            if queued.insert(e) {
                todo.push(e);
            }
        }
    }
    tris
}

/// Exact sign (-1, 0, +1) of `incircle(a, b, c, d)`: positive when `d` lies strictly inside the circle through
/// counterclockwise `a b c`. Uses outward-rounded interval fast path and falls back to exact Shewchuk
/// floating-point expansions so near-cocircular configurations have a consistent, antisymmetric sign and never cycle.
pub(super) fn incircle_sign(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    use ink_core::interval::{add_o, mul_o, sub_o};
    let r = |p: [f64; 2]| {
        let dx = sub_o(I::point(p[0]), I::point(d[0]));
        let dy = sub_o(I::point(p[1]), I::point(d[1]));
        let r2 = add_o(mul_o(dx, dx), mul_o(dy, dy));
        [dx, dy, r2]
    };
    let (ai, bi, ci) = (r(a), r(b), r(c));
    let t0 = mul_o(ai[0], sub_o(mul_o(bi[1], ci[2]), mul_o(bi[2], ci[1])));
    let t1 = mul_o(ai[1], sub_o(mul_o(bi[0], ci[2]), mul_o(bi[2], ci[0])));
    let t2 = mul_o(ai[2], sub_o(mul_o(bi[0], ci[1]), mul_o(bi[1], ci[0])));
    let det = add_o(sub_o(t0, t1), t2);
    if det.lo > 0.0 {
        return 1.0;
    }
    if det.hi < 0.0 {
        return -1.0;
    }
    incircle_exact_sign(a, b, c, d)
}

pub(super) fn orient_sign(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    use ink_core::interval::{mul_o, sub_o};
    let det = sub_o(
        mul_o(sub_o(I::point(b[0]), I::point(a[0])), sub_o(I::point(c[1]), I::point(a[1]))),
        mul_o(sub_o(I::point(b[1]), I::point(a[1])), sub_o(I::point(c[0]), I::point(a[0]))),
    );
    if det.lo > 0.0 {
        return 1.0;
    }
    if det.hi < 0.0 {
        return -1.0;
    }
    orient_exact_sign(a, b, c)
}

fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let x = a + b;
    let bv = x - a;
    let y = (a - (x - bv)) + (b - bv);
    (x, y)
}

fn two_prod(a: f64, b: f64) -> (f64, f64) {
    let x = a * b;
    let y = a.mul_add(b, -x);
    (x, y)
}

fn grow_expansion(e: &[f64], mut q: f64) -> Vec<f64> {
    let mut out = Vec::with_capacity(e.len() + 1);
    for &en in e {
        let (qn, h) = two_sum(q, en);
        q = qn;
        if h != 0.0 {
            out.push(h);
        }
    }
    if q != 0.0 || out.is_empty() {
        out.push(q);
    }
    out
}

fn expansion_sum(e: &[f64], f: &[f64]) -> Vec<f64> {
    let mut out = e.to_vec();
    for &x in f {
        out = grow_expansion(&out, x);
    }
    out
}

fn scale_expansion(e: &[f64], b: f64) -> Vec<f64> {
    if e.is_empty() || b == 0.0 {
        return vec![0.0];
    }
    let mut out = Vec::with_capacity(2 * e.len());
    let (mut q, hh) = two_prod(e[0], b);
    if hh != 0.0 {
        out.push(hh);
    }
    for &en in &e[1..] {
        let (t1, t0) = two_prod(en, b);
        let (q1, h1) = two_sum(q, t0);
        if h1 != 0.0 {
            out.push(h1);
        }
        let (q2, h2) = two_sum(t1, q1);
        if h2 != 0.0 {
            out.push(h2);
        }
        q = q2;
    }
    if q != 0.0 || out.is_empty() {
        out.push(q);
    }
    out
}

fn expansion_mul(e: &[f64], f: &[f64]) -> Vec<f64> {
    let mut acc = vec![0.0];
    for &x in f {
        acc = expansion_sum(&acc, &scale_expansion(e, x));
    }
    acc
}

fn expansion_neg(e: &[f64]) -> Vec<f64> {
    e.iter().map(|&x| -x).collect()
}

fn expansion_sign(e: &[f64]) -> f64 {
    for &x in e.iter().rev() {
        if x > 0.0 {
            return 1.0;
        }
        if x < 0.0 {
            return -1.0;
        }
    }
    0.0
}

fn exact_scale(pts: &[[f64; 2]]) -> Option<f64> {
    let max_abs = pts.iter().flat_map(|p| p.iter()).map(|x| x.abs()).fold(0.0f64, f64::max);
    if !max_abs.is_finite() || max_abs == 0.0 {
        return None;
    }
    let exp = ((max_abs.to_bits() >> 52) & 0x7ff) as i32 - 1023;
    if exp.abs() > 900 {
        return None;
    }
    Some(f64::from_bits(((1023 - exp) as u64) << 52))
}

fn exact_diff(a: f64, b: f64) -> Vec<f64> {
    let (hi, lo) = two_sum(a, -b);
    if lo == 0.0 { vec![hi] } else { vec![lo, hi] }
}

fn orient_exact_sign(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    let Some(s) = exact_scale(&[a, b, c]) else { return 0.0 };
    let (ax, ay, bx, by, cx, cy) = (a[0] * s, a[1] * s, b[0] * s, b[1] * s, c[0] * s, c[1] * s);
    let p1 = expansion_mul(&exact_diff(bx, ax), &exact_diff(cy, ay));
    let p2 = expansion_mul(&exact_diff(by, ay), &exact_diff(cx, ax));
    expansion_sign(&expansion_sum(&p1, &expansion_neg(&p2)))
}

fn incircle_exact_sign(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    let Some(s) = exact_scale(&[a, b, c, d]) else { return 0.0 };
    let row = |p: [f64; 2]| {
        let dx = exact_diff(p[0] * s, d[0] * s);
        let dy = exact_diff(p[1] * s, d[1] * s);
        let r2 = expansion_sum(&expansion_mul(&dx, &dx), &expansion_mul(&dy, &dy));
        (dx, dy, r2)
    };
    let (ax, ay, ar) = row(a);
    let (bx, by, br) = row(b);
    let (cx, cy, cr) = row(c);
    let det2 = |u1: &[f64], u2: &[f64], v1: &[f64], v2: &[f64]| expansion_sum(&expansion_mul(u1, v2), &expansion_neg(&expansion_mul(u2, v1)));
    let m0 = det2(&by, &br, &cy, &cr);
    let m1 = det2(&bx, &br, &cx, &cr);
    let m2 = det2(&bx, &by, &cx, &cy);
    let det = expansion_sum(&expansion_sum(&expansion_mul(&ax, &m0), &expansion_neg(&expansion_mul(&ay, &m1))), &expansion_mul(&ar, &m2));
    expansion_sign(&det)
}

/// Twice the signed area of triangle a b c.
fn orient(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> f64 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

pub(super) fn simple(p: &[[f64; 2]], rings: &[Vec<usize>]) -> bool {
    let sides: Vec<(usize, usize, [f64; 2], [f64; 2])> =
        rings.iter().enumerate().flat_map(|(r, ring)| (0..ring.len()).map(move |k| (r, k, p[ring[k]], p[ring[(k + 1) % ring.len()]]))).collect();
    let s = sides.iter().map(|(_, _, a, b)| (a[0] - b[0]).abs().max((a[1] - b[1]).abs())).fold(0.0f64, f64::max);
    if !(s > 0.0 && s.is_finite()) {
        return false;
    }
    let key = |q: [f64; 2]| [(q[0] / s).floor() as i64, (q[1] / s).floor() as i64];
    let mut near: HashMap<[i64; 2], Vec<usize>> = HashMap::new();
    for (k, (_, _, a, b)) in sides.iter().enumerate() {
        let (a, b) = (key(*a), key(*b));
        for x in a[0].min(b[0])..=a[0].max(b[0]) {
            for y in a[1].min(b[1])..=a[1].max(b[1]) {
                near.entry([x, y]).or_default().push(k);
            }
        }
    }
    let meet = |(a, b): ([f64; 2], [f64; 2]), (c, d): ([f64; 2], [f64; 2])| {
        let (o1, o2, o3, o4) = (orient(a, b, c), orient(a, b, d), orient(c, d, a), orient(c, d, b));
        if o1 * o2 < 0.0 && o3 * o4 < 0.0 {
            return true;
        }
        let on = |o: f64, a: [f64; 2], b: [f64; 2], q: [f64; 2]| o == 0.0 && q[0] >= a[0].min(b[0]) && q[0] <= a[0].max(b[0]) && q[1] >= a[1].min(b[1]) && q[1] <= a[1].max(b[1]);
        on(o1, a, b, c) || on(o2, a, b, d) || on(o3, c, d, a) || on(o4, c, d, b)
    };
    near.values().all(|ks| {
        ks.iter().enumerate().all(|(x, &i)| {
            ks[x + 1..].iter().all(|&j| {
                let ((ri, ki, a, b), (rj, kj, c, d)) = (sides[i], sides[j]);
                let n = rings[ri].len();
                if ri == rj && (ki + 1) % n == kj {
                    orient(a, b, d) != 0.0 || (b[0] - a[0]) * (d[0] - b[0]) + (b[1] - a[1]) * (d[1] - b[1]) > 0.0
                } else if ri == rj && (kj + 1) % n == ki {
                    orient(c, d, b) != 0.0 || (d[0] - c[0]) * (b[0] - d[0]) + (d[1] - c[1]) * (b[1] - d[1]) > 0.0
                } else {
                    !meet((a, b), (c, d))
                }
            })
        })
    })
}

/// Holes joined by bridges (Eberly, Triangulation by Ear Clipping, 2002).
pub(super) fn bridge(p: &[[f64; 2]], mut poly: Vec<usize>, mut holes: Vec<Vec<usize>>) -> Option<Vec<usize>> {
    let far = |r: &[usize]| (0..r.len()).max_by(|&a, &b| p[r[a]][0].total_cmp(&p[r[b]][0]).then(p[r[b]][1].total_cmp(&p[r[a]][1]))).unwrap();
    holes.sort_by(|a, b| p[b[far(b)]][0].total_cmp(&p[a[far(a)]][0]));
    for hole in holes {
        let m = far(&hole);
        let mp = p[hole[m]];
        let n = poly.len();
        let mut best: Option<(f64, usize)> = None;
        for i in 0..n {
            let (a, b) = (p[poly[i]], p[poly[(i + 1) % n]]);
            if (a[1] - mp[1]) * (b[1] - mp[1]) > 0.0 || a[1] == b[1] {
                continue;
            }
            let x = a[0] + (mp[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
            if x >= mp[0] && best.is_none_or(|(bx, _)| x < bx) {
                best = Some((x, i));
            }
        }
        let (x, i) = best?;
        let ray = [x, mp[1]];
        let mut pick = if p[poly[i]][0] >= p[poly[(i + 1) % n]][0] { i } else { (i + 1) % n };
        if p[poly[pick]] != ray {
            let tri = [mp, ray, p[poly[pick]]];
            let sign = orient(tri[0], tri[1], tri[2]).signum();
            let angle = |q: [f64; 2]| ((q[1] - mp[1]).abs()).atan2(q[0] - mp[0]);
            let mut least = angle(p[poly[pick]]);
            for (k, &q) in poly.iter().enumerate() {
                let q = p[q];
                let inside = (0..3).all(|e| orient(tri[e], tri[(e + 1) % 3], q) * sign >= 0.0);
                if k != pick && inside && q != mp && angle(q) < least {
                    (pick, least) = (k, angle(q));
                }
            }
        }
        let mut joined = Vec::with_capacity(n + hole.len() + 2);
        joined.extend_from_slice(&poly[..=pick]);
        joined.extend(hole[m..].iter().chain(&hole[..=m]));
        joined.extend_from_slice(&poly[pick..]);
        poly = joined;
    }
    Some(poly)
}

pub(super) fn ear_clip(p: &[[f64; 2]], poly: &[usize], way: f64) -> Option<Vec<[usize; 3]>> {
    let n = poly.len();
    let at = |k: usize| p[poly[k]];
    let (mut prev, mut next): (Vec<usize>, Vec<usize>) = ((0..n).map(|k| (k + n - 1) % n).collect(), (0..n).map(|k| (k + 1) % n).collect());
    let convex = |a: usize, b: usize, c: usize| orient(at(a), at(b), at(c)) * way > 0.0;
    let mut reflex: std::collections::BTreeSet<usize> = (0..n).filter(|&k| !convex(prev[k], k, next[k])).collect();
    let ear = |prev: &[usize], next: &[usize], reflex: &std::collections::BTreeSet<usize>, k: usize| {
        let (a, c) = (prev[k], next[k]);
        let corners = [at(a), at(k), at(c)];
        convex(a, k, c)
            && !reflex.iter().any(|&q| {
                let pq = at(q);
                !corners.contains(&pq) && {
                    let (o1, o2, o3) = (orient(corners[0], corners[1], pq) * way, orient(corners[1], corners[2], pq) * way, orient(corners[2], corners[0], pq) * way);
                    o1 >= 0.0 && o2 >= 0.0 && o3 >= 0.0
                }
            })
    };
    let mut out = Vec::with_capacity(n.saturating_sub(2));
    let (mut left, mut k, mut tried) = (n, 0, 0);
    while left > 3 {
        if tried > left {
            return None;
        }
        if ear(&prev, &next, &reflex, k) {
            let (a, c) = (prev[k], next[k]);
            out.push([poly[a], poly[k], poly[c]]);
            next[a] = c;
            prev[c] = a;
            reflex.remove(&k);
            left -= 1;
            for q in [a, c] {
                if convex(prev[q], q, next[q]) {
                    reflex.remove(&q);
                } else {
                    reflex.insert(q);
                }
            }
            tried = 0;
            k = a;
        } else {
            tried += 1;
            k = next[k];
        }
    }
    if !convex(prev[k], k, next[k]) {
        return None;
    }
    out.push([poly[prev[k]], poly[k], poly[next[k]]]);
    Some(out)
}
