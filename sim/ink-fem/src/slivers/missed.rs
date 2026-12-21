//! A cell's missed material: deep boxes walked down from its faces and edges.

use super::Lattice;
use super::near::{Near, OWN};
use super::walk::{can_flush_mouth_in_cell, flush_mouth_air, flush_mouth_air_hint, segment_in_material, tape_for, touched, touched_with, walk, walk_checked};
use crate::eval::{Ctx, eval_interval_sign, eval_points};
use crate::tape::Tape;
use ink_core::{V3, eval, interval, v3};
use std::sync::Arc;

pub(super) const DEEP: f64 = 64.0;

fn points_4_and_center(b: &[interval::I; 3], c: V3) -> ([V3; 65], usize) {
    let w: V3 = std::array::from_fn(|a| b[a].hi - b[a].lo);
    let k: [usize; 3] = std::array::from_fn(|a| if w[a] > 0.0 { 4 } else { 1 });
    let count = k[0] * k[1] * k[2];
    let mut out = [[0.0; 3]; 65];
    for i in 0..count {
        let j = [i % k[0], i / k[0] % k[1], i / (k[0] * k[1])];
        out[i] = std::array::from_fn(|a| b[a].lo + (j[a] as f64 + 0.5) / k[a] as f64 * w[a]);
    }
    out[count] = c;
    (out, count + 1)
}

pub(super) fn points(b: &[interval::I; 3], n: usize) -> Vec<V3> {
    let w: V3 = std::array::from_fn(|a| b[a].hi - b[a].lo);
    let k: [usize; 3] = std::array::from_fn(|a| if w[a] > 0.0 { n } else { 1 });
    (0..k[0] * k[1] * k[2])
        .map(|i| {
            let j = [i % k[0], i / k[0] % k[1], i / (k[0] * k[1])];
            std::array::from_fn(|a| b[a].lo + (j[a] as f64 + 0.5) / k[a] as f64 * w[a])
        })
        .collect()
}

pub(super) struct Deep<'a> {
    pub(super) tape: &'a Tape,
    pub(super) full: &'a Tape,
    pub(super) local: Option<&'a crate::octree::Local<'a>>,
    pub(super) cell: [interval::I; 3],
    pub(super) mono_dir: [i8; 3],
    pub(super) can_flush_mouth: bool,
    pub(super) ctx: &'a Ctx,
    pub(super) floor: f64,
    pub(super) tol: f64,
    pub(super) empty: &'a dyn Fn(&[interval::I; 3]) -> bool,
    pub(super) band: &'a dyn Fn(&V3) -> bool,
    pub(super) counted: &'a dyn Fn(V3) -> bool,
    pub(super) lost: &'a dyn Fn(V3) -> bool,
    pub(super) lose: &'a dyn Fn(V3) -> bool,
    pub(super) thin: &'a dyn Fn(&[V3]),
}

impl Deep<'_> {
    fn walk(&self, b: [interval::I; 3], parent_anchor: Option<V3>) -> Option<V3> {
        // Pure-arithmetic band check before any tape evaluation: skips millions of interior-band sub-boxes.
        let mut corners = [[0.0; 3]; 8];
        let mut n_corners = 0usize;
        let xn = if b[0].lo < b[0].hi { 2 } else { 1 };
        let yn = if b[1].lo < b[1].hi { 2 } else { 1 };
        let zn = if b[2].lo < b[2].hi { 2 } else { 1 };
        let xs = [b[0].lo, b[0].hi];
        let ys = [b[1].lo, b[1].hi];
        let zs = [b[2].lo, b[2].hi];
        for &z in &zs[..zn] {
            for &y in &ys[..yn] {
                for &x in &xs[..xn] {
                    corners[n_corners] = [x, y, z];
                    n_corners += 1;
                }
            }
        }
        if corners[..n_corners].iter().all(self.band) {
            return None;
        }
        let (tape, ctx) = (tape_for(self.tape, self.full, &self.cell, &b), self.ctx);
        let q_min = if self.mono_dir != [0; 3] && (0..3).all(|a| b[a].lo >= self.cell[a].lo && b[a].hi <= self.cell[a].hi) {
            std::array::from_fn(|a| match self.mono_dir[a] {
                1 => interval::I::point(b[a].lo),
                -1 => interval::I::point(b[a].hi),
                _ => b[a],
            })
        } else {
            b
        };
        let r = eval_interval_sign(tape, ctx, q_min);
        if r.lo > 0.0 {
            return None;
        }
        let r_full = if q_min == b { r } else { eval_interval_sign(tape, ctx, b) };
        if r_full.lo > 0.0
            || touched(tape, self.full, self.local, &self.cell, ctx, &b, r_full)
            || flush_mouth_air_hint(tape, self.full, self.local, &self.cell, ctx, &b, r_full, self.can_flush_mouth)
        {
            return None;
        }
        if (self.empty)(&b) {
            return None;
        }
        let w: V3 = std::array::from_fn(|a| b[a].hi - b[a].lo);
        let c: V3 = std::array::from_fn(|a| b[a].mid());
        let (pts_arr, n_pts) = points_4_and_center(&b, c);
        let pts = &pts_arr[..n_pts];
        let all_solid = r_full.hi <= 0.0;
        let mut read_arr = [[0.0; 3]; 65];
        let mut n_read = 0usize;
        let (vc, v_min, grid_vals): (f64, f64, [f64; 64]) = if all_solid {
            for x in pts {
                if !(self.band)(x) {
                    read_arr[n_read] = *x;
                    n_read += 1;
                }
            }
            (0.0, 0.0, [0.0; 64])
        } else {
            thread_local! {
                static DEEP_V: std::cell::Cell<Vec<f64>> = const { std::cell::Cell::new(Vec::new()) };
            }
            let mut v = DEEP_V.try_with(std::cell::Cell::take).unwrap_or_default();
            eval_points(tape, ctx, pts, &mut v);
            let vc = v[n_pts - 1];
            let n_grid = n_pts - 1;
            let mut v_min = f64::INFINITY;
            let mut gv = [0.0; 64];
            for i in 0..n_grid {
                let val = v[i];
                gv[i] = val;
                if val < v_min {
                    v_min = val;
                }
            }
            for (x, &val) in pts.iter().zip(&v) {
                if val <= 0.0 && !(self.band)(x) {
                    read_arr[n_read] = *x;
                    n_read += 1;
                }
            }
            let _ = DEEP_V.try_with(|cell| cell.set(v));
            (vc, v_min, gv)
        };
        let (face, next_anchor) = match self.sort(&read_arr[..n_read], parent_anchor, all_solid) {
            Err(x) => return Some(x),
            Ok(res) => res,
        };
        let bottom = !(0..3).any(|a| w[a] > self.floor * (1.0 + 1e-9) && b[a].lo < c[a] && c[a] < b[a].hi);
        if (face && w.iter().all(|&w| w <= self.tol * (1.0 + 1e-9))) || bottom {
            return None;
        }
        if !all_solid && (vc > 0.0 || v_min > 0.0) {
            let g_b = eval::eval_interval_grad(tape, ctx, b);
            if vc > 0.0 && vc >= interval::lipschitz(&g_b) * 0.5 * interval::norm(w) {
                return None;
            }
            if g_b.d.iter().all(|d| d.lo.is_finite() && d.hi.is_finite()) {
                let sub_bound = interval::mul_up(0.125_000_000_001, interval::sum_up((0..3).map(|a| interval::mul_up(interval::mag(g_b.d[a]), w[a]))));
                if v_min > 0.0 && v_min > sub_bound {
                    return None;
                }
                return self.split_pruned(&b, next_anchor, &grid_vals[..n_pts - 1], sub_bound);
            }
        }
        self.split(&b, next_anchor)
    }
    pub(super) fn split(&self, b: &[interval::I; 3], parent_anchor: Option<V3>) -> Option<V3> {
        let can = |a: usize| {
            let m = b[a].mid();
            b[a].hi - b[a].lo > self.floor * (1.0 + 1e-9) && b[a].lo < m && m < b[a].hi
        };
        if !(0..3).any(can) {
            return None;
        }
        let halves = |a: usize| -> ([interval::I; 2], usize) {
            if !can(a) { ([b[a], b[a]], 1) } else { ([interval::I::new(b[a].lo, b[a].mid()), interval::I::new(b[a].mid(), b[a].hi)], 2) }
        };
        let ((h0, n0), (h1, n1), (h2, n2)) = (halves(0), halves(1), halves(2));
        h0[..n0].iter().find_map(|x| h1[..n1].iter().find_map(|y| h2[..n2].iter().find_map(|z| self.walk([*x, *y, *z], parent_anchor))))
    }
    /// Splits `b` while skipping any child whose already-evaluated 4x4(x4) subgrid points all exceed
    /// `sub_bound` (exact MVT proof that `f > 0` throughout that child).
    pub(super) fn split_pruned(&self, b: &[interval::I; 3], parent_anchor: Option<V3>, grid_vals: &[f64], sub_bound: f64) -> Option<V3> {
        let can = |a: usize| {
            let m = b[a].mid();
            b[a].hi - b[a].lo > self.floor * (1.0 + 1e-9) && b[a].lo < m && m < b[a].hi
        };
        if !(0..3).any(can) {
            return None;
        }
        let halves = |a: usize| -> ([interval::I; 2], usize) {
            if !can(a) { ([b[a], b[a]], 1) } else { ([interval::I::new(b[a].lo, b[a].mid()), interval::I::new(b[a].mid(), b[a].hi)], 2) }
        };
        let ((h0, n0), (h1, n1), (h2, n2)) = (halves(0), halves(1), halves(2));
        let k: [usize; 3] = std::array::from_fn(|a| if b[a].hi - b[a].lo > 0.0 { 4 } else { 1 });
        let range = |idx: usize, n: usize, ka: usize| -> std::ops::Range<usize> {
            if n == 1 || ka == 1 {
                0..ka
            } else if idx == 0 {
                0..2
            } else {
                2..4
            }
        };
        for ix in 0..n0 {
            for iy in 0..n1 {
                for iz in 0..n2 {
                    let mut all_air = true;
                    'check: for jz in range(iz, n2, k[2]) {
                        for jy in range(iy, n1, k[1]) {
                            for jx in range(ix, n0, k[0]) {
                                let gi = jx + k[0] * (jy + k[1] * jz);
                                if !(grid_vals[gi] > sub_bound) {
                                    all_air = false;
                                    break 'check;
                                }
                            }
                        }
                    }
                    if all_air {
                        continue;
                    }
                    if let Some(found) = self.walk([h0[ix], h1[iy], h2[iz]], parent_anchor) {
                        return Some(found);
                    }
                }
            }
        }
        None
    }
    pub(super) fn sort(&self, xs: &[V3], parent_anchor: Option<V3>, all_solid: bool) -> Result<(bool, Option<V3>), V3> {
        let mut joined: Vec<V3> = Vec::new();
        let mut by: Vec<V3> = Vec::new();
        for &x in xs {
            let by_line = if all_solid && !joined.is_empty() {
                // Entire box `b` satisfies `f <= 0`, so every segment between points of `b` stays in material.
                true
            } else {
                let nearest = joined.iter().min_by(|a, b| v3::norm(v3::sub(**a, x)).total_cmp(&v3::norm(v3::sub(**b, x)))).copied().or(parent_anchor);
                nearest.is_some_and(|y| {
                    let seg: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(x[a].min(y[a]), x[a].max(y[a])));
                    segment_in_material(tape_for(self.tape, self.full, &self.cell, &seg), self.ctx, x, y, 1e-9 * self.tol / OWN)
                })
            };
            if if by_line { !(self.counted)(x) && (self.lose)(x) } else { (self.lost)(x) } {
                return Err(x);
            }
            if by_line {
                by.push(x);
            }
            joined.push(x);
        }
        if !by.is_empty() {
            (self.thin)(&by);
        }
        Ok((!joined.is_empty(), joined.first().copied().or(parent_anchor)))
    }
}

#[cfg(test)]
pub(crate) fn missed_in_cell(tape: &Arc<Tape>, ctx: &Ctx, i: [i64; 3], ctr: V3, cell: [interval::I; 3], h: f64, lat: &Lattice, on: bool) -> Missed {
    missed_in_cell_with_monotone(tape, ctx, i, ctr, cell, h, lat, on, None)
}

pub(crate) fn missed_in_cell_with_monotone(
    tape: &Arc<Tape>,
    ctx: &Ctx,
    i: [i64; 3],
    ctr: V3,
    cell: [interval::I; 3],
    h: f64,
    lat: &Lattice,
    on: bool,
    precomputed_mono: Option<(bool, [interval::I; 3], [i8; 3])>,
) -> Missed {
    let at_end = |a: usize, high: bool| match high {
        false if cell[a].lo.is_finite() => cell[a].lo,
        true if cell[a].hi.is_finite() => cell[a].hi,
        _ => (ctr[a] + if high { 0.5 } else { -0.5 } * h).clamp(cell[a].lo, cell[a].hi),
    };
    let cb: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(at_end(a, false), at_end(a, true)));
    let t = tape_for(tape, lat.shape, &cell, &cb);
    let r = eval_interval_sign(t, ctx, cb);
    if r.lo > 0.0
        || r.hi <= 0.0
        || ((lat.cell)(i) == 0
            && ((r.lo == 0.0 && touched_with(t, lat.shape, lat.local, &cell, ctx, &cb, r, Some(lat.s))) || flush_mouth_air(t, lat.shape, lat.local, &cell, ctx, &cb, r)))
    {
        return Missed { found: Vec::new(), joined: Vec::new() };
    }
    let (monotone, mono_dir) = match precomputed_mono {
        Some((m, mb, md)) if mb == cb || (m && (0..3).all(|a| mb[a].lo <= cb[a].lo && mb[a].hi >= cb[a].hi)) => {
            let dir = if (0..3).all(|a| mb[a].lo <= cb[a].lo && mb[a].hi >= cb[a].hi) { md } else { [0; 3] };
            (m, dir)
        }
        _ => {
            let cg = eval::eval_interval_grad(t, ctx, cb).d;
            let finite = cg.iter().all(|d| d.lo.is_finite() && d.hi.is_finite());
            let md = if finite {
                std::array::from_fn(|a| {
                    if cg[a].lo >= 0.0 {
                        1
                    } else if cg[a].hi <= 0.0 {
                        -1
                    } else {
                        0
                    }
                })
            } else {
                [0; 3]
            };
            let m = finite
                && cg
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
            (m, md)
        }
    };
    let can_flush_mouth = can_flush_mouth_in_cell(t, ctx, cb);
    let nb = Near::of(lat, i, cell, tape, on, monotone, mono_dir, can_flush_mouth);
    walk_cell(tape, ctx, i, ctr, h, lat, &nb);
    Missed { found: nb.found.into_inner(), joined: nb.joined.into_inner() }
}

pub(crate) struct Missed {
    pub(crate) found: Vec<V3>,
    pub(crate) joined: Vec<V3>,
}

fn walk_cell(tape: &Tape, ctx: &Ctx, i: [i64; 3], ctr: V3, h: f64, lat: &Lattice, nb: &Near) -> Option<V3> {
    let xs = [-1.0, -0.75, -0.25, 0.25, 0.75, 1.0];
    let at = |a: usize, j: usize| match j {
        0 if nb.cell[a].lo.is_finite() => nb.cell[a].lo,
        5 if nb.cell[a].hi.is_finite() => nb.cell[a].hi,
        _ => (ctr[a] + 0.5 * h * xs[j]).clamp(nb.cell[a].lo, nb.cell[a].hi),
    };
    let floor = h / 8.0;
    let edges: [[f64; 5]; 3] = std::array::from_fn(|a| nb.edges(lat, a));
    let unclipped = (0..3).all(|a| {
        edges[a][0] == at(a, 0)
            && edges[a][4] == at(a, 5)
            && edges[a][0] < at(a, 1)
            && at(a, 1) < edges[a][1]
            && edges[a][1] < at(a, 2)
            && at(a, 2) < edges[a][2]
            && edges[a][2] < at(a, 3)
            && at(a, 3) < edges[a][3]
            && edges[a][3] < at(a, 4)
            && at(a, 4) < edges[a][4]
    });
    for ax in 0..3 {
        let (u, w) = ((ax + 1) % 3, (ax + 2) % 3);
        for n in 1..5 {
            let rect = |k: [usize; 2], l: [usize; 2]| -> [interval::I; 3] {
                let mut b = [interval::I::new(at(ax, n), at(ax, n)); 3];
                b[u] = interval::I::new(at(u, k[0]), at(u, k[1]));
                b[w] = interval::I::new(at(w, l[0]), at(w, l[1]));
                b
            };
            if unclipped && nb.monotone {
                let m_ax = (n - 1) as i64;
                let mut any_unseen = false;
                'check_slice: for mu in 0..4i64 {
                    for mw in 0..4i64 {
                        let mut k = [0i64; 3];
                        k[ax] = m_ax;
                        k[u] = mu;
                        k[w] = mw;
                        let g = [nb.base[0] + 4 + k[0], nb.base[1] + 4 + k[1], nb.base[2] + 4 + k[2]];
                        if !nb.seen(g) {
                            any_unseen = true;
                            break 'check_slice;
                        }
                    }
                }
                if !any_unseen {
                    continue;
                }
            }
            let plane = rect([0, 5], [0, 5]);
            if eval_interval_sign(tape_for(tape, lat.shape, &nb.cell, &plane), ctx, nb.min_box(&plane)).lo > 0.0 {
                continue;
            }
            if unclipped {
                let m_ax = n - 1;
                for mu in 0..4usize {
                    for mw in 0..4usize {
                        let mut k = [0i64; 3];
                        k[ax] = m_ax as i64;
                        k[u] = mu as i64;
                        k[w] = mw as i64;
                        let g = [nb.base[0] + 4 + k[0], nb.base[1] + 4 + k[1], nb.base[2] + 4 + k[2]];
                        let (seen_g, mine) = if nb.seen(g) {
                            let m = nb.past(lat, tape, ctx, g);
                            if m.is_none() {
                                continue;
                            }
                            (true, m)
                        } else {
                            if nb.whole(lat, tape, ctx, g) == Some(false) {
                                continue;
                            }
                            (false, None)
                        };
                        let mut sb = [interval::I::new(at(ax, n), at(ax, n)); 3];
                        sb[u] = interval::I::new(edges[u][mu], edges[u][mu + 1]);
                        sb[w] = interval::I::new(edges[w][mw], edges[w][mw + 1]);
                        let mut sc = [[0.0; 3]; 4];
                        let ax_v = sb[ax].lo;
                        for (ci, &(uv, wv)) in [(sb[u].lo, sb[w].lo), (sb[u].hi, sb[w].lo), (sb[u].lo, sb[w].hi), (sb[u].hi, sb[w].hi)].iter().enumerate() {
                            sc[ci][ax] = ax_v;
                            sc[ci][u] = uv;
                            sc[ci][w] = wv;
                        }
                        if let Some(ref m) = mine {
                            if !sc.iter().any(|x| m.past(x)) {
                                continue;
                            }
                        } else if !seen_g && nb.beside(g).next().is_some() && nb.own(lat, ctx, g, &sc) {
                            continue;
                        }
                        let t_sb = tape_for(tape, lat.shape, &nb.cell, &sb);
                        let sb_min = nb.min_box(&sb);
                        let r_sb = eval_interval_sign(t_sb, ctx, sb_min);
                        if r_sb.lo > 0.0 || {
                            let r_full = if sb_min == sb { r_sb } else { eval_interval_sign(t_sb, ctx, sb) };
                            r_full.lo > 0.0
                                || touched(t_sb, lat.shape, lat.local, &nb.cell, ctx, &sb, r_full)
                                || flush_mouth_air_hint(t_sb, lat.shape, lat.local, &nb.cell, ctx, &sb, r_full, nb.can_flush_mouth)
                        } {
                            continue;
                        }
                        let u_mid = at(u, mu + 1);
                        let w_mid = at(w, mw + 1);
                        let u_halves = [interval::I::new(edges[u][mu], u_mid), interval::I::new(u_mid, edges[u][mu + 1])];
                        let w_halves = [interval::I::new(edges[w][mw], w_mid), interval::I::new(w_mid, edges[w][mw + 1])];
                        let mut live_qs: [[interval::I; 3]; 4] = [sb; 4];
                        let mut n_live = 0usize;
                        for &uh in &u_halves {
                            for &wh in &w_halves {
                                let mut q = sb;
                                q[u] = uh;
                                q[w] = wh;
                                let t_q = tape_for(tape, lat.shape, &nb.cell, &q);
                                let q_min = nb.min_box(&q);
                                let r_q = eval_interval_sign(t_q, ctx, q_min);
                                if r_q.lo > 0.0 || {
                                    let r_full = if q_min == q { r_q } else { eval_interval_sign(t_q, ctx, q) };
                                    r_full.lo > 0.0
                                        || touched(t_q, lat.shape, lat.local, &nb.cell, ctx, &q, r_full)
                                        || flush_mouth_air_hint(t_q, lat.shape, lat.local, &nb.cell, ctx, &q, r_full, nb.can_flush_mouth)
                                } {
                                    continue;
                                }
                                live_qs[n_live] = q;
                                n_live += 1;
                            }
                        }
                        if n_live == 0 {
                            continue;
                        }
                        if n_live >= 2 {
                            let union_q = if n_live == 4 {
                                sb
                            } else {
                                let mut uq = live_qs[0];
                                for q in &live_qs[1..n_live] {
                                    for a in 0..3 {
                                        uq[a] = interval::I::new(uq[a].lo.min(q[a].lo), uq[a].hi.max(q[a].hi));
                                    }
                                }
                                uq
                            };
                            let mut uc = [[0.0; 3]; 4];
                            let u_xs = [union_q[u].lo, union_q[u].hi];
                            let w_xs = [union_q[w].lo, union_q[w].hi];
                            let ax_v = union_q[ax].lo;
                            for (ci, &(uv, wv)) in [(u_xs[0], w_xs[0]), (u_xs[1], w_xs[0]), (u_xs[0], w_xs[1]), (u_xs[1], w_xs[1])].iter().enumerate() {
                                uc[ci][ax] = ax_v;
                                uc[ci][u] = uv;
                                uc[ci][w] = wv;
                            }
                            let cleared = if let Some(ref m) = mine {
                                !uc.iter().any(|x| m.past(x)) || m.empty(tape_for(tape, lat.shape, &nb.cell, &union_q), ctx, &union_q)
                            } else if !seen_g && nb.beside(g).next().is_some() {
                                nb.own(lat, ctx, g, &uc) || nb.own_clear(lat, tape, ctx, g, &union_q)
                            } else {
                                false
                            };
                            if cleared {
                                continue;
                            }
                        }
                        for &q in &live_qs[..n_live] {
                            if let Some(x) = walk_checked(tape, ctx, q, floor, lat, nb, Some(g), true) {
                                return Some(x);
                            }
                        }
                    }
                }
                continue;
            }
            for k in 0..5 {
                for l in 0..5 {
                    let b = rect([k, k + 1], [l, l + 1]);
                    let ks = |a: usize| (0..4).filter(move |&m| edges[a][m + 1] >= b[a].lo && edges[a][m] <= b[a].hi);
                    let settled = (0..3).all(|a| b[a].lo >= edges[a][0] && b[a].hi <= edges[a][4])
                        && ks(0).all(|k0| {
                            ks(1).all(|k1| {
                                ks(2).all(|k2| {
                                    let g = [nb.base[0] + 4 + k0 as i64, nb.base[1] + 4 + k1 as i64, nb.base[2] + 4 + k2 as i64];
                                    if nb.seen(g) { nb.past(lat, tape, ctx, g).is_none() } else { nb.whole(lat, tape, ctx, g) == Some(false) }
                                })
                            })
                        });
                    if settled {
                        continue;
                    }
                    if let Some(x) = walk(tape, ctx, b, floor, lat, nb, None) {
                        return Some(x);
                    }
                }
            }
        }
        if !nb.monotone {
            // A rod between two seen samples along the axis can cross no plane outside their
            // bands, so the face their boxes share is walked too, just inside the upper box.
            for n in 1..5 {
                for (ju, jw) in (1..5).flat_map(|ju| (1..5).map(move |jw| (ju, jw))) {
                    let mut j = [0usize; 3];
                    (j[ax], j[u], j[w]) = (n, ju, jw);
                    let up: [i64; 3] = std::array::from_fn(|a| 4 * i[a] + j[a] as i64 - 1);
                    let down: [i64; 3] = std::array::from_fn(|a| up[a] - i64::from(a == ax));
                    if !(nb.seen(up) && nb.seen(down)) {
                        continue;
                    }
                    let Some(own) = nb.past(lat, tape, ctx, up) else { continue };
                    let (Some(lower), Some(upper)) = (nb.region(lat, ctx, down), nb.region(lat, ctx, up)) else { continue };
                    if !(lower.planes.iter().any(|p| p[ax] > 1e-9) && upper.planes.iter().any(|p| p[ax] < -1e-9)) {
                        continue;
                    }
                    let sb = nb.sample_box(lat, up);
                    let apart = (0..5).any(|q| {
                        let x: V3 = std::array::from_fn(|a| {
                            if a == ax {
                                sb[a].lo
                            } else if q == 4 {
                                sb[a].mid()
                            } else if q >> usize::from(a == w) & 1 == 1 {
                                sb[a].hi
                            } else {
                                sb[a].lo
                            }
                        });
                        own.past(&x) && lower.at(x) > lower.band
                    });
                    if !apart || sb[ax].lo >= sb[ax].hi {
                        continue;
                    }
                    let mut b = sb;
                    let p = (sb[ax].lo + 1e-6 * lat.s).max(sb[ax].lo.next_up()).min(sb[ax].hi);
                    b[ax] = interval::I::new(p, p);
                    if let Some(x) = walk(tape, ctx, b, floor, lat, nb, Some(up)) {
                        return Some(x);
                    }
                }
            }
        }
    }
    None
}
