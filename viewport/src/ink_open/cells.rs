use super::V;
use super::bodies::window_ends;
use super::cache::Refused;
use super::motion::with_span;
use super::program::{self, Program};
use crate::scene::Dump;
use crate::shapes::NATIVE_VARIANTS;
use bytemuck::Zeroable;
use ink::eval::{Ctx, GradTimeCache, eval_interval, eval_interval_every, eval_interval_grad};
use ink::grid::GridData;
use ink::interval::{self, G, I};
use ink::tape::{BOTH, FIRST, Op, SECOND, Tape};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::Instant;

pub(super) type Channel = (usize, Program, Vec<Arc<GridData>>);

pub(super) struct Made {
    pub(super) s: f64,
    pub(super) whole: Program,
    pub(super) grids: Vec<Arc<GridData>>,
    pub(super) own: Vec<(u64, Program, usize)>,
    pub(super) paint: Option<Vec<Channel>>,
    pub(super) leaves: Vec<Vec<Leaf>>,
    pub(super) sets: Vec<Vec<u32>>,
}

pub(super) struct Leaf {
    pub(super) lo: V,
    pub(super) hi: V,
    pub(super) hash: Option<u64>,
    pub(super) slope: f64,
    pub(super) mask: u32,
}

#[derive(Clone)]
pub(super) struct FrontierCell {
    pub(super) lo: V,
    pub(super) hi: V,
    pub(super) tape: Option<Arc<Tape>>,
    pub(super) depth: u8,
}

pub(super) struct Whole {
    pub(super) p: Program,
    pieces: (u8, Vec<usize>),
    space_ops: Vec<usize>,
    /// For each entry in `space_ops`, bitmask of which pieces (`0..pieces.1.len()`, when `<= 32`)
    /// read it. Empty when hierarchical piece pruning is disabled.
    space_op_pieces: Vec<u32>,
    pub(super) grids: Vec<Arc<GridData>>,
    own: Option<std::sync::Mutex<HashMap<u64, (Program, usize)>>>,
    sets: Option<std::sync::Mutex<HashMap<Vec<u32>, u32>>>,
    /// When true, `limit_variants` will never truncate `own` for this body, so a cell that gets
    /// its own pruned program will never fall back to `whole` + `mask`.
    pub(super) keep_all_own: bool,
}

impl Whole {
    pub(super) fn new(p: Program, grids: Vec<Arc<GridData>>, own: bool, own_limit: usize) -> Whole {
        let pieces = pieces(&p);
        let mut is_space = vec![false; p.code.len()];
        let mut space_ops = Vec::new();
        for (i, x) in p.code.iter().enumerate() {
            let sp = match x.op {
                0 | 4 => false,
                1..=3 => true,
                _ => {
                    let (args, n) = x.args();
                    args[..n].iter().any(|&a| is_space[a])
                }
            };
            is_space[i] = sp;
            if sp {
                space_ops.push(i);
            }
        }
        let space_op_pieces = if pieces.0 != 0 && (2..=crate::compiled::MASK_PIECES).contains(&pieces.1.len()) {
            let mut dep = vec![0u32; p.code.len()];
            for (k, &root) in pieces.1.iter().enumerate() {
                dep[root] |= 1u32 << k;
            }
            for i in (0..p.code.len()).rev() {
                let m = dep[i];
                if m == 0 {
                    continue;
                }
                let (args, n) = p.code[i].args();
                for &a in &args[..n] {
                    dep[a] |= m;
                }
            }
            space_ops.iter().map(|&i| dep[i]).collect()
        } else {
            Vec::new()
        };
        let indexed = pieces.0 != 0 && pieces.1.len() > crate::compiled::MASK_PIECES;
        let keep_all_own = own && own_limit == usize::MAX && space_ops.len().saturating_sub(pieces.1.len()) > crate::shapes::SHADER_STEPS;
        Whole {
            pieces,
            p,
            space_ops,
            space_op_pieces,
            grids,
            own: own.then(|| std::sync::Mutex::new(HashMap::new())),
            sets: indexed.then(|| std::sync::Mutex::new(HashMap::new())),
            keep_all_own,
        }
    }

    pub(super) fn has_own(&self) -> bool {
        self.own.is_some()
    }

    /// Full bitmask of all pieces when hierarchical u32 piece pruning is active (`2..=32` pieces), else 0.
    pub(super) fn all_pieces_mask(&self) -> u32 {
        if self.space_op_pieces.is_empty() {
            return 0;
        }
        let n = self.pieces.1.len();
        if n == 32 { u32::MAX } else { (1u32 << n) - 1 }
    }

    /// Evaluates only the spatial ops feeding pieces in `active`, tightening the surviving piece
    /// mask on `[lo, hi]`. Returns `(new_mask, all_finite)`: when `!all_finite` (NaN or Inf),
    /// callers must not prune ancestors and leaf callers fall back to `all_pieces_mask()`.
    pub(super) fn prune_active_mask(&self, active: u32, lo: V, hi: V, v: &mut [I]) -> (u32, bool) {
        debug_assert!(!self.space_op_pieces.is_empty());
        if active.count_ones() <= 1 {
            return (active, true);
        }
        for (&i, &pm) in self.space_ops.iter().zip(&self.space_op_pieces) {
            if (pm & active) == 0 {
                continue;
            }
            v[i] = node_interval(&self.p.code[i], &self.grids, lo, hi, I::point(0.0), v);
        }
        let (op, ref pieces) = self.pieces;
        let mut all_finite = true;
        for k in bits(active) {
            let iv = v[pieces[k]];
            if iv.lo.is_nan() || iv.hi.is_nan() {
                return (self.all_pieces_mask(), false);
            }
            all_finite &= iv.lo.is_finite() && iv.hi.is_finite();
        }
        let mut w = 0u32;
        if op == 19 {
            let least = bits(active).map(|k| v[pieces[k]].hi).fold(f64::INFINITY, f64::min);
            for k in bits(active).filter(|&k| v[pieces[k]].lo <= least) {
                w |= 1u32 << k;
            }
        } else {
            let most = bits(active).map(|k| v[pieces[k]].lo).fold(f64::NEG_INFINITY, f64::max);
            for k in bits(active).filter(|&k| v[pieces[k]].hi >= most) {
                w |= 1u32 << k;
            }
        }
        (w, all_finite)
    }

    /// What each step that reads no space takes over the times `t`. A long formula of t (a routed
    /// cable's) loses more the wider the times: it is bounded over sixteenths of them, and hulled, or
    /// every box's mask keeps nearly every piece (two wires in one body: 125 ms a frame).
    pub(super) fn base_ranges(&self, t: I) -> Vec<I> {
        let mut is_space = vec![false; self.p.code.len()];
        for &i in &self.space_ops {
            is_space[i] = true;
        }
        let over = |t: I| {
            let mut v = vec![I::point(0.0); self.p.code.len()];
            for (i, x) in self.p.code.iter().enumerate() {
                if !is_space[i] {
                    v[i] = node_interval(x, &self.grids, [0.0; 3], [0.0; 3], t, &v);
                }
            }
            v
        };
        if self.p.code.len() - self.space_ops.len() <= LONG_IN_TIME / 4 || t.lo >= t.hi {
            return over(t);
        }
        const PARTS: usize = 16;
        let at = |k: usize| if k == PARTS { t.hi } else { t.lo + (t.hi - t.lo) * k as f64 / PARTS as f64 };
        let mut all = over(I::new(at(0), at(1)));
        for k in 1..PARTS {
            for (a, b) in all.iter_mut().zip(over(I::new(at(k), at(k + 1)))) {
                *a = interval::hull(*a, b);
            }
        }
        all
    }

    pub(super) fn kept(&self, limit: usize) -> Vec<(u64, Program, usize)> {
        let Some(own) = &self.own else {
            return Vec::new();
        };
        let mut kept: Vec<_> = own.lock().unwrap().drain().map(|(h, (p, n))| (h, p, n)).collect();
        kept.sort_unstable_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
        kept.truncate(limit);
        kept
    }

    pub(super) fn sets(&self) -> (Vec<Vec<u32>>, HashMap<u32, u32>) {
        let Some(m) = &self.sets else {
            return (Vec::new(), HashMap::new());
        };
        let mut all: Vec<(Vec<u32>, u32)> = m.lock().unwrap().drain().collect();
        all.sort();
        let renamed = all.iter().enumerate().map(|(k, (_, was))| (*was, k as u32)).collect();
        (all.into_iter().map(|(w, _)| w).collect(), renamed)
    }
}

/// The set bits of `m`, lowest first.
fn bits(mut m: u32) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        (m != 0).then(|| {
            let k = m.trailing_zeros() as usize;
            m &= m - 1;
            k
        })
    })
}

/// High-bit tag on `Op::Within(id)` nodes emitted by `window_specialize_tape` for non-constant
/// `t`-dependent subexpressions, so `finalize_cell_with` skips `repeat::slope` identically to
/// `Op::Var(Var::T)` whenever a simplified sub-tape still reads time.
const WINDOW_WITHIN_TAG: u64 = 0x5749_4E54_0000_0000;
const WINDOW_WITHIN_MASK: u64 = 0xFFFF_FFFF_0000_0000;

/// Specialize a timed `Tape` once for a single time window `ctx`: evaluates every non-spatial
/// (constant / `t`-only) instruction over `ctx` via `eval_interval_every`, replaces each one
/// with a constant (when singleton) or `Op::Within` enclosure, folds decided `t`-only `Select`
/// branches, and rebuilds a compact spatial-only `Tape`. Returns `None` if ineligible or if
/// non-spatial ops are too small a share to pay for rebuilding.
pub(super) fn window_specialize_tape(t: &Tape, ctx: &Ctx) -> Option<Arc<Tape>> {
    use ink::graph::{BinOp, Graph, NodeId, UnOp, Var};
    if ctx.t_span.is_none() || !ctx.p_spans.is_empty() || !t.forms.is_empty() || !t.slopes.is_empty() || !t.grids.is_empty() || !t.opaque.is_empty() || t.ssa.is_empty() {
        return None;
    }
    let n = t.ssa.len();
    let mut sp = vec![false; n];
    let mut n_space = 0usize;
    let mut has_t = false;
    for (i, ins) in t.ssa.iter().enumerate() {
        let is_sp = match ins.op {
            Op::Const(_) | Op::Var(Var::Param(_)) => false,
            Op::Var(Var::T) => {
                has_t = true;
                false
            }
            Op::Var(Var::X | Var::Y | Var::Z) => true,
            Op::Un(_) | Op::Tag(_) | Op::Real => sp[ins.a as usize],
            Op::Bin(_) => sp[ins.a as usize] || sp[ins.b as usize],
            Op::Within(_) => {
                if sp[ins.a as usize] || sp[ins.b as usize] {
                    return None;
                }
                false
            }
            Op::Select | Op::Frame => sp[ins.a as usize] || sp[ins.b as usize] || sp[ins.c as usize],
            Op::Lipschitz => {
                let f = &t.ssa[ins.c as usize];
                if !matches!(f.op, Op::Frame)
                    || !matches!(t.ssa[f.a as usize].op, Op::Var(Var::X))
                    || !matches!(t.ssa[f.b as usize].op, Op::Var(Var::Y))
                    || !matches!(t.ssa[f.c as usize].op, Op::Var(Var::Z))
                {
                    return None;
                }
                sp[ins.a as usize] || sp[ins.b as usize] || sp[ins.c as usize]
            }
            Op::CornerReach(..) | Op::Deriv(_) | Op::Grid(..) | Op::Read => return None,
        };
        sp[i] = is_sp;
        if is_sp {
            n_space += 1;
        }
    }
    if !has_t || n_space * 5 >= n * 4 {
        return None;
    }
    let v = time_values(t, ctx, n - n_space);
    if v.iter().zip(&sp).any(|(iv, &spatial)| !spatial && !iv.is_finite()) {
        return None;
    }
    // Preserve correlated forks if a non-spatial jump straddles inside this window and its
    // rejoin spans spatial instructions.
    for &j in &t.jumps {
        let j = j as usize;
        if !sp[j] {
            let r = t.rejoin(j);
            if r > j && r < n && (j..=r).any(|k| sp[k]) {
                let ins = &t.ssa[j];
                let straddles = match ins.op {
                    Op::Un(UnOp::Floor) => v[j].lo != v[j].hi || !v[j].lo.is_finite(),
                    Op::Bin(BinOp::Atan2) => {
                        let (y, x) = (v[ins.a as usize], v[ins.b as usize]);
                        x.hi < 0.0 && y.lo < 0.0 && y.hi >= 0.0
                    }
                    Op::Select => {
                        let c = v[ins.a as usize];
                        c.lo < 0.0 && c.hi >= 0.0
                    }
                    _ => true,
                };
                if straddles {
                    return None;
                }
            }
        }
    }
    let mut g = Graph::new();
    let mut map: Vec<NodeId> = vec![u32::MAX; n];
    let get = |idx: usize, g: &mut Graph, map: &mut [NodeId]| -> NodeId {
        let cur = map[idx];
        if cur != u32::MAX {
            return cur;
        }
        debug_assert!(!sp[idx]);
        let iv = v[idx];
        let id = if iv.lo == iv.hi {
            let c = g.constant(iv.lo);
            if t.fixed[idx] { c } else { g.real(c) }
        } else {
            let mid = iv.lo.midpoint(iv.hi).clamp(iv.lo, iv.hi);
            g.within(iv.lo, iv.hi, mid, WINDOW_WITHIN_TAG | (idx as u64))
        };
        map[idx] = id;
        id
    };
    for (i, ins) in t.ssa.iter().enumerate() {
        if !sp[i] {
            continue;
        }
        let node = match ins.op {
            Op::Var(var) => g.var(var),
            Op::Un(op) => {
                let a = get(ins.a as usize, &mut g, &mut map);
                g.un(op, a)
            }
            Op::Bin(op) => {
                let a = get(ins.a as usize, &mut g, &mut map);
                let b = get(ins.b as usize, &mut g, &mut map);
                g.bin(op, a, b)
            }
            Op::Select => {
                let ca = ins.a as usize;
                if !sp[ca] && v[ca].hi < 0.0 {
                    get(ins.b as usize, &mut g, &mut map)
                } else if !sp[ca] && v[ca].lo >= 0.0 {
                    get(ins.c as usize, &mut g, &mut map)
                } else {
                    let c = get(ca, &mut g, &mut map);
                    let a = get(ins.b as usize, &mut g, &mut map);
                    let b = get(ins.c as usize, &mut g, &mut map);
                    g.select(c, a, b)
                }
            }
            Op::Tag(_) | Op::Real => get(ins.a as usize, &mut g, &mut map),
            Op::Lipschitz => {
                let a = get(ins.a as usize, &mut g, &mut map);
                let k = get(ins.b as usize, &mut g, &mut map);
                g.lipschitz(a, k)
            }
            Op::Frame => continue,
            _ => return None,
        };
        // A decided select can leave a fixed operand where the model read
        // space or time. Its parents still need outward-rounded arithmetic.
        map[i] = g.real(node);
    }
    let root = get(n - 1, &mut g, &mut map);
    Some(Arc::new(Tape::new(&g, root)))
}

/// Steps past which a timed body's tape is mostly its own motion: a routed cable's.
pub(super) const LONG_IN_TIME: usize = 4000;

/// Every value of `t` over a window, those that read space aside (they are read at the origin). A
/// routed cable's thousands of steps in time take near joints from each other: by their rates, or
/// a window that moves them their own spacing leaves nothing bounded.
fn time_values(t: &Tape, ctx: &Ctx, steps: usize) -> Vec<I> {
    if steps > LONG_IN_TIME / 4 { ink::eval::eval_interval_by_rates(t, ctx, [I::point(0.0); 3]) } else { eval_interval_every(t, ctx, [I::point(0.0); 3]) }
}

/// Optional per-phase timing counters for `INK_OPEN_TIMING` during cell finalization.
#[derive(Default)]
pub(super) struct FinalizeTiming {
    pub(super) lip_ns: AtomicU64,
    pub(super) rep_ns: AtomicU64,
    pub(super) mrk_ns: AtomicU64,
    pub(super) lip_inf: AtomicUsize,
}

/// Choose how many uniform time windows (`1..=max_w`) a timed body actually needs so stationary-
/// envelope deforming bodies (e.g. phase-shifting belts) emit 1 window instead of `max_w` copies,
/// while spatially sweeping bodies preserve both tight occupancy and Lipschitz boundedness.
#[allow(clippy::too_many_arguments)]
pub(super) fn choose_windows(root: &Arc<Tape>, ctx0: &Ctx, all: &Ctx, lo: V, hi: V, t0: f64, t1: f64, max_w: usize, target: f64) -> usize {
    if max_w <= 1 || t1 <= t0 {
        return 1;
    }
    let long = (0..3).map(|a| hi[a] - lo[a]).fold(0.0, f64::max);
    let s_probe = (long / 24.0).max(target * 4.0);
    let memo = TapeMemo::new();
    let count_one = |ctx: &Ctx| -> (usize, bool) {
        let wr = window_specialize_tape(root, ctx);
        let r = wr.as_ref().unwrap_or(root);
        let local = wr.is_some().then(TapeMemo::new_local);
        (count_cells(r, FrontierCell { lo, hi, tape: None, depth: 0 }, ctx, s_probe, 0, local.as_ref().unwrap_or(&memo)), wr.is_some())
    };
    let max_ends = window_ends(t0, t1, max_w);
    let max_actual = max_ends.len() - 1;
    let samples = 8usize.min(max_actual);
    let (max_sum, own): (usize, bool) = (0..samples)
        .into_par_iter()
        .map(|i| {
            let wi = (i * max_actual) / samples;
            let ctx = with_span(ctx0, max_ends[wi], max_ends[wi + 1]);
            count_one(&ctx)
        })
        .reduce(|| (0, true), |a, b| (a.0 + b.0, a.1 && b.1));
    // The finest windows have tapes of their own, of a long formula of t. A wider one that has
    // none moves it too far to bound: it is no fewer cells, and each reads all of the formula.
    let long_t = own && root.len() > LONG_IN_TIME;
    let c_max = max_sum as f64 / samples as f64;
    if c_max <= 0.0 {
        return 1;
    }
    // Stationary-envelope deforming body (e.g. circulating timing belt on fixed pulleys):
    // full-span occupancy matches finest-window occupancy, so 1 spatial tree suffices and
    // per-leaf time-bisected Lipschitz evaluation recovers exact finite slope bounds.
    // Counted no further than that asks: over the full span a shape that travels fills the box,
    // each cell reading all its formulas of t.
    let most = (c_max * 1.15) as usize;
    let full = std::sync::atomic::AtomicUsize::new(0);
    if !(long_t && window_specialize_tape(root, all).is_none()) && count_cells_to(root, FrontierCell { lo, hi, tape: None, depth: 0 }, all, s_probe, 4, &memo, &full, most) {
        return 1;
    }
    let mut cands = Vec::new();
    let mut n = 2usize;
    while n < max_actual {
        cands.push(n);
        n *= 2;
    }
    if cands.is_empty() {
        return max_actual;
    }
    let (mut lo_i, mut hi_i) = (0usize, cands.len());
    let mut best = max_actual;
    while lo_i < hi_i {
        let mid = (lo_i + hi_i) / 2;
        let ends = window_ends(t0, t1, cands[mid]);
        let actual = ends.len() - 1;
        let k_samples = actual.min(6);
        let sum: Option<usize> = (0..k_samples)
            .into_par_iter()
            .map(|j| {
                let wi = (j * actual) / k_samples;
                let ctx = with_span(ctx0, ends[wi], ends[wi + 1]);
                if long_t && window_specialize_tape(root, &ctx).is_none() { None } else { Some(count_one(&ctx).0) }
            })
            .sum();
        let avg = sum.map_or(f64::INFINITY, |s| s as f64 / k_samples as f64);
        if avg <= c_max * 1.05 {
            best = actual;
            hi_i = mid;
        } else {
            lo_i = mid + 1;
        }
    }
    best
}

/// Whether `subdivide_cell` would make at most `most` leaf cells: stops once it is over.
#[allow(clippy::too_many_arguments)]
fn count_cells_to(root: &Arc<Tape>, cell: FrontierCell, ctx: &Ctx, s: f64, par_depth: u8, memo: &TapeMemo, found: &std::sync::atomic::AtomicUsize, most: usize) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    if found.load(Relaxed) > most {
        return false;
    }
    let cur = cell.tape.as_ref().unwrap_or(root);
    let Some(sub) = narrowed_memo(cur, ctx, cell.lo, cell.hi, memo) else {
        return true;
    };
    let next_tape = sub.or(cell.tape);
    let to = |c: FrontierCell, d: u8| count_cells_to(root, c, ctx, s, d, memo, found, most);
    match split_box(FrontierCell { lo: cell.lo, hi: cell.hi, tape: next_tape, depth: cell.depth }, s) {
        Ok((c0, c1)) if par_depth > 0 => {
            let (a, b) = rayon::join(|| to(c0, par_depth - 1), || to(c1, par_depth - 1));
            a && b
        }
        Ok((c0, c1)) => to(c0, 0) && to(c1, 0),
        Err(_) => found.fetch_add(1, Relaxed) < most,
    }
}

/// The leaf cells `subdivide_cell` would make, counted without keeping them: the top `par_depth`
/// splits run in parallel.
fn count_cells(root: &Arc<Tape>, cell: FrontierCell, ctx: &Ctx, s: f64, par_depth: u8, memo: &TapeMemo) -> usize {
    let cur = cell.tape.as_ref().unwrap_or(root);
    let Some(sub) = narrowed_memo(cur, ctx, cell.lo, cell.hi, memo) else {
        return 0;
    };
    let next_tape = sub.or(cell.tape);
    match split_box(FrontierCell { lo: cell.lo, hi: cell.hi, tape: next_tape, depth: cell.depth }, s) {
        Ok((c0, c1)) if par_depth > 0 => {
            let (a, b) = rayon::join(|| count_cells(root, c0, ctx, s, par_depth - 1, memo), || count_cells(root, c1, ctx, s, par_depth - 1, memo));
            a + b
        }
        Ok((c0, c1)) => count_cells(root, c0, ctx, s, 0, memo) + count_cells(root, c1, ctx, s, 0, memo),
        Err(_) => 1,
    }
}

/// Per-`(tape, window)` spatial-only gradient evaluator: evaluates all constant and `t`-only
/// instructions once for the window `ctx` via the kernel's `eval_interval_every`, then for each
/// leaf box runs an `I`-only prescan + backward liveness + `G` pass over only the spatial subset.
/// Constructed lazily on repeated tape reuse and auto-disabled on tapes whose spatial jumps
/// consistently straddle, falling back immediately to `eval_interval_grad`.
pub(super) struct WindowGradPlan {
    space_ops: Vec<usize>,
    /// True iff SSA instruction `i` is a forking jump (`i` in `t.jumps` with valid `rejoin`).
    is_fork_jump: Vec<bool>,
    /// True iff `i` is a spatial `Op::Select` whose branches differ (`ins.b != ins.c`),
    /// where an undecided condition must defer to `eval_interval_grad` in case `same_branches` applies.
    select_diff: Vec<bool>,
    v: Vec<I>,
    g: Vec<G>,
    picks: Vec<u8>,
    live: Vec<bool>,
    straddled: Vec<usize>,
    root: usize,
}

pub(super) enum GradPlanState {
    /// Not yet seen enough times in this window to justify building a plan.
    Unseen,
    /// Seen once; build a plan on the next use if eligible.
    SeenOnce,
    /// Active plan with `(hits, consecutive_fallbacks)` for adaptive disable.
    Ready(Box<WindowGradPlan>, u32, u8),
    /// Ineligible or consistently falling back to `eval_interval_grad`.
    Disabled,
}

impl WindowGradPlan {
    pub(super) fn new(t: &Tape, ctx: &Ctx) -> Option<Self> {
        use ink::graph::{BinOp, UnOp, Var};
        if !ctx.p_spans.is_empty() || !t.forms.is_empty() || !t.slopes.is_empty() || !t.grids.is_empty() || t.ssa.is_empty() {
            return None;
        }
        let n = t.ssa.len();
        let mut sp = vec![false; n];
        let mut space_ops = Vec::new();
        for (i, ins) in t.ssa.iter().enumerate() {
            let is_sp = match ins.op {
                Op::Const(_) | Op::Var(Var::T | Var::Param(_)) => false,
                Op::Var(Var::X | Var::Y | Var::Z) => true,
                Op::Un(_) | Op::Tag(_) | Op::Read | Op::Real => sp[ins.a as usize],
                Op::Bin(_) => sp[ins.a as usize] || sp[ins.b as usize],
                Op::Within(_) => sp[ins.a as usize] || sp[ins.b as usize],
                Op::Select | Op::Frame | Op::Lipschitz => sp[ins.a as usize] || sp[ins.b as usize] || sp[ins.c as usize],
                Op::CornerReach(..) | Op::Deriv(_) | Op::Grid(..) => return None,
            };
            sp[i] = is_sp;
            if is_sp {
                space_ops.push(i);
            }
        }
        // Only worthwhile when non-spatial ops are a meaningful share of the tape.
        if space_ops.len() * 4 >= n * 3 {
            return None;
        }
        let v = eval_interval_every(t, ctx, [I::point(0.0); 3]);
        // A singular time-only expression cannot be treated as a finite spatial
        // constant. Spatial slots here are placeholders evaluated at the origin.
        if v.iter().zip(&sp).any(|(iv, &spatial)| !spatial && !iv.is_finite()) {
            return None;
        }
        let mut is_fork_jump = vec![false; n];
        for &j in &t.jumps {
            let j = j as usize;
            let r = t.rejoin(j);
            let valid_rejoin = r > j && r < n;
            is_fork_jump[j] = valid_rejoin;
            if !sp[j] {
                let ins = &t.ssa[j];
                let straddles = match ins.op {
                    Op::Un(UnOp::Floor) => v[j].lo != v[j].hi || !v[j].lo.is_finite(),
                    Op::Bin(BinOp::Atan2) => {
                        let (y, x) = (v[ins.a as usize], v[ins.b as usize]);
                        x.hi < 0.0 && y.lo < 0.0 && y.hi >= 0.0
                    }
                    Op::Select => {
                        let c = v[ins.a as usize];
                        c.lo < 0.0 && c.hi >= 0.0
                    }
                    _ => true,
                };
                if straddles && valid_rejoin && (j..=r).any(|k| sp[k]) {
                    return None;
                }
            }
        }
        let select_diff: Vec<bool> = t.ssa.iter().map(|ins| matches!(ins.op, Op::Select) && ins.b != ins.c).collect();
        let mut g = vec![G::constant(0.0); n];
        for (gi, &vi) in g.iter_mut().zip(&v) {
            interval::g_set_const_range(gi, vi);
        }
        Some(Self { space_ops, is_fork_jump, select_diff, v, g, picks: vec![BOTH; n], live: vec![false; n], straddled: Vec::new(), root: n - 1 })
    }

    /// Evaluates Lipschitz bound for `bx`, bailing immediately in Pass 1 if a spatial jump
    /// straddles or an ambiguous select requires the full kernel evaluator (`eval_interval_grad`).
    pub(super) fn eval_lipschitz(&mut self, t: &Tape, ctx: &Ctx, bx: [I; 3]) -> Option<f64> {
        use ink::graph::{BinOp, UnOp, Var};
        if self.space_ops.is_empty() {
            return Some(0.0);
        }
        let ssa = &t.ssa;
        self.straddled.clear();
        for &i in &self.space_ops {
            let ins = &ssa[i];
            let vi = match ins.op {
                Op::Var(Var::X) => bx[0],
                Op::Var(Var::Y) => bx[1],
                Op::Var(Var::Z) => bx[2],
                Op::Un(op) => {
                    let v = interval::un(op, self.v[ins.a as usize]);
                    if op == UnOp::Floor && self.is_fork_jump[i] && (v.lo != v.hi || !v.lo.is_finite()) {
                        self.straddled.push(i);
                    }
                    v
                }
                Op::Bin(BinOp::Mul) if ins.a == ins.b => interval::un(UnOp::Square, self.v[ins.a as usize]),
                Op::Bin(op) => {
                    let (av, bv) = (self.v[ins.a as usize], self.v[ins.b as usize]);
                    if op == BinOp::Atan2 && self.is_fork_jump[i] && bv.hi < 0.0 && av.lo < 0.0 && av.hi >= 0.0 {
                        self.straddled.push(i);
                    }
                    let (v, c) = interval::bin(op, av, bv);
                    if matches!(op, BinOp::Min | BinOp::Max | BinOp::Emax) {
                        self.picks[i] = c;
                    }
                    v
                }
                Op::Select => {
                    let (v, c) = interval::select(self.v[ins.a as usize], self.v[ins.b as usize], self.v[ins.c as usize]);
                    if c == BOTH && (self.is_fork_jump[i] || self.select_diff[i]) {
                        self.straddled.push(i);
                    }
                    self.picks[i] = c;
                    v
                }
                Op::Within(_) => I::new(self.v[ins.a as usize].lo, self.v[ins.b as usize].hi),
                Op::Frame => I::point(0.0),
                Op::Tag(_) | Op::Read | Op::Real | Op::Lipschitz => self.v[ins.a as usize],
                _ => return None,
            };
            if !vi.is_finite() {
                return None;
            }
            self.v[i] = vi;
        }
        for &i in &self.space_ops {
            self.live[i] = false;
        }
        self.live[self.root] = true;
        for &i in self.space_ops.iter().rev() {
            if !self.live[i] {
                continue;
            }
            let ins = &ssa[i];
            match ins.op {
                Op::Var(_) | Op::Within(_) => {}
                Op::Un(_) | Op::Tag(_) | Op::Read | Op::Real => {
                    self.live[ins.a as usize] = true;
                }
                Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) => match self.picks[i] {
                    FIRST => self.live[ins.a as usize] = true,
                    SECOND => self.live[ins.b as usize] = true,
                    _ => {
                        self.live[ins.a as usize] = true;
                        self.live[ins.b as usize] = true;
                    }
                },
                Op::Bin(_) => {
                    self.live[ins.a as usize] = true;
                    self.live[ins.b as usize] = true;
                }
                Op::Frame | Op::Lipschitz => {
                    self.live[ins.a as usize] = true;
                    self.live[ins.b as usize] = true;
                    self.live[ins.c as usize] = true;
                }
                Op::Select => match self.picks[i] {
                    FIRST => self.live[ins.b as usize] = true,
                    SECOND => self.live[ins.c as usize] = true,
                    _ => {
                        self.live[ins.a as usize] = true;
                        self.live[ins.b as usize] = true;
                        self.live[ins.c as usize] = true;
                    }
                },
                _ => return None,
            }
        }
        // Only defer to `eval_interval_grad` if a straddling jump or ambiguous select is
        // actually reachable from `root` (matching `gradient/run.rs`'s `any_live_jump` check).
        if self.straddled.iter().any(|&j| self.live[j]) {
            return None;
        }
        for &i in &self.space_ops {
            if !self.live[i] {
                continue;
            }
            let ins = &ssa[i];
            let (below, rest) = self.g.split_at_mut(i);
            let out = &mut rest[0];
            match ins.op {
                Op::Var(Var::X) => interval::g_set_plain(out, bx[0], [I::point(1.0), I::point(0.0), I::point(0.0)], 1.0),
                Op::Var(Var::Y) => interval::g_set_plain(out, bx[1], [I::point(0.0), I::point(1.0), I::point(0.0)], 1.0),
                Op::Var(Var::Z) => interval::g_set_plain(out, bx[2], [I::point(0.0), I::point(0.0), I::point(1.0)], 1.0),
                Op::Within(_) => interval::g_set_const_range(out, self.v[i]),
                Op::Un(op) => interval::g_un_into(op, &below[ins.a as usize], out),
                Op::Bin(BinOp::Mul) if ins.a == ins.b => interval::g_un_into(UnOp::Square, &below[ins.a as usize], out),
                Op::Bin(op) => {
                    if matches!(op, BinOp::Min | BinOp::Max | BinOp::Emax) {
                        match self.picks[i] {
                            FIRST => {
                                interval::g_copy(&below[ins.a as usize], out);
                                continue;
                            }
                            SECOND => {
                                interval::g_copy(&below[ins.b as usize], out);
                                continue;
                            }
                            _ => {}
                        }
                    }
                    interval::g_bin_into(op, &below[ins.a as usize], &below[ins.b as usize], out);
                }
                Op::Select => match self.picks[i] {
                    FIRST => interval::g_copy(&below[ins.b as usize], out),
                    SECOND => interval::g_copy(&below[ins.c as usize], out),
                    _ => interval::g_select_into(&below[ins.a as usize], &below[ins.b as usize], &below[ins.c as usize], ins.b == ins.c, out),
                },
                Op::Frame => interval::g_frame_into([&below[ins.a as usize], &below[ins.b as usize], &below[ins.c as usize]], out),
                Op::Lipschitz => {
                    if ink::eval::promise_valid(t, ctx, i, bx) {
                        interval::g_lipschitz_into(&below[ins.a as usize], &below[ins.b as usize], &below[ins.c as usize], out);
                    } else {
                        interval::g_copy(&below[ins.a as usize], out);
                    }
                }
                Op::Tag(_) | Op::Read | Op::Real => interval::g_copy(&below[ins.a as usize], out),
                _ => return None,
            }
        }
        Some(interval::lipschitz(&self.g[self.root]))
    }
}

impl GradPlanState {
    fn try_eval(&mut self, t: &Tape, ctx: &Ctx, bx: [I; 3]) -> Option<f64> {
        match self {
            GradPlanState::Unseen => {
                *self = GradPlanState::SeenOnce;
                None
            }
            GradPlanState::SeenOnce => match WindowGradPlan::new(t, ctx) {
                Some(mut plan) => {
                    let res = plan.eval_lipschitz(t, ctx, bx);
                    *self = GradPlanState::Ready(Box::new(plan), u32::from(res.is_some()), u8::from(res.is_none()));
                    res
                }
                None => {
                    *self = GradPlanState::Disabled;
                    None
                }
            },
            GradPlanState::Ready(plan, hits, streak) => match plan.eval_lipschitz(t, ctx, bx) {
                Some(l) => {
                    *hits = hits.saturating_add(1);
                    *streak = 0;
                    Some(l)
                }
                None => {
                    *streak = streak.saturating_add(1);
                    if *hits == 0 && *streak >= 4 {
                        *self = GradPlanState::Disabled;
                    }
                    None
                }
            },
            GradPlanState::Disabled => None,
        }
    }
}

pub(super) fn bounded_lipschitz(t: &Tape, ctx0: &Ctx, ctx: &Ctx, bx: [I; 3], min_dt: f64) -> f64 {
    bounded_lipschitz_with(t, ctx0, ctx, bx, min_dt, None)
}

pub(super) fn bounded_lipschitz_with(t: &Tape, ctx0: &Ctx, ctx: &Ctx, bx: [I; 3], min_dt: f64, plan: Option<&mut GradPlanState>) -> f64 {
    let Some((ta, tb)) = ctx.t_span else {
        return plan.and_then(|p| p.try_eval(t, ctx, bx)).unwrap_or_else(|| interval::lipschitz(&eval_interval_grad(t, ctx, bx)));
    };
    if min_dt <= 0.0 || tb - ta <= min_dt * 1.05 {
        return plan.and_then(|p| p.try_eval(t, ctx, bx)).unwrap_or_else(|| interval::lipschitz(&eval_interval_grad(t, ctx, bx)));
    }
    let span = tb - ta;
    // For narrow multi-slice windows (e.g. 64/120), try the cheap window-hoisted plan first so
    // non-straddling leaves skip `GradTimeCache::new` completely; failing leaves fall straight
    // into `GradTimeCache` without redundant `eval_interval_grad` retries.
    if span <= min_dt * 2.5
        && let Some(l) = plan.and_then(|p| p.try_eval(t, ctx, bx))
        && l.is_finite()
        && l > 0.0
        && l <= 64.0
    {
        return l;
    }
    // Hoist all time-independent spatial SSA instructions & forks once for this box,
    // then evaluate only the t-dependent ops across time slices.
    let mut cache = GradTimeCache::new(t, ctx0, bx);
    let mut eval_span = |a: f64, b: f64| -> f64 { interval::lipschitz(&cache.eval(&with_span(ctx0, a, b))) };
    let l = eval_span(ta, tb);
    if l.is_finite() && l > 0.0 && l <= 64.0 {
        return l;
    }
    if span <= min_dt * 4.5 {
        let n = (span / min_dt).ceil().max(1.0) as usize;
        let step = span / n as f64;
        let mut acc = 0.0f64;
        for i in 0..n {
            let a = ta + i as f64 * step;
            let b = if i + 1 == n { tb } else { ta + (i + 1) as f64 * step };
            let ls = eval_span(a, b);
            if !ls.is_finite() || ls <= 0.0 {
                return ls;
            }
            acc = acc.max(ls);
        }
        return acc;
    }
    // Quick check on stratified `min_dt` slices before full sweep: catches unbounded seam boxes in <= 4 evals.
    for frac in [0.0, 0.25, 0.5, 0.75] {
        let a = ta + span * frac;
        let b = (a + min_dt).min(tb);
        if b.partial_cmp(&a) != Some(std::cmp::Ordering::Greater) {
            continue;
        }
        let lp = eval_span(a, b);
        if !lp.is_finite() || lp <= 0.0 {
            return lp;
        }
    }
    // Probe the coarsest working slab width on the leftmost edge (<= 8 evals) so we jump directly
    // to a working resolution instead of wasting 255 failing internal binary-tree nodes.
    let mut w_dt = span * 0.5;
    let first_l;
    loop {
        let end = (ta + w_dt).min(tb);
        let lw = eval_span(ta, end);
        if lw.is_finite() && lw > 0.0 && lw <= 64.0 {
            first_l = lw;
            break;
        }
        if w_dt <= min_dt * 1.05 {
            if !lw.is_finite() || lw <= 0.0 {
                return lw;
            }
            first_l = lw;
            break;
        }
        w_dt = (w_dt * 0.5).max(min_dt);
    }
    let n = (span / w_dt).ceil().max(1.0) as usize;
    let step = span / n as f64;
    let mut acc = if (step - w_dt).abs() <= w_dt * 0.05 { first_l } else { 0.0 };
    let start_i = if acc > 0.0 { 1 } else { 0 };
    fn refine_slab(eval_span: &mut impl FnMut(f64, f64) -> f64, a: f64, b: f64, min_dt: f64) -> f64 {
        let l = eval_span(a, b);
        if (l.is_finite() && l > 0.0 && l <= 64.0) || b - a <= min_dt * 1.05 {
            return l;
        }
        let m = a.midpoint(b);
        if !(m > a && m < b) {
            return f64::INFINITY;
        }
        let la = refine_slab(eval_span, a, m, min_dt);
        if !la.is_finite() || la <= 0.0 {
            return la;
        }
        let lb = refine_slab(eval_span, m, b, min_dt);
        if !lb.is_finite() || lb <= 0.0 {
            return lb;
        }
        la.max(lb)
    }
    for i in start_i..n {
        let a = ta + i as f64 * step;
        let b = if i + 1 == n { tb } else { ta + (i + 1) as f64 * step };
        let ls = refine_slab(&mut eval_span, a, b, min_dt);
        if !ls.is_finite() || ls <= 0.0 {
            return ls;
        }
        acc = acc.max(ls);
    }
    acc
}

#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_cell(
    root: &Arc<Tape>,
    ctx0: &Ctx,
    cell: FrontierCell,
    ctx: &Ctx,
    whole: &Whole,
    scratch: &mut [I],
    local_sets: &mut LocalSets,
    min_dt: f64,
    timing: Option<&FinalizeTiming>,
) -> Leaf {
    let mut skip = None;
    finalize_cell_with(root, ctx0, cell, ctx, whole, scratch, local_sets, min_dt, timing, None, None, &mut skip)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_cell_with(
    root: &Arc<Tape>,
    ctx0: &Ctx,
    cell: FrontierCell,
    ctx: &Ctx,
    whole: &Whole,
    scratch: &mut [I],
    local_sets: &mut LocalSets,
    min_dt: f64,
    timing: Option<&FinalizeTiming>,
    plan: Option<&mut GradPlanState>,
    active_mask: Option<u32>,
    skip_repeat_slope: &mut Option<bool>,
) -> Leaf {
    let t = cell.tape.as_deref().unwrap_or(root);
    let bx = std::array::from_fn(|a| I::new(cell.lo[a], cell.hi[a]));
    let t0 = timing.map(|_| Instant::now());
    let mut slope = bounded_lipschitz_with(t, ctx0, ctx, bx, min_dt, plan);
    if let (Some(tm), Some(t0)) = (timing, t0) {
        tm.lip_ns.fetch_add(t0.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
    let mut lowered = None;
    // (On a repeat's seam the kernel has no slope: its copies', where they meet, repeat.rs.)
    if !(slope.is_finite() && slope > 0.0) {
        if let Some(tm) = timing {
            tm.lip_inf.fetch_add(1, Ordering::Relaxed);
        }
        let skip = *skip_repeat_slope.get_or_insert_with(|| {
            let has_floor_jump = t.jumps.iter().any(|&j| matches!(t.ssa[j as usize].op, ink::tape::Op::Un(ink::graph::UnOp::Floor)));
            let has_window_t = t.ssa.iter().any(|ins| matches!(ins.op, Op::Within(id) if (id & WINDOW_WITHIN_MASK) == WINDOW_WITHIN_TAG));
            // `repeat::slope` immediately returns INFINITY whenever the lowered program reads `t`
            // (op 4) or a grid (op 25). When `t.forms.is_empty()`, `Program::from_tape_in` does
            // not depend on cell bounds, so check once lazily per unique tape.
            !has_floor_jump || has_window_t || (!whole.has_own() && t.forms.is_empty() && Program::from_tape(t, ctx).code.iter().any(|n| n.op == 4 || n.op == 25))
        });
        if !skip {
            let t1 = timing.map(|_| Instant::now());
            let p = Program::from_tape_in(t, ctx, Some((cell.lo, cell.hi)));
            let s = crate::repeat::slope(&p, cell.lo, cell.hi);
            if let (Some(tm), Some(t1)) = (timing, t1) {
                tm.rep_ns.fetch_add(t1.elapsed().as_nanos() as u64, Ordering::Relaxed);
            }
            if s.is_finite() && s > 0.0 {
                slope = s;
            }
            lowered = Some(p);
        }
    }
    let t2 = timing.map(|_| Instant::now());
    let (hash, mask) = match active_mask {
        Some(active) if !whole.has_own() => (None, whole.prune_active_mask(active, cell.lo, cell.hi, scratch).0),
        _ => marks_fast(t, ctx, lowered, whole, cell.lo, cell.hi, scratch, local_sets),
    };
    if let (Some(tm), Some(t2)) = (timing, t2) {
        tm.mrk_ns.fetch_add(t2.elapsed().as_nanos() as u64, Ordering::Relaxed);
    }
    Leaf { lo: cell.lo, hi: cell.hi, hash, slope, mask }
}

/// Fused subdivision + hierarchical piece-mask pruning into leaf callback `on_leaf`: narrows
/// `active` at intermediate boxes so descendants skip eliminated pieces (and O(1) once 1 piece
/// remains).
#[allow(clippy::too_many_arguments)]
pub(super) fn subdivide_with_mask(
    root: &Arc<Tape>,
    cell: FrontierCell,
    ctx: &Ctx,
    s: f64,
    memo: &TapeMemo,
    stop: &(dyn Fn() -> bool + Sync),
    whole: &Whole,
    active: u32,
    scratch: &mut [I],
    checked_entry: bool,
    on_leaf: &mut impl FnMut(FrontierCell, u32, &mut [I]),
) {
    if stop() {
        return;
    }
    let cell = if checked_entry {
        cell
    } else {
        let cur = cell.tape.as_ref().unwrap_or(root);
        let will_leaf = is_leaf_box(&cell, s);
        let sub = if will_leaf && !whole.has_own() { narrowed_memo_leaf(cur, ctx, cell.lo, cell.hi, memo) } else { narrowed_memo(cur, ctx, cell.lo, cell.hi, memo) };
        let Some(sub) = sub else {
            return;
        };
        let next_tape = sub.or(cell.tape);
        FrontierCell { lo: cell.lo, hi: cell.hi, tape: next_tape, depth: cell.depth }
    };
    let mut active = active;
    let max_side = (cell.hi[0] - cell.lo[0]).max(cell.hi[1] - cell.lo[1]).max(cell.hi[2] - cell.lo[2]);
    // Prune active pieces at coarse intermediate levels (every 3 splits once within 16*s) so
    // ancestor pruning costs <1/8 of leaf work and collapses most sub-trees to 1-2 pieces.
    if active != 0 && active.count_ones() > 1 && max_side > s && max_side <= s * 16.0 && cell.depth % 3 == 0 {
        let (pruned, all_finite) = whole.prune_active_mask(active, cell.lo, cell.hi, scratch);
        if all_finite && pruned != 0 {
            active = pruned;
        }
    }
    match split_box(cell, s) {
        Ok((c0, c1)) => {
            subdivide_with_mask(root, c0, ctx, s, memo, stop, whole, active, scratch, false, on_leaf);
            subdivide_with_mask(root, c1, ctx, s, memo, stop, whole, active, scratch, false, on_leaf);
        }
        Err(leaf) => on_leaf(leaf, active, scratch),
    }
}

/// Cells with surviving `CornerReach` (which expand to gradient+shifted-eval programs with no
/// finite Lipschitz slope), jump ops (`floor`/`atan2` in polar repeats and involute gears whose
/// slope is unbounded across seams/teeth), or large unpruned tapes (> 256 ops) stay GPU-expensive
/// if left in coarse 5-10 mm boxes.
pub(super) fn is_heavy_cell(t: &Tape) -> bool {
    t.len() > 256 || !t.jumps.is_empty() || (!t.forms.is_empty() && t.ssa.iter().any(|ins| matches!(ins.op, ink::tape::Op::CornerReach(..))))
}

pub(super) fn formula_tape_axes(tape: &Tape) -> u8 {
    use ink::graph::Var;
    use ink::tape::Op;
    let mut mask = 0u8;
    for ins in &tape.ssa {
        match ins.op {
            Op::Var(Var::X) => mask |= 1,
            Op::Var(Var::Y) => mask |= 2,
            Op::Var(Var::Z) => mask |= 4,
            Op::CornerReach(fa, fb) => {
                mask |= formula_tape_axes(&tape.forms[fa as usize]) | formula_tape_axes(&tape.forms[fb as usize]);
            }
            _ => {}
        }
        if mask == 0b111 {
            break;
        }
    }
    mask
}

type TapeMemoEntry = (Weak<Tape>, Box<[(u32, u8)]>, Weak<Tape>);
type TapeMemoShard = std::sync::Mutex<HashMap<u64, Vec<TapeMemoEntry>, ink_core::hash::MixHash>>;

/// Sharded weak-reference deduplication table for simplified tapes across a body's frontier
/// cells and time windows: uses sparse `(idx, choice)` keys (10-20x smaller than dense `Vec<u8>`
/// on 1,700-step belt tapes) to avoid retaining hundreds of MiB of key arrays.
/// `Local` avoids allocating 64 mutex shards when a single worker owns one window-specialized tape.
pub(super) enum TapeMemo {
    // A surviving child must never match another parent allocated at the same address.
    // Weak pins the parent's allocation without retaining its SSA buffers.
    Shared(Box<[TapeMemoShard; 64]>),
    Local(std::sync::Mutex<HashMap<u64, Vec<TapeMemoEntry>, ink_core::hash::MixHash>>),
}

impl TapeMemo {
    pub(super) fn new() -> Self {
        Self::Shared(Box::new(std::array::from_fn(|_| std::sync::Mutex::new(HashMap::default()))))
    }

    pub(super) fn new_local() -> Self {
        Self::Local(std::sync::Mutex::new(HashMap::default()))
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Shared(shards) => {
                for s in shards.iter_mut() {
                    *s.get_mut().unwrap() = HashMap::default();
                }
            }
            Self::Local(m) => {
                *m.get_mut().unwrap() = HashMap::default();
            }
        }
    }

    fn simplify(&self, parent: &Arc<Tape>, ch: &[u8]) -> Arc<Tape> {
        const MAX_PER_SHARD: usize = 2048;
        const MAX_LOCAL: usize = 16384;
        use std::hash::{Hash, Hasher};
        thread_local! {
            static SPARSE: std::cell::RefCell<Vec<(u32, u8)>> = const { std::cell::RefCell::new(Vec::new()) };
        }
        let ptr = Arc::as_ptr(parent) as usize;
        SPARSE.with(|cell| {
            let (mut spare, mut lent) = (Vec::new(), cell.try_borrow_mut());
            let sparse = lent.as_deref_mut().unwrap_or(&mut spare);
            sparse.clear();
            let mut h = ink_core::hash::Fx::<true>::default();
            ptr.hash(&mut h);
            for (idx, &c) in ch.iter().enumerate() {
                if c != BOTH {
                    let pair = (idx as u32, c);
                    pair.hash(&mut h);
                    sparse.push(pair);
                }
            }
            let hash = h.finish();
            let (shard, cap) = match self {
                Self::Shared(shards) => (&shards[(hash as usize) & 63], MAX_PER_SHARD),
                Self::Local(m) => (m, MAX_LOCAL),
            };
            {
                let guard = shard.lock().unwrap();
                if let Some(bucket) = guard.get(&hash) {
                    for (p, key, w) in bucket {
                        if p.as_ptr() == Arc::as_ptr(parent)
                            && key.as_ref() == sparse.as_slice()
                            && let Some(hit) = w.upgrade()
                        {
                            return hit;
                        }
                    }
                }
            }
            let made = Arc::new(parent.simplify(ch));
            let mut guard = shard.lock().unwrap();
            if guard.len() >= cap && !guard.contains_key(&hash) {
                guard.retain(|_, v| {
                    v.retain(|(p, _, w)| p.strong_count() > 0 && w.strong_count() > 0);
                    !v.is_empty()
                });
                if guard.len() >= cap {
                    return made;
                }
            }
            let bucket = guard.entry(hash).or_default();
            bucket.retain(|(p, _, w)| p.strong_count() > 0 && w.strong_count() > 0);
            for (p, key, w) in bucket.iter() {
                if p.as_ptr() == Arc::as_ptr(parent)
                    && key.as_ref() == sparse.as_slice()
                    && let Some(hit) = w.upgrade()
                {
                    return hit;
                }
            }
            bucket.push((Arc::downgrade(parent), sparse.as_slice().into(), Arc::downgrade(&made)));
            made
        })
    }
}

#[test]
fn memo_pins_parent_identity_only_until_eviction() {
    let mut graph = ink::graph::Graph::new();
    let x = graph.var(ink::graph::Var::X);
    let parent = Arc::new(Tape::new(&graph, x));
    let mut memo = TapeMemo::new();
    let child = memo.simplify(&parent, &[BOTH]);
    assert!(Arc::ptr_eq(&child, &memo.simplify(&parent, &[BOTH])));
    assert_eq!(Arc::strong_count(&parent), 1);
    assert_eq!(Arc::weak_count(&parent), 1, "the child cache key must reserve the parent address");
    memo.clear();
    assert_eq!(Arc::weak_count(&parent), 0);
}

fn is_leaf_box(cell: &FrontierCell, s: f64) -> bool {
    let axis = (0..3).max_by(|&a, &b| (cell.hi[a] - cell.lo[a]).total_cmp(&(cell.hi[b] - cell.lo[b])).then(b.cmp(&a))).unwrap();
    let mid = ((cell.lo[axis] as f32) * 0.5 + (cell.hi[axis] as f32) * 0.5) as f64;
    cell.hi[axis] - cell.lo[axis] <= s || cell.depth >= 64 || !(mid > cell.lo[axis] && mid < cell.hi[axis])
}

fn split_box(cell: FrontierCell, s: f64) -> Result<(FrontierCell, FrontierCell), FrontierCell> {
    let axis = (0..3).max_by(|&a, &b| (cell.hi[a] - cell.lo[a]).total_cmp(&(cell.hi[b] - cell.lo[b])).then(b.cmp(&a))).unwrap();
    let mid = ((cell.lo[axis] as f32) * 0.5 + (cell.hi[axis] as f32) * 0.5) as f64;
    if cell.hi[axis] - cell.lo[axis] <= s || cell.depth >= 64 || !(mid > cell.lo[axis] && mid < cell.hi[axis]) {
        return Err(cell);
    }
    let mut a0 = cell.hi;
    a0[axis] = mid;
    let mut a1 = cell.lo;
    a1[axis] = mid;
    let d = cell.depth + 1;
    let c0 = FrontierCell { lo: cell.lo, hi: a0, tape: cell.tape.clone(), depth: d };
    let c1 = FrontierCell { lo: a1, hi: cell.hi, tape: cell.tape, depth: d };
    Ok((c0, c1))
}

pub(super) fn subdivide_cell_par(root: &Arc<Tape>, cell: FrontierCell, ctx: &Ctx, s: f64, par_depth: u8, memo: &TapeMemo, stop: &(dyn Fn() -> bool + Sync)) -> Vec<FrontierCell> {
    if stop() {
        return Vec::new();
    }
    if par_depth == 0 {
        let mut out = Vec::new();
        subdivide_cell(root, cell, ctx, s, memo, stop, &mut out);
        return out;
    }
    let cur = cell.tape.as_ref().unwrap_or(root);
    let Some(sub) = narrowed_memo(cur, ctx, cell.lo, cell.hi, memo) else {
        return Vec::new();
    };
    let next_tape = sub.or(cell.tape);
    let cell = FrontierCell { lo: cell.lo, hi: cell.hi, tape: next_tape, depth: cell.depth };
    let (c0, c1) = match split_box(cell, s) {
        Ok(pair) => pair,
        Err(leaf) => return vec![leaf],
    };
    let (mut left, right) = rayon::join(|| subdivide_cell_par(root, c0, ctx, s, par_depth - 1, memo, stop), || subdivide_cell_par(root, c1, ctx, s, par_depth - 1, memo, stop));
    left.extend(right);
    left
}

pub(super) fn subdivide_cell(root: &Arc<Tape>, cell: FrontierCell, ctx: &Ctx, s: f64, memo: &TapeMemo, stop: &(dyn Fn() -> bool + Sync), out: &mut Vec<FrontierCell>) {
    if stop() {
        return;
    }
    let cur = cell.tape.as_ref().unwrap_or(root);
    let Some(sub) = narrowed_memo(cur, ctx, cell.lo, cell.hi, memo) else {
        return;
    };
    let next_tape = sub.or(cell.tape);
    split_checked(root, FrontierCell { lo: cell.lo, hi: cell.hi, tape: next_tape, depth: cell.depth }, ctx, s, memo, stop, out);
}

pub(super) fn split_checked(root: &Arc<Tape>, cell: FrontierCell, ctx: &Ctx, s: f64, memo: &TapeMemo, stop: &(dyn Fn() -> bool + Sync), out: &mut Vec<FrontierCell>) {
    if stop() {
        return;
    }
    match split_box(cell, s) {
        Ok((c0, c1)) => {
            subdivide_cell(root, c0, ctx, s, memo, stop, out);
            subdivide_cell(root, c1, ctx, s, memo, stop, out);
        }
        Err(leaf) => out.push(leaf),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn cells_frontier(t: &Arc<Tape>, ctx: &Ctx, lo: V, hi: V, s: f64, far: Option<&[usize]>, depth: usize, memo: &TapeMemo, out: &mut Vec<FrontierCell>) {
    let Some(sub) = narrowed_memo(t, ctx, lo, hi, memo) else {
        return;
    };
    let next = sub.unwrap_or_else(|| t.clone());
    let (axis, leaf) = match far {
        Some(plan) => plan.get(depth).map_or((0, true), |&a| (a, false)),
        None => {
            let a = (0..3).max_by(|&a, &b| (hi[a] - lo[a]).total_cmp(&(hi[b] - lo[b])).then(b.cmp(&a))).unwrap();
            (a, hi[a] - lo[a] <= s || depth >= 64)
        }
    };
    let mid = ((lo[axis] as f32) * 0.5 + (hi[axis] as f32) * 0.5) as f64;
    if leaf || !(mid > lo[axis] && mid < hi[axis]) {
        out.push(FrontierCell { lo, hi, tape: Some(next), depth: depth.min(255) as u8 });
        return;
    }
    let mut a0 = hi;
    a0[axis] = mid;
    let mut a1 = lo;
    a1[axis] = mid;
    cells_frontier(&next, ctx, lo, a0, s, far, depth + 1, memo, out);
    cells_frontier(&next, ctx, a1, hi, s, far, depth + 1, memo, out);
}

/// Worth simplifying `t` under `live` (`kept` live steps) for frontier subdivision:
/// crossing the heavy-cell size threshold, dropping a `CornerReach` or jump op, or shrinking
/// a non-trivial tape by at least 20%.
fn worth_narrowing(t: &Tape, kept: usize, live: &[bool]) -> bool {
    let old = t.len();
    if old > 256 && kept <= 256 {
        return true;
    }
    if !t.forms.is_empty() && t.ssa.iter().zip(live).any(|(x, &l)| !l && matches!(x.op, ink::tape::Op::CornerReach(..))) {
        return true;
    }
    if !t.jumps.is_empty() && t.jumps.iter().any(|&j| !live[j as usize]) {
        return true;
    }
    kept * 10 < old * 8
}

/// Leaf-depth variant of `narrowed_memo` when `!whole.has_own()`: avoids building a one-shot
/// simplified `Tape` unless simplifying actually drops a jump or halves a large (>256 op) tape.
fn narrowed_memo_leaf(t: &Arc<Tape>, ctx: &Ctx, lo: V, hi: V, memo: &TapeMemo) -> Option<Option<Arc<Tape>>> {
    let bx = std::array::from_fn(|a| I::new(lo[a], hi[a]));
    if t.jumps.is_empty() && t.len() <= 256 {
        let r = eval_interval(t, ctx, bx, None);
        return (!(r.lo > 0. || r.hi < 0.)).then_some(None);
    }
    thread_local! {
        static SCRATCH: std::cell::RefCell<(Vec<u8>, Vec<bool>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
    }
    SCRATCH.with(|s| {
        let mut s = s.borrow_mut();
        let (ch, live) = &mut *s;
        ch.clear();
        ch.resize(t.len(), BOTH);
        let r = eval_interval(t, ctx, bx, Some(&mut ch[..]));
        if r.lo > 0. || r.hi < 0. {
            return None;
        }
        if !ch.iter().any(|&x| x != BOTH) {
            return Some(None);
        }
        let kept = t.live_into(ch, live);
        let drops_jump = !t.jumps.is_empty() && t.jumps.iter().any(|&j| !live[j as usize]);
        let shrinks_big = t.len() > 256 && kept * 2 < t.len();
        if !drops_jump && !shrinks_big {
            return Some(None);
        }
        for (c, &is_live) in ch.iter_mut().zip(live.iter()) {
            if !is_live {
                *c = BOTH;
            }
        }
        Some(Some(memo.simplify(t, ch)))
    })
}

/// Evaluate `t` over `[lo, hi]`, returning `None` if it does not straddle 0, `Some(None)` if it
/// keeps `t`, or `Some(Some(simplified))` deduplicated through `memo` (keyed on canonical live choices).
fn narrowed_memo(t: &Arc<Tape>, ctx: &Ctx, lo: V, hi: V, memo: &TapeMemo) -> Option<Option<Arc<Tape>>> {
    thread_local! {
        static SCRATCH: std::cell::RefCell<(Vec<u8>, Vec<bool>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
    }
    SCRATCH.with(|s| {
        let mut s = s.borrow_mut();
        let (ch, live) = &mut *s;
        ch.clear();
        ch.resize(t.len(), BOTH);
        let r = eval_interval(t, ctx, std::array::from_fn(|a| I::new(lo[a], hi[a])), Some(&mut ch[..]));
        if r.lo > 0. || r.hi < 0. {
            return None;
        }
        if !ch.iter().any(|&x| x != BOTH) {
            return Some(None);
        }
        let kept = t.live_into(ch, live);
        if !worth_narrowing(t, kept, live) {
            return Some(None);
        }
        // Canonicalize dead choices so siblings differing only in unreachable branches share one tape.
        for (c, &is_live) in ch.iter_mut().zip(live.iter()) {
            if !is_live {
                *c = BOTH;
            }
        }
        Some(Some(memo.simplify(t, ch)))
    })
}

fn narrowed(t: &Tape, ctx: &Ctx, lo: V, hi: V) -> Option<Option<Tape>> {
    thread_local! {
        static CH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    CH.with(|c| {
        let mut ch = c.borrow_mut();
        ch.clear();
        ch.resize(t.len(), BOTH);
        let r = eval_interval(t, ctx, std::array::from_fn(|a| I::new(lo[a], hi[a])), Some(&mut ch[..]));
        if r.lo > 0. || r.hi < 0. {
            return None;
        }
        Some(ch.iter().any(|&x| x != BOTH).then(|| t.simplify(&ch)))
    })
}

/// Per-worker cache of piece-mask bitsets -> global `Whole::sets` IDs plus a reusable bitset buffer.
/// Eliminates both per-leaf `Vec<u32>` allocations and per-leaf `Whole::sets` mutex contention.
#[derive(Default)]
pub(super) struct LocalSets {
    buf: Vec<u32>,
    seen: HashMap<Box<[u32]>, u32, ink_core::hash::MixHash>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn marks_fast(t: &Tape, ctx: &Ctx, lowered: Option<Program>, whole: &Whole, lo: V, hi: V, scratch: &mut [I], local_sets: &mut LocalSets) -> (Option<u64>, u32) {
    marks(t, ctx, lowered, whole, lo, hi, scratch, local_sets, |h, p| {
        if let Some(own) = &whole.own {
            own.lock().unwrap().entry(h).or_insert((p, 0)).1 += 1;
        }
    })
}

/// A cell's own program (`record`ed under its hash, where `whole` keeps them and it is at most half
/// the whole's size) and its piece mask (else `whole.sets`' id for it).
#[allow(clippy::too_many_arguments)]
fn marks(
    t: &Tape,
    ctx: &Ctx,
    lowered: Option<Program>,
    whole: &Whole,
    lo: V,
    hi: V,
    scratch: &mut [I],
    local_sets: &mut LocalSets,
    record: impl FnOnce(u64, Program),
) -> (Option<u64>, u32) {
    let hash = whole.own.as_ref().and_then(|_| {
        let p = lowered.unwrap_or_else(|| Program::from_tape_in(t, ctx, Some((lo, hi))));
        // (A repeat as the box has it, repeat.rs: a wedge its copy turned, a seam the shape is far from gone.)
        let p = crate::repeat::collapse_program(&p, lo, hi, 1, true).unwrap_or(p);
        if p.code.len() > whole.p.code.len() / 2 {
            return None;
        }
        let h = p.hash(true) ^ (p.code.len() as u64).rotate_left(17);
        record(h, p);
        Some(h)
    });
    if hash.is_some() && whole.keep_all_own {
        return (hash, 0);
    }
    let mask = match &whole.sets {
        None => mask_fast_u32(&whole.p, &whole.grids, &whole.pieces, &whole.space_ops, lo, hi, scratch),
        Some(sets) => {
            mask_fast_into(&whole.p, &whole.grids, &whole.pieces, &whole.space_ops, lo, hi, scratch, &mut local_sets.buf);
            if let Some(&id) = local_sets.seen.get(local_sets.buf.as_slice()) {
                id
            } else {
                let mut sets = sets.lock().unwrap();
                let n = sets.len() as u32;
                let id = *sets.entry(local_sets.buf.clone()).or_insert(n);
                drop(sets);
                local_sets.seen.insert(local_sets.buf.as_slice().into(), id);
                id
            }
        }
    };
    (hash, mask)
}

/// Per-worker accumulator for `Whole::own` variant counts, flushed under one lock on drop so
/// parallel marking (`refused_formulas`) avoids acquiring `Whole::own`'s mutex on every cell.
struct LocalOwn<'a> {
    target: Option<&'a std::sync::Mutex<HashMap<u64, (Program, usize)>>>,
    seen: HashMap<u64, (Program, usize), ink_core::hash::MixHash>,
}

impl<'a> LocalOwn<'a> {
    fn new(whole: &'a Whole) -> Self {
        Self { target: whole.own.as_ref(), seen: HashMap::default() }
    }

    fn record(&mut self, h: u64, p: Program) {
        self.seen.entry(h).or_insert((p, 0)).1 += 1;
    }
}

impl Drop for LocalOwn<'_> {
    fn drop(&mut self) {
        if let Some(target) = self.target
            && !self.seen.is_empty()
        {
            let mut own = target.lock().unwrap();
            for (h, (p, count)) in self.seen.drain() {
                own.entry(h).and_modify(|e| e.1 += count).or_insert((p, count));
            }
        }
    }
}

pub(super) fn refused_formulas(store: &mut Dump, tape: &Tape, ctx: &Ctx, own: usize, stop: &(dyn Fn() -> bool + Sync)) -> Option<Refused> {
    let p = Program::from_tape(tape, ctx);
    let whole = Whole::new(p, tape.grids.clone(), own > 0, own);
    let refused: Vec<usize> = (0..store.cells.len()).filter(|&i| store.programs[store.cells[i].program as usize].closed != 3).collect();
    let tw = ctx.t_span.map_or(I::point(ctx.t), |(a, b)| I::new(a, b));
    let base_v = whole.base_ranges(tw);
    // (Those stored together lie together: the whole is narrowed once for a few of them, and what is
    // left of it for each.)
    let marked: Vec<Vec<_>> = refused
        .par_chunks(16)
        .map_init(
            || (base_v.clone(), LocalSets::default(), LocalOwn::new(&whole)),
            |(scratch, local_sets, local_own), few| {
                let ends = |i: usize| (store.cells[i].lo.map(f64::from), store.cells[i].hi.map(f64::from));
                let all = few.iter().map(|&i| ends(i)).reduce(|(lo, hi), (l, h)| (std::array::from_fn(|a| lo[a].min(l[a])), std::array::from_fn(|a| hi[a].max(h[a]))));
                let near = all.filter(|_| few.len() > 1).and_then(|(lo, hi)| narrowed(tape, ctx, lo, hi).flatten());
                let near = near.as_ref().unwrap_or(tape);
                few.iter()
                    .map(|&i| {
                        if stop() {
                            return None;
                        }
                        let (lo, hi) = ends(i);
                        let sub = narrowed(near, ctx, lo, hi).flatten();
                        Some(marks(sub.as_ref().unwrap_or(near), ctx, None, &whole, lo, hi, scratch, local_sets, |h, p| local_own.record(h, p)))
                    })
                    .collect()
            },
        )
        .collect::<Option<Vec<_>>>()?;
    let mut marked = marked.concat();
    if stop() {
        return None;
    }
    let (sets, renamed) = whole.sets();
    if !sets.is_empty() {
        for m in &mut marked {
            if !(m.0.is_some() && whole.keep_all_own) {
                m.1 = renamed[&m.1];
            }
        }
    }
    let kept = whole.kept(own);
    let named: HashMap<u64, u32> = kept.iter().enumerate().map(|(j, o)| (o.0, j as u32 + 1)).collect();
    let mut at: HashMap<(u32, u32), u32> = HashMap::new();
    for (&i, &(hash, mask)) in refused.iter().zip(&marked) {
        let j = hash.and_then(|h| named.get(&h).copied()).unwrap_or(0);
        let keep_mask = j == 0 || (!whole.keep_all_own && own == usize::MAX && j as usize > NATIVE_VARIANTS);
        let key = (j, if keep_mask { mask } else { u32::MAX });
        let program = *at.entry(key).or_insert_with(|| {
            store.programs.push(crate::scene::Program::zeroed());
            let k = store.programs.len() as u32 - 1;
            store.compiled.insert(k, key);
            k
        });
        store.cells[i].program = program;
    }
    Some(Refused { whole: whole.p, own: kept.into_iter().map(|o| o.1).collect(), sets })
}

fn pieces(p: &Program) -> (u8, Vec<usize>) {
    let root = p.code.len() - 1;
    let op = p.code[root].op;
    if op != 19 && op != 20 {
        return (0, vec![root]);
    }
    fn go(p: &Program, i: usize, op: u8, out: &mut Vec<usize>) {
        if p.code[i].op == op {
            go(p, p.code[i].a, op, out);
            go(p, p.code[i].b, op, out);
        } else {
            out.push(i);
        }
    }
    let mut out = vec![];
    go(p, root, op, &mut out);
    (op, out)
}

#[inline]
fn eval_space_ops(p: &Program, grids: &[Arc<GridData>], space_ops: &[usize], lo: V, hi: V, v: &mut [I]) {
    // Non-space indices in `v` are initialized from `whole.base_ranges(tw)` once per window
    // and never mutated here, so we avoid re-copying `base_v` on every leaf.
    for &i in space_ops {
        v[i] = node_interval(&p.code[i], grids, lo, hi, I::point(0.0), v);
    }
}

/// Step `x`'s range in the box `[lo, hi]` over the times `t`, from its arguments' in `v`.
#[inline]
fn node_interval(x: &program::Node, grids: &[Arc<GridData>], lo: V, hi: V, t: I, v: &[I]) -> I {
    match x.op {
        0 => I::point(x.v),
        1..=3 => I::new(lo[x.op as usize - 1], hi[x.op as usize - 1]),
        4 => t,
        5..=14 => interval::un(program::un(x.op), v[x.a]),
        15..=23 => interval::bin(program::bin(x.op), v[x.a], v[x.b]).0,
        24 => interval::select(v[x.a], v[x.b], v[x.c]).0,
        25 => {
            let (g, m) = program::grid_of(x.v);
            grids[g as usize].component_bound([v[x.a], v[x.b], v[x.c]], m)
        }
        _ => panic!("a step of unknown kind {}", x.op),
    }
}

#[allow(clippy::too_many_arguments)]
fn mask_fast_u32(p: &Program, grids: &[Arc<GridData>], (op, pieces): &(u8, Vec<usize>), space_ops: &[usize], lo: V, hi: V, v: &mut [I]) -> u32 {
    if *op == 0 {
        return 1;
    }
    eval_space_ops(p, grids, space_ops, lo, hi, v);
    let n = pieces.len();
    debug_assert!(n <= 32);
    if pieces.iter().any(|&i| v[i].lo.is_nan() || v[i].hi.is_nan()) {
        return if n == 32 { u32::MAX } else { (1u32 << n) - 1 };
    }
    let mut w = 0u32;
    if *op == 19 {
        let least = pieces.iter().map(|&i| v[i].hi).fold(f64::INFINITY, f64::min);
        for (k, &i) in pieces.iter().enumerate() {
            if v[i].lo <= least {
                w |= 1u32 << k;
            }
        }
    } else {
        let most = pieces.iter().map(|&i| v[i].lo).fold(f64::NEG_INFINITY, f64::max);
        for (k, &i) in pieces.iter().enumerate() {
            if v[i].hi >= most {
                w |= 1u32 << k;
            }
        }
    }
    w
}

#[allow(clippy::too_many_arguments)]
fn mask_fast_into(p: &Program, grids: &[Arc<GridData>], (op, pieces): &(u8, Vec<usize>), space_ops: &[usize], lo: V, hi: V, v: &mut [I], out: &mut Vec<u32>) {
    out.clear();
    if *op == 0 {
        out.push(1);
        return;
    }
    eval_space_ops(p, grids, space_ops, lo, hi, v);
    let n = pieces.len();
    let nwords = n.div_ceil(32);
    out.resize(nwords, 0);
    if pieces.iter().any(|&i| v[i].lo.is_nan() || v[i].hi.is_nan()) {
        for k in 0..n {
            out[k / 32] |= 1u32 << (k % 32);
        }
        return;
    }
    if *op == 19 {
        let least = pieces.iter().map(|&i| v[i].hi).fold(f64::INFINITY, f64::min);
        for (k, &i) in pieces.iter().enumerate() {
            if v[i].lo <= least {
                out[k / 32] |= 1u32 << (k % 32);
            }
        }
    } else {
        let most = pieces.iter().map(|&i| v[i].lo).fold(f64::NEG_INFINITY, f64::max);
        for (k, &i) in pieces.iter().enumerate() {
            if v[i].hi >= most {
                out[k / 32] |= 1u32 << (k % 32);
            }
        }
    }
}

#[test]
fn mask_paths_agree_across_reused_leaves() {
    let p = Program { code: vec![program::Node { op: 1, a: 0, b: 0, c: 0, v: 0.0 }; 32] };
    let mut buf = vec![u32::MAX; 3];
    for op in [19, 20] {
        for n in 1..=32 {
            let pieces = (op, (0..n).collect());
            let mut v: Vec<_> = (0..32).map(|i| I::point(i as f64)).collect();
            for x in [-1., 33., 0., f64::NAN, 17.] {
                let mut fresh: Vec<_> = (0..32).map(|i| I::point(i as f64)).collect();
                let bits = mask_fast_u32(&p, &[], &pieces, &[0], [x; 3], [x; 3], &mut v);
                mask_fast_into(&p, &[], &pieces, &[0], [x; 3], [x; 3], &mut fresh, &mut buf);
                assert_eq!(buf, [bits]);
            }
        }
    }
}

#[test]
fn hierarchical_prune_active_mask_matches_full_mask_bit_for_bit() {
    // Build a multi-piece Min (19) and Max (20) Program at both 11 pieces and the 32-piece boundary:
    // piece k computes `x - offset_k`, combined in a balanced tree so `pieces(&p)` recovers all n pieces.
    fn make_program(op: u8, n: usize) -> Program {
        let mut code = vec![program::Node { op: 1, a: 0, b: 0, c: 0, v: 0.0 }]; // 0: X
        let mut roots = Vec::with_capacity(n);
        for k in 0..n {
            let c_idx = code.len();
            code.push(program::Node { op: 0, a: 0, b: 0, c: 0, v: (k as f64) * 3.0 });
            let s_idx = code.len();
            // op 16 = Sub: x - 3*k
            code.push(program::Node { op: 16, a: 0, b: c_idx, c: 0, v: 0.0 });
            roots.push(s_idx);
        }
        let mut acc = roots[0];
        for &r in &roots[1..] {
            let join = code.len();
            code.push(program::Node { op, a: acc, b: r, c: 0, v: 0.0 });
            acc = join;
        }
        Program { code }
    }

    for op in [19u8, 20u8] {
        for n in [11usize, 32usize] {
            let whole = Whole::new(make_program(op, n), Vec::new(), false, 0);
            let all = whole.all_pieces_mask();
            assert_eq!(all, if n == 32 { u32::MAX } else { (1u32 << n) - 1 });
            let mut scratch_hier = whole.base_ranges(I::point(0.0));
            let mut scratch_full = whole.base_ranges(I::point(0.0));

            // Hierarchical coarse -> mid -> leaf refinement must yield the exact same mask as full eval.
            for &(c_lo, c_hi, m_lo, m_hi, l_lo, l_hi) in &[(-10.0, 100.0, 10.0, 30.0, 14.0, 16.0), (-5.0, 40.0, -5.0, 5.0, -2.0, 1.0), (50.0, 120.0, 80.0, 100.0, 91.0, 95.0)] {
                let (m1, fin1) = whole.prune_active_mask(all, [c_lo, 0.0, 0.0], [c_hi, 0.0, 0.0], &mut scratch_hier);
                assert!(fin1);
                let (m2, fin2) = whole.prune_active_mask(m1, [m_lo, 0.0, 0.0], [m_hi, 0.0, 0.0], &mut scratch_hier);
                assert!(fin2);
                let (leaf_hier, fin3) = whole.prune_active_mask(m2, [l_lo, 0.0, 0.0], [l_hi, 0.0, 0.0], &mut scratch_hier);
                assert!(fin3);
                let leaf_full = mask_fast_u32(&whole.p, &whole.grids, &whole.pieces, &whole.space_ops, [l_lo, 0.0, 0.0], [l_hi, 0.0, 0.0], &mut scratch_full);
                assert_eq!(leaf_hier, leaf_full, "op={op} n={n} leaf=[{l_lo}, {l_hi}]");
            }

            // NaN input must report all_finite = false and return the full mask safely.
            let (nan_mask, nan_fin) = whole.prune_active_mask(all, [f64::NAN, 0.0, 0.0], [f64::NAN, 0.0, 0.0], &mut scratch_hier);
            assert!(!nan_fin);
            assert_eq!(nan_mask, all);
        }
    }
}

#[test]
fn window_grad_plan_matches_eval_interval_grad_and_auto_disables() {
    // 1. Smooth timed shape with heavy t-only arithmetic + spatial ops: WindowGradPlan must match
    //    `eval_interval_grad` bit-for-bit on non-straddling boxes and bail (`None`) on straddling Floor.
    let src = r#"(import "std")
        (t-span 0 1s)
        (def u (/ t 1s))
        (def phase (+ (sin (* 6.2831853 u)) (cos (* 3.1415926 u)) (sin (* 12.56637 u)) (cos (* 9.42477 u))))
        (def offset (+ (* phase 2.0) (* phase phase 0.25) (sin phase) (cos phase) (sin (+ phase 1.0)) (cos (+ phase 2.0))))
        (body smooth (shape (- (sqrt (+ (* (- x offset) (- x offset)) (* y y) (* z z))) 5)))
        (body teeth (shape (- (abs (- (- x offset) (* 4 (floor (/ (- x offset) 4))))) 1)))"#;
    let doc = ink::load_str(src, "grad-plan.ink", std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let ctx0 = doc.ctx(&[], 0.0).unwrap();
    let ctx = with_span(&ctx0, 0.1, 0.15);

    let smooth_id = doc.body("smooth").unwrap().shape;
    let smooth_tape = Tape::new(&doc.g, smooth_id);
    let mut plan = WindowGradPlan::new(&smooth_tape, &ctx).expect("smooth timed tape with t-only prefix should build a plan");
    for bx in [
        [I::new(1.0, 2.0), I::new(-0.5, 0.5), I::new(-0.5, 0.5)],
        [I::new(-6.0, -4.0), I::new(1.0, 3.0), I::new(-2.0, 0.0)],
        [I::new(4.0, 6.0), I::new(-3.0, -1.0), I::new(0.5, 1.5)],
    ] {
        let fast = plan.eval_lipschitz(&smooth_tape, &ctx, bx).expect("smooth box must succeed");
        let exact = interval::lipschitz(&eval_interval_grad(&smooth_tape, &ctx, bx));
        assert_eq!(fast.to_bits(), exact.to_bits(), "bit-exact Lipschitz mismatch on {bx:?}: fast={fast} exact={exact}");
    }

    // 2. Tape with a spatial `floor` jump: straddling boxes return None, and GradPlanState
    //    auto-disables after 4 consecutive zero-hit fallbacks (Unseen -> SeenOnce -> Ready -> Disabled).
    let teeth_id = doc.body("teeth").unwrap().shape;
    let teeth_tape = Tape::new(&doc.g, teeth_id);
    let straddling = [I::new(-10.0, 10.0), I::new(0.0, 1.0), I::new(0.0, 1.0)];
    let mut state = GradPlanState::Unseen;
    // Call 1: Unseen -> SeenOnce
    assert!(state.try_eval(&teeth_tape, &ctx, straddling).is_none());
    assert!(matches!(state, GradPlanState::SeenOnce));
    // Call 2: SeenOnce -> Ready(hits=0, streak=1)
    assert!(state.try_eval(&teeth_tape, &ctx, straddling).is_none());
    assert!(matches!(state, GradPlanState::Ready(_, 0, 1)));
    // Calls 3, 4, 5: streak reaches 4 with 0 hits -> auto-Disabled
    for _ in 0..3 {
        assert!(state.try_eval(&teeth_tape, &ctx, straddling).is_none());
    }
    assert!(matches!(state, GradPlanState::Disabled), "plan must auto-disable after 4 zero-hit fallbacks");
}

#[test]
fn window_grad_plan_defers_singular_ranges_and_switches_to_kernel() {
    use ink::graph::{BinOp, Graph, Var};
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let x = g.var(Var::X);
    let one = g.constant(1.0);
    let ctx = with_span(&Ctx::new(0.0, vec![]), -1.0, 1.0);
    let reciprocal = g.bin(BinOp::Div, one, t);
    let offset = g.bin(BinOp::Add, x, reciprocal);
    assert!(WindowGradPlan::new(&Tape::new(&g, offset), &ctx).is_none());

    let crossing = [I::new(-1.0, 1.0); 3];
    let clear = [I::new(1.0, 2.0); 3];
    for root in [g.bin(BinOp::Div, t, x), g.select(x, t, one)] {
        let tape = Tape::new(&g, root);
        let mut plan = WindowGradPlan::new(&tape, &ctx).unwrap();
        assert!(plan.eval_lipschitz(&tape, &ctx, crossing).is_none());
        let expected = interval::lipschitz(&eval_interval_grad(&tape, &ctx, clear));
        assert_eq!(plan.eval_lipschitz(&tape, &ctx, clear), Some(expected));
    }
}

#[test]
fn window_grad_plan_handles_lipschitz_frame_and_dead_straddling_floor() {
    use ink::graph::{BinOp, Graph, UnOp, Var};
    // Build a timed tape with heavy t-only prefix, `Op::Lipschitz` + `Op::Frame`, and a far-away
    // branch containing a straddling `Op::Un(UnOp::Floor)` eliminated by `Min`: the dead `Floor`
    // must NOT force a bailout and `WindowGradPlan` must match `eval_interval_grad` bit-for-bit.
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let mut shift = g.un(UnOp::Sin, t);
    for k in 1..=20 {
        let c = g.constant(k as f64 * 0.25);
        let p = g.bin(BinOp::Mul, t, c);
        let s = g.un(UnOp::Sin, p);
        let q = g.un(UnOp::Cos, p);
        let sum = g.bin(BinOp::Add, s, q);
        shift = g.bin(BinOp::Add, shift, sum);
    }
    let scale = g.constant(0.05);
    let shift = g.bin(BinOp::Mul, shift, scale);
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let dx = g.bin(BinOp::Sub, x, shift);
    let raw_near = g.bin(BinOp::Add, dx, y);
    let k1 = g.constant(1.0);
    let near = g.lipschitz(raw_near, k1);

    let two = g.constant(2.0);
    let half = g.bin(BinOp::Div, x, two);
    let fl = g.un(UnOp::Floor, half);
    let k100 = g.constant(100.0);
    let far_teeth = g.bin(BinOp::Add, fl, k100);
    let root = g.bin(BinOp::Min, near, far_teeth);

    let tape = Tape::new(&g, root);
    let ctx = with_span(&Ctx::new(0.0, vec![]), 0.1, 0.15);
    assert!(tape.ssa.iter().any(|i| matches!(i.op, Op::Lipschitz)), "expected Op::Lipschitz in tape");
    assert!(tape.ssa.iter().any(|i| matches!(i.op, Op::Frame)), "expected Op::Frame in tape");
    let mut plan = WindowGradPlan::new(&tape, &ctx).expect("lipschitz+frame timed tape should build a plan");
    // Box where `x` spans multiple 2 mm floor periods so the dead `far_teeth` floor straddles,
    // yet `Min` eliminates `far_teeth`.
    let bx = [I::new(-5.0, 5.0), I::new(-2.0, 2.0), I::new(-2.0, 2.0)];
    let fast = plan.eval_lipschitz(&tape, &ctx, bx).expect("dead straddling floor must not bail");
    let exact = interval::lipschitz(&eval_interval_grad(&tape, &ctx, bx));
    assert_eq!(fast.to_bits(), exact.to_bits(), "bit-exact mismatch: fast={fast} exact={exact}");
}

#[test]
fn window_keeps_real_arithmetic_after_selecting_a_constant() {
    use ink::graph::{BinOp, Graph, Var};
    let mut g = Graph::new();
    let t = g.var(Var::T);
    let x = g.var(Var::X);
    let y = g.var(Var::Y);
    let one = g.constant(1.0);
    let big = g.constant(1e16);
    let offset = g.select(t, one, y);
    let sum = g.bin(BinOp::Add, big, offset);
    let shift = g.bin(BinOp::Sub, sum, big);
    let field = g.bin(BinOp::Sub, x, shift);
    let orig = Tape::new(&g, field);
    let ctx = with_span(&Ctx::new(0.0, vec![]), -2.0, -1.0);
    let spec = window_specialize_tape(&orig, &ctx).unwrap();
    // Throughout this window the exact field is x - 1. Folding the sum as
    // fixed floating-point arithmetic loses the unit and culls this cell.
    let bx = [I::new(0.9, 1.1), I::point(0.0), I::point(0.0)];
    let expected = eval_interval(&orig, &ctx, bx, None);
    assert!(expected.contains(0.0));
    let actual = eval_interval(&spec, &ctx, bx, None);
    assert_eq!((actual.lo, actual.hi), (expected.lo, expected.hi));
}

#[test]
fn window_specialize_tape_matches_eval_and_grad_bit_for_bit() {
    let src = r#"(import "std")
        (t-span 0 1s)
        (def u (/ t 1s))
        (def phase (+ (sin (* 6.2831853 u)) (cos (* 3.1415926 u)) (sin (* 12.56637 u)) (cos (* 9.42477 u))))
        (def offset (+ (* phase 2.0) (* phase phase 0.25) (sin phase) (cos phase) (sin (+ phase 1.0)) (cos (+ phase 2.0))))
        (def pick (select (- u 0.5) (- (sqrt (+ (* (- x offset) (- x offset)) (* y y) (* z z))) 5) (- (abs (- (- x offset) (* 4 (floor (/ (- x offset) 4))))) 1)))
        (body mixed (shape pick))"#;
    let doc = ink::load_str(src, "win-spec.ink", std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
    let ctx0 = doc.ctx(&[], 0.0).unwrap();
    let id = doc.body("mixed").unwrap().shape;
    let orig = Arc::new(Tape::new(&doc.g, id));

    for &(ta, tb) in &[(0.10, 0.12), (0.60, 0.62)] {
        let ctx = with_span(&ctx0, ta, tb);
        let spec = window_specialize_tape(&orig, &ctx).expect("timed tape with heavy t-only prefix should specialize");
        assert!(spec.len() < orig.len(), "specialized tape must shrink: {} vs {}", spec.len(), orig.len());
        assert!(spec.ssa.iter().any(|ins| matches!(ins.op, Op::Within(id) if (id & WINDOW_WITHIN_MASK) == WINDOW_WITHIN_TAG)));
        for bx in [
            [I::new(1.0, 2.0), I::new(-0.5, 0.5), I::new(-0.5, 0.5)],
            [I::new(-6.0, -4.0), I::new(1.0, 3.0), I::new(-2.0, 0.0)],
            [I::new(-1.0, 5.0), I::new(-1.0, 1.0), I::new(-1.0, 1.0)],
        ] {
            let r_orig = eval_interval(&orig, &ctx, bx, None);
            let r_spec = eval_interval(&spec, &ctx, bx, None);
            assert_eq!((r_spec.lo.to_bits(), r_spec.hi.to_bits()), (r_orig.lo.to_bits(), r_orig.hi.to_bits()));
            let l_orig = interval::lipschitz(&eval_interval_grad(&orig, &ctx, bx));
            let l_spec = interval::lipschitz(&eval_interval_grad(&spec, &ctx, bx));
            assert_eq!(l_spec.to_bits(), l_orig.to_bits(), "lipschitz mismatch on window [{ta},{tb}] box {bx:?}");
        }
    }
}
