//! What a cut cell's samples hold: material share, centroid and spread, and the faces crossing them.

use crate::cells::K;
use crate::eval::{Ctx, eval_interval, eval_interval_sign, eval_points};
use crate::gaps::Gap;
use crate::laminate::Laminate;
use crate::octree::{Cell, Grid};
use crate::tape::Tape;
use ink_core::{V3, interval, v3};
use std::sync::Arc;

mod faces;
mod parts;
mod planes;
#[cfg(test)]
mod tests;

pub(crate) use faces::{Faces, read_offset, region_faces, region_faces_from_tangent, tangent_near, tangent_near_with_raw, tangent_offsets};
use faces::{ReadInfo, read_points, sample_faces_indexed};
use parts::two_plane_occupancy;
pub(crate) use parts::{SECANT_STEPS, clipped_cov, planes_part, sets_part, surface_cell, surface_normals};
#[cfg(test)]
use planes::bend;
use planes::{NONE, a_distance, all, back_to_back, cell_bend, faces_fit, faces_part, plane_part, rim_faces, thin_axis_skin};
pub(crate) use planes::{WHOLE, plane_occupancy, plane_of, slope, unit_normal, unit_plane};

/// Heuristic for trying a single face first. Even these operations can form a crease, e.g. sqrt(x²).
pub(crate) fn is_smooth_tape(tape: &Tape) -> bool {
    use crate::tape::Op;
    use ink_core::graph::{BinOp, UnOp};
    tape.ssa.iter().all(|ins| {
        matches!(
            ins.op,
            Op::Var(_)
                | Op::Const(_)
                | Op::Tag(_)
                | Op::Real
                | Op::Lipschitz
                | Op::Bin(BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div)
                | Op::Un(UnOp::Neg | UnOp::Sqrt | UnOp::Square | UnOp::Exp | UnOp::Ln | UnOp::Sin | UnOp::Cos)
        )
    })
}

#[derive(Clone)]
pub(crate) struct Classified {
    pub(crate) idx: [i64; 3],
    pub(crate) frac: f64,
    pub(crate) coef: f64,
    pub(crate) nu: f64,
    pub(crate) moments: Option<[f64; 27]>,
    pub(crate) tape: Option<Arc<Tape>>,
    pub(crate) mask: u64,
    pub(crate) partial: u64,
    pub(crate) thin: u8,
    pub(crate) resolved: u8,
    /// No sample of a varying-property piece confirmed solid; stays unresolved, `material_held` must not clear it.
    pub(crate) unconfirmed_material: bool,
    pub(crate) level: u8,
    pub(crate) sub: [u16; 3],
    pub(crate) thinnest: Option<f64>,
    pub(crate) lam: Option<Box<Laminate>>,
    /// Where the material about the cell is not one piece.
    pub(crate) gap: Option<Arc<Gap>>,
}

pub(crate) fn occupied(tape: &Tape, ctx: &Ctx, pts: &[V3], xis: &[V3], h: f64) -> Vec<(f64, V3)> {
    occupied_spread(tape, ctx, pts, xis, h).into_iter().map(|(o, at, _)| (o, at)).collect()
}

#[cfg(test)]
pub(crate) fn occupied_parts(tape: &Tape, ctx: &Ctx, pts: &[V3], h: f64) -> Vec<(f64, V3, Cov)> {
    occupied_parts_inner(tape, ctx, pts, h, false).0
}

pub(crate) type Cov = [f64; 6];

pub(crate) fn occupied_spread(tape: &Tape, ctx: &Ctx, pts: &[V3], xis: &[V3], h: f64) -> Vec<(f64, V3, Cov)> {
    occupied_spread_with_raw(tape, ctx, pts, xis, h, false).0
}

pub(crate) fn occupied_spread_with_raw(
    tape: &Tape,
    ctx: &Ctx,
    pts: &[V3],
    xis: &[V3],
    h: f64,
    keep_raw: bool,
) -> (Vec<(f64, V3, Cov)>, Option<Vec<[f64; 4]>>, Option<(bool, [interval::I; 3], [i8; 3])>) {
    let to_xi = 2.0 / h;
    let (parts, _, raw, mono) = occupied_parts_inner(tape, ctx, pts, h, keep_raw);
    let out = parts.into_iter().zip(xis).map(|((o, off, cov), xi)| (o, std::array::from_fn(|k| xi[k] + off[k] * to_xi), cov.map(|v| v * to_xi * to_xi))).collect();
    (out, raw, mono)
}

/// Moments `m[a + 3b + 9c]` of x^a y^b z^c (a, b, c <= 2) from centroid and covariance; higher central moments by Isserlis.
pub(crate) fn spread_moments(c: V3, cov: &Cov) -> [f64; 27] {
    if cov[3] == 0.0 && cov[4] == 0.0 && cov[5] == 0.0 {
        let p: [[f64; 3]; 3] = std::array::from_fn(|a| [1.0, c[a], c[a] * c[a] + cov[a]]);
        return std::array::from_fn(|k| p[0][k % 3] * p[1][(k / 3) % 3] * p[2][k / 9]);
    }
    let [s00, s11, s22, s01, s12, s02] = *cov;
    let mut cm = [0.0; 27];
    cm[0] = 1.0;
    cm[2] = s00;
    cm[6] = s11;
    cm[18] = s22;
    cm[4] = s01;
    cm[12] = s12;
    cm[10] = s02;
    cm[8] = s00 * s11 + 2.0 * s01 * s01;
    cm[20] = s00 * s22 + 2.0 * s02 * s02;
    cm[24] = s11 * s22 + 2.0 * s12 * s12;
    cm[14] = s00 * s12 + 2.0 * s01 * s02;
    cm[16] = s11 * s02 + 2.0 * s01 * s12;
    cm[22] = s22 * s01 + 2.0 * s02 * s12;
    cm[26] = s00 * cm[24] + 2.0 * s01 * cm[22] + 2.0 * s02 * cm[16];
    let px = [1.0, c[0], c[0] * c[0]];
    let py = [1.0, c[1], c[1] * c[1]];
    let pz = [1.0, c[2], c[2] * c[2]];
    const BINOM: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 2.0, 1.0]];
    let mut out = [0.0; 27];
    for e2 in 0..3 {
        for e1 in 0..3 {
            for e0 in 0..3 {
                let mut sum = 0.0;
                for j in 0..=e2 {
                    let wz = BINOM[e2][j] * pz[e2 - j];
                    for i in 0..=e1 {
                        let wyz = wz * BINOM[e1][i] * py[e1 - i];
                        for h in 0..=e0 {
                            if (h + i + j) & 1 != 0 {
                                continue;
                            }
                            sum += wyz * BINOM[e0][h] * px[e0 - h] * cm[h + 3 * i + 9 * j];
                        }
                    }
                }
                out[e0 + 3 * e1 + 9 * e2] = sum;
            }
        }
    }
    out
}

pub(crate) fn occupied_parts_with_tangents(tape: &Tape, ctx: &Ctx, pts: &[V3], h: f64) -> (Vec<(f64, V3, Cov)>, Vec<[f64; 4]>) {
    let (out, g, _, _) = occupied_parts_inner(tape, ctx, pts, h, false);
    (out, g)
}

pub(crate) fn occupied_parts_inner(
    tape: &Tape,
    ctx: &Ctx,
    pts: &[V3],
    h: f64,
    keep_raw: bool,
) -> (Vec<(f64, V3, Cov)>, Vec<[f64; 4]>, Option<Vec<[f64; 4]>>, Option<(bool, [interval::I; 3], [i8; 3])>) {
    let s = h / K as f64;
    let (none, all) = (NONE, all(s));
    let mut cell_mono: Option<(bool, [interval::I; 3], [i8; 3])> = None;
    let mut mono_dir = [0i8; 3];
    let mut lip_reach = f64::INFINITY;
    if !pts.is_empty() {
        let half = 0.5 * s;
        let cell_box: [interval::I; 3] = std::array::from_fn(|a| {
            let (lo, hi) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p[a]), hi.max(p[a])));
            interval::I::new(lo - half, hi + half)
        });
        let ig = crate::eval::eval_interval_grad(tape, ctx, cell_box);
        let half_up = half.next_up();
        let lip = interval::lipschitz(&ig);
        let l2_reach = if lip.is_finite() { interval::mul_up(lip, interval::norm([half_up; 3])) } else { f64::INFINITY };
        let l1_reach = if ig.d.iter().all(|d| d.is_finite()) { interval::sum_up(ig.d.iter().map(|d| interval::mul_up(interval::mag(*d), half_up))) } else { f64::INFINITY };
        lip_reach = l2_reach.min(l1_reach);
        let finite_d = ig.d.iter().all(|d| d.lo.is_finite() && d.hi.is_finite());
        if finite_d {
            mono_dir = std::array::from_fn(|a| {
                if ig.d[a].lo >= 0.0 {
                    1
                } else if ig.d[a].hi <= 0.0 {
                    -1
                } else {
                    0
                }
            });
        }
        let monotone = finite_d
            && ig
                .d
                .iter()
                .map(|d| {
                    if d.lo >= 0.0 {
                        d.lo * d.lo
                    } else if d.hi <= 0.0 {
                        d.hi * d.hi
                    } else {
                        d.lo * d.hi
                    }
                })
                .sum::<f64>()
                > 0.0;
        cell_mono = Some((monotone, cell_box, mono_dir));
        if ig.d.iter().all(|d| d.lo == d.hi && d.lo.is_finite()) && ig.d.iter().any(|d| d.lo != 0.0) {
            let grad = [ig.d[0].lo, ig.d[1].lo, ig.d[2].lo];
            let mut fv = Vec::with_capacity(pts.len());
            eval_points(tape, ctx, pts, &mut fv);
            // An exact gradient does not make the point values exact: cancellation
            // (2^54 + x - 2^54) rounds them. Trust them only when the first one is tight,
            // the rest follow it along the gradient, and the plane stays inside the box's
            // interval value, each to within a value that moves a fill by WHOLE.
            let tol = WHOLE * s * v3::norm(grad);
            let v0 = eval_interval(tape, ctx, pts[0].map(|c| interval::I::new(c, c)), None);
            let at = |p: V3| fv[0] + v3::dot(grad, v3::sub(p, pts[0]));
            let reach: f64 = (0..3).map(|a| grad[a].abs() * (cell_box[a].hi - cell_box[a].lo)).sum();
            let lo = at(std::array::from_fn(|a| if grad[a] > 0.0 { cell_box[a].lo } else { cell_box[a].hi }));
            let mut ok = v0.hi - v0.lo <= tol && lo >= ig.v.lo - tol && lo + reach <= ig.v.hi + tol && fv.iter().zip(pts).all(|(&v, &p)| (v - at(p)).abs() <= tol);
            let mut g = Vec::with_capacity(pts.len());
            let mut out = Vec::with_capacity(pts.len());
            for (i, &v) in fv.iter().enumerate() {
                if !ok {
                    break;
                }
                let raw = [v, grad[0], grad[1], grad[2]];
                let Some((n, d)) = unit_plane(&raw) else {
                    ok = false;
                    break;
                };
                let gp = plane_of((n, d));
                g.push(gp);
                let o = plane_occupancy(&gp, s);
                if d.abs() >= s {
                    out.push(if o >= 1.0 { all } else { none });
                } else if o <= 0.0 {
                    out.push(none);
                } else if o >= 1.0 {
                    out.push(all);
                } else if let Some(skin) = thin_axis_skin(tape, ctx, pts[i], s, &gp) {
                    out.push(skin);
                } else {
                    let p = plane_part(&gp, None, s);
                    if p.0 >= 1.0 - WHOLE {
                        out.push(all);
                    } else if p.0 <= WHOLE {
                        out.push(none);
                    } else {
                        out.push(p);
                    }
                }
            }
            if ok {
                return (out, g, None, cell_mono);
            }
        }
    }
    let (tangent, g, near, raw_g, near_v0) = tangent_near_with_raw(tape, ctx, pts, h, keep_raw);
    let mut out: Vec<(f64, V3, Cov)> = tangent.iter().map(|t| if t.0 >= 1.0 { all } else { none }).collect();
    let mut ask: Vec<usize> = Vec::new();
    let any_mono = mono_dir != [0; 3];
    let collapse = |p: V3, half: f64, max: bool| -> [interval::I; 3] {
        std::array::from_fn(|a| {
            let lo = p[a] - half;
            let hi = p[a] + half;
            match if max { -mono_dir[a] } else { mono_dir[a] } {
                1 => interval::I::point(lo),
                -1 => interval::I::point(hi),
                _ => interval::I::new(lo, hi),
            }
        })
    };
    for (ni, &i) in near.iter().enumerate() {
        let v0 = near_v0[ni];
        let (is_none, is_all) = if any_mono {
            let half = 0.5 * s;
            let shrunk_half = half * (1.0 - 1e-9);
            if v0 > 0.0 {
                // Centre is strictly positive (air), so the box cannot be all-solid: only test min_box.
                let r_min = eval_interval_sign(tape, ctx, collapse(pts[i], half, false));
                let is_air = r_min.lo > 0.0 || (r_min.lo == 0.0 && eval_interval_sign(tape, ctx, collapse(pts[i], shrunk_half, false)).lo > 0.0);
                (is_air, false)
            } else {
                // Centre is <= 0 (solid), so the box cannot be all-air: only test max_box.
                let r_max = eval_interval_sign(tape, ctx, collapse(pts[i], half, true));
                (false, r_max.hi <= 0.0)
            }
        } else {
            let bounds = |shrunk: f64| {
                let half = 0.5 * s * (1.0 - shrunk);
                eval_interval_sign(tape, ctx, std::array::from_fn(|a| interval::I::new(pts[i][a] - half, pts[i][a] + half)))
            };
            let r = bounds(0.0);
            if r.lo > 0.0 {
                (true, false)
            } else if r.hi <= 0.0 {
                (false, true)
            } else if r.lo == 0.0 && bounds(1e-9).lo > 0.0 {
                (true, false)
            } else {
                (false, false)
            }
        };
        if is_none {
            out[i] = none;
        } else if is_all {
            out[i] = all;
        } else {
            if !any_mono && lip_reach.is_finite() && v0.abs() > lip_reach {
                let pv = eval_interval_sign(tape, ctx, pts[i].map(interval::I::point));
                if pv.lo > lip_reach {
                    out[i] = none;
                    continue;
                }
                if pv.hi <= -lip_reach {
                    out[i] = all;
                    continue;
                }
            }
            if let Some(skin) = thin_axis_skin(tape, ctx, pts[i], s, &g[i]) {
                out[i] = skin;
            } else {
                ask.push(i);
            }
        }
    }
    let read = read_points(tape, ctx, pts, &ask, s);
    let mut keep_ask = Vec::with_capacity(ask.len());
    let mut keep_read = Vec::with_capacity(read.len());
    for (n, &i) in ask.iter().enumerate() {
        let slice = &read[16 * n..16 * n + 16];
        let bx = || std::array::from_fn(|a| interval::I::new(pts[i][a] - 0.5 * s, pts[i][a] + 0.5 * s));
        if slice.iter().all(|r| r[0] <= 0.0) && ink_core::sign::solid(tape, ctx, bx()) {
            out[i] = all;
        } else if slice.iter().all(|r| r[0] >= 0.0) && ink_core::sign::air(tape, ctx, bx()) {
            out[i] = none;
        } else {
            keep_ask.push(i);
            keep_read.extend_from_slice(slice);
        }
    }
    let (ask, read) = (keep_ask, keep_read);
    let mut one_face: Vec<usize> = Vec::new();
    let own_bend = |i: usize, info: &ReadInfo| cell_bend(&g[i], s, |q| info[q].map(|(n, _, _)| n));
    if is_smooth_tape(tape) {
        let mut fallback_ask: Vec<usize> = Vec::new();
        let mut fallback_read: Vec<[f64; 4]> = Vec::new();
        for (n, &i) in ask.iter().enumerate() {
            let r = &read[16 * n..16 * n + 16];
            if let Some(b) = cell_bend(&g[i], s, |q| unit_normal(&r[q]))
                && b.even()
            {
                out[i] = plane_part(&g[i], Some(&b), s);
                one_face.push(i);
            } else {
                fallback_ask.push(i);
                fallback_read.extend_from_slice(r);
            }
        }
        if !fallback_ask.is_empty() {
            let (faces2, infos2) = sample_faces_indexed(tape, ctx, pts, s, true, false, None, &g, &fallback_ask, &fallback_read, None);
            for (k, &i) in fallback_ask.iter().enumerate() {
                let r = &fallback_read[16 * k..16 * k + 16];
                let f_opt = &faces2[k];
                if let Some(f) = f_opt
                    && f.planes.len() > 1
                    && !back_to_back(&f.planes)
                    && a_distance(&f.read, r)
                    && faces_fit(f, r, s)
                {
                    out[i] = faces_part(f, r, s);
                    continue;
                }
                let single_read = f_opt.as_ref().is_some_and(|f| f.planes.len() == 1 && f.read.len() == 1);
                let b = if single_read { own_bend(i, &infos2[k]).filter(|b| b.fits()) } else { None };
                out[i] = plane_part(&g[i], b.as_ref(), s);
                one_face.push(i);
            }
        }
    } else {
        let (faces, infos) = sample_faces_indexed(tape, ctx, pts, s, true, true, None, &g, &ask, &read, None);
        let mut rest: Vec<(usize, usize)> = Vec::new();
        for (n, &i) in ask.iter().enumerate() {
            let r = &read[16 * n..16 * n + 16];
            if let Some(f) = &faces[n] {
                if f.planes.len() > 1 {
                    out[i] = sets_part(None, &[f.set(true)], s);
                    continue;
                }
                if let Some(rf) = rim_faces(&g[i], &f.read, r, s) {
                    out[i] = faces_part(&rf, r, s);
                    continue;
                }
            }
            match own_bend(i, &infos[n]) {
                Some(b) if b.even() => {
                    out[i] = plane_part(&g[i], Some(&b), s);
                    one_face.push(i);
                }
                _ => rest.push((n, i)),
            }
        }
        if !rest.is_empty() {
            let at: Vec<usize> = rest.iter().map(|r| r.1).collect();
            let rest_read: Vec<[f64; 4]> = rest.iter().flat_map(|r| read[16 * r.0..16 * r.0 + 16].iter().copied()).collect();
            let rest_infos: Vec<ReadInfo> = rest.iter().map(|r| infos[r.0]).collect();
            let (faces2, _) = sample_faces_indexed(tape, ctx, pts, s, true, false, None, &g, &at, &rest_read, Some(&rest_infos));
            for (k, &i) in at.iter().enumerate() {
                let r = &rest_read[16 * k..16 * k + 16];
                let f_opt = &faces2[k];
                if let Some(f) = f_opt
                    && f.planes.len() > 1
                    && !back_to_back(&f.planes)
                    && a_distance(&f.read, r)
                    && faces_fit(f, r, s)
                {
                    out[i] = faces_part(f, r, s);
                    continue;
                }
                let single_read = f_opt.as_ref().is_some_and(|f| f.planes.len() == 1 && f.read.len() == 1);
                let b = if single_read { own_bend(i, &rest_infos[k]).filter(|b| b.fits()) } else { None };
                out[i] = plane_part(&g[i], b.as_ref(), s);
                one_face.push(i);
            }
        }
    }
    one_face.retain(|&i| out[i].0 > 0.0 && out[i].0 < 1.0);
    if !one_face.is_empty() {
        let at: Vec<V3> = one_face.iter().map(|&i| v3::add(pts[i], out[i].1)).collect();
        let mut fv = Vec::with_capacity(at.len());
        eval_points(tape, ctx, &at, &mut fv);
        let pos: Vec<(usize, V3)> = one_face.iter().zip(&at).zip(&fv).filter(|&(_, &v)| v > 0.0).map(|((&i, &q), _)| (i, q)).collect();
        if !pos.is_empty() {
            let pos_at: Vec<V3> = pos.iter().map(|&(_, q)| q).collect();
            let g2 = crate::eval::eval_grads(tape, ctx, &pos_at);
            for (&(i, q), g2) in pos.iter().zip(&g2) {
                if g2[0] > 0.0 {
                    out[i] = two_plane_occupancy(&g[i], pts[i], g2, q, s);
                }
            }
        }
    }
    for &i in &ask {
        if out[i].0 >= 1.0 - WHOLE {
            out[i] = all;
        } else if out[i].0 <= WHOLE {
            out[i] = none;
        }
    }
    (out, g, raw_g, cell_mono)
}

pub(crate) fn center(grid: &Grid, idx: [i64; 3]) -> V3 {
    let (a, b) = grid.cell_bounds(Cell { i: idx, size: 1 });
    [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0, (a[2] + b[2]) / 2.0]
}

pub(crate) fn at_xi(c: V3, h: f64, xi: V3) -> V3 {
    [c[0] + 0.5 * h * xi[0], c[1] + 0.5 * h * xi[1], c[2] + 0.5 * h * xi[2]]
}

pub(crate) fn occupied_centroid(f: &[f64; 4], s: f64) -> V3 {
    let Some((n, d)) = unit_plane(f) else {
        return [0.0; 3];
    };
    let w = s * (n[0].abs() + n[1].abs() + n[2].abs());
    let top = d.clamp(-0.5 * w, 0.5 * w);
    let c = 0.5 * (top - 0.5 * w);
    n.map(|g| (g * c).clamp(-0.5 * s, 0.5 * s))
}
