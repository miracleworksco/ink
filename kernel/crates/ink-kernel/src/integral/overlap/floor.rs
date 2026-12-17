use super::empty::{direct_empty, no_nan};
use super::narrow_on;
use crate::integral::adaptive::Integrals;
use ink_core::eval::{Ctx, eval_interval_every, eval_point};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::{I, add_dir};
use ink_core::tape::{Ins, OWN_TAPE_AT_MOST, Op, Tape};
use std::sync::Arc;

/// Build smooth `Floor`-free branch tapes for `b` when 1 or 2 `Floor` nodes straddle a single
/// integer boundary `k1 = k0 + 1` (so `eval_interval_grad` returns `[-inf, +inf]` across the seam).
///
/// Requires `no_nan(tape, ctx, b)` (and finite `over[arg]` on every split `Floor`) so neither
/// `arg` nor `root` can evaluate to `NaN` anywhere on `b` (ruling out `defined(x - NaN) == 0` in
/// upper guards and `f64::max(NaN, g)` swallowing `NaN` in lower guards).
///
/// - When `for_upper == true`: each branch uses `arg - k1.next_up() < 0` (`floor = k0`) or
///   `k1.next_down() - arg < 0` (`floor = k1`), so the union of the `2^n` branches covers every
///   point `x in b` (including `arg(x) == k1`) and summing their upper bounds is unconditionally
///   sound by subadditivity.
/// - When `for_upper == false`: each branch uses `arg - k1 < 0` (`floor = k0`) or `k1 - arg < 0`
///   (`floor = k1`). Every point in a branch satisfies `arg(x) < k1` or `arg(x) > k1` strictly, so
///   the `2^n` branches are pairwise disjoint subsets of `inside(tape) ∩ b` and summing their lower
///   bounds (rounded downward) is unconditionally sound.
pub(in crate::integral) fn floor_split_branches(tape: &Tape, ctx: &Ctx, b: [I; 3], for_upper: bool) -> Option<Vec<Arc<Tape>>> {
    const MAX_EXACT_INT: f64 = 4503599627370496.0; // 2^52
    if !no_nan(tape, ctx, b) {
        return None;
    }
    let over = eval_interval_every(tape, ctx, b);
    let mut splits: [(usize, usize, f64, f64); 2] = [(0, 0, 0.0, 0.0); 2];
    let mut n = 0usize;
    for (idx, ins) in tape.ssa.iter().enumerate() {
        if !matches!(ins.op, Op::Un(UnOp::Floor)) {
            continue;
        }
        let arg = ins.a as usize;
        if tape.fixed[idx] || tape.fixed[arg] || !over[arg].is_finite() {
            continue;
        }
        let iv = over[idx];
        if iv.lo == iv.hi {
            continue;
        }
        if !(iv.lo.is_finite() && iv.hi.is_finite() && iv.hi == iv.lo + 1.0 && iv.lo.abs() <= MAX_EXACT_INT && iv.hi.abs() <= MAX_EXACT_INT) {
            return None;
        }
        if n >= 2 {
            return None;
        }
        splits[n] = (idx, arg, iv.lo, iv.hi);
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(1usize << n);
    for mask in 0..(1usize << n) {
        let mut consts = [(0usize, 0.0); 2];
        for i in 0..n {
            let (idx, _, k0, k1) = splits[i];
            consts[i] = (idx, if (mask >> i) & 1 == 0 { k0 } else { k1 });
        }
        let base = tape.with_consts(&consts[..n]);
        let mut root = base.len() as u32 - 1;
        let mut next_id = base.len() as u32;
        let mut more = Vec::with_capacity(3 * n);
        for i in 0..n {
            let (_, arg, _, k1) = splits[i];
            let hi_branch = (mask >> i) & 1 == 1;
            let bound_c = if for_upper { if hi_branch { k1.next_down() } else { k1.next_up() } } else { k1 };
            let c_id = next_id;
            more.push(Ins { op: Op::Const(bound_c), out: c_id, a: 0, b: 0, c: 0 });
            next_id += 1;
            let diff_id = next_id;
            let (lhs, rhs) = if hi_branch { (c_id, arg as u32) } else { (arg as u32, c_id) };
            more.push(Ins { op: Op::Bin(BinOp::Sub), out: diff_id, a: lhs, b: rhs, c: 0 });
            next_id += 1;
            let max_id = next_id;
            more.push(Ins { op: Op::Bin(BinOp::Max), out: max_id, a: root, b: diff_id, c: 0 });
            next_id += 1;
            root = max_id;
        }
        let branch = Arc::new(base.appended(&more));
        if let Some(nar) = narrow_on(&branch, ctx, b) {
            out.push(nar);
        }
    }
    Some(out)
}

/// Exact upper bound on the overlap volume inside `b` when 1 or 2 `Floor` nodes straddle a single
/// integer boundary `m = k0 + 1` (so `eval_interval_grad` returns `[-inf, +inf]` across the seam).
/// Summing the smooth branch upper bounds with outward upward rounding yields a sound upper bound
/// on the union's volume, and branches proven empty by `direct_empty` (including `Select` case
/// splitting on the now `Floor`-free branch) contribute 0.
pub(super) fn floor_split_upper(q: &Integrals, tape: &Tape, ctx: &Ctx, b: [I; 3], cap: f64, all: f64) -> Option<f64> {
    let branches = floor_split_branches(tape, ctx, b, true)?;
    let mid = b.map(|x| x.mid());
    let mut sum = 0.0;
    for nar in branches {
        if eval_point(&nar, ctx, mid) >= 0.0 && direct_empty(&nar, ctx, b) {
            continue;
        }
        let Some(bt) = q.test(&nar, b, OWN_TAPE_AT_MOST) else {
            continue;
        };
        let b_hi = if bt.share[2] >= 0.0 { bt.share[2].min(all) } else { all };
        sum = add_dir(sum, b_hi, true);
        if !(sum < cap) {
            return None;
        }
    }
    Some(sum)
}

/// Exact lower bound on the overlap volume inside `b` across the pairwise-disjoint strict interiors
/// `arg < k1` and `arg > k1` of 1 or 2 straddling `Floor` nodes.
pub(super) fn floor_split_lower(q: &Integrals, tape: &Tape, ctx: &Ctx, b: [I; 3], hi: f64) -> f64 {
    let Some(branches) = floor_split_branches(tape, ctx, b, false) else {
        return 0.0;
    };
    let mut sum = 0.0;
    for nar in branches {
        let Some(bt) = q.test(&nar, b, OWN_TAPE_AT_MOST) else {
            continue;
        };
        if bt.share[1] > 0.0 {
            sum = add_dir(sum, bt.share[1], false);
        }
    }
    sum.min(hi)
}
