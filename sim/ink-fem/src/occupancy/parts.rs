//! Material held under sets of planes, glued gaps, and the cells a surface crosses.

use super::Cov;
use super::planes::{NONE, centred, part_from, plane_at, plane_occupancy, plane_of, unit_normal, unit_plane};
use crate::cells::{K, Placed, locate, place};
use crate::eval::{Ctx, eval_interval, eval_points};
use crate::hold;
use crate::octree::Grid;
use crate::tape::Tape;
use ink_core::{V3, interval, v3};
use std::sync::Arc;

pub(crate) const SECANT_STEPS: usize = 8;

pub(super) fn two_plane_occupancy(a: &[f64; 4], p: V3, b: &[f64; 4], q: V3, s: f64) -> (f64, V3, Cov) {
    let b = match unit_plane(b) {
        Some((bn, bd)) => [v3::dot(bn, v3::sub(p, q)) - bd, bn[0], bn[1], bn[2]],
        None => [b[0] + (0..3).map(|k| b[1 + k] * (p[k] - q[k])).sum::<f64>(), b[1], b[2], b[3]],
    };
    points_part(s, |d| ![a, &b].iter().any(|g| plane_at(g, d) > 0.0))
}

fn points_part(s: f64, keep: impl Fn(V3) -> bool) -> (f64, V3, Cov) {
    const N: usize = 8;
    let (mut n, mut sum, mut sq) = (0usize, [0.0; 3], [0.0; 6]);
    for i in 0..N * N * N {
        let d: V3 = std::array::from_fn(|k| ((([i % N, (i / N) % N, i / (N * N)][k]) as f64 + 0.5) / N as f64 - 0.5) * s);
        if !keep(d) {
            continue;
        }
        n += 1;
        sum = v3::add(sum, d);
        sq.iter_mut().zip(centred(d)).for_each(|(a, b)| *a += b);
    }
    if n == 0 {
        return NONE;
    }
    let (c, cell): (V3, f64) = (sum.map(|v| v / n as f64), (s / N as f64).powi(2) / 12.0);
    let cc = centred(c);
    (n as f64 / (N * N * N) as f64, c, std::array::from_fn(|k| sq[k] / n as f64 - cc[k] + if k < 3 { cell } else { 0.0 }))
}

pub(crate) fn planes_part(first: Option<&[f64; 4]>, planes: &[[f64; 4]], s: f64) -> (f64, V3, Cov) {
    sets_part(first, &planes.iter().map(|g| (vec![*g], true)).collect::<Vec<_>>(), s)
}

const MAX_SETS_OUTER: usize = 16;

pub(crate) fn sets_part(first: Option<&[f64; 4]>, sets: &[(Vec<[f64; 4]>, bool)], s: f64) -> (f64, V3, Cov) {
    let mut inner: Vec<[f64; 4]> = first.into_iter().copied().collect();
    let mut outer: Vec<&Vec<[f64; 4]>> = Vec::new();
    for (planes, inside) in sets {
        if *inside {
            inner.extend(planes.iter().copied());
        } else if planes.is_empty() {
            return NONE;
        } else if planes.len() == 1 {
            if unit_plane(&planes[0]).is_some() {
                inner.push(planes[0].map(|v| -v));
            } else if planes[0][0] < 0.0 {
                return NONE;
            }
        } else {
            outer.push(planes);
        }
    }
    if outer.len() > MAX_SETS_OUTER {
        return sets_part_points(&inner, &outer, s);
    }
    let (mut v, mut m1, mut m2) = (0.0, [0.0; 3], [0.0; 6]);
    for t in 0..(1u32 << outer.len()) {
        let planes: Vec<[f64; 4]> = inner.iter().copied().chain(outer.iter().enumerate().filter(|(q, _)| t >> q & 1 == 1).flat_map(|(_, o)| o.iter().copied())).collect();
        let (pv, p1, p2) = hold::within(&planes, s);
        let sign = if t.count_ones() % 2 == 0 { 1.0 } else { -1.0 };
        v += sign * pv;
        (0..3).for_each(|k| m1[k] += sign * p1[k]);
        (0..6).for_each(|k| m2[k] += sign * p2[k]);
    }
    part_from(v, m1, m2, s)
}

fn sets_part_points(inner: &[[f64; 4]], outer: &[&Vec<[f64; 4]>], s: f64) -> (f64, V3, Cov) {
    let mut in_planes: Vec<[f64; 4]> = Vec::with_capacity(inner.len());
    for g in inner {
        match unit_plane(g) {
            Some(p) => in_planes.push(plane_of(p)),
            None if g[0] < 0.0 => {}
            None => return NONE,
        }
    }
    let mut out_sets: Vec<Vec<[f64; 4]>> = Vec::with_capacity(outer.len());
    for o in outer {
        let mut set = Vec::with_capacity(o.len());
        let mut empty = false;
        for g in *o {
            match unit_plane(g) {
                Some(p) => set.push(plane_of(p)),
                None if g[0] < 0.0 => {}
                None => {
                    empty = true;
                    break;
                }
            }
        }
        if empty {
            continue;
        }
        if set.is_empty() {
            return NONE;
        }
        out_sets.push(set);
    }
    points_part(s, |d| !(in_planes.iter().any(|g| plane_at(g, d) > 0.0) || out_sets.iter().any(|o| o.iter().all(|g| plane_at(g, d) <= 0.0))))
}

pub(crate) fn clipped_cov(g: &[f64; 4], s: f64) -> Cov {
    const M: usize = 8;
    let k = (0..3).max_by(|&a, &b| g[1 + a].abs().total_cmp(&g[1 + b].abs())).unwrap_or(2);
    let (i, j) = ((k + 1) % 3, (k + 2) % 3);
    let (gk, half, w) = (g[1 + k], 0.5 * s, s / M as f64);
    let (mut vol, mut m1, mut m2) = (0.0, [0.0; 3], [0.0; 6]);
    for c in 0..M * M {
        let mut d = [0.0; 3];
        d[i] = ((c % M) as f64 + 0.5) * w - half;
        d[j] = ((c / M) as f64 + 0.5) * w - half;
        let a = g[0] + g[1 + i] * d[i] + g[1 + j] * d[j];
        let (lo, hi) = if gk == 0.0 {
            if a <= 0.0 { (-half, half) } else { (0.0, 0.0) }
        } else if gk > 0.0 {
            (-half, (-a / gk).clamp(-half, half))
        } else {
            ((-a / gk).clamp(-half, half), half)
        };
        let len = hi - lo;
        if len <= 0.0 {
            continue;
        }
        let (t1, t2) = ((hi * hi - lo * lo) / 2.0, (hi * hi * hi - lo * lo * lo) / 3.0);
        vol += len;
        m1[i] += len * d[i];
        m1[j] += len * d[j];
        m1[k] += t1;
        let mut sq = [0.0; 3];
        sq[i] = len * (d[i] * d[i] + w * w / 12.0);
        sq[j] = len * (d[j] * d[j] + w * w / 12.0);
        sq[k] = t2;
        let mut cross = [[0.0; 3]; 3];
        cross[i][j] = len * d[i] * d[j];
        cross[i][k] = d[i] * t1;
        cross[j][k] = d[j] * t1;
        let at = |a: usize, b: usize| cross[a.min(b)][a.max(b)] + cross[a.max(b)][a.min(b)];
        let add = [sq[0], sq[1], sq[2], at(0, 1), at(1, 2), at(0, 2)];
        m2.iter_mut().zip(add).for_each(|(m, v)| *m += v);
    }
    if vol <= 0.0 {
        return [0.0; 6];
    }
    let cc = centred(m1.map(|v| v / vol));
    std::array::from_fn(|n| m2[n] / vol - cc[n])
}

pub(crate) fn glued_gap(t: &Tape, whole: &Arc<Tape>, local: Option<&crate::octree::Local>, ctx: &Ctx, pts: &[V3], partial_mask: u64, h: f64, centre: V3) -> Option<(f64, V3)> {
    if partial_mask == 0 {
        return None;
    }
    let s = h / K as f64;
    let partial: Vec<V3> = pts.iter().enumerate().filter(|&(i, _)| partial_mask >> i & 1 == 1).map(|(_, &p)| p).collect();
    if partial.is_empty() {
        return None;
    }
    let cut = |g: &[f64; 4]| {
        let o = plane_occupancy(g, s);
        o > 0.0 && o < 1.0
    };
    let steps: Vec<(V3, V3)> =
        partial.iter().zip(crate::eval::eval_grads(t, ctx, &partial)).filter(|(_, g)| cut(g)).filter_map(|(p, g)| unit_normal(&g).map(|n| (*p, n))).collect();
    if steps.is_empty() {
        return None;
    }
    let next: Vec<V3> = steps.iter().map(|(p, n)| std::array::from_fn(|a| p[a] + s * n[a])).collect();
    let next_tape = local.map(|l| {
        let pad = 0.5 * h + s;
        let bx: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(centre[a] - pad, centre[a] + pad));
        l.tape_over(&bx)
    });
    let next_t: &Tape = next_tape.as_deref().unwrap_or(whole);
    let ahead: Vec<(V3, V3, V3)> = steps
        .iter()
        .zip(&next)
        .zip(crate::eval::eval_grads(next_t, ctx, &next))
        .filter(|((pn, _), g)| unit_normal(g).is_some_and(|ng| -v3::dot(ng, pn.1) > 0.5) && plane_occupancy(g, s) > 0.0)
        .map(|((&(p, n), &q), _)| (p, q, n))
        .collect();
    if ahead.is_empty() {
        return None;
    }
    let lo: V3 = std::array::from_fn(|a| centre[a] - 1.5 * h);
    let hi: V3 = std::array::from_fn(|a| centre[a] + 1.5 * h);
    let base_block = local.map(|l| l.tape_over(&std::array::from_fn(|a| interval::I::new(lo[a], hi[a]))));
    let block = crate::query::focus(base_block.as_ref().unwrap_or(whole), ctx, lo, hi);
    const ALONG: usize = 192;
    let mut line = Vec::with_capacity(ALONG);
    let mut f = Vec::with_capacity(ALONG);
    let mut candidates: Vec<(V3, V3, V3, f64, V3)> = Vec::new();
    for (p, q, n) in ahead {
        line.clear();
        line.extend((0..ALONG).map(|k| std::array::from_fn(|a| p[a] + s * (3.0 * (k as f64 + 0.5) / ALONG as f64 - 1.0) * n[a])));
        eval_points(&block, ctx, &line, &mut f);
        let (mut best, mut run) = ((0, 0), 0);
        for (k, v) in f.iter().enumerate() {
            run = if *v > 0.0 { run + 1 } else { 0 };
            if run > best.1 {
                best = (k + 1 - run, run);
            }
        }
        if best.1 > 0 && !f[best.0 + best.1..].iter().any(|v| *v <= 0.0) {
            continue;
        }
        // No air found proves nothing (a hairline passes between any points): a gap of width 0.
        let width = 3.0 * s * best.1 as f64 / ALONG as f64;
        let mid = if best.1 == 0 { std::array::from_fn(|a| 0.5 * (p[a] + q[a])) } else { line[best.0 + best.1 / 2] };
        candidates.push((p, q, n, width, mid));
    }
    if candidates.is_empty() {
        return None;
    }
    let piece = block_pieces(&block, ctx, lo, h);
    let b = 3.0 * h / FINE as f64;
    let label = |q: V3| -> u32 {
        let i: [i64; 3] = std::array::from_fn(|a| ((q[a] - lo[a]) / b).floor() as i64);
        if i.iter().all(|&v| (0..FINE as i64).contains(&v)) { piece[i[0] as usize + FINE * (i[1] as usize + FINE * i[2] as usize)] } else { 0 }
    };
    let seed = |from: V3, d: V3| (0..=(2.0 * s / b).ceil() as usize).map(|k| label(std::array::from_fn(|a| from[a] + 0.5 * b * k as f64 * d[a]))).find(|&l| l != 0);
    let mut out: Option<(f64, V3)> = None;
    for (p, q, n, width, mid) in candidates {
        if out.is_some_and(|o| width >= o.0) {
            continue;
        }
        if let (Some(a), Some(c)) = (seed(p, n.map(|v| -v)), seed(q, n))
            && a == c
        {
            continue;
        }
        out = Some((width, mid));
    }
    out
}

pub(crate) fn surface_normals(part: &Tape, ctx: &Ctx, pts: &[V3]) -> Vec<Option<V3>> {
    let mut at = pts.to_vec();
    for _ in 0..3 {
        let g = crate::eval::eval_grads(part, ctx, &at);
        for (p, g) in at.iter_mut().zip(&g) {
            if let Some((n, d)) = unit_plane(g) {
                *p = v3::add(*p, v3::scale(n, d));
            }
        }
    }
    crate::eval::eval_grads(part, ctx, &at).iter().map(unit_normal).collect()
}

const FINE: usize = 32;

fn block_pieces(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, h: f64) -> Vec<u32> {
    let b = 3.0 * h / FINE as f64;
    let mut full = vec![false; FINE * FINE * FINE];
    let mut stack: Vec<([usize; 3], usize, Arc<Tape>)> = vec![([0usize; 3], FINE, tape.clone())];
    let mut ch: Vec<u8> = Vec::new();
    while let Some((i, n, t)) = stack.pop() {
        let bx: [interval::I; 3] = std::array::from_fn(|a| interval::I::new(lo[a] + i[a] as f64 * b, lo[a] + (i[a] + n) as f64 * b));
        let narrow = n >= 4 && t.len() > 24;
        let r = if narrow {
            ch.clear();
            ch.resize(t.len(), ink_core::tape::BOTH);
            eval_interval(&t, ctx, bx, Some(&mut ch))
        } else {
            eval_interval(&t, ctx, bx, None)
        };
        let is_solid = if r.all_inside() {
            true
        } else if n == 1 && r.may_be_inside() {
            // `sign::solid` proves the whole voxel is solid (`f <= 0` everywhere), so an air
            // midpoint immediately refutes it without running cut-level proofs.
            let mid = std::array::from_fn(|a| lo[a] + (i[a] as f64 + 0.5) * b);
            ink_core::eval::eval_point(&t, ctx, mid) <= 0.0 && ink_core::sign::solid(&t, ctx, bx)
        } else {
            false
        };
        if is_solid {
            for z in i[2]..i[2] + n {
                for y in i[1]..i[1] + n {
                    full[i[0] + FINE * (y + FINE * z)..i[0] + n + FINE * (y + FINE * z)].fill(true);
                }
            }
        } else if r.may_be_inside() && n > 1 {
            let child_tape = if narrow { t.narrowed(&ch) } else { t };
            let m = n / 2;
            for k in 0..8 {
                stack.push(([i[0] + (k & 1) * m, i[1] + (k >> 1 & 1) * m, i[2] + (k >> 2 & 1) * m], m, child_tape.clone()));
            }
        }
    }
    let mut piece = vec![0u32; full.len()];
    let mut next = 0;
    for start in 0..full.len() {
        if !full[start] || piece[start] != 0 {
            continue;
        }
        next += 1;
        piece[start] = next;
        let mut todo = vec![start];
        while let Some(k) = todo.pop() {
            let at = [k % FINE, (k / FINE) % FINE, k / (FINE * FINE)];
            for a in 0..3 {
                for up in [false, true] {
                    if (up && at[a] + 1 == FINE) || (!up && at[a] == 0) {
                        continue;
                    }
                    let step = [1, FINE, FINE * FINE][a];
                    let j = if up { k + step } else { k - step };
                    if full[j] && piece[j] == 0 {
                        piece[j] = next;
                        todo.push(j);
                    }
                }
            }
        }
    }
    piece
}

pub(crate) fn surface_cell<T: Placed>(
    cells: &[T],
    at: &dyn Fn([i64; 3]) -> std::ops::Range<usize>,
    grid: &Grid,
    finest: u8,
    q: V3,
    n: V3,
    takes: &dyn Fn(usize) -> bool,
) -> Option<(usize, V3)> {
    let holding = |p: V3| -> Option<(usize, f64, V3)> {
        let idx: [i64; 3] = std::array::from_fn(|a| ((p[a] - grid.origin[a]) / grid.h).floor() as i64);
        let (ci, xi) = locate(cells, at(idx), grid, p)?;
        let size = place(grid, &cells[ci]).1;
        Some((ci, size, std::array::from_fn(|a| xi[a] + (q[a] - p[a]) * 2.0 / size)))
    };
    let taken = |c: Option<(usize, f64, V3)>| c.filter(|c| takes(c.0)).map(|c| (c.0, c.2));
    let here = holding(q);
    if let Some(c) = taken(here) {
        return Some(c);
    }
    let sizes: Vec<f64> = match here {
        Some(c) => vec![c.1],
        None => (0..=finest).rev().map(|l| grid.h / f64::from(1u32 << l)).collect(),
    };
    sizes.iter().find_map(|&size| taken(holding(std::array::from_fn(|a| q[a] - 0.5 * size * n[a]))))
}
