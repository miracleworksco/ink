//! Whether the material two solids share is under a volume: a flush fit's question, where a point inside both by
//! a rounding is no clash and a press fit's ring is.
//!
//! The region is halved where its bounds are widest. Each box's volume of material lies between the two bounds the
//! integrals take of it (adaptive.rs, faces.rs); the bounds are summed over every box, the lower rounded down and
//! the upper up, so the answer holds whatever the boxes left open.

mod empty;
mod envelope;
mod floor;
mod frame;
mod screw;

use super::adaptive::{Integrals, Tested};
use empty::branch_non_negative;
pub(super) use empty::{axis_plane_cut, proven_empty, strip_satisfied_conjuncts, weak_axes};
use floor::{floor_split_lower, floor_split_upper};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_cases_none_inside, eval_point};
use ink_core::graph::{UnOp, Var};
use ink_core::interval::{I, add_dir, mul_up, sub_o};
use ink_core::tape::{BOTH, OWN_TAPE_AT_MOST, Op, Tape};
use rayon::prelude::*;
use screw::screw_section_upper;
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::sync::Arc;

#[cfg(test)]
pub(super) use floor::floor_split_branches;
#[cfg(test)]
pub(super) use screw::{about_axis_field, polar_section, section_tape};

/// An overlap's volume against a threshold. `lower` and `upper` are proven bounds of the volume in the region
/// asked: every sum behind them is rounded down for the one and up for the other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OverlapVolume {
    /// Under the threshold: at most `upper`, which is 0 where no point is inside both.
    CertifiedBelow { upper: f64 },
    /// At least the threshold: at least `lower`. `witness` is a point proven inside both, where one was read.
    Exceeds { lower: f64, upper: f64, witness: Option<V3> },
    /// Neither, within the boxes or the call's time (or nothing asked that has an answer): between the two.
    Unknown { lower: f64, upper: f64, witness: Option<V3> },
}

/// The boxes halved in one round, each tested on its own thread.
const ROUND: usize = 256;

struct Open {
    b: [I; 3],
    tape: Arc<Tape>,
    lo: f64,
    hi: f64,
    smear: [f64; 3],
    /// Tried by `sweep` and not proven empty: the same box and tape would give the same answer again.
    swept: bool,
    /// Halvings left before a union is split here again (`branch_non_negative`), after one failed above.
    wait: u8,
}

impl Open {
    fn width(&self) -> f64 {
        self.hi - self.lo
    }
}

impl PartialEq for Open {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o).is_eq()
    }
}

impl Eq for Open {}

impl PartialOrd for Open {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Open {
    /// The widest first; of two as wide, by their corners, so the order is the same every run.
    fn cmp(&self, o: &Self) -> Ordering {
        let corner = |x: &Open| [x.b[0].lo, x.b[1].lo, x.b[2].lo, x.b[0].hi, x.b[1].hi, x.b[2].hi];
        self.width().total_cmp(&o.width()).then_with(|| corner(self).iter().zip(corner(o)).map(|(x, y)| x.total_cmp(&y)).find(|c| c.is_ne()).unwrap_or(Ordering::Equal))
    }
}

/// The boxes a witness is looked for in, and the halvings each is followed down.
const WITNESSES: usize = 8;
const HALVINGS: usize = 64;

/// A point proven inside both, from the boxes whose bounds say they hold some: a box's centre, or a step from it
/// down the field, else the same in the half of it that holds the most, and so on down. Read on the whole field
/// (a narrowed tape is the field only within its own box), over the point as a box of no width.
fn witness(q: &Integrals, open: &BinaryHeap<Open>) -> Option<V3> {
    let inside = |p: V3, b: [I; 3]| (0..3).all(|k| b[k].contains(p[k])) && eval_interval(q.shape, q.ctx, p.map(I::point), None).all_inside();
    let mut holding: Vec<&Open> = open.iter().filter(|o| o.lo > 0.0).collect();
    holding.sort_by(|x, y| y.lo.total_cmp(&x.lo).then(y.cmp(x)));
    holding.into_iter().take(WITNESSES).find_map(|o| {
        let (mut b, mut tape) = (o.b, o.tape.clone());
        for _ in 0..HALVINGS {
            let c: V3 = b.map(|x| x.mid());
            let scale = b.iter().map(|x| x.hi - x.lo).fold(0.0, f64::max);
            if let Some(p) = std::iter::once(c).chain(crate::query::confirm_inside(q.shape, q.ctx, c, scale)).find(|&p| inside(p, b)) {
                return Some(p);
            }
            let k = (0..3).filter(|&k| b[k].lo < b[k].mid() && b[k].mid() < b[k].hi).max_by(|&i, &j| (b[i].hi - b[i].lo).total_cmp(&(b[j].hi - b[j].lo)))?;
            let halves = [I::new(b[k].lo, b[k].mid()), I::new(b[k].mid(), b[k].hi)].map(|side| {
                let mut half = b;
                half[k] = side;
                (half, q.test(&tape, half, OWN_TAPE_AT_MOST))
            });
            let [(b0, t0), (b1, t1)] = halves;
            let held = |t: &Option<Tested>| t.as_ref().map_or((0.0, 0.0), |t| (t.share[1].max(0.0), t.share[2].max(0.0)));
            let (next, t) = if held(&t1) > held(&t0) { (b1, t1) } else { (b0, t0) };
            (b, tape) = (next, t?.tape);
        }
        None
    })
}

/// The boxes tested before the first sweep, and the factor by which each next one waits longer.
pub(super) const SWEEP_FIRST: usize = 4096;
const SWEEP_GROWTH: usize = 4;
/// The first round of a sweep while the search goes on: a probe, so a sweep that prunes little costs little.
const PROBE: usize = 32;
/// Halvings a box waits, after a union split in it proves nothing, before one is tried again in its halves: a
/// contact's surface fails it at every depth, so trying each other depth halves that cost and prunes as much.
const UNION_WAIT: u8 = 1;

/// Prove empty the open boxes no bound has put material in (`lo == 0`), widest first, a round at a time, with the
/// stronger provers (`proven_empty`); a box proven empty holds no volume, so dropping it keeps both sums sound.
/// Returns the upper bound once it is under `threshold`. Each box tried counts as tested, and is marked so no later
/// sweep tries it again (the same box and tape give the same answer).
///
/// `last` (the budget spent) goes on until a round proves none empty, so a contact that cannot be pruned pays one
/// round. Otherwise the search goes on after, and a sweep pays its way: it begins with a round of `PROBE` boxes,
/// and goes on (each round twice the last, up to `ROUND`) only while a round proves at least half of its boxes empty.
fn sweep(open: &mut BinaryHeap<Open>, ctx: &Ctx, held_hi: f64, threshold: f64, tested: &mut usize, last: bool) -> Option<f64> {
    let mut kept: Vec<Open> = Vec::new();
    let mut out = None;
    let mut size = if last { ROUND } else { PROBE };
    while !crate::stop::reached() {
        let mut batch: Vec<Open> = Vec::with_capacity(size);
        while batch.len() < size {
            let Some(o) = open.pop() else { break };
            if o.lo == 0.0 && o.hi > 0.0 && !o.swept { batch.push(o) } else { kept.push(o) }
        }
        if batch.is_empty() {
            break;
        }
        let before = batch.len();
        *tested += before;
        let survivors: Vec<Open> = batch.into_par_iter().filter(|o| !proven_empty(&o.tape, ctx, o.b)).map(|o| Open { swept: true, ..o }).collect();
        let pruned = before - survivors.len();
        kept.extend(survivors);
        if crate::stop::reached() || pruned == 0 || (!last && 2 * pruned < before) {
            break;
        }
        let new_upper = open.iter().chain(&kept).fold(held_hi, |h, o| add_dir(h, o.hi, true));
        if new_upper < threshold {
            out = Some(new_upper);
            break;
        }
        size = (2 * size).min(ROUND);
    }
    open.extend(kept);
    out
}

/// A box's volume, rounded up. A zero-width axis always gives 0 even if another axis overflows.
fn whole(b: [I; 3]) -> f64 {
    let side = |x: I| sub_o(I::point(x.hi), I::point(x.lo)).hi.max(0.0);
    let (sx, sy, sz) = (side(b[0]), side(b[1]), side(b[2]));
    if sx == 0.0 || sy == 0.0 || sz == 0.0 {
        return 0.0;
    }
    mul_up(mul_up(sx, sy), sz)
}

/// True if `tape` (or any nested form) reads a time or parameter span that is not a single finite
/// point (including reversed `lo > hi`, NaN, infinite, or derived-only parameter bands), or a NaN `t`.
fn has_unfixed_or_malformed_scope(tape: &Tape, ctx: &Ctx) -> bool {
    let bad_span = |(a, b): (f64, f64)| !(a.is_finite() && b.is_finite() && a == b);
    let mut stack: Vec<&Tape> = vec![tape];
    while let Some(t) = stack.pop() {
        for ins in &t.ssa {
            match ins.op {
                Op::Var(Var::T) if ctx.t_span.map_or(ctx.t.is_nan(), bad_span) => return true,
                Op::Var(Var::Param(k))
                    if ctx.p_spans.get(k).map_or_else(|| ctx.params.get(k as usize).is_some_and(|v| v.is_nan()), bad_span)
                        || ctx.p_spans.sources(k).into_iter().any(|src| ctx.p_spans.get(src).is_some_and(bad_span)) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        stack.extend(t.forms.iter().map(|f| f.as_ref()));
    }
    false
}

/// Narrow `tape` on `b` if any `Min`/`Max`/`Select` choice is decided there, stripping dead
/// branches before `space_read` or case-splitting runs on it.
fn narrow_on(tape: &Arc<Tape>, ctx: &Ctx, b: [I; 3]) -> Option<Arc<Tape>> {
    let mut ch = vec![BOTH; tape.len()];
    if eval_interval(tape, ctx, b, Some(&mut ch)).none_inside() {
        return None;
    }
    if ch.iter().any(|&c| c != BOTH) { Some(tape.narrowed(&ch)) } else { Some(tape.clone()) }
}

/// Whether the volume inside `both` within `lo..hi` is under `threshold`, and how many boxes it took to say.
///
/// `both` is the two solids' intersection, max(f_a, f_b), with both placed on one graph: inside both where it is
/// below 0. It is read at the moment and the values `ctx` holds; a field that changes over a span `ctx` ranges is
/// not answered, as a volume is one moment's. At most about `boxes` boxes are tested.
///
/// A field need not be a distance: only its sign says what is inside. Where a field cannot be bounded (it is not
/// a number somewhere, or has no bounded slope), its box counts in full from above and for nothing from below.
pub fn certify_overlap_volume(both: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, threshold: f64, boxes: usize) -> (OverlapVolume, usize) {
    certify_overlap_volume_inner(both, ctx, lo, hi, threshold, boxes, true)
}

fn certify_overlap_volume_inner(both: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, threshold: f64, boxes: usize, allow_screw: bool) -> (OverlapVolume, usize) {
    let unknown = |upper: f64| (OverlapVolume::Unknown { lower: 0.0, upper, witness: None }, 0);
    if !(0..3).all(|k| lo[k].is_finite() && hi[k].is_finite() && lo[k] <= hi[k]) {
        return unknown(f64::INFINITY);
    }
    let region: [I; 3] = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    let ranged = has_unfixed_or_malformed_scope(both, ctx);
    // No volume is under a threshold that is not over 0, and none is known to be at least one that is no number.
    if ranged || !(threshold > 0.0) {
        return unknown(whole(region));
    }
    let q = Integrals { shape: both, gs: &[None], moments: false, tight_moments: false, skip_est: true, about: [0.0; 3], ctx, n: 1 };
    // A box's bounds as an open box, or none where it holds no material.
    let place = |b: [I; 3], t: Option<Tested>, split_unions: bool, wait: u8| -> Option<Open> {
        let mut next_wait = wait.saturating_sub(1);
        let mut t = t?;
        if let Some(stripped) = strip_satisfied_conjuncts(&t.tape, ctx, b) {
            t = q.test(&stripped, b, OWN_TAPE_AT_MOST)?;
        }
        let all = whole(b);
        let hi = if t.share[2] >= 0.0 { t.share[2].min(all) } else { all };
        let lo = if t.share[1] >= 0.0 { t.share[1].min(hi) } else { 0.0 };
        if !(hi > 0.0) {
            return None;
        }
        // When interval and face bounds left a box open on a branch seam (Select/Floor, e.g. a
        // Voronoi nearest-copy bisector or periodic tooth seam where plain interval arithmetic
        // merges distinct branches or sets infinite Floor slopes), case-split the switch only if
        // `lo == 0.0`.
        let mut tape = t.tape;
        let mut lo = lo;
        let mut hi = hi;
        if lo == 0.0 && tape.ssa.iter().any(|x| matches!(x.op, Op::Select | Op::Un(UnOp::Floor))) {
            let mid_val = eval_point(&tape, ctx, b.map(|x| x.mid()));
            let want_floor = (split_unions || hi >= 0.25 * all || t.smear.iter().any(|s| s.is_nan())) && tape.ssa.iter().any(|x| matches!(x.op, Op::Un(UnOp::Floor)));
            let want_cases = (hi >= 0.5 * all || t.smear.iter().any(|s| s.is_nan())) && mid_val >= 0.0;
            if want_cases || want_floor {
                let sub = narrow_on(&tape, ctx, b)?;
                if want_cases {
                    let switches = sub.ssa.iter().filter(|x| matches!(x.op, Op::Select | Op::Un(UnOp::Floor))).count();
                    if switches > 0 && eval_interval_cases_none_inside(&sub, ctx, b) {
                        return None;
                    }
                    if split_unions && switches > 3 && wait == 0 {
                        if branch_non_negative(&sub, ctx, b, 32) {
                            return None;
                        }
                        next_wait = UNION_WAIT;
                    }
                }
                if want_floor {
                    if let Some(split_hi) = floor_split_upper(&q, &sub, ctx, b, hi, all) {
                        hi = split_hi;
                        if !(hi > 0.0) {
                            return None;
                        }
                    }
                    if mid_val < 0.0 {
                        lo = floor_split_lower(&q, &sub, ctx, b, hi);
                    }
                }
                tape = sub;
            }
        }
        Some(Open { b, tape, lo, hi, smear: t.smear, swept: false, wait: next_wait })
    };
    let mut open: BinaryHeap<Open> = place(region, q.test(both, region, OWN_TAPE_AT_MOST), false, 0).into_iter().collect();
    // What no halving can change: boxes with no axis left to halve.
    let (mut held_lo, mut held_hi) = (0.0, 0.0);
    let mut tested = 1;
    let mut tried_screw = false;
    let mut next_sweep = SWEEP_FIRST;
    loop {
        let (lower, upper) = open.iter().fold((held_lo, held_hi), |(l, h), o| (add_dir(l, o.lo, false), add_dir(h, o.hi, true)));
        if upper < threshold {
            return (OverlapVolume::CertifiedBelow { upper }, tested);
        }
        if lower >= threshold {
            return (OverlapVolume::Exceeds { lower, upper, witness: witness(&q, &open) }, tested);
        }
        // Once normal 3D subdivision didn't settle quickly (e.g. a zero-clearance phase-rotated
        // helical thread), try the 2D `(r, z)` screw section once before burning the 3D budget.
        if allow_screw && !tried_screw && tested >= 256 && lower == 0.0 {
            tried_screw = true;
            if let Some((sec_upper, sec_tested)) = screw_section_upper(both, ctx, region, threshold, boxes)
                && sec_upper < threshold
            {
                return (OverlapVolume::CertifiedBelow { upper: sec_upper }, tested + sec_tested);
            }
        }
        // Once the search has run a while, prove empty the boxes no bound has put material in, so the budget
        // goes to the boxes that hold some (a contact's surface), not to halving empty ones the bounds cannot clear.
        if tested >= next_sweep && tested < boxes && !crate::stop::reached() {
            next_sweep = next_sweep.saturating_mul(SWEEP_GROWTH);
            if let Some(upper) = sweep(&mut open, ctx, held_hi, threshold, &mut tested, false) {
                return (OverlapVolume::CertifiedBelow { upper }, tested);
            }
            continue;
        }
        // Boxes all as wide as nothing are known as well as they can be.
        if open.peek().is_none_or(|o| !(o.width() > 0.0)) || tested >= boxes || crate::stop::reached() {
            // Before giving up on an over-budget call, sweep once more.
            if boxes >= 256 && !crate::stop::reached() && open.peek().is_some_and(|o| o.width() > 0.0) {
                if let Some(upper) = sweep(&mut open, ctx, held_hi, threshold, &mut tested, true) {
                    return (OverlapVolume::CertifiedBelow { upper }, tested);
                }
                let (lower, upper) = open.iter().fold((held_lo, held_hi), |(l, h), o| (add_dir(l, o.lo, false), add_dir(h, o.hi, true)));
                return (OverlapVolume::Unknown { lower, upper, witness: witness(&q, &open) }, tested);
            }
            return (OverlapVolume::Unknown { lower, upper, witness: witness(&q, &open) }, tested);
        }
        let mut halves: Vec<([I; 3], Arc<Tape>, u8)> = Vec::new();
        for _ in 0..(open.len() / 8).clamp(1, ROUND) {
            let Some(o) = open.pop() else { break };
            if o.lo == 0.0
                && let Some((k, cut_lo, cut_hi)) = axis_plane_cut(&o.tape, ctx, o.b)
            {
                for (a, e) in [(o.b[k].lo, cut_lo), (cut_lo, cut_hi), (cut_hi, o.b[k].hi)] {
                    if a < e {
                        let mut part = o.b;
                        part[k] = I::new(a, e);
                        halves.push((part, o.tape.clone(), o.wait));
                    }
                }
                continue;
            }
            // Along the axis the field changes the most across. Never split an axis the tape does
            // not read (e.g. a Select/CornerReach on a 2D extrusion sets NaN slopes on every axis).
            // An unbounded slope gets a 2x priority over the steepest finite slope (at least 1.0 so
            // a near-constant ~1e-7 rotated extrusion axis never beats a real NaN seam), and axes
            // that only enter `o.tape` through `<= 1e-4` linear coefficients (`weak_axes`) are
            // demoted below active axes while keeping active 2D axes splitting cleanly by `half`.
            let any_nan = o.smear.iter().any(|s| s.is_nan());
            let read = if any_nan { o.tape.space_read() } else { [true; 3] };
            let dead_axis = if any_nan { weak_axes(&o.tape) } else { [false; 3] };
            let halvable = |k: usize| read[k] && o.b[k].lo < o.b[k].mid() && o.b[k].mid() < o.b[k].hi;
            let half = |k: usize| 0.5 * o.b[k].hi - 0.5 * o.b[k].lo;
            let max_slope = (0..3)
                .filter(|&k| halvable(k) && o.smear[k].is_finite() && o.smear[k] > 0.0)
                .filter_map(|k| {
                    let h = half(k);
                    (h > 0.0 && h.is_finite()).then_some(o.smear[k] / h)
                })
                .fold(0.0_f64, f64::max);
            let across = |k: usize| {
                if !o.smear[k].is_nan() {
                    o.smear[k]
                } else if dead_axis[k] {
                    0.0
                } else if max_slope > 0.0 && max_slope.is_finite() {
                    2.0 * max_slope.max(1.0) * half(k)
                } else {
                    f64::INFINITY
                }
            };
            let by = |i: &usize, j: &usize| across(*i).total_cmp(&across(*j)).then(half(*i).total_cmp(&half(*j)));
            let Some(k) = (0..3).filter(|&k| halvable(k)).max_by(by) else {
                (held_lo, held_hi) = (add_dir(held_lo, o.lo, false), add_dir(held_hi, o.hi, true));
                continue;
            };
            let m = o.b[k].mid();
            for side in [I::new(o.b[k].lo, m), I::new(m, o.b[k].hi)] {
                let mut half = o.b;
                half[k] = side;
                halves.push((half, o.tape.clone(), o.wait));
            }
        }
        tested += halves.len();
        let split_unions = tested >= 256;
        let next: Vec<Open> = halves.par_iter().filter_map(|(b, tape, wait)| place(*b, q.test(tape, *b, OWN_TAPE_AT_MOST), split_unions, *wait)).collect();
        open.extend(next);
    }
}
