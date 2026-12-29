use crate::octree::{Cell, Grid, try_root_for};
use crate::search;
use crate::stop::{Limit, Stopped};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval};
use ink_core::interval::{I, add_o, mul_o};
use ink_core::tape::{BOTH, Tape};
use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

mod extent;
mod exterior;
mod sums;

pub(super) use extent::cover_proposal;
use extent::{Cones, members, value_of, whole};
pub use extent::{Extent, REACH, extent, extent_with_limit};
#[cfg(test)]
pub(super) use extent::{Found, extent_now};
pub(super) use exterior::{EXTERIOR_READS, certified_box, partitioned_exterior};

pub fn max_extent(lo: V3, hi: V3) -> f64 {
    (0..3).map(|a| hi[a] - lo[a]).fold(0.0, f64::max)
}

pub fn focus(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3) -> Arc<Tape> {
    let b: [I; 3] = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    let mut ch = vec![BOTH; tape.len()];
    eval_interval(tape, ctx, b, Some(&mut ch));
    tape.narrowed(&ch)
}

pub type Bounds = (V3, V3, f64);

pub fn bounds(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3) -> Option<(V3, V3, f64)> {
    bounds_with_limit(tape, ctx, lo, hi, Limit::current()).unwrap_or_else(|_| Some((lo, hi, max_extent(lo, hi))))
}

pub fn bounds_with_limit(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, limit: Limit) -> Result<Option<Bounds>, Stopped> {
    enclosing_bounds(tape, ctx, lo, hi, "bounds", &[64.0, 256.0], limit)
}

pub fn bounds_quick(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3) -> Option<(V3, V3, f64)> {
    bounds_quick_with_limit(tape, ctx, lo, hi, Limit::current()).unwrap_or_else(|_| Some((lo, hi, max_extent(lo, hi))))
}

pub fn bounds_quick_with_limit(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, limit: Limit) -> Result<Option<Bounds>, Stopped> {
    enclosing_bounds(tape, ctx, lo, hi, "bounds-quick", &QUICK, limit)
}

/// [`bounds_quick`] for a search of `boxes`, over no more cells at a time than that: finding where to look is not to take
/// longer than looking there.
pub(super) fn bounds_brief(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, boxes: usize) -> Option<(V3, V3, f64)> {
    let within = |n: f64| n.powi(3) <= boxes as f64;
    if within(QUICK[1]) {
        return bounds_quick(tape, ctx, lo, hi);
    }
    let across = if within(QUICK[0]) { QUICK[0] } else { (boxes as f64).cbrt().floor().max(1.0) };
    enclosing_bounds(tape, ctx, lo, hi, "bounds-brief", &[across], Limit::current()).unwrap_or_else(|_| Some((lo, hi, max_extent(lo, hi))))
}

const QUICK: [f64; 2] = [32.0, 64.0];

fn enclosing_bounds(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, query: &str, passes: &[f64], limit: Limit) -> Result<Option<Bounds>, Stopped> {
    let (key, ctx) = crate::cache::ask_region(crate::code(), query, &[tape], ctx, (lo, hi), |fp| _ = fp.f64(passes[0]));
    crate::cache::answer_if(
        key,
        || {
            if limit.reached() {
                return Err(Stopped);
            }
            let bounds = bounds_passes(tape, &ctx, lo, hi, passes, limit);
            if limit.reached() { Err(Stopped) } else { Ok(bounds) }
        },
        Result::is_ok,
    )
}

pub fn radial_extent(tape: &Tape, ctx: &Ctx, lo: V3, hi: V3, split_z: bool, tol: f64, budget: usize) -> Option<(f64, f64)> {
    radial_extent_with_limit(tape, ctx, (lo, hi), split_z, tol, budget, Limit::current())
}

pub fn radial_extent_with_limit(tape: &Tape, ctx: &Ctx, (lo, hi): (V3, V3), split_z: bool, tol: f64, budget: usize, limit: Limit) -> Option<(f64, f64)> {
    radial_extent_by(ctx, (lo, hi), split_z, tol, budget, limit, |c, b| Some(eval_interval(tape, c, b, None)))
}

pub(super) fn radial_extent_by(
    ctx: &Ctx,
    (lo, hi): (V3, V3),
    split_z: bool,
    tol: f64,
    budget: usize,
    limit: Limit,
    eval: impl FnMut(&Ctx, [I; 3]) -> Option<I>,
) -> Option<(f64, f64)> {
    use std::cell::{Cell, RefCell};
    let far = |b: &[I; 3]| radius(b[0].lo.abs().max(b[0].hi.abs()), b[1].lo.abs().max(b[1].hi.abs())).hi;
    let corner = |b: &[I; 3]| {
        let pick = |x: I| if x.lo.abs() > x.hi.abs() { x.lo } else { x.hi };
        radius(pick(b[0]), pick(b[1])).lo
    };
    let (lower, kept, seen) = (Cell::new(0.0f64), Cell::new(0.0f64), Cell::new(false));
    let eval = RefCell::new(eval);
    let test = |n: &search::Node<f64>| -> search::Test<f64, ()> {
        let Some(v) = (eval.borrow_mut())(&n.ctx, n.b) else {
            return search::Test::Settled;
        };
        if v.none_inside() {
            return search::Test::Settled;
        }
        seen.set(true);
        let gap = |x: I| x.lo.max(-x.hi).max(0.0);
        if v.all_inside() || far(&n.b) - radius(gap(n.b[0]), gap(n.b[1])).lo.max(lower.get()) <= tol {
            if v.all_inside() {
                lower.set(lower.get().max(corner(&n.b)));
            }
            kept.set(kept.get().max(far(&n.b)));
            return search::Test::Settled;
        }
        let mid = n.b.map(|x| x.mid());
        if (eval.borrow_mut())(&n.ctx, mid.map(I::point)).is_some_and(I::all_inside) {
            lower.set(lower.get().max(radius(mid[0], mid[1]).lo));
        }
        let w = n.b.map(|x| x.hi - x.lo);
        let space = [w[0], w[1], if split_z && w[2] > w[0].max(w[1]) { w[2] } else { 0.0 }];
        search::Test::Open { bound: -far(&n.b), smear: search::Smear { space, ..Default::default() }, state: far(&n.b) }
    };
    let root = search::Node { b: std::array::from_fn(|k| I::new(lo[k], hi[k])), ctx: Arc::new(ctx.clone()), state: 0.0 };
    let first = test(&root);
    let mut s = search::Search::start(vec![(root, first)], search::Precision { finest: 0.0, splits: 0, maps: true, closing: false });
    s.serially_with_limit(budget, 8, limit, test);
    let upper = s.left().map(|n| n.state).fold(kept.get(), f64::max);
    (seen.get() || s.left().next().is_some()).then(|| (lower.get(), upper.max(lower.get())))
}

/// Scaled by a power of two so the squares neither underflow nor overflow; each step rounded outward.
fn radius(x: f64, y: f64) -> I {
    use ink_core::graph::UnOp;
    use ink_core::interval::un;
    let m = x.abs().max(y.abs());
    if m == 0.0 || !m.is_finite() {
        return I::point(m);
    }
    let e = (m.log2().floor() as i32).clamp(-1000, 1000);
    let sq = |v: f64| un(UnOp::Square, mul_o(I::point(v), I::point(2f64.powi(-e))));
    mul_o(un(UnOp::Sqrt, add_o(sq(x), sq(y))), I::point(2f64.powi(e)))
}

fn bounds_passes(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, passes: &[f64], limit: Limit) -> Option<(V3, V3, f64)> {
    let (mut lo, mut hi) = (lo, hi);
    let mut h = 0.0;
    let last = passes[passes.len() - 1];
    let extra = passes.iter().copied().chain(std::iter::repeat(last));
    let mut n = 0;
    let mut before = None;
    let parts = material_parts(tape);
    for divisions in extra {
        if limit.reached() {
            break;
        }
        n += 1;
        if n > passes.len() && (max_extent(lo, hi) >= 3.0 * h || before == Some((lo, hi))) {
            break;
        }
        before = Some((lo, hi));
        h = max_extent(lo, hi) / divisions;
        let Some((grid, root)) = try_root_for(lo, hi, h, 1) else { return Some((lo, hi, h)) };
        let ((nlo, nhi), ..) = bounds_cells(&parts, ctx, &grid, root, limit);
        if nlo[0] > nhi[0] {
            return None;
        }
        for k in 0..3 {
            lo[k] = lo[k].max(nlo[k]);
            hi[k] = hi[k].min(nhi[k]);
        }
    }
    Some((lo, hi, h))
}

pub(super) fn bounds_cells(parts: &[Arc<Tape>], ctx: &Ctx, grid: &Grid, root: Cell, limit: Limit) -> ((V3, V3), usize, usize) {
    let longest = parts.iter().map(|t| t.len()).max().unwrap_or(0);
    let (visited, waiting) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let threads = if longest >= PARALLEL_BOUNDS { rayon::current_num_threads() } else { 1 };
    let found = if threads > 1 {
        rayon::in_place_scope(|scope| bounds_below(parts, ctx, grid, root, limit, &visited, Some((scope, &waiting, 8 * threads))))
    } else if longest < PARALLEL_BOUNDS && parts.len() > 1 {
        // Short parts: a walk each, side by side. Their boxes join in any order.
        parts.par_iter().map(|p| bounds_below(std::slice::from_ref(p), ctx, grid, root, limit, &visited, None)).reduce(|| ink_core::v3::EMPTY_BOX, ink_core::v3::box_union)
    } else {
        bounds_below(parts, ctx, grid, root, limit, &visited, None)
    };
    (found, visited.into_inner(), longest)
}

const PARALLEL_BOUNDS: usize = 4096;
type CellRange = (I, Vec<u8>);

fn bounds_below<'scope>(
    parts: &[Arc<Tape>],
    ctx: &'scope Ctx,
    grid: &Grid,
    root: Cell,
    limit: Limit<'scope>,
    visited: &'scope AtomicUsize,
    scope: Option<(&rayon::Scope<'scope>, &'scope AtomicUsize, usize)>,
) -> (V3, V3) {
    let (mut lo, mut hi) = ink_core::v3::EMPTY_BOX;
    let mut pending: Vec<_> = parts.iter().map(|t| (t.clone(), root, None::<Arc<OnceLock<CellRange>>>)).collect();
    let parallel = |t: &Tape| t.len() >= PARALLEL_BOUNDS && scope.is_some();
    let full = move |t: &Tape, bx| {
        visited.fetch_add(1, Relaxed);
        let mut choices = vec![BOTH; t.len()];
        (eval_interval(t, ctx, bx, Some(&mut choices)), choices)
    };
    let outside = |bx: [I; 3], lo: V3, hi: V3| (0..3).any(|k| bx[k].lo < lo[k] || bx[k].hi > hi[k]);
    while let Some((t, c, prefetched)) = pending.pop() {
        if limit.reached() {
            return grid.cell_bounds(root);
        }
        let local = OnceLock::new();
        let range = prefetched.as_deref().unwrap_or(&local);
        if !grid.meets(c) {
            continue;
        }
        let bx = grid.cell_box(c);
        if !outside(bx, lo, hi) || range.get().is_some_and(|(v, _)| v.none_inside()) {
            continue;
        }
        if lo[0] <= hi[0] {
            let mut slabs = [bx; 6];
            let mut n = 0;
            let mut whole = false;
            for k in 0..3 {
                for side in
                    [(bx[k].lo < lo[k]).then(|| I::new(bx[k].lo, bx[k].hi.min(lo[k]))), (bx[k].hi > hi[k]).then(|| I::new(bx[k].lo.max(hi[k]), bx[k].hi))].into_iter().flatten()
                {
                    whole |= side.lo.to_bits() == bx[k].lo.to_bits() && side.hi.to_bits() == bx[k].hi.to_bits();
                    slabs[n][k] = side;
                    n += 1;
                }
            }
            let read = |&b: &[I; 3]| {
                visited.fetch_add(1, Relaxed);
                eval_interval(&t, ctx, b, None).may_be_inside()
            };
            let inside = if whole {
                crate::once::get_or_compute(range, || full(&t, bx)).0.may_be_inside()
            } else if n > 1 && parallel(&t) {
                slabs[..n].par_iter().any(read)
            } else {
                slabs[..n].iter().any(read)
            };
            if !inside {
                continue;
            }
        }
        let (r, ch) = crate::once::get_or_compute(range, || full(&t, bx));
        if r.none_inside() {
            continue;
        }
        if r.all_inside() || c.size == 1 {
            (lo, hi) = ink_core::v3::box_union((lo, hi), grid.cell_bounds(c));
        } else {
            let sub = t.narrowed(ch);
            pending.extend(c.children().into_iter().map(|child| {
                let b = grid.cell_box(child);
                let prepared =
                    scope.filter(|(_, waiting, limit)| parallel(&sub) && waiting.load(Relaxed) < *limit && grid.meets(child) && outside(b, lo, hi)).map(|(scope, waiting, _)| {
                        waiting.fetch_add(1, Relaxed);
                        let slot = Arc::new(OnceLock::new());
                        let (out, t) = (slot.clone(), sub.clone());
                        scope.spawn(move |_| {
                            if !limit.reached() {
                                crate::once::get_or_compute(&out, || full(&t, b));
                            }
                            waiting.fetch_sub(1, Relaxed);
                        });
                        slot
                    });
                (sub.clone(), child, prepared)
            }));
        }
    }
    (lo, hi)
}

pub(super) fn material_parts(tape: &Arc<Tape>) -> Vec<Arc<Tape>> {
    use ink_core::graph::BinOp;
    use ink_core::tape::Op;
    let is = |i: usize, o: BinOp| matches!(tape.ssa[i].op, Op::Bin(x) if x == o);
    let i = value_of(tape, tape.len() - 1);
    let sets: Vec<Vec<usize>> = if is(i, BinOp::Min) {
        members(tape, i, BinOp::Min).into_iter().map(|m| vec![m]).collect()
    } else if is(i, BinOp::Max) {
        let ms = members(tape, i, BinOp::Max);
        let Some(&u) = ms.iter().rev().find(|&&m| is(m, BinOp::Min)) else { return vec![tape.clone()] };
        let rest: Vec<usize> = ms.iter().copied().filter(|&m| m != u).collect();
        members(tape, u, BinOp::Min).into_iter().map(|m| rest.iter().copied().chain([m]).collect()).collect()
    } else {
        return vec![tape.clone()];
    };
    let mut cones = Cones::new(tape);
    let read: usize = sets.iter().map(|s| cones.len(s)).sum();
    if sets.len() < 2 || read > 2 * tape.len() {
        return vec![tape.clone()];
    }
    sets.iter().map(|s| whole(tape, s)).collect()
}
