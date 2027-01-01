//! A solid's faces as the importer reads them: each an exact analytic surface (a B-spline that is
//! one to within a micron included), its outward side, its tessellation and its neighbours.

use solidcore_record::brep::{self as b, Loop, Surface};

use crate::brep_ops::{apply_dir, apply_point};
use crate::math::{add3, cross3, dot3, norm3, normalize3, scale3, sub3};
use crate::step_io::LoadedStep;

pub type V3 = [f64; 3];
pub type Tri = [V3; 3];

/// A B-spline is the analytic surface it lies on when no point read off it stands farther than
/// this from it, mm.
const SPLINE_FIT_MM: f64 = 1e-3;

#[derive(Clone, Copy, Debug)]
pub enum Surf {
    Plane {
        n: V3,
        d: f64,
    },
    Cylinder {
        o: V3,
        a: V3,
        r: f64,
    },
    /// Radius `r` at `o`, growing by `k` a mm along `a`.
    Cone {
        o: V3,
        a: V3,
        r: f64,
        k: f64,
    },
    Sphere {
        o: V3,
        r: f64,
    },
    Torus {
        o: V3,
        a: V3,
        big: f64,
        r: f64,
    },
    Free,
}

pub struct Face {
    pub surf: Surf,
    /// +1 where the material lies on the surface's inner side (a boss), -1 on its outer (a bore).
    pub convex: f64,
    pub area: f64,
    pub tris: Vec<Tri>,
    pub normals: Vec<V3>,
    pub next_to: Vec<usize>,
}

pub struct Solid {
    pub faces: Vec<Face>,
    pub lo: V3,
    pub hi: V3,
}

/// Height along, and offset square to, the line through `o` along unit `a`.
pub fn along(o: V3, a: V3, p: V3) -> (f64, V3) {
    let d = sub3(p, o);
    let t = dot3(d, a);
    (t, sub3(d, scale3(a, t)))
}

impl Surf {
    /// The unit normal at `p` pointing away from the axis, centre or tube, and `p` put on the
    /// surface.
    pub fn foot(&self, p: V3) -> Option<(V3, V3)> {
        let away = |c: V3, r: f64| {
            let d = sub3(p, c);
            let l = norm3(d);
            (l > 1e-9).then(|| (add3(c, scale3(d, r / l)), scale3(d, 1.0 / l)))
        };
        match *self {
            Surf::Plane { n, d } => Some((sub3(p, scale3(n, dot3(p, n) - d)), n)),
            Surf::Cylinder { o, a, r } => away(add3(o, scale3(a, along(o, a, p).0)), r),
            Surf::Sphere { o, r } => away(o, r),
            Surf::Torus { o, a, big, r } => {
                let off = along(o, a, p).1;
                let l = norm3(off);
                if l < 1e-9 { None } else { away(add3(o, scale3(off, big / l)), r) }
            }
            Surf::Cone { o, a, r, k } => {
                let (t, off) = along(o, a, p);
                let l = norm3(off);
                if l < 1e-9 {
                    return None;
                }
                let u = scale3(off, 1.0 / l);
                let c = 1.0 / k.hypot(1.0);
                let gap = (l - r - k * t) * c;
                let n = sub3(scale3(u, c), scale3(a, k * c));
                Some((sub3(p, scale3(n, gap)), n))
            }
            Surf::Free => None,
        }
    }

    fn off(&self, p: V3) -> f64 {
        self.foot(p).map_or(f64::INFINITY, |(q, _)| norm3(sub3(p, q)))
    }

    /// The line a surface of revolution turns about (any line through its centre for a sphere).
    pub fn axis(&self) -> Option<(V3, V3)> {
        match *self {
            Surf::Cylinder { o, a, .. } | Surf::Cone { o, a, .. } | Surf::Torus { o, a, .. } => Some((o, a)),
            _ => None,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Surf::Plane { .. } => "plane",
            Surf::Cylinder { .. } => "cylinder",
            Surf::Cone { .. } => "cone",
            Surf::Sphere { .. } => "sphere",
            Surf::Torus { .. } => "torus",
            Surf::Free => "freeform",
        }
    }
}

/// Reads solid `idx` of `step`; `None` if its record cannot be read back.
pub fn read(step: &LoadedStep, idx: usize) -> Option<Solid> {
    let placed = step.bodies.get(idx)?;
    let (rec, _) = placed.body.to_record().ok()?;
    let mut faces: Vec<Face> = Vec::with_capacity(rec.faces.len());
    for f in &rec.faces {
        let surf = surface(&f.surface).or_else(|| fit(&spline_grid(f.nurbs.as_deref().unwrap_or(&f.surface), f.domain)?)).unwrap_or(Surf::Free);
        let surf = if placed.is_identity { surf } else { moved(surf, &placed.from_proto) };
        faces.push(Face { surf, convex: 1.0, area: 0.0, tris: Vec::new(), normals: Vec::new(), next_to: Vec::new() });
    }
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for m in step.face_meshes.iter().filter(|m| m.solid_idx == idx) {
        let f = faces.get_mut(m.face_idx)?;
        f.area = m.area_mm2;
        f.tris.clone_from(&m.tris);
        f.normals.clone_from(&m.normals);
        for p in m.tris.iter().flatten() {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        // Which way out: the triangles' own normals against the surface's.
        let vote: f64 = m
            .tris
            .iter()
            .zip(&m.normals)
            .filter_map(|(t, n)| Some(norm3(cross3(sub3(t[1], t[0]), sub3(t[2], t[0]))) * dot3(*n, f.surf.foot(scale3(add3(add3(t[0], t[1]), t[2]), 1.0 / 3.0))?.1)))
            .sum();
        f.convex = if vote < 0.0 { -1.0 } else { 1.0 };
        if let Surf::Plane { n, d } = &mut f.surf
            && vote < 0.0
        {
            (*n, *d, f.convex) = (scale3(*n, -1.0), -*d, 1.0);
        }
    }
    let mut by_edge: Vec<Vec<usize>> = vec![Vec::new(); rec.edges.len()];
    for (fi, f) in rec.faces.iter().enumerate() {
        for l in &f.loops {
            if let Loop::Edges { edges } = l {
                edges.iter().for_each(|e| by_edge[e.edge as usize].push(fi));
            }
        }
    }
    for l in by_edge {
        for &i in &l {
            for &j in l.iter().filter(|&&j| j != i) {
                if !faces[i].next_to.contains(&j) {
                    faces[i].next_to.push(j);
                }
            }
        }
    }
    lo[0].is_finite().then_some(Solid { faces, lo, hi })
}

fn moved(s: Surf, m: &[[f64; 4]; 4]) -> Surf {
    let (p, v) = (|o: V3| apply_point(m, o), |a: V3| normalize3(apply_dir(m, a)));
    match s {
        Surf::Plane { n, d } => {
            let (q, n) = (p(scale3(n, d)), v(n));
            Surf::Plane { n, d: dot3(q, n) }
        }
        Surf::Cylinder { o, a, r } => Surf::Cylinder { o: p(o), a: v(a), r },
        Surf::Cone { o, a, r, k } => Surf::Cone { o: p(o), a: v(a), r, k },
        Surf::Sphere { o, r } => Surf::Sphere { o: p(o), r },
        Surf::Torus { o, a, big, r } => Surf::Torus { o: p(o), a: v(a), big, r },
        Surf::Free => Surf::Free,
    }
}

fn surface(s: &Surface) -> Option<Surf> {
    let z = |f: &b::Frame| normalize3(cross3(f.x_axis, f.y_axis));
    Some(match s {
        Surface::Plane { origin, u_axis, v_axis } => {
            let n = normalize3(cross3(*u_axis, *v_axis));
            Surf::Plane { n, d: dot3(n, *origin) }
        }
        Surface::PlaneThrough { origin, u_point, v_point } => {
            let n = normalize3(cross3(sub3(*u_point, *origin), sub3(*v_point, *origin)));
            Surf::Plane { n, d: dot3(n, *origin) }
        }
        Surface::Cylinder { frame, radius } => Surf::Cylinder { o: frame.origin, a: z(frame), r: *radius },
        Surface::Cone { frame, radius_at_origin, half_angle } if half_angle.abs() < 1e-10 => Surf::Cylinder { o: frame.origin, a: z(frame), r: *radius_at_origin },
        Surface::Cone { frame, radius_at_origin, half_angle } => Surf::Cone { o: frame.origin, a: z(frame), r: *radius_at_origin, k: half_angle.tan() },
        Surface::Sphere { frame, radius } => Surf::Sphere { o: frame.origin, r: *radius },
        Surface::BallPatch { center, radius } => Surf::Sphere { o: *center, r: *radius },
        Surface::Torus { frame, major_radius, minor_radius, .. } => Surf::Torus { o: frame.origin, a: z(frame), big: *major_radius, r: *minor_radius },
        _ => return None,
    })
}

/// B-spline basis values and slopes at `t`, and the first control point they weigh.
fn basis(knots: &[f64], n: usize, t: f64) -> Option<(usize, Vec<f64>, Vec<f64>)> {
    let p = knots.len().checked_sub(n + 1)?;
    let k = (p..n).rev().find(|&k| knots[k] < knots[k + 1] && knots[k] <= t)?;
    let mut w = vec![1.0];
    let mut low = vec![1.0];
    for d in 1..=p {
        low.clone_from(&w);
        let mut next = vec![0.0; d + 1];
        for (j, v) in w.iter().enumerate() {
            let (a, c) = (knots[k + 1 + j - d], knots[k + 1 + j]);
            let f = (t - a) / (c - a);
            next[j] += v * (1.0 - f);
            next[j + 1] += v * f;
        }
        w = next;
    }
    let mut dw = vec![0.0; p + 1];
    if p > 0 {
        for (j, v) in low.iter().enumerate() {
            let s = v * p as f64 / (knots[k + 1 + j] - knots[k + 1 + j - p]);
            dw[j] -= s;
            dw[j + 1] += s;
        }
    }
    Some((k - p, w, dw))
}

/// Points and unit normals of a spline surface over `domain`, enough in every span to tell what
/// it is.
fn spline_grid(s: &Surface, domain: [[f64; 2]; 2]) -> Option<Vec<(V3, V3)>> {
    let (uk, vk, rows): (_, _, Vec<Vec<[f64; 4]>>) = match s {
        Surface::Spline { u_knots, v_knots, points } => (u_knots, v_knots, points.iter().map(|r| r.iter().map(|p| [p[0], p[1], p[2], 1.0]).collect()).collect()),
        Surface::RationalSpline { u_knots, v_knots, homogeneous } => (u_knots, v_knots, homogeneous.clone()),
        _ => return None,
    };
    let (nu, nv) = (rows.len(), rows.first()?.len());
    let stations = |k: &[f64], n: usize, d: [f64; 2]| {
        let p = k.len().saturating_sub(n + 1);
        let mut at: Vec<f64> = k[p..=n].iter().copied().filter(|&t| t > d[0] && t < d[1]).chain(d).collect();
        at.sort_by(f64::total_cmp);
        at.dedup();
        let per = (12 / at.len()).max(3);
        at.windows(2).flat_map(|w| (0..per).map(move |i| w[0] + (w[1] - w[0]) * (i as f64 + 0.5) / per as f64)).chain([d[0], d[1]]).collect::<Vec<_>>()
    };
    let (us, vs) = (stations(uk, nu, domain[0]), stations(vk, nv, domain[1]));
    if us.len() * vs.len() > 20_000 {
        return None;
    }
    let vb: Vec<_> = vs.iter().map(|&v| basis(vk, nv, v)).collect::<Option<_>>()?;
    let mut out = Vec::with_capacity(us.len() * vs.len());
    for &u in &us {
        let (i0, bu, du) = basis(uk, nu, u)?;
        for (j0, bv, dv) in &vb {
            let (mut p, mut pu, mut pv) = ([0.0; 4], [0.0; 4], [0.0; 4]);
            for (i, (wu, su)) in bu.iter().zip(&du).enumerate() {
                for (j, (wv, sv)) in bv.iter().zip(dv).enumerate() {
                    let c = rows[i0 + i][j0 + j];
                    for k in 0..4 {
                        p[k] += wu * wv * c[k];
                        pu[k] += su * wv * c[k];
                        pv[k] += wu * sv * c[k];
                    }
                }
            }
            let x = [p[0] / p[3], p[1] / p[3], p[2] / p[3]];
            let slope = |d: [f64; 4]| [(d[0] - x[0] * d[3]) / p[3], (d[1] - x[1] * d[3]) / p[3], (d[2] - x[2] * d[3]) / p[3]];
            let n = cross3(slope(pu), slope(pv));
            let l = norm3(n);
            // A pole or a collapsed edge has a point but no normal.
            out.push((x, if l > 1e-9 { scale3(n, 1.0 / l) } else { [0.0; 3] }));
        }
    }
    Some(out)
}

/// Eigenvector of the least eigenvalue of symmetric `m`, by Jacobi rotations.
fn least_eigenvector<const N: usize>(mut m: [[f64; N]; N]) -> [f64; N] {
    let mut v = [[0.0; N]; N];
    (0..N).for_each(|i| v[i][i] = 1.0);
    for _ in 0..60 {
        let mut off = 0.0;
        for i in 0..N {
            for j in i + 1..N {
                off += m[i][j] * m[i][j];
                if m[i][j].abs() < 1e-300 {
                    continue;
                }
                let th = 0.5 * (m[j][j] - m[i][i]) / m[i][j];
                let t = if th == 0.0 { 1.0 } else { th.signum() / (th.abs() + th.hypot(1.0)) };
                let c = 1.0 / t.hypot(1.0);
                let s = t * c;
                for k in 0..N {
                    let (a, b) = (m[k][i], m[k][j]);
                    (m[k][i], m[k][j]) = (c * a - s * b, s * a + c * b);
                }
                for k in 0..N {
                    let (a, b) = (m[i][k], m[j][k]);
                    (m[i][k], m[j][k]) = (c * a - s * b, s * a + c * b);
                    let (a, b) = (v[k][i], v[k][j]);
                    (v[k][i], v[k][j]) = (c * a - s * b, s * a + c * b);
                }
            }
        }
        if off < 1e-28 {
            break;
        }
    }
    let i = (0..N).min_by(|&a, &b| m[a][a].total_cmp(&m[b][b])).unwrap_or(0);
    std::array::from_fn(|k| v[k][i])
}

/// The analytic surface every one of `pts` (point, unit normal) lies on, to `SPLINE_FIT_MM`.
fn fit(pts: &[(V3, V3)]) -> Option<Surf> {
    let good: Vec<(V3, V3)> = pts.iter().copied().filter(|(_, n)| norm3(*n) > 0.5).collect();
    let m = good.len() as f64;
    if good.len() < 8 {
        return None;
    }
    let c = scale3(good.iter().fold([0.0; 3], |s, g| add3(s, g.0)), 1.0 / m);
    let size = good.iter().map(|g| norm3(sub3(g.0, c))).fold(0.0, f64::max).max(1e-9);
    // A radius many times the patch is a fit to its flatness, not the shape it was drawn as.
    let drawn = |s: &Surf| !matches!(s, Surf::Cylinder { r, .. } | Surf::Sphere { r, .. } | Surf::Torus { r, .. } if *r > 100.0 * size);
    let fits = |s: &Surf| drawn(s) && pts.iter().all(|(p, _)| s.off(*p) < SPLINE_FIT_MM);
    let covariance = |f: &dyn Fn(&(V3, V3)) -> V3| {
        let mut a = [[0.0; 3]; 3];
        for g in &good {
            let v = f(g);
            for i in 0..3 {
                for j in 0..3 {
                    a[i][j] += v[i] * v[j];
                }
            }
        }
        a
    };
    let n = least_eigenvector(covariance(&|g| sub3(g.0, c)));
    let plane = Surf::Plane { n, d: dot3(n, c) };
    if fits(&plane) {
        return Some(plane);
    }
    // Every normal line of a sphere meets its centre: p = o + r n, by least squares in o and r.
    let (sp, sn, spn) = good.iter().fold(([0.0; 3], [0.0; 3], 0.0), |(a, b, k), (p, n)| (add3(a, sub3(*p, c)), add3(b, *n), k + dot3(sub3(*p, c), *n)));
    let denom = m - dot3(sn, sn) / m;
    if denom > 1e-9 {
        let r = (spn - dot3(sp, sn) / m) / denom;
        let sphere = Surf::Sphere { o: add3(c, scale3(sub3(sp, scale3(sn, r)), 1.0 / m)), r: r.abs() };
        if fits(&sphere) {
            return Some(sphere);
        }
    }
    // Every normal line of a surface of revolution meets its axis: with line moment p x n, axis
    // direction a and moment q, n.q + (p x n).a = 0. A cylinder leaves its axis free to slide off
    // that way, so its direction is read from its normals, which are all square to it.
    let flat = least_eigenvector(covariance(&|g| g.1));
    let lines = {
        let mut a = [[0.0; 6]; 6];
        for (p, n) in &good {
            let w = cross3(scale3(sub3(*p, c), 1.0 / size), *n);
            let row = [w[0], w[1], w[2], n[0], n[1], n[2]];
            for i in 0..6 {
                for j in 0..6 {
                    a[i][j] += row[i] * row[j];
                }
            }
        }
        let v = least_eigenvector(a);
        let (a, q) = ([v[0], v[1], v[2]], [v[3], v[4], v[5]]);
        let l = norm3(a);
        (l > 1e-6).then(|| (add3(c, scale3(cross3(a, q), size / (l * l))), scale3(a, 1.0 / l)))
    };
    for (o, a) in std::iter::once(centre_across(&good, flat)).flatten().chain(lines) {
        // The profile, radius against height: a line across, a line aslant, or an arc.
        let prof: Vec<[f64; 2]> = good.iter().map(|g| along(o, a, g.0)).map(|(t, off)| [norm3(off), t]).collect();
        let mean = |f: &dyn Fn(&[f64; 2]) -> f64| prof.iter().map(f).sum::<f64>() / m;
        let (r, t) = (mean(&|q| q[0]), mean(&|q| q[1]));
        let cyl = Surf::Cylinder { o, a, r };
        if fits(&cyl) {
            return Some(cyl);
        }
        let (stt, srt) = (mean(&|q| (q[1] - t).powi(2)), mean(&|q| (q[1] - t) * (q[0] - r)));
        if stt > 1e-12 {
            let k = srt / stt;
            let cone = Surf::Cone { o: add3(o, scale3(a, t)), a, r, k };
            if fits(&cone) {
                return Some(cone);
            }
        }
        if let Some((q, rt)) = circle(&prof) {
            let torus = Surf::Torus { o: add3(o, scale3(a, q[1])), a, big: q[0], r: rt };
            if q[0] > 1e-6 && fits(&torus) {
                return Some(torus);
            }
        }
    }
    None
}

/// The axis along `a` whose lines square to it all the normals meet.
fn centre_across(good: &[(V3, V3)], a: V3) -> Option<(V3, V3)> {
    let u = normalize3(cross3(a, if a[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] }));
    let v = cross3(a, u);
    let c0 = good.first()?.0;
    let flat: Vec<[f64; 2]> = good.iter().map(|g| sub3(g.0, c0)).map(|p| [dot3(p, u), dot3(p, v)]).collect();
    let (q, _) = circle(&flat)?;
    Some((add3(c0, add3(scale3(u, q[0]), scale3(v, q[1]))), a))
}

/// Least-squares circle through `pts`.
fn circle(pts: &[[f64; 2]]) -> Option<([f64; 2], f64)> {
    let m = pts.len() as f64;
    let c = pts.iter().fold([0.0; 2], |s, p| [s[0] + p[0] / m, s[1] + p[1] / m]);
    let (mut a, mut b2) = ([0.0; 3], [0.0; 2]);
    for p in pts {
        let (x, y) = (p[0] - c[0], p[1] - c[1]);
        let z = x * x + y * y;
        a = [a[0] + x * x, a[1] + x * y, a[2] + y * y];
        b2 = [b2[0] + 0.5 * x * z, b2[1] + 0.5 * y * z];
    }
    let det = a[0] * a[2] - a[1] * a[1];
    if det.abs() < 1e-14 * (a[0] + a[2]).powi(2) {
        return None;
    }
    let q = [(b2[0] * a[2] - b2[1] * a[1]) / det, (b2[1] * a[0] - b2[0] * a[1]) / det];
    let r = (q[0] * q[0] + q[1] * q[1] + (a[0] + a[2]) / m).sqrt();
    Some(([c[0] + q[0], c[1] + q[1]], r))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rational quarter-turn patch: `prof` (r, z, weight) turned about z through the point `at`.
    fn turned(prof: &[[f64; 3]], at: V3) -> Surface {
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let rows = [[1.0, 0.0, 1.0], [1.0, 1.0, h], [0.0, 1.0, 1.0]]
            .map(|[x, y, w]| prof.iter().map(|&[r, z, k]| [x * r + at[0], y * r + at[1], z + at[2], 1.0].map(|v| v * w * k)).collect::<Vec<_>>())
            .to_vec();
        let ends = |n: usize| [vec![0.0; n], vec![1.0; n]].concat();
        Surface::RationalSpline { u_knots: ends(3), v_knots: ends(prof.len()), homogeneous: rows }
    }

    fn read_as(s: &Surface) -> Option<Surf> {
        fit(&spline_grid(s, [[0.0, 1.0]; 2]).unwrap())
    }

    #[test]
    fn splines_that_are_analytic_read_as_what_they_are_and_others_do_not() {
        let (at, h) = ([3., -40., 7.], std::f64::consts::FRAC_1_SQRT_2);
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        let got = read_as(&turned(&[[5., 0., 1.], [5., 9., 1.]], at)).unwrap();
        assert!(matches!(got, Surf::Cylinder { r, a, o } if near(r, 5.) && near(a[2].abs(), 1.) && near(o[0], 3.) && near(o[1], -40.)), "{got:?}");
        let got = read_as(&turned(&[[5., 0., 1.], [4., 2., 1.]], at)).unwrap();
        assert!(matches!(got, Surf::Cone { k, .. } if near(k.abs(), 0.5)), "{got:?}");
        // A quarter of a tube of radius 1.5 swept at 8, and one that closes on the axis: a ball.
        let got = read_as(&turned(&[[9.5, 0., 1.], [9.5, 1.5, h], [8., 1.5, 1.]], at)).unwrap();
        assert!(matches!(got, Surf::Torus { big, r, o, .. } if near(big, 8.) && near(r, 1.5) && near(o[2], 7.)), "{got:?}");
        let got = read_as(&turned(&[[2., 0., 1.], [2., 2., h], [0., 2., 1.]], at)).unwrap();
        assert!(matches!(got, Surf::Sphere { r, .. } if near(r, 2.)), "{got:?}");
        let flat = |lift: f64| Surface::Spline {
            u_knots: vec![0., 0., 1., 1.],
            v_knots: vec![0., 0., 1., 1.],
            points: vec![vec![[0., 0., 0.], [0., 9., 0.]], vec![[9., 0., 0.], [9., 9., lift]]],
        };
        assert!(matches!(read_as(&flat(0.)), Some(Surf::Plane { .. })));
        assert!(read_as(&flat(0.02)).is_none());
        assert!(read_as(&turned(&[[5., 0., 1.], [5.2, 4., 1.], [5., 9., 1.]], at)).is_none_or(|s| matches!(s, Surf::Torus { .. })));
        assert!(read_as(&turned(&[[5., 0., 1.], [6., 3., 1.], [4., 6., 1.], [5., 9., 1.]], at)).is_none());
    }
}
