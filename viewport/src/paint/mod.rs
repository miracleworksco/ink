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

use prune::{axis_cuts, min_cut_steps, prune, prune_steps};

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
/// The box grown by this share of its diagonal (and as many mm).
const PAD: f64 = 1e-3;
/// A cell is split only where the shape may be within this share of the
/// box's diagonal of 0 (the fitted surface the picture's points are on is
/// near the shape's).
const NEAR: f64 = 4e-3;

/// A part's paint, its body's box and its body's shape (its last step),
/// whose surface is where the paint is read.
pub type Source = (Changing, [i32; 6], [f32; 3], [f32; 3], Vec<Step>);

/// Paints, those alike made once: a paint's cells shared by every part with its steps and box.
pub fn paints(each: Vec<Option<Source>>) -> Vec<Option<Paint>> {
    paints_kept(each, None).0
}

/// `paints`, a paint's cells taken from `cache` where an open before (of generation `g`'s cache)
/// made them; with each paint's key (`key`), where there is a cache.
pub(crate) fn paints_kept(each: Vec<Option<Source>>, cache: Option<(&BodyCache, u64)>) -> (Vec<Option<Paint>>, Vec<Option<Key>>) {
    // (Alike: the same steps, roots and box, as words.)
    let mut first: HashMap<Vec<u32>, usize> = HashMap::new();
    let mut of = vec![usize::MAX; each.len()];
    for (i, p) in each.iter().enumerate() {
        if let Some((f, roots, lo, hi, _)) = p {
            let mut k: Vec<u32> = roots.iter().map(|&r| r as u32).chain(lo.iter().chain(hi).map(|v| v.to_bits())).collect();
            for s in &f.code {
                k.extend([s.op, s.a, s.b, s.c, s.v.to_bits() as u32, (s.v.to_bits() >> 32) as u32]);
            }
            of[i] = *first.entry(k).or_insert(i);
        }
    }
    let (made, keys): (Vec<Option<Arc<Cells>>>, Vec<Option<Key>>) = (0..each.len())
        .into_par_iter()
        .map(|i| match &each[i] {
            Some(p @ (f, roots, lo, hi, shape)) if of[i] == i => {
                let key = cache.and_then(|_| key(p));
                if let (Some((c, g)), Some(k)) = (cache, &key)
                    && let Some(hit) = c.paint(k, g)
                {
                    return ((*hit).clone(), key);
                }
                let cells = split(f, roots, *lo, *hi, shape).map(Arc::new);
                if let (Some((c, g)), Some(k)) = (cache, key) {
                    c.keep_paint(k, g, Arc::new(cells.clone()));
                }
                (cells, key)
            }
            _ => (None, None),
        })
        .unzip();
    let keys = (0..each.len()).map(|i| keys.get(of[i]).copied().flatten()).collect();
    (each.into_iter().enumerate().map(|(i, p)| p.map(|(f, roots, _, _, _)| Paint { f, roots, cells: made[of[i]].clone() })).collect(), keys)
}

/// What a paint's cells are made from: its steps, roots, box and shape. None for a paint or shape
/// that reads a grid (its cells hold the grids of the open that made them).
fn key((f, roots, lo, hi, shape): &Source) -> Option<Key> {
    let reads_grid = |c: &[Step]| c.iter().any(|s| s.op == crate::compiled::GRID);
    if reads_grid(&f.code) || reads_grid(shape) {
        return None;
    }
    let mut h = Keyed::new("paint-v2");
    h.code(&f.code).code(shape).f64s(&lo.map(f64::from)).f64s(&hi.map(f64::from));
    for &r in roots {
        h.u64(r as u64);
    }
    Some(h.done())
}

struct Cell {
    code: Vec<Step>,
    roots: [i32; 6],
    shape: Vec<Step>,
    lo: [f32; 3],
    hi: [f32; 3],
    depth: u32,
    near: bool,
    cut: Option<(usize, f32, usize)>,
    /// Its paint's key and steps (`Live`).
    paint: (u64, usize),
}

/// The paint over the box, split where its cells are dearest for the
/// surface they may hold. (Where the shape keeps from 0 by more than
/// `NEAR` of the box's diagonal no picture's point is, unless the
/// shape's fit is that far off: there a cell is not split, its paint its
/// parent's, which holds there too.)
fn split(f: &Changing, roots: &[i32; 6], lo: [f32; 3], hi: [f32; 3], shape: &[Step]) -> Option<Cells> {
    let whole = f.paint_steps();
    if f.kinds.contains(&1) || whole <= LEAF_STEPS || shape.is_empty() {
        return None;
    }
    let size = (0..3).map(|k| (hi[k] - lo[k]) as f64).map(|d| d * d).sum::<f64>().sqrt();
    let pad = PAD * size + PAD;
    if !pad.is_finite() {
        return None;
    }
    let near = NEAR * size + PAD;
    let lo = lo.map(|v| (v as f64 - pad) as f32);
    let hi = hi.map(|v| (v as f64 + pad) as f32);
    let one = [shape.len() as i32 - 1, -1, -1, -1, -1, -1];
    let (code, roots, _) = prune(&f.code, roots, lo, hi);
    let (shape, _, r) = prune(shape, &one, lo, hi);
    let mut live = Live::default();
    let paint = Live::of(&code, &roots);
    live.add(paint, 1);
    let mut cells = vec![Cell { code, roots, shape, lo, hi, depth: 0, near: r.lo <= near && r.hi >= -near, cut: None, paint }];
    let budget = BUDGET * whole + BASE;
    let splits = |c: &Cell| c.near && c.depth < DEPTH && steps(&c.code) > LEAF_STEPS && prunable(&c.code);
    // (Most steps times area first, of cells the surface may cross.)
    let weigh = |c: &Cell| {
        let d = [0, 1, 2].map(|k| (c.hi[k] - c.lo[k]) as f64);
        splits(c).then(|| (steps(&c.code) as f64 * (d[0] * d[1] + d[1] * d[2] + d[2] * d[0])).to_bits())
    };
    let mut queue = std::collections::BinaryHeap::new();
    queue.extend(weigh(&cells[0]).map(|w| (w, 0)));
    while let Some((_, i)) = queue.pop() {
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
    let max_budget = PAST * budget;
    let mut dear: Vec<usize> = (0..cells.len()).filter(|&i| cells[i].cut.is_none()).collect();
    while !dear.is_empty() && cells.len() + 2 <= max_budget {
        let mut next = Vec::new();
        for batch in dear.chunks(BATCH) {
            if cells.len() + 2 > max_budget {
                break;
            }
            let made: Vec<Option<PlannedCut>> = batch
                .par_iter()
                .map(|&i| {
                    let c = &cells[i];
                    let wide = || {
                        Changing::read(c.code.clone(), f.grids.clone()).and_then(|f| crate::interp::program(&f, 0, Some(&c.roots), false)).is_ok_and(|p| crate::interp::wide(&p))
                    };
                    let n = steps(&c.code);
                    if n <= LEAF_STEPS || c.depth >= WIDE_DEPTH || !prunable(&c.code) || !(c.near && n > MOST && c.depth < DEPTH || wide()) {
                        return None;
                    }
                    plan_cut(c)
                })
                .collect();
            for (&i, planned) in batch.iter().zip(made) {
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
    let mut b = Build { nodes: vec![Node::Leaf(0)], leaves: Vec::new(), seen: HashMap::default() };
    b.emit(&mut cells, 0, 0);
    let leaves = b.leaves.into_iter().map(|(code, roots)| Changing::read(code, f.grids.clone()).map(|f| (f, roots))).collect::<Result<Vec<_>, _>>().ok()?;
    Some(Cells { nodes: b.nodes, leaves })
}

fn hash_paint(code: &[Step], roots: &[i32; 6]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = crate::scene::FastHasher::default();
    roots.hash(&mut h);
    code.len().hash(&mut h);
    for s in code {
        (s.op, s.a, s.b, s.c, s.v.to_bits()).hash(&mut h);
    }
    h.finish()
}

/// The leaves' distinct paints: how many leaves each is, and their steps.
#[derive(Default)]
struct Live {
    count: HashMap<u64, usize, crate::scene::Fast>,
    steps: usize,
}

impl Live {
    /// A paint's key and steps.
    fn of(code: &[Step], roots: &[i32; 6]) -> (u64, usize) {
        (hash_paint(code, roots), steps(code))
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

/// A cell's best paint cut and its two halves' paints (child shapes are pruned only if `take` accepts the budget).
struct PlannedCut {
    axis: usize,
    mid: f32,
    l_hi: [f32; 3],
    r_lo: [f32; 3],
    a: (Vec<Step>, [i32; 6], (u64, usize)),
    b: (Vec<Step>, [i32; 6], (u64, usize)),
}

/// Cell c cut where its halves' paints are fewest steps.
/// Scores candidate axes via `prune_steps` first (zero `Vec<Step>` allocations) and only
/// materializes the winning axis's halves unless 2-ply lookahead is needed.
fn plan_cut(c: &Cell) -> Option<PlannedCut> {
    let (axes_buf, n_axes) = axis_cuts(&c.code, c.lo, c.hi);
    if n_axes == 0 {
        return None;
    }
    let mut scores = [0usize; 3];
    let mut best_idx = 0;
    for i in 0..n_axes {
        let (_, _, l_hi, r_lo) = axes_buf[i];
        scores[i] = prune_steps(&c.code, &c.roots, c.lo, l_hi) + prune_steps(&c.code, &c.roots, r_lo, c.hi);
        if scores[i] < scores[best_idx] {
            best_idx = i;
        }
    }
    let materialize = |axis, mid, l_hi, r_lo| {
        let (a, ar, _) = prune(&c.code, &c.roots, c.lo, l_hi);
        let (b, br, _) = prune(&c.code, &c.roots, r_lo, c.hi);
        let (a_paint, b_paint) = (Live::of(&a, &ar), Live::of(&b, &br));
        PlannedCut { axis, mid, l_hi, r_lo, a: (a, ar, a_paint), b: (b, br, b_paint) }
    };
    if 10 * scores[best_idx] < 19 * steps(&c.code) {
        let (axis, mid, l_hi, r_lo) = axes_buf[best_idx];
        return Some(materialize(axis, mid, l_hi, r_lo));
    }
    // (Where no one cut sheds a twentieth, the cut whose halves' best cuts
    // shed most: a label read through a mirror, x < 0 its one side, is
    // decided only once both x and the label's own axes are cut.)
    let mut first: Vec<PlannedCut> = axes_buf[..n_axes].iter().map(|&(axis, mid, l_hi, r_lo)| materialize(axis, mid, l_hi, r_lo)).collect();
    let mut best_two = usize::MAX;
    for (i, x) in first.iter().enumerate() {
        let halves = [(&x.a.0, &x.a.1, c.lo, x.l_hi), (&x.b.0, &x.b.1, x.r_lo, c.hi)];
        let two: usize = halves.iter().map(|&(code, roots, lo, hi)| min_cut_steps(code, roots, lo, hi).unwrap_or(2 * steps(code))).sum();
        if two < best_two {
            best_two = two;
            best_idx = i;
        }
    }
    Some(first.swap_remove(best_idx))
}

/// Cell i cut so, unless the leaves' distinct paints' steps and the cells
/// (a step each) would then pass the budget: its halves' first place.
fn take(cells: &mut Vec<Cell>, i: usize, live: &mut Live, budget: usize, near: f64, p: PlannedCut) -> Option<usize> {
    let c = &cells[i];
    live.add(c.paint, -1);
    live.add(p.a.2, 1);
    if live.add(p.b.2, 1) + cells.len() + 2 > budget {
        live.add(p.a.2, -1);
        live.add(p.b.2, -1);
        live.add(c.paint, 1);
        return None;
    }
    let one = [c.shape.len() as i32 - 1, -1, -1, -1, -1, -1];
    let (lo, hi, depth) = (c.lo, c.hi, c.depth + 1);
    let (sa, _, ra) = prune(&c.shape, &one, lo, p.l_hi);
    let (sb, _, rb) = prune(&c.shape, &one, p.r_lo, hi);
    let is_near = |r: I| r.lo <= near && r.hi >= -near;
    let a = Cell { code: p.a.0, roots: p.a.1, shape: sa, lo, hi: p.l_hi, depth, near: is_near(ra), cut: None, paint: p.a.2 };
    let b = Cell { code: p.b.0, roots: p.b.1, shape: sb, lo: p.r_lo, hi, depth, near: is_near(rb), cut: None, paint: p.b.2 };
    let k = cells.len();
    let c = &mut cells[i];
    c.cut = Some((p.axis, p.mid, k));
    c.code = Vec::new();
    c.shape = Vec::new();
    cells.extend([a, b]);
    Some(k)
}

struct Build {
    nodes: Vec<Node>,
    leaves: Vec<(Vec<Step>, [i32; 6])>,
    seen: HashMap<u64, Vec<u32>, crate::scene::Fast>,
}

impl Build {
    fn emit(&mut self, cells: &mut [Cell], i: usize, at: usize) {
        let Some((axis, mid, k)) = cells[i].cut else {
            let (code, roots) = (std::mem::take(&mut cells[i].code), cells[i].roots);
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

    fn leaf(&mut self, code: Vec<Step>, roots: [i32; 6]) -> u32 {
        let bucket = self.seen.entry(hash_paint(&code, &roots)).or_default();
        for &id in bucket.iter() {
            let (ref ec, er) = self.leaves[id as usize];
            if er == roots && ec.len() == code.len() && ec.iter().zip(&code).all(|(a, b)| a.op == b.op && a.a == b.a && a.b == b.b && a.c == b.c && a.v.to_bits() == b.v.to_bits())
            {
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

/// Whether `prune` can ever simplify `code` in a smaller sub-cell: only `min` (19), `max` (20),
/// `select` (24), or polar repeats (`floor` 14 + `atan2` 21) can ever be decided.
fn prunable(code: &[Step]) -> bool {
    let mut has_floor = false;
    let mut has_atan2 = false;
    for s in code {
        match s.op {
            19 | 20 | 24 => return true,
            14 => has_floor = true,
            21 => has_atan2 = true,
            _ => {}
        }
    }
    has_floor && has_atan2
}
