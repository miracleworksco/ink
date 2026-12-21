use super::brick::{B, Brick, cell_of, padded_box};
use super::build::{CellSet, Cells};
use super::proof::{CROSSED, FOUND, INSIDE, PROVEN, proven, resolve_untried};
use super::report::Ran;
use super::samples::Samples;
use crate::octree::{Cell, Grid};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads, eval_interval};
use ink_core::hash::MixHash;
use ink_core::interval::I;
use ink_core::sign::inside;
use ink_core::tape::{Pass, Tape};
use ink_core::v3::unit;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) fn finest_length(lo: V3, hi: V3) -> f64 {
    1e-9 * lo.iter().chain(&hi).fold(1e3f64, |m, x| m.max(x.abs()))
}

const PART_COST: f64 = 27.0 + 8.0 * 2.0;
const SUB_SIDE: usize = (B as usize) / 2;
const SUB_BLOCKS: usize = SUB_SIDE * SUB_SIDE * SUB_SIDE;
const _: () = assert!(B > 0 && B % 2 == 0);

pub(super) fn lattice_points(lo: V3, hi: V3) -> impl Iterator<Item = V3> {
    let mid: V3 = std::array::from_fn(|a| I::new(lo[a], hi[a]).mid());
    let coords = [lo, mid, hi];
    (0..27).map(move |q| -> V3 { std::array::from_fn(|a| coords[(q / [1, 3, 9][a]) % 3][a]) })
}

pub(super) fn searched_cells(allowed: f64, h: f64, finest: f64) -> usize {
    if 0.5 * h >= finest { (allowed / PART_COST).max(0.0) as usize } else { 0 }
}

pub(super) fn search(
    bricks: &mut [Brick],
    whole: &Arc<Tape>,
    ctx: &Ctx,
    grid: &Grid,
    allowed: f64,
    finest: f64,
    cells: &Cells,
    failing: &mut CellSet,
    untried_cells: &mut HashMap<[i64; 3], (usize, u16), MixHash>,
    ran: &Ran,
) -> (Vec<([i64; 3], V3, bool, f64)>, f64, f64, HashMap<(u32, u16), f64>) {
    let h = grid.h;
    let range_of = |plo: V3, phi: V3| -> [std::ops::RangeInclusive<i64>; 3] {
        std::array::from_fn(|a| {
            let first = ((phi[a] - 1.5 * h - grid.origin[a]) / h).ceil() as i64;
            let last = ((plo[a] + 0.5 * h - grid.origin[a]) / h).floor() as i64;
            first..=last
        })
    };
    let open: usize = bricks.iter().map(|b| b.open.iter().filter(|o| o.1 & CROSSED == 0).count()).sum();
    let box_of = |i0: [i64; 3], k: u16| {
        let lo = grid.pos(cell_of(i0, k));
        (lo, lo.map(|x| x + h))
    };
    let (mut spacing, mut left, mut samples, mut coarsest) = (h, allowed, 0.0, 0.0f64);
    let affords = |left: f64| (left / PART_COST).max(0.0) as usize;
    let mut parts: Vec<(V3, V3, u32, u32)> = Vec::new();
    let first = searched_cells(allowed, h, finest).min(open);
    'cells: for (bi, b) in bricks.iter_mut().enumerate() {
        let i0 = b.i0;
        for (oi, o) in b.open.iter_mut().enumerate().filter(|o| o.1.1 & CROSSED == 0) {
            if parts.len() == first {
                break 'cells;
            }
            o.1 |= PROVEN;
            let (lo, hi) = box_of(i0, o.0);
            parts.push((lo, hi, bi as u32, oi as u32));
        }
    }
    if first < open {
        coarsest = h;
    }
    let mut stopped: Vec<(u32, u32, f64)> = Vec::new();
    let mut found: Vec<(u32, u32, V3)> = Vec::new();
    while !parts.is_empty() {
        let k = if 0.5 * spacing < finest { 0 } else { affords(left).min(parts.len()) };
        if k < parts.len() {
            coarsest = coarsest.max(spacing);
            stopped.extend(parts.drain(k..).map(|p| (p.2, p.3, spacing)));
        }
        if k == 0 {
            break;
        }
        let cost = PART_COST * k as f64;
        (left, samples, spacing) = (left - cost, samples + cost, 0.5 * spacing);
        let groups: Vec<&[(V3, V3, u32, u32)]> = parts.chunk_by(|a, b| a.2 == b.2).collect();
        let level: Vec<(Vec<Option<(u32, u32, V3)>>, Vec<Vec<(u32, u32, V3)>>, Vec<Vec<(V3, V3, u32, u32, bool)>>, Vec<(usize, u16)>)> = {
            let (bricks_ref, failing_ref, untried_ref) = (&*bricks, &*failing, &*untried_cells);
            let known_accepted = |c: [i64; 3]| cells.contains_key(&c) && !failing_ref.contains(&c) && !untried_ref.contains_key(&c);
            let known_covered = |plo: V3, phi: V3| {
                let [rx, ry, rz] = range_of(plo, phi);
                rx.clone().any(|i| ry.clone().any(|j| rz.clone().any(|k| known_accepted([i, j, k]))))
            };
            let collect_untried = |plo: V3, phi: V3, need: &mut Vec<(usize, u16)>| -> bool {
                if untried_ref.is_empty() {
                    return false;
                }
                let [rx, ry, rz] = range_of(plo, phi);
                let mut any = false;
                for i in rx {
                    for j in ry.clone() {
                        for k in rz.clone() {
                            if let Some(&u) = untried_ref.get(&[i, j, k]) {
                                need.push(u);
                                any = true;
                            }
                        }
                    }
                }
                any
            };
            groups
                .par_iter()
                .map(|g| {
                    let b = &bricks_ref[g[0].2 as usize];
                    let held = padded_box(grid, Cell { i: b.i0, size: B });
                    let brick_tape = b.tape.clone().unwrap_or_else(|| {
                        ran.tapes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        crate::query::focus(whole, ctx, held.map(|i| i.lo), held.map(|i| i.hi))
                    });
                    let mut sub_parts: [Vec<usize>; SUB_BLOCKS] = std::array::from_fn(|_| Vec::new());
                    let mut sub_boxes: [Option<(V3, V3)>; SUB_BLOCKS] = [None; SUB_BLOCKS];
                    for (q, &(lo, hi, _, oi)) in g.iter().enumerate() {
                        let k = b.open[oi as usize].0 as usize;
                        let (bx_i, by_i, bz_i) = (k % B as usize, k / B as usize % B as usize, k / (B * B) as usize);
                        let sid = (bx_i / 2) + SUB_SIDE * ((by_i / 2) + SUB_SIDE * (bz_i / 2));
                        sub_parts[sid].push(q);
                        sub_boxes[sid] = Some(match sub_boxes[sid] {
                            None => (lo, hi),
                            Some((alo, ahi)) => (std::array::from_fn(|a| alo[a].min(lo[a])), std::array::from_fn(|a| ahi[a].max(hi[a]))),
                        });
                    }
                    let active_subs: Vec<(usize, (V3, V3), Vec<usize>)> =
                        sub_parts.into_iter().zip(sub_boxes).enumerate().filter_map(|(sid, (qs, bx))| (!qs.is_empty()).then(|| (sid, bx.unwrap(), qs))).collect();
                    let run_sub = |(_, (ulo, uhi), qs): &(usize, (V3, V3), Vec<usize>)| {
                        let bx: [I; 3] = std::array::from_fn(|a| I::new(ulo[a], uhi[a]));
                        let mut ch = vec![ink_core::tape::BOTH; brick_tape.len()];
                        eval_interval(&brick_tape, ctx, bx, Some(&mut ch));
                        let tape = if ch.iter().any(|&x| x != ink_core::tape::BOTH) {
                            let s = Arc::new(brick_tape.simplify(&ch));
                            ran.tapes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            ran.boxes.fetch_add(brick_tape.work(Pass::Box) + brick_tape.simplify_work(&s), std::sync::atomic::Ordering::Relaxed);
                            s
                        } else {
                            ran.boxes.fetch_add(brick_tape.work(Pass::Box), std::sync::atomic::Ordering::Relaxed);
                            brick_tape.clone()
                        };
                        let at: Vec<V3> = qs.iter().flat_map(|&q| lattice_points(g[q].0, g[q].1)).collect();
                        let mut v = Vec::new();
                        let samples = Samples::new(&tape, whole, ctx, bx, Some(ran)).with_padded(&brick_tape, held);
                        ran.boxes.fetch_add(8 * qs.len() * tape.work(Pass::Box), std::sync::atomic::Ordering::Relaxed);
                        let open = samples.drawn(&at, &mut v);
                        let open: HashSet<_> = open.into_iter().map(|p| p.map(f64::to_bits)).collect();
                        let eval_q = |(idx, &q): (usize, &usize)| {
                            let (lo, hi, bi, oi) = g[q];
                            let side = b.open[oi as usize].1 & INSIDE != 0;
                            let mut hit_q = None;
                            let mut phits_q = Vec::new();
                            let mut next_q = Vec::new();
                            let mut need_q = Vec::new();
                            let mut confirmed_hit = false;
                            for i in 0..27 {
                                let vi = 27 * idx + i;
                                if inside(v[vi]) != side && (v[vi] != 0.0 || !open.contains(&at[vi].map(f64::to_bits))) {
                                    let p = at[vi];
                                    if known_covered(p, p) {
                                        continue;
                                    }
                                    if collect_untried(p, p, &mut need_q) {
                                        phits_q.push((bi, oi, p));
                                    } else {
                                        hit_q = Some((bi, oi, p));
                                        confirmed_hit = true;
                                        break;
                                    }
                                }
                            }
                            if !confirmed_hit {
                                let mid: V3 = std::array::from_fn(|a| I::new(lo[a], hi[a]).mid());
                                for o in 0..8 {
                                    let pick = |a: usize, x: [V3; 2]| x[(o >> a) & 1][a];
                                    let (clo, chi): (V3, V3) = (std::array::from_fn(|a| pick(a, [lo, mid])), std::array::from_fn(|a| pick(a, [mid, hi])));
                                    if known_covered(clo, chi) || proven(&tape, ctx, grid, clo, chi, side) {
                                        continue;
                                    }
                                    let has_untried = collect_untried(clo, chi, &mut need_q);
                                    next_q.push((clo, chi, bi, oi, has_untried));
                                }
                            }
                            (q, hit_q, phits_q, next_q, need_q)
                        };
                        if qs.len() >= 16 { qs.par_iter().enumerate().map(eval_q).collect::<Vec<_>>() } else { qs.iter().enumerate().map(eval_q).collect::<Vec<_>>() }
                    };
                    let sub_results: Vec<_> = if active_subs.len() > 1 { active_subs.par_iter().map(run_sub).collect() } else { active_subs.iter().map(run_sub).collect() };
                    let mut per_hit: Vec<Option<(u32, u32, V3)>> = vec![None; g.len()];
                    let mut pending_hits: Vec<Vec<(u32, u32, V3)>> = vec![Vec::new(); g.len()];
                    let mut per_next: Vec<Vec<(V3, V3, u32, u32, bool)>> = vec![Vec::new(); g.len()];
                    let mut need: Vec<(usize, u16)> = Vec::new();
                    for sub in sub_results {
                        for (q, h, ph, nx, nd) in sub {
                            per_hit[q] = h;
                            pending_hits[q] = ph;
                            per_next[q] = nx;
                            need.extend(nd);
                        }
                    }
                    (per_hit, pending_hits, per_next, need)
                })
                .collect()
        };
        let mut by_brick_need: HashMap<usize, Vec<u16>> = HashMap::new();
        for (_, _, _, need) in &level {
            for &(bi, k) in need {
                by_brick_need.entry(bi).or_default().push(k);
            }
        }
        if !by_brick_need.is_empty() {
            for ks in by_brick_need.values_mut() {
                ks.sort_unstable();
                ks.dedup();
            }
            for (&bi, ks) in &by_brick_need {
                let i0 = bricks[bi].i0;
                for &k in ks {
                    untried_cells.remove(&cell_of(i0, k));
                }
            }
            let newly_failed = resolve_untried(bricks, &by_brick_need, ctx, grid, ran);
            failing.extend(newly_failed);
        }
        let known_covered = |plo: V3, phi: V3| {
            let [rx, ry, rz] = range_of(plo, phi);
            rx.clone().any(|i| ry.clone().any(|j| rz.clone().any(|k| cells.contains_key(&[i, j, k]) && !failing.contains(&[i, j, k]) && !untried_cells.contains_key(&[i, j, k]))))
        };
        let mut next_parts: Vec<(V3, V3, u32, u32)> = Vec::new();
        for (per_hit, pending_hits, per_next, _) in level {
            for ((hit, phits), nexts) in per_hit.into_iter().zip(pending_hits).zip(per_next) {
                let final_hit = phits.into_iter().find(|&(_, _, p)| !known_covered(p, p)).or(hit);
                if let Some((bi, oi, p)) = final_hit {
                    let o = &mut bricks[bi as usize].open[oi as usize];
                    if o.1 & FOUND == 0 {
                        o.1 |= FOUND;
                        found.push((bi, oi, p));
                    }
                } else {
                    for (clo, chi, bi, oi, check_cov) in nexts {
                        if check_cov && known_covered(clo, chi) {
                            continue;
                        }
                        next_parts.push((clo, chi, bi, oi));
                    }
                }
            }
        }
        parts = next_parts.into_iter().filter(|p| bricks[p.2 as usize].open[p.3 as usize].1 & FOUND == 0).collect();
    }
    stopped.extend(parts.iter().map(|p| (p.2, p.3, spacing)));
    for p in &stopped {
        bricks[p.0 as usize].open[p.1 as usize].1 &= !PROVEN;
    }
    found.sort_by_key(|f| (f.0, f.1));
    let by_brick: Vec<&[(u32, u32, V3)]> = found.chunk_by(|a, b| a.0 == b.0).collect();
    let bricks_ref = &*bricks;
    let out: Vec<([i64; 3], V3, bool, f64)> = by_brick
        .par_iter()
        .flat_map_iter(|g| {
            let b = &bricks_ref[g[0].0 as usize];
            let (lo, hi) = (grid.pos(b.i0), grid.pos(b.i0).map(|x| x + B as f64 * h));
            let near = crate::query::focus(whole, ctx, lo.map(|x| x - h), hi.map(|x| x + h));
            let pts: Vec<(V3, bool)> = g.iter().map(|f| (f.2, b.open[f.1 as usize].1 & INSIDE == 0)).collect();
            let bx = std::array::from_fn(|a| I::new(lo[a] - h, hi[a] + h));
            let runs = across(&Samples::new(&near, whole, ctx, bx, Some(ran)), &pts, h);
            g.iter().zip(pts).zip(runs).map(|((f, (p, material)), r)| (cell_of(b.i0, b.open[f.1 as usize].0), p, material, r)).collect::<Vec<_>>()
        })
        .collect();
    let searched = if coarsest > 0.0 {
        coarsest
    } else if samples > 0.0 {
        spacing
    } else {
        h
    };
    let mut at: HashMap<(u32, u16), f64> = HashMap::new();
    for &(bi, oi, s) in &stopped {
        let k = bricks[bi as usize].open[oi as usize].0;
        let e = at.entry((bi, k)).or_insert(s);
        *e = e.max(s);
    }
    for b in bricks.iter_mut() {
        if !b.open.is_sorted_by_key(|o| o.0) {
            let mut all: Vec<((u16, u8), f64)> = b.open.drain(..).zip(b.thin.drain(..)).collect();
            all.sort_unstable_by_key(|o| o.0.0);
            (b.open, b.thin) = all.into_iter().unzip();
        }
    }
    (out, searched, samples, at)
}

const ACROSS: usize = 16;

fn across(samples: &Samples, pts: &[(V3, bool)], h: f64) -> Vec<f64> {
    let step = h / ACROSS as f64;
    let at: Vec<V3> = pts.iter().map(|p| p.0).collect();
    let mut rays: Vec<(V3, V3, bool)> = Vec::with_capacity(2 * pts.len());
    for (&(p, side), g) in pts.iter().zip(eval_grads(samples.tape, samples.ctx, &at)) {
        let u = unit([g[1], g[2], g[3]]);
        let u = if u == [0.0; 3] { [0.0, 0.0, 1.0] } else { u };
        rays.push((p, u, side));
        rays.push((p, u.map(|x| -x), side));
    }
    let along = |(p, u, _): (V3, V3, bool), s: f64| -> V3 { std::array::from_fn(|a| p[a] + s * u[a]) };
    let line: Vec<V3> = rays.iter().flat_map(|&r| (1..=ACROSS).map(move |i| along(r, step * i as f64))).collect();
    let mut v = Vec::new();
    let mut unknown = vec![false; rays.len()];
    if !samples.read(&line, &mut v) {
        for (u, fs) in unknown.iter_mut().zip(v.chunks(ACROSS)) {
            *u = fs.iter().any(|f| f.is_nan());
        }
    }
    let mut span: Vec<(f64, f64)> = v
        .chunks(ACROSS)
        .zip(&rays)
        .map(|(f, r)| match f.iter().position(|&x| inside(x) != r.2) {
            Some(i) => (step * i as f64, step * (i + 1) as f64),
            None => (h, h),
        })
        .collect();
    for _ in 0..20 {
        let mids: Vec<V3> = rays.iter().zip(&span).map(|(&r, &(a, b))| along(r, 0.5 * (a + b))).collect();
        if !samples.read(&mids, &mut v) {
            for (u, f) in unknown.iter_mut().zip(&v) {
                *u |= f.is_nan();
            }
        }
        for ((s, &f), r) in span.iter_mut().zip(&v).zip(&rays) {
            let m = 0.5 * (s.0 + s.1);
            if s.0 < s.1 {
                *s = if inside(f) == r.2 { (m, s.1) } else { (s.0, m) };
            }
        }
    }
    span.chunks(2).zip(unknown.chunks(2)).map(|(w, u)| if u[0] || u[1] { 0.0 } else { w[0].1 + w[1].1 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_core::graph::{Graph, Var};

    #[test]
    fn thickness_uses_physical_distance_even_for_tiny_gradients() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let (k, wall) = (g.constant(1.125 * 2f64.powi(-537)), g.constant(8.5625));
        let dx = g.sub(x, wall);
        let f = g.mul(k, dx);
        let t = Tape::new(&g, f);
        let ctx = Ctx::new(0.0, vec![]);
        let samples = Samples::new(&t, &t, &ctx, [I::new(-1.0, 9.0); 3], None);
        assert_eq!(across(&samples, &[([8.0, 0.0, 0.0], true)], 1.0), [1.5625]);
    }

    #[test]
    fn a_probe_outside_the_focus_box_reads_the_whole_field() {
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let (k, ten, wall) = (g.constant(1.125 * 2f64.powi(-537)), g.constant(10.0), g.constant(9.0625));
        let dx = g.sub(x, ten);
        let ramp = g.mul(k, dx);
        let stop = g.sub(x, wall);
        let f = g.max(ramp, stop);
        let whole = Arc::new(Tape::new(&g, f));
        let ctx = Ctx::new(0.0, vec![]);
        let near = crate::query::focus(&whole, &ctx, [-1.0; 3], [9.0; 3]);
        assert!(near.len() < whole.len());
        let samples = Samples::new(&near, &whole, &ctx, [I::new(-1.0, 9.0); 3], None);
        let mut v = Vec::new();
        assert!(samples.read(&[[8.0, 0.0, 0.0], [9.125, 0.0, 0.0]], &mut v));
        assert!(v[0] < 0.0);
        assert_eq!(v[1], 0.0625);
    }
}
