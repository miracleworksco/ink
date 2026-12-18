use super::memo::{AxisMemo, emit_cached};
#[cfg(test)]
use super::shorten::shorten_cow;
use super::shorten::{shorten, shorten_into, shorten_len};
use super::tree::{Built, Table, TreeBuilder};
use super::{Options, Step};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub lo: [f32; 3],
    pub hi: [f32; 3],
    pub built: Built,
}

const OTHERS: [usize; 26] = [4, 10, 12, 14, 16, 22, 1, 3, 5, 7, 9, 11, 15, 17, 19, 21, 23, 25, 0, 2, 6, 8, 18, 20, 24, 26];
const TRIES: usize = 14;

fn size(lo: [f32; 3], hi: [f32; 3]) -> f64 {
    let e = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    e[0].max(e[1].max(e[2])) as f64
}

/// Box span across the coordinates actually read by the formula (`<= size(lo, hi)`), so
/// tolerance is invariant to inactive-axis `f32` rounding (strictly tighter or equal, never looser).
#[inline]
pub fn cell_size(axes: u8, lo: [f32; 3], hi: [f32; 3]) -> f64 {
    if axes == 0 || axes == 0b111 {
        return size(lo, hi);
    }
    let mut m = 0.0f32;
    for a in 0..3 {
        if (axes & (1 << a)) != 0 {
            m = m.max(hi[a] - lo[a]);
        }
    }
    m as f64
}

/// 3-bit mask of spatial coordinates (`x=1`, `y=2`, `z=4`) read by `ssa`.
#[inline]
pub fn active_axes(ssa: &[Step]) -> u8 {
    let mut mask = 0u8;
    for s in ssa {
        if (1..=3).contains(&s.op) {
            mask |= 1u8 << (s.op - 1);
            if mask == 0b111 {
                break;
            }
        }
    }
    mask
}

/// Express `[sub_lo, sub_hi]` as an exact dyadic halving `(depth, idx)` of `[lo, hi]`
/// using the same `(l + h) * 0.5` midpoint rule as `eighth()`.
#[inline]
pub(super) fn locate_dyadic(lo: f32, hi: f32, sub_lo: f32, sub_hi: f32) -> Option<(u8, u8)> {
    let (mut l, mut h) = (lo, hi);
    let (mut depth, mut idx) = (0u8, 0u8);
    while l != sub_lo || h != sub_hi {
        if depth >= 6 {
            return None;
        }
        let m = (l + h) * 0.5;
        if !(l < m && m < h) {
            return None;
        }
        if sub_hi <= m {
            h = m;
            idx <<= 1;
        } else if sub_lo >= m {
            l = m;
            idx = (idx << 1) | 1;
        } else {
            return None;
        }
        depth += 1;
    }
    Some((depth, idx))
}

#[inline]
pub(super) fn apply_dyadic(lo: f32, hi: f32, depth: u8, idx: u8) -> (f32, f32) {
    let (mut l, mut h) = (lo, hi);
    for step in 0..depth {
        let m = (l + h) * 0.5;
        if (idx >> (depth - 1 - step)) & 1 == 0 {
            h = m;
        } else {
            l = m;
        }
    }
    (l, h)
}

/// True iff `[lo, hi]` can be halved `depth` times with `l < m < h` at every step.
pub(super) fn can_halve(lo: f32, hi: f32, depth: u8) -> bool {
    if depth == 0 {
        return true;
    }
    let m = (lo + hi) * 0.5;
    lo < m && m < hi && can_halve(lo, m, depth - 1) && can_halve(m, hi, depth - 1)
}

/// True iff `[lo, hi]` can be halved `depth` times with `l < m < h` and equal half widths at
/// every step (matching the template cell's `size()` to the bit when `axes == 0`).
pub(super) fn can_halve_exact(lo: f32, hi: f32, depth: u8) -> bool {
    if depth == 0 {
        return true;
    }
    let m = (lo + hi) * 0.5;
    lo < m && m < hi && (m - lo) == (hi - m) && can_halve_exact(lo, m, depth - 1) && can_halve_exact(m, hi, depth - 1)
}

fn eighth(lo: [f32; 3], hi: [f32; 3], k: usize) -> ([f32; 3], [f32; 3]) {
    let m: [f32; 3] = std::array::from_fn(|a| (lo[a] + hi[a]) * 0.5);
    (std::array::from_fn(|a| if k >> a & 1 == 1 { m[a] } else { lo[a] }), std::array::from_fn(|a| if k >> a & 1 == 1 { hi[a] } else { m[a] }))
}

/// Reused for each cell, from shortening through the final fits.
#[derive(Default)]
pub struct ShortScratch {
    cell: Vec<Step>,
    depth: [Vec<Step>; 4],
    attempts: Vec<Attempt>,
    finished: Vec<Part>,
}

/// Keep the formula only for a refused box, until `refit` knows whether it found
/// a different problem to solve. A mirrored box has never been tried in place.
#[derive(Clone)]
struct Attempt {
    part: Part,
    refused: Option<Box<[Step]>>,
}

impl Attempt {
    fn empty(lo: [f32; 3], hi: [f32; 3]) -> Self {
        Self { part: Part { lo, hi, built: Built { state: 2, ..Built::default() } }, refused: None }
    }
}

type MirroredOctant = ([f32; 3], [f32; 3], Vec<Attempt>, bool);

#[allow(clippy::too_many_arguments)]
fn solve_box_in(ssa: &[Step], lo: [f32; 3], hi: [f32; 3], o: &Options, depth: u32, out: &mut Vec<Attempt>, t: &mut Table, bufs: &mut [Vec<Step>]) {
    let axes = active_axes(ssa);
    let b = fit_whole(ssa, lo, hi, (o.tol * cell_size(axes, lo, hi)).max(o.least), t);
    let m: [f32; 3] = std::array::from_fn(|a| (lo[a] + hi[a]) * 0.5);
    if b.state == 0 && depth > 0 && (0..3).all(|a| lo[a] < m[a] && m[a] < hi[a]) {
        let can_mirror = axes != 0b111
            && (0..3).all(|a| {
                (axes & (1 << a)) != 0
                    || if axes != 0 {
                        can_halve(lo[a], m[a], (depth - 1) as u8) && can_halve(m[a], hi[a], (depth - 1) as u8)
                    } else {
                        (m[a] - lo[a]) == (hi[a] - m[a]) && can_halve_exact(lo[a], m[a], (depth - 1) as u8) && can_halve_exact(m[a], hi[a], (depth - 1) as u8)
                    }
            });
        let mut parts = Vec::new();
        let mut stuck = 0;
        let mut fallback_buf = Vec::new();
        let (cur_buf, rest_bufs): (&mut Vec<Step>, &mut [Vec<Step>]) = match bufs.split_first_mut() {
            Some((first, rest)) => (first, rest),
            None => (&mut fallback_buf, &mut []),
        };
        if can_mirror {
            // Solve only the 1/2/4 canonical octants along active axes and mirror to inactive halves.
            let mut solved: [Option<MirroredOctant>; 8] = Default::default();
            for k in 0..8 {
                let ck = k & (axes as usize);
                let (clo, chi) = eighth(lo, hi, k);
                if k == ck {
                    let mut sub = Vec::new();
                    match shorten_into(ssa, clo, chi, true, cur_buf) {
                        None => sub.push(Attempt::empty(clo, chi)),
                        Some((short, _)) => solve_box_in(short, clo, chi, o, depth - 1, &mut sub, t, rest_bufs),
                    }
                    let is_stuck = sub.len() == 1 && sub[0].part.built.state == 0;
                    stuck += is_stuck as usize;
                    parts.extend(sub.iter().cloned());
                    solved[ck] = Some((clo, chi, sub, is_stuck));
                } else if let Some((ref tlo, ref thi, ref sub, is_stuck)) = solved[ck] {
                    stuck += is_stuck as usize;
                    for Attempt { part: p, .. } in sub {
                        let mut q = p.clone();
                        for a in 0..3 {
                            if (axes & (1 << a)) == 0
                                && let Some((d, idx)) = locate_dyadic(tlo[a], thi[a], p.lo[a], p.hi[a])
                            {
                                (q.lo[a], q.hi[a]) = apply_dyadic(clo[a], chi[a], d, idx);
                            }
                        }
                        parts.push(Attempt { part: q, refused: None });
                    }
                }
            }
        } else {
            for k in 0..8 {
                let (clo, chi) = eighth(lo, hi, k);
                let before = parts.len();
                match shorten_into(ssa, clo, chi, true, cur_buf) {
                    None => parts.push(Attempt::empty(clo, chi)),
                    Some((short, _)) => solve_box_in(short, clo, chi, o, depth - 1, &mut parts, t, rest_bufs),
                }
                stuck += (parts.len() == before + 1 && parts.last().is_some_and(|p: &Attempt| p.part.built.state == 0)) as usize;
            }
        }
        if stuck < 8 {
            out.append(&mut parts);
            return;
        }
    }
    out.push(Attempt { refused: (b.state == 0).then(|| ssa.into()), part: Part { lo, hi, built: b } });
}

pub(super) fn fit_whole(ssa: &[Step], lo: [f32; 3], hi: [f32; 3], tol: f64, t: &mut Table) -> Built {
    #[cfg(test)]
    BUILT.with(|b| b.borrow_mut().push((size(lo, hi), ssa.len())));
    let truth = std::cell::OnceCell::new();
    let mut builder = |tol: f64, ei: usize, strict: bool| {
        let mut b = TreeBuilder::new(ssa, lo, hi, tol);
        (b.ei, b.strict, b.truth) = (ei, strict, Some(&truth));
        b.build(t)
    };
    let mut b = builder(tol, 13, false);
    let mut k = 0;
    while k < (if b.why == 4 { TRIES } else { 26 }) && b.state == 0 && (b.why == 1 || b.why == 4) {
        let tol = tol * if b.why == 4 { 0.5 } else { 1.0 };
        let mut r = builder(tol, OTHERS[k], false);
        if r.state != 0 {
            r = builder(tol, OTHERS[k], true);
        }
        if r.state != 0 || (b.why == 1 && r.why != 1) {
            b = r;
        }
        k += 1;
    }
    b
}

/// The box's tree, of no more than `surfaces` atoms where it is more than a table of them,
/// exact: every piece a plane or quadric, or none.
pub fn fit_exact(ssa: &[Step], lo: [f32; 3], hi: [f32; 3], tol: f64, surfaces: usize, t: &mut Table) -> Built {
    let mut b = TreeBuilder::new(ssa, lo, hi, tol);
    (b.exact, b.surfaces) = (true, surfaces);
    b.build(t)
}

struct ShortBox {
    lo: [f32; 3],
    hi: [f32; 3],
    ssa: Vec<Step>,
}

fn short_box(ssa: &[Step], lo: [f32; 3], hi: [f32; 3], depth: u32, out: &mut Vec<ShortBox>) {
    let Some(mine) = shorten(ssa, lo, hi) else { return };
    if depth > 0 {
        let kids: [([f32; 3], [f32; 3]); 8] = std::array::from_fn(|k| eighth(lo, hi, k));
        let sum: usize = kids.iter().map(|&(l, h)| shorten_len(ssa, l, h)).sum();
        if sum * 2 <= mine.len() * 8 {
            for &(l, h) in &kids {
                short_box(ssa, l, h, depth - 1, out);
            }
            return;
        }
    }
    out.push(ShortBox { lo, hi, ssa: mine });
}

/// The parts a cell was solved in (`res`) into `fin`, each left unknown fitted again in the boxes
/// below it its formula is shortest in (`short_box`), or empty where none holds the surface.
fn refit(short: &[Step], res: impl IntoIterator<Item = Attempt>, o: &Options, t: &mut Table, fin: &mut Vec<Part>) {
    for Attempt { part: mut p, refused } in res {
        if p.built.state != 0 {
            fin.push(p);
            continue;
        }
        let mut sh = Vec::new();
        short_box(short, p.lo, p.hi, o.cuts, &mut sh);
        if sh.is_empty() {
            p.built.state = 2;
            fin.push(p);
            continue;
        }
        // short_box can return the same box with precisely the steps already
        // exhausted by fit_whole, including all its alternative sample points.
        if let [q] = &sh[..]
            && q.lo.map(f32::to_bits) == p.lo.map(f32::to_bits)
            && q.hi.map(f32::to_bits) == p.hi.map(f32::to_bits)
            && refused.is_some_and(|tried| super::memo::same_steps(&tried, &q.ssa))
        {
            fin.push(p);
            continue;
        }
        for q in sh {
            let built = fit_whole(&q.ssa, q.lo, q.hi, (o.tol * cell_size(active_axes(&q.ssa), q.lo, q.hi)).max(o.least), t);
            fin.push(Part { lo: q.lo, hi: q.hi, built });
        }
    }
}

/// `fit_cell`, deduplicating cells whose formula (before or after shortening) omits at least one
/// coordinate axis via `memo`, streaming each resulting `(lo, hi, &Built)` straight into `on_part`
/// with zero `Built` cloning on cache hits and zero per-cell scratch allocations.
#[allow(clippy::too_many_arguments)]
pub fn fit_cell_with(
    ssa: &[Step],
    prog_id: u32,
    prog_axes: u8,
    lo: [f32; 3],
    hi: [f32; 3],
    o: &Options,
    t: &mut Table,
    memo: &AxisMemo,
    short_sc: &mut ShortScratch,
    mut on_part: impl FnMut([f32; 3], [f32; 3], &Built, Option<u64>),
) {
    if prog_axes != 0b111
        && let Some(hit) = memo.get_prog(prog_id, prog_axes, lo, hi)
    {
        emit_cached(&hit, prog_axes, lo, hi, &mut on_part);
        return;
    }
    let Some((short, shortened)) = shorten_into(ssa, lo, hi, true, &mut short_sc.cell) else {
        if prog_axes != 0b111 {
            memo.put_prog(prog_id, prog_axes, lo, hi, [0; 3], Arc::from([]));
        }
        return;
    };
    let axes = if shortened { active_axes(short) } else { prog_axes };
    if shortened
        && axes != 0b111
        && let Some(hit) = memo.get_short(short, axes, lo, hi)
    {
        emit_cached(&hit, axes, lo, hi, &mut on_part);
        return;
    }
    let (res, fin) = (&mut short_sc.attempts, &mut short_sc.finished);
    res.clear();
    solve_box_in(short, lo, hi, o, o.cuts, res, t, &mut short_sc.depth);
    fin.clear();
    refit(short, res.drain(..), o, t, fin);
    if axes != 0b111 {
        if shortened {
            if let Some((max_depth, cached)) = AxisMemo::build_cached(axes, lo, hi, fin) {
                if prog_axes != 0b111 && prog_axes == axes {
                    memo.put_prog(prog_id, prog_axes, lo, hi, max_depth, cached.clone());
                } else if prog_axes != 0b111
                    && let Some((pmd, pcached)) = AxisMemo::build_cached(prog_axes, lo, hi, fin)
                {
                    memo.put_prog(prog_id, prog_axes, lo, hi, pmd, pcached);
                }
                memo.put_short(short, axes, lo, hi, max_depth, cached);
            }
        } else if let Some((max_depth, cached)) = AxisMemo::build_cached(prog_axes, lo, hi, fin) {
            memo.put_prog(prog_id, prog_axes, lo, hi, max_depth, cached);
        }
    }
    for p in fin.iter() {
        on_part(p.lo, p.hi, &p.built, None);
    }
    fin.clear();
}

/// A cell's boxes, fitted from its formula shortened for the cell first. The cut prunes a body's
/// tape, which cannot see into a fillet's `corner-reach`: lowered, that is the whole gradient of
/// both sides and both evaluated again at shifted points. A CANivore cell at its case's rounded
/// corners was given 14,194 steps (3,663 `select`s), 161 of them left on the cell, and each of
/// its 16 to 21 tree builds walked them all.
#[cfg(test)]
pub fn fit_cell(ssa: &[Step], lo: [f32; 3], hi: [f32; 3], o: &Options, t: &mut Table) -> Vec<Part> {
    let Some(own) = shorten_cow(ssa, lo, hi) else { return Vec::new() };
    let mut res = Vec::new();
    solve_box_in(&own, lo, hi, o, o.cuts, &mut res, t, &mut ShortScratch::default().depth);
    let mut fin = Vec::with_capacity(res.len());
    refit(&own, res, o, t, &mut fin);
    fin
}

#[cfg(test)]
thread_local! {
    static BUILT: std::cell::RefCell<Vec<(f64, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waves() -> Vec<Step> {
        let s = |op: u8, a: u32, b: u32, v: f64| Step { op, a, b, c: 0, v };
        vec![
            s(1, 0, 0, 0.0),   // 0 x
            s(2, 0, 0, 0.0),   // 1 y
            s(3, 0, 0, 0.0),   // 2 z
            s(0, 0, 0, 4.0),   // 3
            s(17, 0, 3, 0.0),  // 4 4x
            s(11, 4, 0, 0.0),  // 5 sin 4x
            s(17, 1, 3, 0.0),  // 6 4y
            s(11, 6, 0, 0.0),  // 7 sin 4y
            s(17, 5, 7, 0.0),  // 8
            s(0, 0, 0, 0.2),   // 9
            s(17, 8, 9, 0.0),  // 10
            s(16, 2, 10, 0.0), // 11 z - ...
        ]
    }

    fn waves_and_balls(n: usize) -> Vec<Step> {
        let st = |op: u8, a: u32, b: u32, v: f64| Step { op, a, b, c: 0, v };
        let mut s = waves();
        let mut union = s.len() as u32 - 1;
        for k in 0..n {
            let c = [10.0 + k as f64, -20.0 + (k % 7) as f64, 5.0 * (k % 3) as f64];
            let b = s.len() as u32;
            s.extend([st(0, 0, 0, c[0]), st(0, 0, 0, c[1]), st(0, 0, 0, c[2])]);
            s.extend([st(16, 0, b, 0.0), st(16, 1, b + 1, 0.0), st(16, 2, b + 2, 0.0)]);
            s.extend([st(8, b + 3, 0, 0.0), st(8, b + 4, 0, 0.0), st(8, b + 5, 0, 0.0)]);
            s.extend([st(15, b + 6, b + 7, 0.0), st(15, b + 9, b + 8, 0.0), st(0, 0, 0, 1.0), st(16, b + 10, b + 11, 0.0)]);
            s.push(st(19, union, b + 12, 0.0));
            union = b + 13;
        }
        s
    }

    #[test]
    fn refit_only_retries_a_different_problem() {
        let (lo, hi) = ([-1.0; 3], [1.0; 3]);
        let o = Options { cuts: 0, ..Options::default() };
        let t = &mut Table::default();
        BUILT.with(|b| b.borrow_mut().clear());
        let parts = fit_cell(&waves(), lo, hi, &o, t);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].built.state, 0);
        assert_eq!(BUILT.with(|b| b.take()).len(), 1, "the same refused fit was attempted twice");

        // Even with the same bounds, a different formula must get its own fit.
        let tried = Attempt { part: parts[0].clone(), refused: Some(waves().into()) };
        let mut fin = Vec::new();
        let plane = [Step { op: 3, ..Step::default() }];
        refit(&plane, [tried], &o, t, &mut fin);
        assert_eq!(fin, fit_cell(&plane, lo, hi, &o, t));
        assert_eq!(fin[0].built.state, 1);
    }

    #[test]
    fn each_box_is_fitted_with_its_formula_shortened_for_it() {
        let (lo, hi) = ([-1.0f32; 3], [1.0f32; 3]);
        let o = Options::default();
        let tables = super::super::tree::Tables::default();
        let fit = |s: &[Step]| {
            BUILT.with(|b| b.borrow_mut().clear());
            let parts = fit_cell(s, lo, hi, &o, &mut tables.lend());
            (parts, BUILT.with(|b| b.take()))
        };
        let (alone, _) = fit(&waves());
        let long = waves_and_balls(300);
        let (among, built) = fit(&long);
        assert!(alone.len() > 8 && alone.iter().any(|p| p.built.state == 1), "the waves are cut, and solved in parts: {}", alone.len());
        assert_eq!(alone.len(), among.len());
        for (a, b) in alone.iter().zip(&among) {
            assert_eq!((a.lo, a.hi, a.built.state), (b.lo, b.hi, b.built.state));
            if a.built.state == 1 {
                assert_eq!(a.built, b.built);
            }
        }
        assert!(built.iter().any(|b| b.0 == size(lo, hi)) && built.iter().any(|b| b.0 < size(lo, hi)), "the cell is built, then its eighths");
        assert!(built.iter().all(|b| b.1 <= waves().len()), "{} steps given a build, of the cell's {}", built.iter().map(|b| b.1).max().unwrap_or(0), waves().len());
    }
}
