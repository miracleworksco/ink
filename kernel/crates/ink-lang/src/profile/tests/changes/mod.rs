//! Drafted profiles whose section changes within their span: each checked against
//! its sections worked out by hand (half-planes clipped, or the shape drawn as it
//! is past the change), not by the trim the builder takes.
use super::*;

mod arcs;
mod pinch;

/// The convex section n.p <= k + s z of each wall (outward unit n), clipped from a
/// large square: None where it is empty.
fn clipped(walls: &[(P, f64, f64)], z: f64) -> Option<Vec<[f64; 3]>> {
    let mut poly: Vec<P> = vec![[-1e3, -1e3], [1e3, -1e3], [1e3, 1e3], [-1e3, 1e3]];
    for &(n, k, s) in walls {
        let off = |p: P| dot(n, p) - (k + s * z);
        let mut out = Vec::new();
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            let (fa, fb) = (off(a), off(b));
            if fa <= 0.0 {
                out.push(a);
            }
            if (fa < 0.0) != (fb < 0.0) && fa != fb {
                out.push(add(a, mul(sub(b, a), fa / (fa - fb))));
            }
        }
        poly = out;
    }
    let area: f64 = (0..poly.len()).map(|i| cross(poly[i], poly[(i + 1) % poly.len()])).sum();
    (poly.len() >= 3 && area > 1e-9).then(|| poly.into_iter().map(|p| [p[0], p[1], 0.0]).collect())
}

/// A wall through a and b (the profile running a to b), leaning out by `draft` degrees.
fn wall(a: P, b: P, draft: f64) -> (P, f64, f64) {
    let n = right(a, b);
    (n, dot(n, a), draft.to_radians().tan())
}

/// The field against the section at height z (None: empty there), within the
/// polygon's allowance: its sign beyond the allowance, and never over the
/// distance. Probes beside each edge at every scale, and on a grid over `area`.
fn holds(f: &impl Fn([f64; 3]) -> f64, sec: Option<&[[f64; 3]]>, z: f64, allow: f64, area: (P, P), what: &str) {
    let probe = |x: f64, y: f64| {
        let v = f([x, y, z]);
        match sec {
            None => assert!(v > -allow, "{what} at z = {z}: inside an empty section at ({x}, {y}): {v}"),
            Some(s) => {
                let d = exact(s, x, y);
                assert!(d.abs() <= allow || (v < 0.0) == (d < 0.0), "{what} at z = {z}: sign at ({x}, {y}): {v} against {d}");
                assert!(v.abs() <= d.abs() + allow, "{what} at z = {z}: over the distance at ({x}, {y}): {v} against {d}");
            }
        }
    };
    if let Some(s) = sec {
        probe_edges(s, 16, &[1e-6, 1e-4, 1e-2, 1.0], 1.0, probe);
    }
    let (lo, hi) = area;
    for i in 0..=30 {
        for j in 0..=30 {
            probe(lo[0] + (hi[0] - lo[0]) * i as f64 / 30.0, lo[1] + (hi[1] - lo[1]) * j as f64 / 30.0);
        }
    }
}

/// The field is 1-Lipschitz in 3D, through and across its changes.
fn lipschitz(f: &impl Fn([f64; 3]) -> f64, lo: [f64; 3], hi: [f64; 3], seed: u64, what: &str) {
    lipschitz_n(f, lo, hi, seed, 4000, what);
}

fn lipschitz_n(f: &impl Fn([f64; 3]) -> f64, lo: [f64; 3], hi: [f64; 3], seed: u64, count: usize, what: &str) {
    let mut rng = Rng(seed);
    for _ in 0..count {
        let p: [f64; 3] = std::array::from_fn(|k| rng.range(lo[k], hi[k]));
        let r = 10f64.powf(rng.range(-6.0, 0.5));
        let q: [f64; 3] = std::array::from_fn(|k| p[k] + rng.range(-r, r));
        let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt();
        assert!((f(p) - f(q)).abs() <= d * (1.0 + 1e-9) + 1e-12, "{what}: not 1-Lipschitz from {p:?} to {q:?}: {} {}", f(p), f(q));
    }
}

/// Heights through a span, and each change's height and either side of it at
/// every scale.
fn heights(z0: f64, z1: f64, changes: &[f64]) -> Vec<f64> {
    let mut zs: Vec<f64> = (0..=24).map(|i| z0 + (z1 - z0) * i as f64 / 24.0).collect();
    for &c in changes {
        zs.push(c);
        for e in [1e-9, 1e-6, 1e-3, 1e-1] {
            zs.extend([c - e, c + e]);
        }
    }
    zs
}

/// Where a refusal says a trimmed edge comes back.
fn back_at(e: &str) -> f64 {
    e.split("comes back at z = ").nth(1).and_then(|s| s.split(':').next()).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{e}"))
}

/// Where a refusal says an edge vanishes.
fn vanish_at(e: &str) -> f64 {
    e.split("vanishes at z = ").nth(1).and_then(|s| s.split(',').next()).and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("{e}"))
}

#[test]
fn a_trapezoid_drafted_to_a_triangle_closes_at_its_apex() {
    // Its top edge vanishes at z = 1.2, and the triangle left closes at (0, 0, 6).
    let pts = [[-10.0, 0.0], [10.0, 0.0], [2.0, 6.0], [-2.0, 6.0]];
    let drafts = [0.0, -45.0, 0.0, -45.0];
    let src = drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, -1.0, 8.0);
    let f = field(&src);
    let walls: Vec<_> = (0..4).map(|i| wall(pts[i], pts[(i + 1) % 4], drafts[i])).collect();
    let allow = 100.0 * allowance(&pts.map(|p| [p[0], p[1]]));
    for z in heights(-2.0, 9.0, &[1.2, 6.0]) {
        let sec = clipped(&walls, z.max(-1.0));
        holds(&f, sec.as_deref(), z, allow, ([-12.0, -2.0], [12.0, 8.0]), "trapezoid");
    }
    for z in [6.0 + 1e-6, 6.5, 8.0, 20.0] {
        let v = f([0.0, 0.0, z]);
        assert!(v > 0.0 && v <= z - 6.0 + allow, "past the apex, at z = {z}: {v}");
    }
    // No seam where the top edge vanishes: the depth there is the walls'.
    for z in [1.2 - 1e-6, 1.2, 1.2 + 1e-6] {
        let p = [0.0, 3.0, z];
        let depth = walls.iter().map(|&(n, k, s)| k + s * z - dot(n, [p[0], p[1]])).fold(f64::MAX, f64::min) / 2f64.sqrt().max(1.0);
        assert!(f(p) <= -0.9 * depth, "the depth at {p:?}: {} against {depth}", f(p));
    }
    lipschitz(&f, [-12.0, -2.0, -2.0], [12.0, 8.0, 9.0], 3, "trapezoid");
}

#[test]
fn a_rectangle_drafted_in_closes_on_a_ridge() {
    let pts = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [0.0, 4.0]];
    let src = drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &[-45.0; 4], 0.0, 5.0);
    let f = field(&src);
    let walls: Vec<_> = (0..4).map(|i| wall(pts[i], pts[(i + 1) % 4], -45.0)).collect();
    let allow = 100.0 * allowance(&pts);
    for z in heights(-1.0, 6.0, &[2.0]) {
        holds(&f, clipped(&walls, z.max(0.0)).as_deref(), z, allow, ([-1.0, -1.0], [11.0, 5.0]), "ridge");
    }
    lipschitz(&f, [-1.0, -1.0, -1.0], [11.0, 5.0, 6.0], 5, "ridge");
}

#[test]
fn a_chamfer_drafted_to_nothing_leaves_a_square_corner() {
    // claims.rs's trim: the chamfer (0, -1)-(-1, 0) leans out at 45 degrees and
    // vanishes at z = 1/sqrt 2, leaving the corner (0, 0).
    let pts = [[-10.0, -10.0], [0.0, -10.0], [0.0, -1.0], [-1.0, 0.0], [-3.0, 0.0], [-3.0, -2.0], [-7.0, -2.0], [-7.0, 0.0], [-10.0, 0.0]];
    let drafts = [0.0, 0.0, 45.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, 0.0, 1.0));
    let gone = std::f64::consts::FRAC_1_SQRT_2;
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let z = z.clamp(0.0, 1.0);
        let mut s: Vec<P> = pts.to_vec();
        if z < gone {
            let c = 1.0 - z * 2f64.sqrt();
            (s[2], s[3]) = ([0.0, -c], [-c, 0.0]);
        } else {
            s.splice(2..4, [[0.0, 0.0]]);
        }
        s.into_iter().map(|p| [p[0], p[1], 0.0]).collect()
    };
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 1.5, &[gone]) {
        holds(&f, Some(&sec(z)), z, allow, ([-11.0, -11.0], [1.0, 1.0]), "chamfer");
    }
    lipschitz(&f, [-11.0, -11.0, -0.5], [1.0, 1.0, 1.5], 7, "chamfer");
}

#[test]
fn a_notch_drafted_shut_leaves_the_rectangle() {
    // The notch's floor (6, 8)-(4, 8) leans out at 45 degrees: at z = 2 it
    // reaches the top, its sides vanish, and the top is whole past there.
    let pts = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [6.0, 10.0], [6.0, 8.0], [4.0, 8.0], [4.0, 10.0], [0.0, 10.0]];
    let drafts = [0.0, 0.0, 0.0, 0.0, 45.0, 0.0, 0.0, 0.0];
    let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, -1.0, 3.0));
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let z = z.clamp(-1.0, 3.0);
        let s: Vec<P> =
            if z < 2.0 { pts.iter().map(|&p| if p[1] == 8.0 { [p[0], 8.0 + z] } else { p }).collect() } else { vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]] };
        s.into_iter().map(|p| [p[0], p[1], 0.0]).collect()
    };
    let allow = 100.0 * allowance(&pts);
    for z in heights(-1.5, 3.5, &[2.0]) {
        holds(&f, Some(&sec(z)), z, allow, ([-1.0, -1.0], [11.0, 11.0]), "notch");
    }
    lipschitz(&f, [-1.0, -1.0, -1.5], [11.0, 11.0, 3.5], 11, "notch");
}

#[test]
fn a_v_notch_drafted_shut_leaves_the_rectangle() {
    // The notch's floor vanishes at z = 1 (its sides meeting), then the V left
    // closes at z = 3, where its sides vanish on the top.
    let pts = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [7.0, 10.0], [6.0, 7.0], [4.0, 7.0], [3.0, 10.0], [0.0, 10.0]];
    let side = (3.0 / 10f64.sqrt()).atan().to_degrees();
    let drafts = [0.0, 0.0, 0.0, side, 0.0, side, 0.0, 0.0];
    let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, 0.0, 4.0));
    // The V's sides move along x at 1 a unit of z: its floor (2 wide) vanishes at
    // z = 1, and the point they meet at, (5, 7 + 3 (z - 1)), reaches the top at 2.
    let sec = |z: f64| -> Vec<[f64; 3]> {
        let z = z.clamp(0.0, 4.0);
        let s: Vec<P> = if z < 1.0 {
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [7.0 - z, 10.0], [6.0 - z, 7.0], [4.0 + z, 7.0], [3.0 + z, 10.0], [0.0, 10.0]]
        } else if z < 2.0 {
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [7.0 - z, 10.0], [5.0, 7.0 + 3.0 * (z - 1.0)], [3.0 + z, 10.0], [0.0, 10.0]]
        } else {
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
        };
        s.into_iter().map(|p| [p[0], p[1], 0.0]).collect()
    };
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 4.5, &[1.0, 2.0]) {
        holds(&f, Some(&sec(z)), z, allow, ([-1.0, -1.0], [11.0, 11.0]), "V notch");
    }
    lipschitz(&f, [-1.0, -1.0, -0.5], [11.0, 11.0, 4.5], 13, "V notch");
}

#[test]
fn an_arc_corner_drafted_to_nothing_leaves_it_sharp() {
    // A quarter-circle corner of radius 2 about (3, -3), every wall leaning in at
    // 45 degrees: the arc shrinks to its centre at z = 2, the corner sharp past
    // there, and the square closes at its apex (0, 0, 5).
    let q = (std::f64::consts::PI / 8.0).tan();
    let pts = [[-5.0, -5.0, 0.0, 0.0], [3.0, -5.0, q, 0.0], [5.0, -3.0, 0.0, 0.0], [5.0, 5.0, 0.0, 0.0], [-5.0, 5.0, 0.0, 0.0]];
    let f = field(&drafted_src(&pts, &[-45.0; 5], 0.0, 6.0));
    let sec = |z: f64| -> Option<Vec<[f64; 3]>> {
        let z = z.clamp(0.0, 6.0);
        let h = 5.0 - z;
        if h <= 0.0 {
            return None;
        }
        Some(if z < 2.0 { vec![[-h, -h, 0.0], [3.0, -h, q], [h, -3.0, 0.0], [h, h, 0.0], [-h, h, 0.0]] } else { vec![[-h, -h, 0.0], [h, -h, 0.0], [h, h, 0.0], [-h, h, 0.0]] })
    };
    let allow = 100.0 * allowance(&[[-5.0, -5.0], [5.0, 5.0]]);
    for z in heights(-0.5, 6.5, &[2.0, 5.0]) {
        holds(&f, sec(z).as_deref(), z, allow, ([-6.0, -6.0], [6.0, 6.0]), "arc corner");
    }
    lipschitz(&f, [-6.0, -6.0, -0.5], [6.0, 6.0, 6.5], 17, "arc corner");
}

#[test]
fn a_section_pinching_in_two_is_refused() {
    // Two squares joined by a neck whose walls lean in: they meet at z = 0.5,
    // where the section would part in two.
    let src = "(polygon (vec (vec 0 0) (vec 4 0) (vec 4 1.5) (vec 6 1.5) (vec 6 0) (vec 10 0) (vec 10 4) (vec 6 4) (vec 6 2.5) (vec 4 2.5) (vec 4 4) (vec 0 4)) (vec 0 0 -45 0 0 0 0 0 -45 0 0 0) 0 1)";
    let e = refused(src).expect("refused");
    assert!(e.contains("crosses itself") && e.contains("at z = 0.4999"), "{e}");
}

#[test]
fn a_change_the_builder_cannot_cut_is_refused_saying_where() {
    // A rounded corner beside the edge that vanishes.
    let e = refused("(polygon (vec (vec -10 0) (vec 10 0) (vec 2 6 0 1) (vec -2 6)) (vec 0 -45 0 -45) 0 3)").expect("refused");
    assert!(e.contains("vanishes at z = ") && e.contains("rounded corner"), "{e}");
    // The section closing before its span begins.
    let e = refused("(polygon (vec (vec 0 0) (vec 10 0) (vec 10 4) (vec 0 4)) -45 3 5)").expect("refused");
    assert!(e.contains("closes at z = ") && e.contains("outside its span"), "{e}");
}

#[test]
fn a_section_closing_on_a_ridge_or_a_point_ends_the_polygon_there() {
    // A bar whose long walls lean in at 10 degrees: they meet at z = 0.5 / tan 10.
    let bar = [[0.0, 0.0], [10.0, 0.0], [10.0, 1.0], [0.0, 1.0]];
    let drafts = [-10.0, 0.0, -10.0, 0.0];
    let f = field(&drafted_src(&bar.map(|p| [p[0], p[1], 0.0, 0.0]), &drafts, 0.0, 10.0));
    let walls: Vec<_> = (0..4).map(|i| wall(bar[i], bar[(i + 1) % 4], drafts[i])).collect();
    let ridge = 0.5 / 10f64.to_radians().tan();
    for z in heights(-1.0, 10.0, &[ridge]) {
        holds(&f, clipped(&walls, z.max(0.0)).as_deref(), z, 100.0 * allowance(&bar), ([-1.0, -1.0], [11.0, 2.0]), "bar");
    }
    // A triangle whose upright wall leans in as z falls: it closes on its far
    // corner just inside its span's start, and is empty below.
    let pts = [[13.752523, -6.746875, 0.004319, 0.0], [14.516837, -6.502706, 0.0, 0.0], [14.516837, -6.746875, 0.0, 0.0]];
    let drafts = [0.0, 34.051877, 0.0];
    let (z0, z1) = (-1.130933, 1.130933);
    let f = field(&drafted_src(&pts, &drafts, z0, z1));
    let w = drafted_walls(&pts, &drafts);
    let shut = -0.764314 / 34.051877f64.to_radians().tan();
    let allow = 100.0 * allowance(&pts);
    for z in heights(z0 - 0.5, z1 + 0.5, &[shut]) {
        let sec = w.solve(z.min(z1)).ok().map(|s| s.0).filter(|_| z > shut + 1e-6);
        if sec.is_some() || z < shut - 1e-6 {
            holds(&f, sec.as_deref(), z, allow, ([13.6, -6.9], [14.7, -6.4]), "triangle");
        }
    }
}

#[test]
fn convex_profiles_drafted_through_their_changes_are_their_walls_half_planes() {
    use rayon::prelude::*;
    let mut rng = Rng(29);
    let cases: Vec<(Vec<P>, Vec<f64>)> = (0..400)
        .map(|_| {
            let n = 3 + (rng.f() * 6.0) as usize;
            let mut a: Vec<f64> = (0..n).map(|_| rng.range(0.0, std::f64::consts::TAU)).collect();
            a.sort_by(f64::total_cmp);
            let r = rng.range(4.0, 12.0);
            let pts = a.iter().map(|t| [r * t.cos() + rng.range(-0.5, 0.5), r * t.sin()]).collect();
            let drafts = (0..n).map(|_| if rng.f() < 0.2 { rng.range(0.0, 20.0) } else { rng.range(-50.0, -5.0) }).collect();
            (pts, drafts)
        })
        .filter(|(p, _): &(Vec<P>, Vec<f64>)| {
            let n = p.len();
            (0..n).all(|i| cross(sub(p[(i + 1) % n], p[i]), sub(p[(i + 2) % n], p[(i + 1) % n])) > 1.0)
        })
        .collect();
    let built: Vec<Result<usize, String>> = cases
        .par_iter()
        .enumerate()
        .map(|(k, (p, d))| {
            let n = p.len();
            let pts: Vec<[f64; 4]> = p.iter().map(|q| [q[0], q[1], 0.0, 0.0]).collect();
            let src = drafted_src(&pts, d, -1.0, 20.0);
            let f = try_field(&src).map_err(|e| format!("{k}: {}: {src}", e.message))?;
            let walls: Vec<_> = (0..n).map(|i| wall(p[i], p[(i + 1) % n], d[i])).collect();
            let allow = 100.0 * allowance(p);
            let mut kinds = 0;
            let mut last = n;
            for i in 0..=60 {
                let z = -1.5 + 21.5 * i as f64 / 60.0;
                let sec = clipped(&walls, z.max(-1.0));
                let now = sec.as_ref().map_or(0, Vec::len);
                kinds += usize::from(now != last);
                last = now;
                holds(&f, sec.as_deref(), z, allow, ([-14.0, -14.0], [14.0, 14.0]), &format!("convex {k}"));
            }
            Ok(kinds)
        })
        .collect();
    let refused: Vec<&String> = built.iter().filter_map(|r| r.as_ref().err()).collect();
    let changes: usize = built.iter().filter_map(|r| r.as_ref().ok()).sum();
    assert!(cases.len() >= 20 && refused.is_empty(), "{} of {} refused: {refused:#?}", refused.len(), cases.len());
    assert!(changes >= 2 * cases.len(), "the sections change {changes} times over {} profiles", cases.len());
}

/// The section at z of a profile of straight walls, its edges trimmed where they
/// vanish, from z = 0: each edge's length is linear in z between trims, so each
/// trim is at its root. None where it has closed.
fn marched(walls: &[(P, f64, f64)], z: f64) -> Option<Vec<[f64; 3]>> {
    let corners = |live: &[usize], h: f64| -> Vec<P> {
        let m = live.len();
        (0..m)
            .map(|a| {
                let ((n1, k1, s1), (n2, k2, s2)) = (walls[live[(a + m - 1) % m]], walls[live[a]]);
                let (k1, k2, det) = (k1 + s1 * h, k2 + s2 * h, cross(n1, n2));
                [(k1 * n2[1] - k2 * n1[1]) / det, (n1[0] * k2 - n2[0] * k1) / det]
            })
            .collect()
    };
    let lengths = |live: &[usize], h: f64| -> Vec<f64> {
        let c = corners(live, h);
        (0..live.len()).map(|a| dot(sub(c[(a + 1) % c.len()], c[a]), [-walls[live[a]].0[1], walls[live[a]].0[0]])).collect()
    };
    let (mut live, mut h): (Vec<usize>, f64) = ((0..walls.len()).collect(), 0.0);
    loop {
        if live.len() < 3 {
            return None;
        }
        let (l0, l1) = (lengths(&live, h), lengths(&live, z));
        let roots: Vec<Option<f64>> = (0..live.len()).map(|a| (l1[a] <= 0.0).then(|| h + (z - h) * l0[a] / (l0[a] - l1[a]))).collect();
        let first = roots.iter().flatten().map(|r| (r - h).abs()).fold(f64::MAX, f64::min);
        if first == f64::MAX {
            break;
        }
        live = (0..live.len()).filter(|&a| roots[a].is_none_or(|r| (r - h).abs() > first + 1e-9)).map(|a| live[a]).collect();
        h += (z - h).signum() * first;
    }
    let c = corners(&live, z);
    let area: f64 = (0..c.len()).map(|a| cross(sub(c[a], c[0]), sub(c[(a + 1) % c.len()], c[0]))).sum();
    (area > 0.0).then(|| c.into_iter().map(|p| [p[0], p[1], 0.0]).collect())
}

#[test]
fn profiles_drafted_through_their_changes_are_their_sections_trimmed() {
    use rayon::prelude::*;
    let mut rng = Rng(31);
    let cases: Vec<(Vec<P>, Vec<f64>)> = (0..160)
        .map(|_| {
            let n = 5 + (rng.f() * 6.0) as usize;
            let a: Vec<f64> = (0..n).map(|i| (i as f64 + rng.range(0.1, 0.9)) * std::f64::consts::TAU / n as f64).collect();
            let pts = a.iter().map(|t| mul([t.cos(), t.sin()], rng.range(5.0, 12.0))).collect();
            let drafts = (0..n).map(|_| rng.range(-60.0, 60.0)).collect();
            (pts, drafts)
        })
        .collect();
    let built: Vec<Result<usize, String>> = cases
        .par_iter()
        .enumerate()
        .map(|(k, (p, d))| {
            let n = p.len();
            let pts: Vec<[f64; 4]> = p.iter().map(|q| [q[0], q[1], 0.0, 0.0]).collect();
            let src = drafted_src(&pts, d, -6.0, 6.0);
            let f = try_field(&src).map_err(|e| format!("{k}: {}: {src}", e.message))?;
            let walls: Vec<_> = (0..n).map(|i| wall(p[i], p[(i + 1) % n], d[i])).collect();
            let allow = 100.0 * allowance(p);
            let mut changes = 0;
            let mut last = n;
            for i in 0..=30 {
                let z = -6.5 + 13.0 * i as f64 / 30.0;
                let sec = marched(&walls, z.clamp(-6.0, 6.0));
                let now = sec.as_ref().map_or(0, Vec::len);
                changes += usize::from(now != last);
                last = now;
                holds(&f, sec.as_deref(), z, allow, ([-16.0, -16.0], [16.0, 16.0]), &format!("profile {k}: {src}"));
            }
            lipschitz_n(&f, [-16.0, -16.0, -7.0], [16.0, 16.0, 7.0], k as u64 + 1, 300, &format!("profile {k}: {src}"));
            Ok(changes)
        })
        .collect();
    let changed = built.iter().flatten().filter(|&&c| c > 0).count();
    let ok = built.iter().flatten().count();
    // Two of these pinch off (walls not side by side meet), and in three a wall
    // trimmed between convex joins cuts the corner its neighbours left again, as in
    // a_straight_wall_trimmed_before_its_neighbour_is_watched_past_it: each refused,
    // and nothing else is.
    let refused: Vec<&String> = built.iter().filter_map(|r| r.as_ref().err()).collect();
    assert!(refused.iter().all(|e| e.contains("crosses itself") || e.contains("comes back at z = ")), "{refused:#?}");
    assert!(changed >= 140 && ok >= 150, "{ok} of {} built, {changed} of them changing: {refused:#?}", cases.len());
}

/// A convex section's corners (counter-clockwise, sharp) with those `round`
/// rounded to radius r: each a tangent arc between its edges.
fn rounded(c: &[P], round: &[usize], r: f64) -> Vec<[f64; 3]> {
    let n = c.len();
    let mut out = Vec::new();
    for i in 0..n {
        let (a, p, b) = (c[(i + n - 1) % n], c[i], c[(i + 1) % n]);
        if !round.contains(&i) {
            out.push([p[0], p[1], 0.0]);
            continue;
        }
        let (u, v) = (unit(sub(a, p)), unit(sub(b, p)));
        let half = cross(v, u).atan2(dot(u, v)).abs() / 2.0;
        let back = r / half.tan();
        let turn = std::f64::consts::PI - 2.0 * half;
        let (t0, t1) = (add(p, mul(u, back)), add(p, mul(v, back)));
        out.push([t0[0], t0[1], (turn / 4.0).tan()]);
        out.push([t1[0], t1[1], 0.0]);
    }
    out
}

#[test]
fn rounds_and_arcs_away_from_a_change_are_kept_through_it() {
    // The trapezoid, its base corners rounded: its top still vanishes at z = 1.2
    // (and its rounds meet past z = 3.3, where the span stops short of them).
    let pts = [[-10.0, 0.0], [10.0, 0.0], [2.0, 6.0], [-2.0, 6.0]];
    let drafts = [0.0, -45.0, 0.0, -45.0];
    let src = "(polygon (vec (vec -10 0 0 1.5) (vec 10 0 0 1.5) (vec 2 6) (vec -2 6)) (vec 0 -45 0 -45) 0 3)";
    let f = field(src);
    let walls: Vec<_> = (0..4).map(|i| wall(pts[i], pts[(i + 1) % 4], drafts[i])).collect();
    let allow = 100.0 * allowance(&pts);
    for z in heights(-0.5, 3.5, &[1.2]) {
        let c: Vec<P> = clipped(&walls, z.clamp(0.0, 3.0)).unwrap().iter().map(|p| [p[0], p[1]]).collect();
        let bottom: Vec<usize> = (0..c.len()).filter(|&i| c[i][1].abs() < 1e-9).collect();
        holds(&f, Some(&rounded(&c, &bottom, 1.5)), z, allow, ([-12.0, -2.0], [12.0, 8.0]), "rounded trapezoid");
    }
    lipschitz(&f, [-12.0, -2.0, -0.5], [12.0, 8.0, 3.5], 19, "rounded trapezoid");
    // A slot, its ends half circles, every wall leaning in at 45 degrees: it
    // closes on the ridge from (-5, 0) to (5, 0) at z = 2.
    let f = field("(polygon (vec (vec -5 -2) (vec 5 -2 1) (vec 5 2) (vec -5 2 1)) -45 0 3)");
    for z in heights(-0.5, 3.5, &[2.0]) {
        let h = 2.0 - z.max(0.0);
        let sec = (h > 0.0).then(|| vec![[-5.0, -h, 0.0], [5.0, -h, 1.0], [5.0, h, 0.0], [-5.0, h, 1.0]]);
        holds(&f, sec.as_deref(), z, 100.0 * allowance(&[[-7.0, -2.0], [7.0, 2.0]]), ([-8.0, -3.0], [8.0, 3.0]), "slot");
    }
}

#[test]
fn changes_below_z_0_and_before_a_span_are_read_from_z_0() {
    // The trapezoid leaning out: read down from z = 0, its top vanishes at
    // z = -1.2 and it closes at (0, 0, -6).
    let pts = [[-10.0, 0.0], [10.0, 0.0], [2.0, 6.0], [-2.0, 6.0]];
    let out = [0.0, 45.0, 0.0, 45.0];
    let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &out, -8.0, 1.0));
    let walls: Vec<_> = (0..4).map(|i| wall(pts[i], pts[(i + 1) % 4], out[i])).collect();
    let allow = 100.0 * allowance(&pts);
    for z in heights(-9.0, 2.0, &[-1.2, -6.0]) {
        holds(&f, clipped(&walls, z.min(1.0)).as_deref(), z, allow, ([-12.0, -2.0], [12.0, 8.0]), "trapezoid below");
    }
    lipschitz(&f, [-12.0, -2.0, -9.0], [12.0, 8.0, 2.0], 23, "trapezoid below");
    // Leaning in over z = 2..5: its top has vanished before the span starts, so
    // the span is the triangle's, closing at z = 6 past its end.
    let inward = [0.0, -45.0, 0.0, -45.0];
    let f = field(&drafted_src(&pts.map(|p| [p[0], p[1], 0.0, 0.0]), &inward, 2.0, 5.0));
    let walls: Vec<_> = (0..4).map(|i| wall(pts[i], pts[(i + 1) % 4], inward[i])).collect();
    for z in heights(1.0, 6.0, &[]) {
        holds(&f, clipped(&walls, z.clamp(2.0, 5.0)).as_deref(), z, allow, ([-12.0, -2.0], [12.0, 8.0]), "triangle span");
    }
}
