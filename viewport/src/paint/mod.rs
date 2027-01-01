//! A part's paint, split by where it is read. `(paint cs i)` (std.ink) is the
//! value of the piece nearest the point: a `select` over every piece's whole
//! field, and a label is a vector field of hundreds of half-planes, so a
//! painted part's every pixel ran its whole geometry again (the Kraken's
//! housing 7,482 instructions, the AM-3000A's 15,368: wider than the
//! interpreter's registers). Over a cell of the body's box, interval
//! arithmetic decides most selects, mins and maxes (the logo is far, this
//! piece is nearer than that one): `Cells` is a kd-tree of the box whose
//! leaves are the paint with those decided, a few steps or none away from
//! the pieces' seams and the label. A decision is taken only where its
//! operands are apart by more than f32 rounding can move them
//! (`prune`), so a leaf gives what the whole paint gives at every point of
//! its cell: the same steps, less those never taken there. The surface is
//! cut finest (`split`), within a budget of the whole paint's steps; the
//! shade pass finds a pixel's leaf (interp.wgsl `f_paint_at`) and runs it.
//!
//! A paint that reads t is not split (its moments are the whole paint's).
//! The compiled shader text keeps the whole paint (shapes.rs).
use crate::compiled::{Changing, Step};
use crate::ink_open::BodyCache;
use crate::ink_open::cache::{Key, Keyed};
use ink_core::interval::I;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

#[cfg(target_arch = "x86_64")]
mod fma;
mod prune;
#[cfg(test)]
mod tests;

#[cfg(test)]
use prune::prune;
use prune::{AxisCut, Pruned, axis_cuts, min_cut_steps, prune_shared, prune_steps};

fn empty_steps() -> Arc<Vec<Step>> {
    static EMPTY: std::sync::OnceLock<Arc<Vec<Step>>> = std::sync::OnceLock::new();
    Arc::clone(EMPTY.get_or_init(|| Arc::new(Vec::new())))
}

#[derive(Clone, Debug)]
pub struct Paint {
    pub f: Changing,
    pub roots: [i32; 6],
    pub cells: Option<Arc<Cells>>,
}

/// Node 0 is the root; a split's children are `left` and `left + 1`, below
/// `at` on `axis` and at or above it. A point outside the box is in the cell
/// at its edge (a hit is on its body, in the box, the box padded by `PAD`).
#[derive(Debug)]
pub struct Cells {
    pub nodes: Vec<Node>,
    pub leaves: Vec<(Changing, [i32; 6])>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Node {
    Split { axis: u8, at: f32, left: u32 },
    Leaf(u32),
}

/// Split no further a cell whose paint is this many steps (an interpreter
/// instruction or a shader line each) or fewer.
const LEAF_STEPS: usize = 24;
/// Halvings of the box at most (of a cell whose paint needs the wide file, `WIDE_DEPTH`).
const DEPTH: u32 = 20;
const WIDE_DEPTH: u32 = 32;
/// The leaves' steps together at most this many times the whole paint's,
/// and `BASE` more: the cells dearest for the surface they may hold are
/// split first (most steps times area), until then.
const BUDGET: usize = 8;
const BASE: usize = 8192;
/// Past the budget, to `PAST` times it, no cell of the surface more steps than this.
const MOST: usize = 512;
const PAST: usize = 8;
/// Stop after this many consecutive cuts without a substantial reduction along this path.
/// As in plan_cut, shedding a twentieth of the steps counts as progress. A tiny change
/// every few levels must not buy another full tree of speculative cuts.
const STALL: u8 = 10;
/// The box grown by this share of its diagonal (and as many mm).
const PAD: f64 = 1e-3;
/// A cell is split only where the shape may be within this share of the
/// box's diagonal of 0 (the fitted surface the picture's points are on is
/// near the shape's).
const NEAR: f64 = 4e-3;

/// How finely paints are cut. Each gives the same colours, for more or less of the shade pass's time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Detail {
    Full,
    /// For a page to download: no more than about the paint again.
    Shared,
    /// For a model drawn only until more of it is ready.
    /// Those cut in full are taken where they are kept; these are not kept.
    First,
}

/// A part's paint, its body's box and its body's shape (its last step),
/// whose surface is where the paint is read.
pub type Source = (Changing, [i32; 6], [f32; 3], [f32; 3], Vec<Step>);

/// Paints, those alike made once: a paint's cells shared by every part with its steps and box.
pub fn paints(each: Vec<Option<Source>>) -> Vec<Option<Paint>> {
    paints_kept(each, None, Detail::Full, |_| false).0
}

/// `paints`, a paint's cells taken from `cache` where an open before (of generation `g`'s cache)
/// made them; with each paint's key (`key`), where there is a cache.
pub(crate) fn paints_kept(each: Vec<Option<Source>>, cache: Option<(&BodyCache, u64)>, to: Detail, clear: impl Fn(usize) -> bool) -> (Vec<Option<Paint>>, Vec<Option<Key>>) {
    // Alike: identical paint steps, roots, bounds, shape steps, and grid identity.
    // Hash with Fx and verify exact equality so distinct shapes inside the same
    // bounding box never share a surface-pruned kd-tree.
    let same_source = |a: &Source, b: &Source| {
        a.1 == b.1
            && a.2.map(f32::to_bits) == b.2.map(f32::to_bits)
            && a.3.map(f32::to_bits) == b.3.map(f32::to_bits)
            && Arc::ptr_eq(&a.0.grids, &b.0.grids)
            && same_steps(&a.0.code, &b.0.code)
            && same_steps(&a.4, &b.4)
    };
    let hash_source = |p: &Source| -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = ink_core::hash::Fx::<true>::default();
        p.1.hash(&mut h);
        p.2.map(f32::to_bits).hash(&mut h);
        p.3.map(f32::to_bits).hash(&mut h);
        (Arc::as_ptr(&p.0.grids) as usize).hash(&mut h);
        hash_steps(&mut h, &p.0.code);
        hash_steps(&mut h, &p.4);
        h.finish()
    };
    let mut first: HashMap<u64, Vec<usize>, ink_core::hash::MixHash> = HashMap::default();
    let mut of = vec![usize::MAX; each.len()];
    let mut layered = vec![false; each.len()];
    for (i, p) in each.iter().enumerate() {
        if let Some(src) = p {
            let h = hash_source(src);
            let bucket = first.entry(h).or_default();
            if let Some(&j) = bucket.iter().find(|&&j| same_source(each[j].as_ref().unwrap(), src)) {
                of[i] = j;
            } else {
                bucket.push(i);
                of[i] = i;
            }
            // A clear and a solid part can share this paint in either order.
            if to == Detail::First && clear(i) {
                layered[of[i]] = true;
            }
        }
    }
    let mut unique: Vec<usize> = (0..each.len()).filter(|&i| of[i] == i).collect();
    // Schedule the largest painted formulas first so straggler bodies start immediately on t=0.
    unique.sort_unstable_by(|&a, &b| each[b].as_ref().unwrap().0.code.len().cmp(&each[a].as_ref().unwrap().0.code.len()));
    let built: Vec<(usize, Option<Arc<Cells>>, Option<Key>)> = unique
        .into_par_iter()
        .map(|i| {
            let p @ (f, roots, lo, hi, shape) = each[i].as_ref().unwrap();
            let key = cache.and_then(|_| key(p, to));
            if let (Some((c, g)), Some(k)) = (cache, &key)
                && let Some(hit) = c.paint(k, g)
            {
                return (i, (*hit).clone(), key);
            }
            // (What is drawn is not the full cut's model: it is replaced, not kept as the same.)
            let (cache, key) = if to == Detail::First { (None, None) } else { (cache, key) };
            let cells = split(f, roots, *lo, *hi, shape, to, layered[i]).0.map(Arc::new);
            if let (Some((c, g)), Some(k)) = (cache, key) {
                c.keep_paint(k, g, Arc::new(cells.clone()));
            }
            (i, cells, key)
        })
        .collect();
    let mut made: Vec<Option<Arc<Cells>>> = vec![None; each.len()];
    let mut keys: Vec<Option<Key>> = vec![None; each.len()];
    for (i, cells, key) in built {
        made[i] = cells;
        keys[i] = key;
    }
    let keys = (0..each.len()).map(|i| keys.get(of[i]).copied().flatten()).collect();
    (each.into_iter().enumerate().map(|(i, p)| p.map(|(f, roots, _, _, _)| Paint { f, roots, cells: made[of[i]].clone() })).collect(), keys)
}

/// What a paint's cells are made from: its steps, roots, box and shape. None for a paint or shape
/// that reads a grid (its cells hold the grids of the open that made them).
fn key((f, roots, lo, hi, shape): &Source, to: Detail) -> Option<Key> {
    let reads_grid = |c: &[Step]| c.iter().any(|s| s.op == crate::compiled::GRID);
    if reads_grid(&f.code) || reads_grid(shape) {
        return None;
    }
    let mut h = Keyed::new(if to == Detail::Shared { "paint-share-v1" } else { "paint-v3" });
    h.code(&f.code).code(shape).f64s(&lo.map(f64::from)).f64s(&hi.map(f64::from));
    for &r in roots {
        h.u64(r as u64);
    }
    Some(h.done())
}

struct Cell {
    code: Arc<Vec<Step>>,
    roots: [i32; 6],
    shape: Arc<Vec<Step>>,
    lo: [f32; 3],
    hi: [f32; 3],
    depth: u32,
    stall: u8,
    near: bool,
    polar: bool,
    shape_polar: bool,
    prunable: bool,
    wide: Option<bool>,
    cut: Option<(usize, f32, usize)>,
    /// Its paint's key and steps (`Live`).
    paint: (u64, usize),
}

/// The paint over the box, split where its cells are dearest for the
/// surface they may hold. (Where the shape keeps from 0 by more than
/// `NEAR` of the box's diagonal no picture's point is, unless the
/// shape's fit is that far off: there a cell is not split, its paint its
/// parent's, which holds there too.)
fn split(f: &Changing, roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3], shape: &[Step], to: Detail, layered: bool) -> (Option<Cells>, usize) {
    let whole = f.paint_steps();
    if f.kinds.contains(&1) || whole <= LEAF_STEPS || shape.is_empty() {
        return (None, 0);
    }
    let size = (0..3).map(|k| (hi[k] - lo[k]) as f64).map(|d| d * d).sum::<f64>().sqrt();
    let pad = PAD * size + PAD;
    if !pad.is_finite() {
        return (None, 0);
    }
    let near = NEAR * size + PAD;
    let lo = lo.map(|v| (v as f64 - pad) as f32);
    let hi = hi.map(|v| (v as f64 + pad) as f32);
    let one = [shape.len() as i32 - 1, -1, -1, -1, -1, -1];
    let root_polar = has_polar(&f.code);
    let root_shape_polar = has_polar(shape);
    let root_code = Arc::new(f.code.clone());
    let root_shape = Arc::new(shape.to_vec());
    let pruned_paint = prune_shared(&root_code, roots, lo, hi, root_polar, true);
    let pruned_shape = prune_shared(&root_shape, &one, lo, hi, root_shape_polar, false);
    let polar = root_polar && has_polar(&pruned_paint.code);
    let shape_polar = root_shape_polar && has_polar(&pruned_shape.code);
    let mut live = Live::default();
    let paint = Live::of(&pruned_paint.code, &pruned_paint.roots);
    live.add(paint, 1);
    let mut cells = vec![Cell {
        code: pruned_paint.code,
        roots: pruned_paint.roots,
        shape: pruned_shape.code,
        lo,
        hi,
        depth: 0,
        stall: 0,
        near: pruned_shape.range.lo <= near && pruned_shape.range.hi >= -near,
        polar,
        shape_polar,
        prunable: pruned_paint.prunable,
        wide: None,
        cut: None,
        paint,
    }];
    // Every split duplicates the undecided part of the paint program. For
    // download keep roughly one program's worth of instructions plus room
    // for small paints. An unsplit leaf still evaluates the same expression.
    // A clear part runs the paint on every face along the ray. In a preview spend
    // up to one more copy on cutting it, bounded to leave room for later geometry.
    let budget = match to {
        Detail::Full => BUDGET * whole + BASE,
        Detail::First if layered => whole + 1024 + whole.min(2 * BASE),
        _ => whole + 1024,
    };
    let splits = |c: &Cell| c.near && c.depth < DEPTH && c.paint.1 > LEAF_STEPS && c.prunable && c.stall < STALL;
    // (Most steps times area first, of cells the surface may cross.)
    let weigh = |c: &Cell| {
        let d = [0, 1, 2].map(|k| (c.hi[k] - c.lo[k]) as f64);
        splits(c).then(|| (c.paint.1 as f64 * (d[0] * d[1] + d[1] * d[2] + d[2] * d[0])).to_bits())
    };
    let mut queue = std::collections::BinaryHeap::new();
    queue.extend(weigh(&cells[0]).map(|w| (w, 0)));
    while let Some((_, i)) = queue.pop() {
        // Exact lower bound on `take`: adding the two children cannot reduce `live.steps` below
        // removing `cells[i].paint`, so if even that exceeds `budget`, `take` must reject.
        if live.min_after_remove(cells[i].paint) + cells.len() + 2 > budget {
            continue;
        }
        let Some(k) = plan_cut(&cells[i]).and_then(|p| take(&mut cells, i, &mut live, budget, near, p)) else {
            continue;
        };
        queue.extend(weigh(&cells[k]).map(|w| (w, k)));
        queue.extend(weigh(&cells[k + 1]).map(|w| (w, k + 1)));
    }
    // (A pass waits on its slowest group: past the budget, to `PAST` times
    // it, a cell of the surface is cut until its paint is at most `MOST`
    // steps, or it is DEPTH deep; and any cell until its registers are the
    // interpreter's group's, or it is WIDE_DEPTH deep: a paint needing
    // more is run from the thread's own memory, and its text's every paint
    // slower. Cuts are found in bounded parallel batches and committed in
    // deterministic breadth-first order so peak speculative memory stays
    // bounded and the tree does not depend on thread scheduling.)
    const BATCH: usize = 64;
    let max_budget = if to == Detail::Full { PAST * budget } else { budget };
    let mut dear: Vec<usize> = (0..cells.len()).filter(|&i| cells[i].cut.is_none()).collect();
    while !dear.is_empty() && cells.len() + 2 <= max_budget {
        let mut next = Vec::new();
        for batch in dear.chunks(BATCH) {
            if cells.len() + 2 > max_budget {
                break;
            }
            let made: Vec<(Option<bool>, Option<PlannedCut>)> = batch
                .par_iter()
                .map(|&i| {
                    let c = &cells[i];
                    let n = c.paint.1;
                    if n <= LEAF_STEPS || c.depth >= WIDE_DEPTH || !c.prunable || c.stall >= STALL {
                        return (c.wide, None);
                    }
                    if c.near && n > MOST && c.depth < DEPTH {
                        return (c.wide, plan_cut(c));
                    }
                    let is_wide = c.wide.unwrap_or_else(|| Changing::read_paint_leaf((*c.code).clone(), f.grids.clone()).is_ok_and(|f| crate::interp::is_paint_wide(&f, &c.roots)));
                    (Some(is_wide), if is_wide { plan_cut(c) } else { None })
                })
                .collect();
            for (&i, (wide_flag, planned)) in batch.iter().zip(made) {
                cells[i].wide = wide_flag;
                if let Some(p) = planned
                    && let Some(k) = take(&mut cells, i, &mut live, max_budget, near, p)
                {
                    next.push(k);
                    next.push(k + 1);
                }
            }
        }
        dear = next;
    }
    let built = cells.len();
    let mut b = Build { nodes: vec![Node::Leaf(0)], leaves: Vec::new(), seen: HashMap::default() };
    b.emit(&mut cells, 0, 0);
    let leaves =
        match b.leaves.into_iter().map(|(code, roots)| Changing::read_paint_leaf(Arc::unwrap_or_clone(code), f.grids.clone()).map(|f| (f, roots))).collect::<Result<Vec<_>, _>>() {
            Ok(leaves) => leaves,
            Err(_) => return (None, built),
        };
    (Some(Cells { nodes: b.nodes, leaves }), built)
}

fn hash_paint(code: &[Step], roots: &[i32; 6]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = ink_core::hash::Fx::<true>::default();
    roots.hash(&mut h);
    hash_steps(&mut h, code);
    h.finish()
}

fn hash_steps(h: &mut ink_core::hash::Fx<true>, code: &[Step]) {
    use std::hash::Hash;
    code.len().hash(h);
    for s in code {
        (s.op, s.a, s.b, s.c, s.v.to_bits()).hash(h);
    }
}

/// The same steps, their constants bit for bit.
fn same_steps(a: &[Step], b: &[Step]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.op == y.op && x.a == y.a && x.b == y.b && x.c == y.c && x.v.to_bits() == y.v.to_bits())
}

/// The leaves' distinct paints: how many leaves each is, and their steps.
#[derive(Default)]
struct Live {
    count: HashMap<u64, usize, ink_core::hash::MixHash>,
    steps: usize,
}

impl Live {
    /// A paint's key and steps.
    fn of(code: &[Step], roots: &[i32; 6]) -> (u64, usize) {
        (hash_paint(code, roots), steps(code))
    }

    /// Lower bound on `self.steps` after removing one leaf with `paint`, before adding any children.
    fn min_after_remove(&self, (key, n_steps): (u64, usize)) -> usize {
        if self.count.get(&key).copied().unwrap_or(0) == 1 { self.steps - n_steps } else { self.steps }
    }

    /// The steps were n leaves of this paint added (or, n -1, one taken).
    fn add(&mut self, (key, n_steps): (u64, usize), n: isize) -> usize {
        let c = self.count.entry(key).or_default();
        let was = *c;
        *c = (was as isize + n) as usize;
        match (was, *c) {
            (0, x) if x > 0 => self.steps += n_steps,
            (x, 0) if x > 0 => self.steps -= n_steps,
            _ => {}
        }
        self.steps
    }
}

struct PlannedHalf {
    code: Arc<Vec<Step>>,
    roots: [i32; 6],
    paint: (u64, usize),
    changed: bool,
    prunable: bool,
}

/// A cell's best paint cut and its two halves' paints (child shapes are pruned only if `take` accepts the budget).
struct PlannedCut {
    axis: usize,
    mid: f32,
    l_hi: [f32; 3],
    r_lo: [f32; 3],
    a: PlannedHalf,
    b: PlannedHalf,
}

fn has_polar(code: &[Step]) -> bool {
    let (mut floor, mut atan2) = (false, false);
    for s in code {
        if s.op == 14 {
            floor = true;
        } else if s.op == 21 {
            atan2 = true;
        }
        if floor && atan2 {
            return true;
        }
    }
    false
}

/// Cell c cut where its halves' paints are fewest steps.
/// Scores candidate axes via `prune_steps` first (zero `Vec<Step>` allocations) and only
/// materializes the winning axis's halves unless 2-ply lookahead is needed.
/// For polar paints we materialize the 1-ply halves once to reuse their sector decisions.
/// We only spawn nested Rayon jobs on large formulas (`PAR_POLAR_*_STEPS`) so small polar bodies running inside `paints_kept`'s outer
/// parallel loop never thrash thread-pool barriers.
fn plan_cut(c: &Cell) -> Option<PlannedCut> {
    // 1-ply polar has at most 6 prune calls (only worth a Rayon barrier on large formulas);
    // 2-ply polar fans out up to 24-36 distinct sector probes in 2-probe chunks so
    // straggler polar bodies scale across idle cores without thrashing tiny single-probe tasks.
    const PAR_POLAR_1PLY_STEPS: usize = 512;
    const PAR_POLAR_2PLY_STEPS: usize = 128;
    const PAR_LOOKAHEAD_STEPS: usize = 2048;
    let (axes_buf, n_axes) = axis_cuts(&c.code, c.lo, c.hi);
    if n_axes == 0 {
        return None;
    }
    let polar = c.polar;
    let make_half = |lo: [f32; 3], hi: [f32; 3]| -> PlannedHalf {
        let Pruned { code, roots, changed, prunable, .. } = prune_shared(&c.code, &c.roots, lo, hi, polar, true);
        let paint = if changed { Live::of(&code, &roots) } else { c.paint };
        PlannedHalf { code, roots, paint, changed, prunable }
    };
    let materialize = |axis, mid, l_hi, r_lo| PlannedCut { axis, mid, l_hi, r_lo, a: make_half(c.lo, l_hi), b: make_half(r_lo, c.hi) };
    let half = |&(axis, mid, l_hi, r_lo): &AxisCut| materialize(axis, mid, l_hi, r_lo);
    if n_axes == 1 {
        return Some(half(&axes_buf[0]));
    }
    if polar {
        let mut first: Vec<PlannedCut> = if c.code.len() >= PAR_POLAR_1PLY_STEPS {
            let halves: Vec<_> = axes_buf[..n_axes].iter().flat_map(|&(_, _, l_hi, r_lo)| [(c.lo, l_hi), (r_lo, c.hi)]).collect();
            let pruned: Vec<_> = halves.into_par_iter().map(|(lo, hi)| make_half(lo, hi)).collect();
            let mut pruned = pruned.into_iter();
            axes_buf[..n_axes].iter().map(|&(axis, mid, l_hi, r_lo)| PlannedCut { axis, mid, l_hi, r_lo, a: pruned.next().unwrap(), b: pruned.next().unwrap() }).collect()
        } else {
            axes_buf[..n_axes].iter().map(half).collect()
        };
        let score = |p: &PlannedCut| p.a.paint.1 + p.b.paint.1;
        let mut best_idx = (0..n_axes).min_by_key(|&i| score(&first[i])).unwrap_or(0);
        if 10 * score(&first[best_idx]) < 19 * c.paint.1 {
            return Some(first.swap_remove(best_idx));
        }
        // 2-ply lookahead: evaluate distinct `(code, box)` sub-probes (deduplicating identical
        // cross-axis quadrants like XY/YX when 1-ply halves kept `c.code` unchanged) with exact
        // deterministic per-axis summation and lowest-index tie-breaking.
        let same_as_c = |h: &PlannedHalf| !h.changed || (h.paint == c.paint && h.roots == c.roots && same_steps(&h.code, &c.code));
        type BoxProbe<'a> = (&'a [Step], &'a [i32; 6], [f32; 3], [f32; 3], bool);
        let mut probes: Vec<BoxProbe<'_>> = Vec::with_capacity(n_axes * 12);
        // `(slot, left_probe_idx, right_probe_idx)` for each 2-ply sub-cut (at most 18).
        let mut cut_refs: Vec<(usize, usize, usize)> = Vec::with_capacity(n_axes * 6);
        type BoxKey = ([u32; 3], [u32; 3]);
        let mut parent_box_map: Vec<(BoxKey, usize)> = Vec::with_capacity(24);
        let mut fallback = [0usize; 6];
        for (i, x) in first.iter().enumerate() {
            for (h_idx, (half_cell, lo, hi)) in [(&x.a, c.lo, x.l_hi), (&x.b, x.r_lo, c.hi)].into_iter().enumerate() {
                let slot = 2 * i + h_idx;
                let (sub_axes, sub_n) = axis_cuts(&half_cell.code, lo, hi);
                if sub_n == 0 {
                    fallback[slot] = 2 * half_cell.paint.1;
                } else {
                    let sub_polar = if half_cell.changed { has_polar(&half_cell.code) } else { polar };
                    let is_parent = same_as_c(half_cell);
                    fallback[slot] = usize::MAX;
                    let mut add_box = |blo: [f32; 3], bhi: [f32; 3]| -> usize {
                        if is_parent {
                            let bk = (blo.map(f32::to_bits), bhi.map(f32::to_bits));
                            if let Some(&(_, idx)) = parent_box_map.iter().find(|(k, _)| *k == bk) {
                                return idx;
                            }
                            let idx = probes.len();
                            probes.push((&c.code, &c.roots, blo, bhi, polar));
                            parent_box_map.push((bk, idx));
                            idx
                        } else {
                            let idx = probes.len();
                            probes.push((&half_cell.code, &half_cell.roots, blo, bhi, sub_polar));
                            idx
                        }
                    };
                    for &(_, _, sl_hi, sr_lo) in &sub_axes[..sub_n] {
                        let li = add_box(lo, sl_hi);
                        let ri = add_box(sr_lo, hi);
                        cut_refs.push((slot, li, ri));
                    }
                }
            }
        }
        let scores: Vec<usize> = if c.code.len() >= PAR_POLAR_2PLY_STEPS && probes.len() >= 8 {
            probes.par_chunks(2).flat_map_iter(|chunk| chunk.iter().map(|&(code, roots, lo, hi, sub_polar)| prune_steps(code, roots, lo, hi, sub_polar))).collect()
        } else {
            probes.iter().map(|&(code, roots, lo, hi, sub_polar)| prune_steps(code, roots, lo, hi, sub_polar)).collect()
        };
        for &(slot, li, ri) in &cut_refs {
            fallback[slot] = fallback[slot].min(scores[li] + scores[ri]);
        }
        let mut best_two = usize::MAX;
        for i in 0..n_axes {
            let two = fallback[2 * i] + fallback[2 * i + 1];
            if two < best_two {
                best_two = two;
                best_idx = i;
            }
        }
        return Some(first.swap_remove(best_idx));
    }
    let mut scores = [0usize; 3];
    let mut best_idx = 0;
    for i in 0..n_axes {
        let (_, _, l_hi, r_lo) = axes_buf[i];
        scores[i] = prune_steps(&c.code, &c.roots, c.lo, l_hi, false) + prune_steps(&c.code, &c.roots, r_lo, c.hi, false);
        if scores[i] < scores[best_idx] {
            best_idx = i;
        }
    }
    if 10 * scores[best_idx] < 19 * c.paint.1 {
        let (axis, mid, l_hi, r_lo) = axes_buf[best_idx];
        return Some(materialize(axis, mid, l_hi, r_lo));
    }
    // (Where no one cut sheds a twentieth, the cut whose halves' best cuts
    // shed most: a label read through a mirror, x < 0 its one side, is
    // decided only once both x and the label's own axes are cut.)
    let par = c.code.len() >= PAR_LOOKAHEAD_STEPS;
    let mut first: Vec<PlannedCut> = if par { axes_buf[..n_axes].par_iter().map(half).collect() } else { axes_buf[..n_axes].iter().map(half).collect() };
    let two = |x: &PlannedCut| {
        min_cut_steps(&x.a.code, &x.a.roots, c.lo, x.l_hi, false).unwrap_or(2 * x.a.paint.1) + min_cut_steps(&x.b.code, &x.b.roots, x.r_lo, c.hi, false).unwrap_or(2 * x.b.paint.1)
    };
    let twos: Vec<usize> = if par { first.par_iter().map(two).collect() } else { first.iter().map(two).collect() };
    // (Ties go to the first axis.)
    let best = twos.iter().enumerate().min_by_key(|&(_, &t)| t).map_or(0, |(i, _)| i);
    Some(first.swap_remove(best))
}

/// Cell i cut so, unless the leaves' distinct paints' steps and the cells
/// (a step each) would then pass the budget: its halves' first place.
fn take(cells: &mut Vec<Cell>, i: usize, live: &mut Live, budget: usize, near: f64, p: PlannedCut) -> Option<usize> {
    if !p.a.changed && !p.b.changed && cells[i].stall + 1 >= STALL {
        cells[i].stall = STALL;
        return None;
    }
    let c = &cells[i];
    live.add(c.paint, -1);
    live.add(p.a.paint, 1);
    if live.add(p.b.paint, 1) + cells.len() + 2 > budget {
        live.add(p.a.paint, -1);
        live.add(p.b.paint, -1);
        live.add(c.paint, 1);
        return None;
    }
    let one = [c.shape.len() as i32 - 1, -1, -1, -1, -1, -1];
    let (lo, hi, depth, parent_stall, parent_polar, parent_shape_polar, parent_wide) = (c.lo, c.hi, c.depth + 1, c.stall, c.polar, c.shape_polar, c.wide);
    let next_stall = |steps: usize| if 20 * steps <= 19 * c.paint.1 { 0 } else { parent_stall + 1 };
    let (sa, sb) = if c.shape.len() >= 2048 {
        rayon::join(|| prune_shared(&c.shape, &one, lo, p.l_hi, parent_shape_polar, false), || prune_shared(&c.shape, &one, p.r_lo, hi, parent_shape_polar, false))
    } else {
        (prune_shared(&c.shape, &one, lo, p.l_hi, parent_shape_polar, false), prune_shared(&c.shape, &one, p.r_lo, hi, parent_shape_polar, false))
    };
    let is_near = |r: I| r.lo <= near && r.hi >= -near;
    let a_polar = parent_polar && (!p.a.changed || has_polar(&p.a.code));
    let b_polar = parent_polar && (!p.b.changed || has_polar(&p.b.code));
    let a_shape_polar = parent_shape_polar && (!sa.changed || has_polar(&sa.code));
    let b_shape_polar = parent_shape_polar && (!sb.changed || has_polar(&sb.code));
    let a = Cell {
        code: p.a.code,
        roots: p.a.roots,
        shape: sa.code,
        lo,
        hi: p.l_hi,
        depth,
        stall: next_stall(p.a.paint.1),
        near: is_near(sa.range),
        polar: a_polar,
        shape_polar: a_shape_polar,
        prunable: p.a.prunable,
        wide: if p.a.changed { None } else { parent_wide },
        cut: None,
        paint: p.a.paint,
    };
    let b = Cell {
        code: p.b.code,
        roots: p.b.roots,
        shape: sb.code,
        lo: p.r_lo,
        hi,
        depth,
        stall: next_stall(p.b.paint.1),
        near: is_near(sb.range),
        polar: b_polar,
        shape_polar: b_shape_polar,
        prunable: p.b.prunable,
        wide: if p.b.changed { None } else { parent_wide },
        cut: None,
        paint: p.b.paint,
    };
    let k = cells.len();
    let empty = empty_steps();
    let c = &mut cells[i];
    c.cut = Some((p.axis, p.mid, k));
    c.code = empty.clone();
    c.shape = empty;
    cells.extend([a, b]);
    Some(k)
}

struct Build {
    nodes: Vec<Node>,
    leaves: Vec<(Arc<Vec<Step>>, [i32; 6])>,
    seen: HashMap<u64, Vec<u32>, ink_core::hash::MixHash>,
}

impl Build {
    fn emit(&mut self, cells: &mut [Cell], i: usize, at: usize) {
        let Some((axis, mid, k)) = cells[i].cut else {
            let code = std::mem::replace(&mut cells[i].code, empty_steps());
            let roots = cells[i].roots;
            self.nodes[at] = Node::Leaf(self.leaf(code, roots));
            return;
        };
        let left = self.nodes.len();
        self.nodes.extend([Node::Leaf(0), Node::Leaf(0)]);
        self.nodes[at] = Node::Split { axis: axis as u8, at: mid, left: left as u32 };
        self.emit(cells, k, left);
        self.emit(cells, k + 1, left + 1);
        // (Two leaves alike are one: their parent's cell.)
        if let (Node::Leaf(x), Node::Leaf(y)) = (self.nodes[left], self.nodes[left + 1])
            && x == y
            && self.nodes.len() == left + 2
        {
            self.nodes.truncate(left);
            self.nodes[at] = Node::Leaf(x);
        }
    }

    fn leaf(&mut self, code: Arc<Vec<Step>>, roots: [i32; 6]) -> u32 {
        let bucket = self.seen.entry(hash_paint(&code, &roots)).or_default();
        for &id in bucket.iter() {
            let (ref ec, er) = self.leaves[id as usize];
            if er == roots && (Arc::ptr_eq(ec, &code) || same_steps(ec, &code)) {
                return id;
            }
        }
        let n = self.leaves.len() as u32;
        self.leaves.push((code, roots));
        bucket.push(n);
        n
    }
}

fn steps(code: &[Step]) -> usize {
    code.iter().filter(|s| s.op != 0).count()
}
