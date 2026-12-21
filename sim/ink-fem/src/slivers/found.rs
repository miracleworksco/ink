//! A search of a box for a point of material: halving it, least middle first, to a floor.

use crate::eval::{Ctx, eval_interval, eval_points};
use crate::tape::Tape;
use ink_core::interval::{self, I, add_dir, add_up, mul_dir, mul_up};
use ink_core::{V3, eval};
use rayon::prelude::*;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

/// What a search of a box for material found: a point of it, a proof there is none, or neither.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Found {
    At(V3),
    Empty,
    /// No point found, and some part, at the floor or past the most boxes searched, not shown empty.
    Undecided,
}

impl Found {
    /// The point found, if one was.
    pub(crate) fn at(self) -> Option<V3> {
        match self {
            Found::At(p) => Some(p),
            Found::Empty | Found::Undecided => None,
        }
    }
}

/// Boxes a search halves in order before it asks, in parallel, whether any box left can end it at
/// a point. Most searches end before this; one that reads a film thinner than its floor's middles
/// (a topology layout's part, its surface a ten-thousandth of a cell off a face) halves the face
/// to the floor, 11 million boxes, and ends with no point.
const IN_ORDER: usize = 1 << 12;

/// Levels of the parallel question split across threads; below them each subtree is walked alone.
const SPREAD: u32 = 5;

/// A point of material in `b`, halving to `floor` the box whose middle reads least first, with
/// `below` a point where the field is below zero, not on it. A box is cleared only where outward
/// rounded bounds show it holds none: the field's interval over it, or its value at the middle
/// past the most it can fall to a corner. An axis `b` is flat along is not halved. `Empty` only
/// where every box is so cleared; `Undecided` where one is not, at `floor` or past `most` boxes.
///
/// Which boxes are halved, cleared or left at the floor turns on each box alone, not on the order
/// they are taken in, which decides only which point is found first. So an unbounded search past
/// `IN_ORDER` boxes asks of all the boxes left, in parallel, whether any middle would end it: where
/// none would, it ends as taking them all in order would, with no point (`Empty`, or `Undecided`
/// where any box is left at the floor); where one would, the search goes on in order, and finds
/// the point it always did.
pub(crate) fn material_found(tape: &Tape, ctx: &Ctx, b: [I; 3], floor: f64, below: bool, most: usize) -> Found {
    search(tape, ctx, b, floor, below, most, true, true).0
}

/// Like `material_found(...).at()`, but treats `Found::Empty` and `Found::Undecided` identically
/// as `None`, allowing any box whose interior midpoints are provably clear of material to prune
/// immediately without needing to distinguish empty boxes from thin face films.
pub(crate) fn material_at(tape: &Tape, ctx: &Ctx, b: [I; 3], floor: f64, below: bool) -> Option<V3> {
    search(tape, ctx, b, floor, below, usize::MAX, true, false).0.at()
}

/// `material_found`, asking past `IN_ORDER` boxes or not, and how many boxes it made (plus any
/// speculative boxes walked when asking). When `need_empty` is false, `Empty` and `Undecided`
/// need not be distinguished, so boxes with `no_midpoint_in` prune immediately.
fn search(tape: &Tape, ctx: &Ctx, b: [I; 3], floor: f64, below: bool, most: usize, ask: bool, need_empty: bool) -> (Found, usize) {
    // f64 bits mapped to a u64 that orders as the values do.
    let order = |v: f64| {
        let b = v.to_bits();
        if b >> 63 == 1 { !b } else { b | 1 << 63 }
    };
    let mut v = Vec::new();
    eval_points(tape, ctx, &[mid(&b)], &mut v);
    let mut boxes = vec![b];
    let mut queue = std::collections::BinaryHeap::from([(std::cmp::Reverse(order(v[0])), 0usize)]);
    let (mut undecided, mut next_ask, mut spec_work) = (false, IN_ORDER, 0usize);
    while let Some((p, i)) = queue.pop() {
        if boxes.len() > most || ink_kernel::stop::reached() {
            return (Found::Undecided, boxes.len().saturating_add(spec_work));
        }
        if ask && most == usize::MAX && boxes.len() > next_ask {
            let mut pending = Vec::with_capacity(queue.len() + 1);
            pending.push((p, i));
            pending.extend(queue.drain());
            let (outcomes, found, used) = ends_without_point(tape, ctx, &boxes, &pending, floor, below, next_ask, need_empty);
            spec_work = spec_work.saturating_add(used);
            for (entry, outcome) in pending.into_iter().zip(outcomes) {
                match outcome {
                    Some(false) => {}
                    Some(true) => undecided = true,
                    None => queue.push(entry),
                }
            }
            if queue.is_empty() {
                return (if undecided { Found::Undecided } else { Found::Empty }, boxes.len().saturating_add(spec_work));
            }
            next_ask = if found { usize::MAX } else { boxes.len().saturating_mul(2) };
            continue;
        }
        match step(tape, ctx, &boxes[i], floor, below, !need_empty) {
            Step::At(c) => return (Found::At(c), boxes.len().saturating_add(spec_work)),
            Step::Cleared => {}
            Step::Floor => undecided = true,
            Step::Halved(halves, n) => {
                eval_points(tape, ctx, &halves[..n].iter().map(mid).collect::<Vec<V3>>(), &mut v);
                for (h, &f) in halves[..n].iter().zip(&v) {
                    queue.push((std::cmp::Reverse(order(f)), boxes.len()));
                    boxes.push(*h);
                }
            }
        }
    }
    (if undecided { Found::Undecided } else { Found::Empty }, boxes.len().saturating_add(spec_work))
}

fn mid(b: &[I; 3]) -> V3 {
    std::array::from_fn(|a| b[a].mid())
}

/// One box of the search: a point at its middle, cleared, left at the floor, or halved.
enum Step {
    At(V3),
    Cleared,
    Floor,
    Halved([[I; 3]; 8], usize),
}

/// Rigorously checks if every point in `sub` (contained in `b` where `g = eval_interval_grad(b)`)
/// is provably clear of material (`f > 0`, or `f >= 0` when `below`), using monotonicity on any
/// axis where `g.d[a]` does not straddle zero plus component-wise / L2 Lipschitz bounds on the rest.
fn clear_with_grad(tape: &Tape, ctx: &Ctx, sub: &[I; 3], g: &interval::G, below: bool) -> bool {
    let clear = |lo: f64, past: f64| if below { lo >= past } else { lo > past };
    if clear(eval_interval(tape, ctx, *sub, None).lo, 0.0) {
        return true;
    }
    let lip = interval::lipschitz(g);
    let d_finite = g.d.iter().all(|d| d.lo.is_finite() && d.hi.is_finite() && d.lo <= d.hi);
    if !lip.is_finite() && !d_finite {
        return false;
    }
    let mut reduced = *sub;
    let mut mono = [false; 3];
    if d_finite && lip.is_finite() {
        for a in 0..3 {
            if g.d[a].lo >= 0.0 {
                reduced[a] = I::point(sub[a].lo);
                mono[a] = true;
            } else if g.d[a].hi <= 0.0 {
                reduced[a] = I::point(sub[a].hi);
                mono[a] = true;
            }
        }
    }
    let c = mid(&reduced);
    let at_iv = eval_interval(tape, ctx, c.map(I::point), None);
    if mono == [true; 3] {
        return clear(at_iv.lo, 0.0);
    }
    let reach: V3 = std::array::from_fn(|a| if mono[a] { 0.0 } else { (c[a] - reduced[a].lo).max(reduced[a].hi - c[a]).next_up() });
    let fall_l2 = mul_up(lip, interval::norm(reach));
    let fall = if d_finite {
        let mut s = 0.0;
        for a in 0..3 {
            if !mono[a] {
                s = add_up(s, mul_up(interval::mag(g.d[a]), reach[a]));
            }
        }
        fall_l2.min(s)
    } else {
        fall_l2
    };
    clear(at_iv.lo, fall)
}

fn step(tape: &Tape, ctx: &Ctx, b: &[I; 3], floor: f64, below: bool, prune_no_mid: bool) -> Step {
    // Bounds at or past this show no material: a face of it, where the field is zero, is no piece
    // strictly below zero.
    let clear = |lo: f64, past: f64| if below { lo >= past } else { lo > past };
    let c = mid(b);
    let at_iv = eval_interval(tape, ctx, c.map(I::point), None);
    if below && at_iv.hi < 0.0 || !below && at_iv.hi <= 0.0 {
        return Step::At(c);
    }
    if clear(eval_interval(tape, ctx, *b, None).lo, 0.0) {
        return Step::Cleared;
    }
    // The farthest a corner lies from the middle, on each axis, rounded up.
    let g = eval::eval_interval_grad(tape, ctx, *b);
    let lip = interval::lipschitz(&g);
    let reach: V3 = std::array::from_fn(|a| (c[a] - b[a].lo).max(b[a].hi - c[a]).next_up());
    let fall = mul_up(lip, interval::norm(reach));
    if clear(at_iv.lo, fall) {
        return Step::Cleared;
    }
    // Tighter monotone-corner + component-wise gradient bound over `b` (exact Clarke subdifferential).
    if g.d.iter().any(|d| d.lo >= 0.0 || d.hi <= 0.0) && clear_with_grad(tape, ctx, b, &g, below) {
        return Step::Cleared;
    }
    let w: V3 = std::array::from_fn(|a| b[a].hi - b[a].lo);
    let can_split: [bool; 3] = std::array::from_fn(|a| b[a].lo < c[a] && c[a] < b[a].hi);
    if w.iter().all(|&w| w <= floor) || !can_split.iter().any(|&s| s) {
        return Step::Floor;
    }
    if prune_no_mid && no_midpoint_in_with_grad(tape, ctx, b, floor, below, Some(&g)) {
        return Step::Floor;
    }
    let mut halves = [*b; 8];
    let mut n = 0;
    for o in (0..8usize).filter(|o| (0..3).all(|a| o >> a & 1 == 0 || can_split[a])) {
        halves[n] = std::array::from_fn(|a| {
            if !can_split[a] {
                b[a]
            } else if o >> a & 1 == 1 {
                I::new(c[a], b[a].hi)
            } else {
                I::new(b[a].lo, c[a])
            }
        });
        n += 1;
    }
    Step::Halved(halves, n)
}

struct ProbeState {
    found: AtomicBool,
    out_of_budget: AtomicBool,
    remaining: AtomicUsize,
}

impl ProbeState {
    fn new(budget: usize) -> Self {
        Self { found: AtomicBool::new(false), out_of_budget: AtomicBool::new(false), remaining: AtomicUsize::new(budget) }
    }

    fn stopped(&self) -> bool {
        self.found.load(Relaxed) || self.out_of_budget.load(Relaxed) || ink_kernel::stop::reached()
    }

    fn take(&self, want: usize) -> usize {
        let mut left = self.remaining.load(Relaxed);
        while left > 0 {
            let take = left.min(want);
            match self.remaining.compare_exchange_weak(left, left - take, Relaxed, Relaxed) {
                Ok(_) => return take,
                Err(cur) => left = cur,
            }
        }
        self.out_of_budget.store(true, Relaxed);
        0
    }
}

/// Probes each pending box in parallel within a speculative work budget proportional to
/// `ordered_scale * workers`, returning per-box outcomes (`Some(floored)` where the whole subtree
/// was proven free of material points, `None` where a point was found or the budget expired),
/// whether any material point was seen, and the speculative box budget consumed.
/// When called from a pool capped below the machine's threads (e.g. `solve::sized` on a small
/// study), runs on a dedicated lazy pool rather than the global pool so calling from any Rayon
/// pool (including a full or single-thread global pool) cannot deadlock.
fn ends_without_point(
    tape: &Tape,
    ctx: &Ctx,
    boxes: &[[I; 3]],
    pending: &[(std::cmp::Reverse<u64>, usize)],
    floor: f64,
    below: bool,
    ordered_scale: usize,
    need_empty: bool,
) -> (Vec<Option<bool>>, bool, usize) {
    let target = std::env::var("RAYON_NUM_THREADS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, usize::from));
    let run = |workers: usize| {
        let budget = ordered_scale.saturating_mul(16).saturating_mul(workers.max(1));
        let state = ProbeState::new(budget);
        let outcomes: Vec<Option<bool>> = pending.par_iter().map(|&(_, idx)| below_box(tape, ctx, &boxes[idx], floor, below, need_empty, &state, 0)).collect();
        let used = budget.saturating_sub(state.remaining.load(Relaxed));
        (outcomes, state.found.load(Relaxed), used)
    };
    let cur = rayon::current_num_threads();
    if cur >= target {
        run(cur)
    } else {
        static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
        match POOL.get_or_init(|| rayon::ThreadPoolBuilder::new().num_threads(target).build().ok()) {
            Some(pool) => pool.install(|| run(pool.current_num_threads())),
            None => run(cur),
        }
    }
}

fn below_box(tape: &Tape, ctx: &Ctx, b: &[I; 3], floor: f64, below: bool, need_empty: bool, state: &ProbeState, level: u32) -> Option<bool> {
    if level >= SPREAD {
        return walked(tape, ctx, *b, floor, below, need_empty, state);
    }
    if state.stopped() || state.take(1) == 0 {
        return None;
    }
    match step(tape, ctx, b, floor, below, !need_empty) {
        Step::At(_) => {
            state.found.store(true, Relaxed);
            None
        }
        Step::Cleared => Some(false),
        Step::Floor => Some(true),
        Step::Halved(..) if need_empty && settled(tape, ctx, b, floor, below) => Some(true),
        Step::Halved(halves, n) => halves[..n].par_iter().map(|h| below_box(tape, ctx, h, floor, below, need_empty, state, level + 1)).try_reduce(|| false, |a, b| Some(a || b)),
    }
}

/// `below_box` on one thread, its boxes on a stack: a floor of zero halves as deep as the floats do.
fn walked(tape: &Tape, ctx: &Ctx, b: [I; 3], floor: f64, below: bool, need_empty: bool, state: &ProbeState) -> Option<bool> {
    const CHUNK: usize = 256;
    let (mut stack, mut floored, mut quota) = (vec![b], false, 0usize);
    while let Some(b) = stack.pop() {
        if state.stopped() {
            return None;
        }
        if quota == 0 {
            quota = state.take(CHUNK);
            if quota == 0 {
                return None;
            }
        }
        quota -= 1;
        match step(tape, ctx, &b, floor, below, !need_empty) {
            Step::At(_) => {
                state.found.store(true, Relaxed);
                return None;
            }
            Step::Cleared => {}
            Step::Floor => floored = true,
            Step::Halved(..) if need_empty && settled(tape, ctx, &b, floor, below) => floored = true,
            Step::Halved(halves, n) => stack.extend_from_slice(&halves[..n]),
        }
    }
    Some(floored)
}

/// Whether every midpoint below `b` (down to `floor`) provably lies in a region free of material.
fn no_midpoint_in_with_grad(tape: &Tape, ctx: &Ctx, b: &[I; 3], floor: f64, below: bool, grad: Option<&interval::G>) -> bool {
    if !(floor > 0.0 && floor.is_finite() && b.iter().all(|i| i.is_finite() && i.lo <= i.hi)) {
        return false;
    }
    let w_lo: V3 = std::array::from_fn(|a| add_dir(b[a].hi, -b[a].lo, false));
    let w_hi: V3 = std::array::from_fn(|a| add_dir(b[a].hi, -b[a].lo, true));
    let wide = w_hi.iter().fold(0.0, |m: f64, &w| m.max(w));
    // `I::mid` computes `(0.5 * lo + 0.5 * hi).clamp(lo, hi)`. Each halving errs by at most
    // 0.5 subnormal ulp and the sum by at most 0.5 ulp(mag), so |mid - (lo + hi)/2| <= e.
    // By induction, after j halvings every width W_j stays within 2e of W_0 / 2^j (even if an
    // axis stops splitting), and `fl(hi - lo) <= W_j + 2e <= W_0 / 2^j + 4e`.
    let mag = b.iter().fold(0.0, |m: f64, i| m.max(i.lo.abs()).max(i.hi.abs()));
    let e = add_up(mul_up(0.5 * f64::EPSILON, mag), 2.0 * f64::from_bits(1));
    let four_e = mul_up(4.0, e);
    if !(wide.is_finite() && wide > 0.0 && four_e.is_finite()) {
        return false;
    }
    // Every box k halvings down has `fl(hi - lo) <= floor`: none is halved deeper.
    let mut k = 0;
    while add_up(mul_up(wide, 0.5f64.powi(k)), four_e) > floor {
        k += 1;
        if k > 60 {
            return false;
        }
    }
    let two_e = mul_up(2.0, e);
    let half_k1 = 0.5f64.powi(k + 1);
    let mut inner = *b;
    for a in (0..3).filter(|&a| b[a].lo < b[a].hi) {
        // Every middle at depth j <= k lies at least W_0 / 2^(k+1) - 2e inside both faces
        // (and m > 0 implies W_j > 2e, so the axis stays splittable through depth k).
        let m = add_dir(mul_dir(w_lo[a], half_k1, false), -two_e, false);
        if !(m > 0.0 && m.is_finite()) {
            return false;
        }
        let lo = add_dir(b[a].lo, m, false);
        let hi = add_dir(b[a].hi, -m, true);
        if !(lo <= hi) {
            return false;
        }
        inner[a] = I::new(lo, hi);
    }
    let none = |v: I| if below { v.lo >= 0.0 } else { v.lo > 0.0 };
    if none(eval_interval(tape, ctx, inner, None)) {
        return true;
    }
    match grad {
        Some(g) => clear_with_grad(tape, ctx, &inner, g, below),
        None => {
            let g = eval::eval_interval_grad(tape, ctx, *b);
            clear_with_grad(tape, ctx, &inner, &g, below)
        }
    }
}

/// Whether the search below `b` (halved, not ended at its middle) ends, provably, with no point
/// and a box at the floor, without halving it. Every middle below `b` lies in `b` shrunk by half
/// the narrowest box the halvings reach, where outward-rounded bounds show no material; and a
/// corner of `b` is material, so no box about it is ever cleared: one is left at the floor.
fn settled(tape: &Tape, ctx: &Ctx, b: &[I; 3], floor: f64, below: bool) -> bool {
    let some = |v: I| if below { v.hi < 0.0 } else { v.hi <= 0.0 };
    no_midpoint_in_with_grad(tape, ctx, b, floor, below, None)
        && (0..8).any(|o: usize| some(eval_interval(tape, ctx, std::array::from_fn(|a| I::point(if o >> a & 1 == 1 { b[a].hi } else { b[a].lo })), None)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_core::graph::{Graph, NodeId, Var};

    /// The field of the union of axis-aligned blocks, each from `lo` to `hi`.
    fn blocks(of: &[(V3, V3)]) -> Tape {
        let mut g = Graph::new();
        let at = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let mut union: Option<NodeId> = None;
        for &(lo, hi) in of {
            let mut f: Option<NodeId> = None;
            for a in 0..3 {
                let (l, h) = (g.constant(lo[a]), g.constant(hi[a]));
                let (under, over) = (g.sub(l, at[a]), g.sub(at[a], h));
                let m = g.max(under, over);
                f = Some(f.map_or(m, |f| g.max(f, m)));
            }
            let f = f.expect("three axes");
            union = Some(union.map_or(f, |u| g.min(u, f)));
        }
        Tape::new(&g, union.expect("a block"))
    }

    /// Material a hundred-thousandth thick on the face z = 0 of the unit box, thinner than the
    /// middles of the boxes at the floor: the search halves the whole face and finds no point.
    const FILM: (V3, V3) = ([-1.0, -1.0, -1.0], [2.0, 2.0, 1e-5]);

    #[test]
    fn a_search_past_its_ordered_boxes_ends_as_the_ordered_search_does() {
        let ctx = Ctx::new(0.0, Vec::new());
        let unit = [I::new(0.0, 1.0); 3];
        let mut cases = vec![
            (vec![FILM], 1.0 / 128.0, "a film no middle reads"),
            (vec![FILM, ([0.2, 0.2, 0.2], [0.2 + 1e-6, 0.8, 0.8])], 1.0 / 128.0, "and a sheet thinner than the floor"),
            (vec![FILM, ([0.61, 0.33, 0.7], [0.64, 0.36, 0.73])], 1.0 / 128.0, "and a block found at once"),
            (vec![([1.5, 1.5, 1.5], [1.6, 1.6, 1.6])], 1.0 / 128.0, "nothing in the box"),
        ];
        // Rods about a middle of the finest boxes, which no coarser middle reads, beside a film at a
        // third, which no middle reads but whose middles read nearer: each rod is found only once
        // the film is taken to the floor, past `IN_ORDER`.
        let third = ([-1.0, -1.0, 1.0 / 3.0 - 1e-5], [2.0, 2.0, 1.0 / 3.0 + 1e-5]);
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..8 {
            let mut of = vec![third];
            for _ in 0..1 + next(3) {
                let [x, y] = [next(128), next(128)].map(|j| (j as f64 + 0.5) / 128.0);
                of.push(([x - 5e-6, y - 5e-6, 0.5], [x + 5e-6, y + 5e-6, 0.9]));
            }
            cases.push((of, 1.0 / 128.0, "rods beside a film at a third"));
        }
        // Rods standing on the face film, met only by the middles of its finest boxes: no box about
        // one is taken as settled though its corners on the face are material.
        for _ in 0..6 {
            let mut of = vec![FILM, third];
            for _ in 0..1 + next(3) {
                let [x, y] = [next(128), next(128)].map(|j| (j as f64 + 0.5) / 128.0);
                of.push(([x - 5e-6, y - 5e-6, 0.0], [x + 5e-6, y + 5e-6, 0.0045]));
            }
            cases.push((of, 1.0 / 128.0, "rods on a film on the face"));
        }
        let (mut points, mut none) = (0, 0);
        for (of, floor, what) in &cases {
            let tape = blocks(of);
            for below in [true, false] {
                let (ordered, made) = search(&tape, &ctx, unit, *floor, below, usize::MAX, false, true);
                let (fast, _) = search(&tape, &ctx, unit, *floor, below, usize::MAX, true, true);
                assert_eq!(fast, ordered, "{what}, below {below}: the same answer, the same point");
                assert_eq!(material_at(&tape, &ctx, unit, *floor, below), ordered.at(), "{what}, below {below}: material_at matches");
                if made > IN_ORDER {
                    *if matches!(ordered, Found::At(_)) { &mut points } else { &mut none } += 1;
                }
            }
        }
        // Asked past the ordered boxes, the search both went on to its point and ended at once.
        assert!(points >= 12 && none >= 4, "{points} points and {none} ends past the ordered boxes");
        let film = blocks(&[FILM]);
        assert_eq!(material_found(&film, &ctx, unit, 1.0 / 128.0, false, usize::MAX), Found::Undecided);
        // A box on the film, four floors across, settles at once; one a rod stands in does not.
        let on = [I::new(0.25, 0.25 + 4.0 / 128.0), I::new(0.5, 0.5 + 4.0 / 128.0), I::new(0.0, 4.0 / 128.0)];
        assert!(settled(&film, &ctx, &on, 1.0 / 128.0, false) && settled(&film, &ctx, &on, 1.0 / 128.0, true));
        let x = 0.25 + 1.5 / 128.0;
        let rod = blocks(&[FILM, ([x - 5e-6, 0.51 - 5e-6, 0.0], [x + 5e-6, 0.51 + 5e-6, 0.0045])]);
        assert!(!settled(&rod, &ctx, &on, 1.0 / 128.0, false));
        // A bounded search never asks: past `most` it is undecided.
        assert_eq!(material_found(&film, &ctx, unit, 1.0 / 128.0, false, IN_ORDER / 2), Found::Undecided);
    }

    #[test]
    fn a_floor_of_zero_ends_on_the_float_lattice_when_asked() {
        // `hi` has an odd mantissa bit, so `mid([hi.next_down(), hi])` rounds to even =
        // `hi.next_down() < hi`. Material on the face `z >= hi` is never hit by any midpoint, so
        // the search halves the whole face past `IN_ORDER` to 1-ulp cubes and ends `Undecided`.
        let ctx = Ctx::new(0.0, Vec::new());
        let lo = 1.0f64;
        let hi = (0..127).fold(lo, |v, _| v.next_up());
        let film = blocks(&[([0.0, 0.0, hi], [2.0, 2.0, 2.0])]);
        let b = [I::new(lo, hi), I::new(lo, hi), I::new(lo, hi)];
        let (ordered, made) = search(&film, &ctx, b, 0.0, false, usize::MAX, false, true);
        assert!(made > IN_ORDER, "expected lattice walk past IN_ORDER ({IN_ORDER}), got {made}");
        assert_eq!(ordered, Found::Undecided);
        assert_eq!(search(&film, &ctx, b, 0.0, false, usize::MAX, true, true).0, Found::Undecided);
    }

    #[test]
    fn settled_does_not_underflow_on_subnormal_boxes() {
        let ctx = Ctx::new(0.0, Vec::new());
        let d = f64::from_bits(1);
        let mut g = Graph::new();
        let z = g.var(Var::Z);
        let two = g.constant(2.0 * d);
        let top = g.constant(501.0 * d);
        let a = g.sub(z, two);
        let c = g.sub(top, z);
        let root = g.min(a, c);
        let tape = Tape::new(&g, root);
        let b = [I::new(d, 502.0 * d); 3];
        let floor = 4.0 * d;
        assert!(!settled(&tape, &ctx, &[I::new(d, 252.0 * d); 3], floor, true));
        let (ordered, made) = search(&tape, &ctx, b, floor, true, usize::MAX, false, true);
        let (fast, _) = search(&tape, &ctx, b, floor, true, usize::MAX, true, true);
        assert!(made > IN_ORDER, "expected subnormal search past IN_ORDER ({IN_ORDER}), got {made}");
        assert_eq!(fast, ordered);
        let p = ordered.at().expect("subnormal strip holds material");
        assert!(eval_interval(&tape, &ctx, p.map(I::point), None).hi < 0.0);
    }

    #[test]
    fn material_found_does_not_deadlock_inside_rayon_pools() {
        let ctx = Ctx::new(0.0, Vec::new());
        let unit = [I::new(0.0, 1.0); 3];
        let film = blocks(&[FILM]);
        // Every global Rayon worker enters `ends_without_point` at once: spawning an OS thread
        // that submits back to the global pool would deadlock here.
        let global: Vec<Found> = rayon::broadcast(|_| material_found(&film, &ctx, unit, 1.0 / 128.0, false, usize::MAX));
        assert!(!global.is_empty() && global.iter().all(|&r| r == Found::Undecided));
        let single = rayon::ThreadPoolBuilder::new().num_threads(1).build().expect("single-thread pool");
        assert_eq!(single.install(|| material_found(&film, &ctx, unit, 1.0 / 128.0, false, usize::MAX)), Found::Undecided);
        let small = rayon::ThreadPoolBuilder::new().num_threads(2).build().expect("two-thread pool");
        let both: Vec<Found> = small.broadcast(|_| material_found(&film, &ctx, unit, 1.0 / 128.0, false, usize::MAX));
        assert_eq!(both, vec![Found::Undecided, Found::Undecided]);
    }

    #[test]
    fn speculative_budget_prevents_depth_first_hang_on_floor_zero_face() {
        // Odd mantissa `a`: no midpoint reaches `x = a`, so a naive depth-first probe on the low
        // octant with `floor = 0` would walk 2^90 face cubes instead of resuming the ordered
        // search to hit the interior zero at depth 6.
        let ctx = Ctx::new(0.0, Vec::new());
        let a = 1.0f64.next_up();
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let c_a = g.constant(a);
        let t = g.sub(x, c_a);
        let mut root = t;
        for j in 1..=15 {
            let off = g.constant((8 * j + 1) as f64 / 256.0);
            let over = g.sub(t, off);
            let under = g.sub(off, t);
            let abs_d = g.max(over, under);
            root = g.min(root, abs_d);
        }
        let tape = Tape::new(&g, root);
        let b = [I::new(a, a + 0.5); 3];
        let (ordered, ordered_work) = search(&tape, &ctx, b, 0.0, false, usize::MAX, false, true);
        assert!(ordered.at().is_some(), "expected interior zero, got {ordered:?}");
        assert!(ordered_work > IN_ORDER, "expected ordered search past IN_ORDER, got {ordered_work}");

        // Direct single-thread DFS on the low-x octant hits the speculative budget immediately.
        let low_octant = [I::new(a, a + 0.5 / 64.0), I::new(a, a + 0.5), I::new(a, a + 0.5)];
        let budget = 4 * IN_ORDER;
        let state = ProbeState::new(budget);
        assert_eq!(walked(&tape, &ctx, low_octant, 0.0, false, true, &state), None);
        assert!(state.out_of_budget.load(Relaxed));
        assert!(budget - state.remaining.load(Relaxed) <= budget);

        let (fast, fast_work) = search(&tape, &ctx, b, 0.0, false, usize::MAX, true, true);
        assert_eq!(fast, ordered);
        let workers = std::env::var("RAYON_NUM_THREADS")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&n| n > 0)
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, usize::from))
            .max(rayon::current_num_threads());
        let max_work = ordered_work + 16 * IN_ORDER * workers.max(1);
        assert!(fast_work <= max_work, "speculative work {fast_work} exceeded bound {max_work}");
    }
}
