//! Smooth tangent edges: where a fillet meets a face, the visible surface's curvature jumps
//! though its normal does not turn.

use super::search::{between, sloped};
use super::{Chain, EdgePoint, Tol, chain, n64};
use crate::trace::{Camera, Crossing, LocalField, Tracer};
use ink_core::v3::{cross, dot, unit};
use rayon::prelude::*;

/// Local surface shape operator (Weingarten map) in an orthonormal tangent basis `(e1, e2)` at `w`.
#[derive(Clone, Copy, Debug)]
struct Curvature {
    n: [f64; 3],
    e1: [f64; 3],
    e2: [f64; 3],
    s11: f64,
    s12: f64,
    s22: f64,
}

impl Curvature {
    fn frob(&self) -> f64 {
        (self.s11 * self.s11 + 2.0 * self.s12 * self.s12 + self.s22 * self.s22).sqrt()
    }
}

#[inline]
fn unit_normal_local(local: &LocalField<'_>, w: [f64; 3]) -> Option<[f64; 3]> {
    let g = local.grad(w);
    let n = [g[1], g[2], g[3]];
    let l = dot(n, n).sqrt();
    (l > 1e-12 && l.is_finite()).then(|| [n[0] / l, n[1] / l, n[2] / l])
}

/// Evaluate the 2x2 shape operator on part `part` at surface point `w` using tangential step `delta`.
fn surface_curvature(tracer: &Tracer, part: u16, w: [f64; 3], delta: f64, ext: f64) -> Option<Curvature> {
    let local = tracer.local_field_eval(part, w);
    let n = unit_normal_local(&local, w)?;
    let axis = if n[0].abs() <= n[1].abs() && n[0].abs() <= n[2].abs() {
        [1.0, 0.0, 0.0]
    } else if n[1].abs() <= n[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let e1 = unit(cross(n, axis));
    let e2 = cross(n, e1);
    let crease_cos = 5f64.to_radians().cos();
    let deriv = |dir: [f64; 3]| -> Option<[f64; 3]> {
        let wp = [w[0] + delta * dir[0], w[1] + delta * dir[1], w[2] + delta * dir[2]];
        if let Some(np) = unit_normal_local(&local, wp)
            && dot(n, np) >= crease_cos
        {
            return Some([(np[0] - n[0]) / delta, (np[1] - n[1]) / delta, (np[2] - n[2]) / delta]);
        }
        let wm = [w[0] - delta * dir[0], w[1] - delta * dir[1], w[2] - delta * dir[2]];
        let nm = unit_normal_local(&local, wm)?;
        if dot(n, nm) >= crease_cos { Some([(n[0] - nm[0]) / delta, (n[1] - nm[1]) / delta, (n[2] - nm[2]) / delta]) } else { None }
    };
    let d1 = deriv(e1)?;
    let d2 = deriv(e2)?;
    let s11 = dot(d1, e1);
    let s22 = dot(d2, e2);
    let s12 = 0.5 * (dot(d1, e2) + dot(d2, e1));
    let c = Curvature { n, e1, e2, s11, s12, s22 };
    let kmax = c.frob();
    (kmax.is_finite() && kmax * ext < 1e5).then_some(c)
}

/// Frobenius distance between two shape operators after minimal parallel transport from `a.n` to `b.n`.
fn curvature_diff(a: &Curvature, b: &Curvature) -> f64 {
    let denom = 1.0 + dot(a.n, b.n);
    if denom <= 1e-6 {
        return 0.0;
    }
    let transport = |v: [f64; 3]| {
        let s = dot(v, b.n) / denom;
        [v[0] - s * (a.n[0] + b.n[0]), v[1] - s * (a.n[1] + b.n[1]), v[2] - s * (a.n[2] + b.n[2])]
    };
    let t1 = transport(a.e1);
    let t2 = transport(a.e2);
    // Rotation matrix Q from a's transported tangent basis into b's tangent basis: Q_{ij} = t_j . b.e_i
    let (q00, q01) = (dot(t1, b.e1), dot(t2, b.e1));
    let (q10, q11) = (dot(t1, b.e2), dot(t2, b.e2));
    // S' = Q * S_a * Q^T
    let r00 = q00 * a.s11 + q01 * a.s12;
    let r01 = q00 * a.s12 + q01 * a.s22;
    let r10 = q10 * a.s11 + q11 * a.s12;
    let r11 = q10 * a.s12 + q11 * a.s22;
    let sa11 = r00 * q00 + r01 * q01;
    let sa12 = r00 * q10 + r01 * q11;
    let sa22 = r10 * q10 + r11 * q11;
    let (d11, d12, d22) = (sa11 - b.s11, sa12 - b.s12, sa22 - b.s22);
    (d11 * d11 + 2.0 * d12 * d12 + d22 * d22).sqrt()
}

/// Whether two adjacent surface curvatures represent a genuine G1/G2 tangent-edge transition.
fn is_curvature_jump(a: &Curvature, b: &Curvature, ext: f64) -> bool {
    let diff = curvature_diff(a, b);
    let max_k = a.frob().max(b.frob());
    diff * ext >= 0.5 && diff >= 0.25 * max_k
}

/// Depth-continuous same surface check for tangent-edge bisection: allows a larger normal turn
/// across a single grid step on tight fillets (e.g. R0.8 mm at 0.12 mm pitch turns ~8.6 deg per
/// ray, which `locate_in` already proved is smooth, not a sharp crease).
fn same_smooth_surface(cam: &Camera, x: &Crossing, y: &Crossing, by: [f64; 3], tol: &Tol) -> bool {
    if x.cut != y.cut || x.enter != y.enter || x.part != y.part {
        return false;
    }
    let (nx, ny) = (n64(x.n), n64(y.n));
    !(dot(nx, ny) < 45f64.to_radians().cos()) && sloped(cam, nx, ny, by, y.t - x.t, (1e-4 * tol.ext).max(tol.depth))
}

/// Locate a smooth tangent edge (curvature jump on the visible surface) between two neighbouring
/// rays by bisection using fast first-only visibility rays. Returns `None` if the curvature jump
/// fades as the rays converge (a smoothly varying cone/involute/torus interior, not a tangent edge).
fn locate_tangent(
    tracer: &Tracer,
    mut pa: [f64; 2],
    mut fa: Crossing,
    mut ca: Curvature,
    mut pb: [f64; 2],
    mut fb: Crossing,
    mut cb: Curvature,
    tol: &Tol,
    h: f64,
) -> Option<EdgePoint> {
    let cam = &tracer.cam;
    let tan_stop = (1e-7 * tol.ext).max(tol.stop);
    let part = fa.part;
    for _ in 0..32 {
        let (apart, pm) = between(pa, pb);
        if apart <= tan_stop || pm == pa || pm == pb {
            return Some(EdgePoint { p: pm, visible: true, depth: 0.5 * (fa.t + fb.t), part });
        }
        let delta = (0.05 * apart).clamp(1e-9 * tol.ext, 1e-3 * h);
        // Evaluate midpoint; if it lands right on a crease/seam, try a slightly off-centre split.
        let mut mid_hit = None;
        for frac in [0.5_f64, 0.43, 0.57] {
            let p = [pa[0] + frac * (pb[0] - pa[0]), pa[1] + frac * (pb[1] - pa[1])];
            let Some(fm) = tracer.seen_preferring(p, &[part], f64::INFINITY) else { continue };
            if fm.part != part || fm.cut {
                continue;
            }
            let by_am = cam.point([p[0] - pa[0], p[1] - pa[1]], 0.0);
            let by_mb = cam.point([pb[0] - p[0], pb[1] - p[1]], 0.0);
            if !same_smooth_surface(cam, &fa, &fm, by_am, tol) || !same_smooth_surface(cam, &fm, &fb, by_mb, tol) {
                continue;
            }
            if let Some(cm) = surface_curvature(tracer, part, cam.point(p, fm.t), delta, tol.ext) {
                mid_hit = Some((p, fm, cm));
                break;
            }
        }
        let (p, fm, cm) = mid_hit?;
        let jl = is_curvature_jump(&ca, &cm, tol.ext);
        let jr = is_curvature_jump(&cm, &cb, tol.ext);
        match (jl, jr) {
            (true, false) => (pb, fb, cb) = (p, fm, cm),
            (false, true) => (pa, fa, ca) = (p, fm, cm),
            (true, true) => {
                if curvature_diff(&ca, &cm) >= curvature_diff(&cm, &cb) {
                    (pb, fb, cb) = (p, fm, cm);
                } else {
                    (pa, fa, ca) = (p, fm, cm);
                }
            }
            (false, false) => return None,
        }
    }
    let (_, pm) = between(pa, pb);
    Some(EdgePoint { p: pm, visible: true, depth: 0.5 * (fa.t + fb.t), part })
}

/// The visible smooth tangent edges among a scan's rays (`firsts`, `nx` by `ny`), between neighbours no seen edge (`across_vis`, `up_vis`) parts.
pub(super) fn chains(
    tracer: &Tracer,
    firsts: &[Option<Crossing>],
    across_vis: impl Fn(usize) -> bool + Sync,
    up_vis: impl Fn(usize) -> bool + Sync,
    (node, h, nx, ny): (impl Fn(usize, usize) -> [f64; 2] + Sync, f64, usize, usize),
    tol: &Tol,
) -> Vec<Chain> {
    // Fast pre-filter: mark grid nodes whose visible normal varies in their 1-hop neighbourhood,
    // then dilate 1 hop across non-edge same-part pairs so the flat ray adjacent to a barely-curved
    // ray is always evaluated while isolated edge-bounded pixels are skipped.
    let mut varied = vec![false; nx * ny];
    let n_diff_sq = |a: [f32; 3], b: [f32; 3]| {
        let (dx, dy, dz) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
        dx * dx + dy * dy + dz * dz
    };
    const N_EPS_SQ: f32 = 1e-10; // ||n_a - n_b|| > 1e-5
    for j in 0..ny {
        for i in 0..nx {
            let idx = j * nx + i;
            let Some(fa) = firsts[idx] else { continue };
            if fa.cut {
                continue;
            }
            if i + 1 < nx
                && let Some(fb) = firsts[idx + 1]
                && !fb.cut
                && fb.part == fa.part
                && n_diff_sq(fa.n, fb.n) > N_EPS_SQ
            {
                varied[idx] = true;
                varied[idx + 1] = true;
            }
            if j + 1 < ny
                && let Some(fb) = firsts[idx + nx]
                && !fb.cut
                && fb.part == fa.part
                && n_diff_sq(fa.n, fb.n) > N_EPS_SQ
            {
                varied[idx] = true;
                varied[idx + nx] = true;
            }
        }
    }
    let mut active = vec![false; nx * ny];
    for j in 0..ny {
        for i in 0..nx {
            let idx = j * nx + i;
            let Some(fa) = firsts[idx] else { continue };
            if fa.cut {
                continue;
            }
            if i + 1 < nx
                && !across_vis(j * (nx - 1) + i)
                && let Some(fb) = firsts[idx + 1]
                && !fb.cut
                && fb.part == fa.part
                && (varied[idx] || varied[idx + 1])
            {
                active[idx] = true;
                active[idx + 1] = true;
            }
            if j + 1 < ny
                && !up_vis(j * nx + i)
                && let Some(fb) = firsts[idx + nx]
                && !fb.cut
                && fb.part == fa.part
                && (varied[idx] || varied[idx + nx])
            {
                active[idx] = true;
                active[idx + nx] = true;
            }
        }
    }
    let delta0 = (1e-3 * h).clamp(1e-8 * tol.ext, 1e-2);
    let curvs: Vec<Option<Curvature>> = (0..nx * ny)
        .into_par_iter()
        .map(|idx| {
            if !active[idx] {
                return None;
            }
            let fa = firsts[idx]?;
            if fa.cut {
                return None;
            }
            let p = node(idx % nx, idx / nx);
            surface_curvature(tracer, fa.part, tracer.cam.point(p, fa.t), delta0, tol.ext)
        })
        .collect();
    let find_tan = |edge_has_vis: bool, a: (usize, usize), b: (usize, usize)| -> Option<EdgePoint> {
        if edge_has_vis {
            return None;
        }
        let (ia, ib) = (a.1 * nx + a.0, b.1 * nx + b.0);
        let (fa, fb) = (firsts[ia]?, firsts[ib]?);
        if fa.part != fb.part || fa.cut || fb.cut {
            return None;
        }
        let (ca, cb) = (curvs[ia]?, curvs[ib]?);
        if !is_curvature_jump(&ca, &cb, tol.ext) {
            return None;
        }
        let (pa, pb) = (node(a.0, a.1), node(b.0, b.1));
        let by = tracer.cam.point([pb[0] - pa[0], pb[1] - pa[1]], 0.0);
        if !same_smooth_surface(&tracer.cam, &fa, &fb, by, tol) {
            return None;
        }
        locate_tangent(tracer, pa, fa, ca, pb, fb, cb, tol, h)
    };
    let (tan_across, tan_up): (Vec<Option<EdgePoint>>, Vec<Option<EdgePoint>>) = rayon::join(
        || (0..(nx - 1) * ny).into_par_iter().map(|k| find_tan(across_vis(k), (k % (nx - 1), k / (nx - 1)), (k % (nx - 1) + 1, k / (nx - 1)))).collect(),
        || (0..nx * (ny - 1)).into_par_iter().map(|k| find_tan(up_vis(k), (k % nx, k / nx), (k % nx, k / nx + 1))).collect(),
    );
    chain(nx, ny, &tan_across, &tan_up, tol.depth.max(1e-12))
}
