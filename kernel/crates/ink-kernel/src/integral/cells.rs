use super::adaptive::TAPE_BUDGET;
use super::bounds::{box_volume, centred, intersect};
use super::sampling::{box_samples_2, eval_integrand, gauss_points, moment_sums};
use super::{Measured, about};
use crate::memory::Held;
use crate::octree::{Cell, Grid, root_for};
use crate::query::{max_extent, occupancy};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads_at_live_in, eval_interval, eval_interval_in};
use ink_core::graph::BinOp;
use ink_core::interval::{I, mag, mul_o};
use ink_core::tape::{BOTH, Op, Tape};
use rayon::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub const PASS_CELLS: usize = 1 << 21;

#[derive(Default)]
enum Step {
    #[default]
    Check,
    Root,
    Skip,
    Full,
    Borrow(Arc<Tape>),
    Split(Box<Split>),
}

struct Split {
    // One field for all siblings. Once all eight are classified or have
    // their own narrower fields, none needs to read this one again.
    tape: Option<Arc<Tape>>,
    children: [Step; 8],
}

struct Sums {
    sums: Vec<f64>,
    cells: [usize; 2],
}

#[derive(Default)]
struct CellScratch {
    ch: Vec<u8>,
    slots: Vec<I>,
    live: Vec<bool>,
    grads: Vec<[f64; 4]>,
    vals: Vec<f64>,
}

thread_local! {
    static CELL_SCRATCH: std::cell::Cell<CellScratch> = std::cell::Cell::new(CellScratch::default());
}

fn with_cell_scratch<R>(f: impl FnOnce(&mut CellScratch) -> R) -> R {
    let mut s = CELL_SCRATCH.with(std::cell::Cell::take);
    let out = f(&mut s);
    if s.slots.capacity() <= 65536 {
        CELL_SCRATCH.with(|cell| cell.set(s));
    }
    out
}

pub(super) fn estimate(shape: &Arc<Tape>, gs: &[Option<&Tape>], moments: bool, ctx: &Ctx, lo: V3, hi: V3, a: f64, known: (Vec<f64>, Vec<f64>)) -> Measured {
    let mut h = max_extent(lo, hi) / 100.0;
    // One choice cannot leave more branches to prune below it. Keep the
    // ordinary borrowed traversal for simple fields or when room is scarce.
    let mut choices = shape.ssa.iter().filter(|i| matches!(i.op, Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) | Op::Select | Op::Lipschitz));
    let room = choices.nth(1).and_then(|_| Held::new(TAPE_BUDGET));
    let left = AtomicUsize::new(TAPE_BUDGET);
    let mut tree = room.as_ref().map(|_| Step::Root);
    let mut previous = None;
    let mut pass = |h| {
        let (grid, root) = root_for(lo, hi, h, 1);
        // The same origin, half the spacing and double the indices give
        // identical box endpoints. Otherwise restart without the tree.
        if previous.is_some_and(|old| old != (grid.h * 2.0, root.size / 2)) {
            tree = None;
        }
        previous = Some((grid.h, root.size));
        sums(shape, gs, moments, ctx, about(lo, hi), &grid, root, tree.as_mut(), &left)
    };
    let mut last = pass(h);
    let (mut spread, mut settled) = (None, last.sums.is_empty());
    let mut moved = vec![0.0; last.sums.len()];
    while !settled && last.sums[0].is_finite() && !(spread.is_some() && (last.cells[0] + last.cells[1]).saturating_mul(4) > PASS_CELLS) {
        let next = pass(h / 2.0);
        h /= 2.0;
        let s = 2.0 * (next.sums[0] - last.sums[0]).abs() / next.sums[0].abs();
        settled = next.cells == [0; 2] || (next.cells[0] > 0 && s <= a);
        moved = next.sums.iter().zip(&last.sums).map(|(a, b)| 2.0 * (a - b).abs()).collect();
        (last, spread) = (next, Some(if s.is_finite() { s } else { 0.0 }));
    }
    let region = (lo, hi);
    let (lo, hi) = known;
    for (k, x) in last.sums.iter_mut().enumerate() {
        *x = x.clamp(lo[k], hi[k]);
    }
    let why = (!settled).then(|| match last.cells[0] {
        0 => "no cell is proven full of material (a wall thinner than every cell), and the next halving would take over 2097152 cells".to_string(),
        _ => format!("a halving moved it over {}% of it, and the next would take over 2097152 cells", a * 50.0),
    });
    Measured { sums: last.sums, about: about(region.0, region.1), lo, hi, res: h, boxes: last.cells[0] + last.cells[1], settled, why, sampled: spread, moved }
}

fn full_integral(g: &Tape, ctx: &Ctx, grid: &Grid, c: Cell) -> (I, bool) {
    let b = grid.cell_box(c);
    let vol = box_volume(b);
    let plain = mul_o(vol, eval_interval(g, ctx, b, None));
    let (cent, d) = centred(g, ctx, b, vol);
    let linear = d.iter().all(|x| x.is_finite() && x.hi - x.lo <= 1e-9 * mag(*x));
    (intersect(plain, cent), linear)
}

fn add_at(gs: &[Option<&Tape>], moments: bool, ctx: &Ctx, o: V3, pts: &[V3; 8], w: &[f64; 8], vals: &mut Vec<f64>, out: &mut [f64]) {
    let mut k = 0;
    for (i, g) in gs.iter().enumerate() {
        eval_integrand(*g, ctx, pts, vals);
        let v = vals.as_slice();
        if i == 0 && moments {
            let s = moment_sums(pts, v, w, &[], o);
            for j in 0..10 {
                out[k + j] += s[j];
            }
            k += 10;
        } else {
            let mut sum = 0.0;
            for p in 0..8 {
                sum += v[p] * w[p];
            }
            out[k] += sum;
            k += 1;
        }
    }
}

fn sums(shape: &Arc<Tape>, gs: &[Option<&Tape>], moments: bool, ctx: &Ctx, o: V3, grid: &Grid, root: Cell, tree: Option<&mut Step>, left: &AtomicUsize) -> Sums {
    let n = gs.len() + if moments && !gs.is_empty() { 9 } else { 0 };
    let first = gs.first().copied().flatten();
    let gauss = |c: Cell, vals: &mut Vec<f64>, out: &mut [f64]| {
        let pts = gauss_points(grid.cell_box(c));
        add_at(gs, moments, ctx, o, &pts, &[(grid.h * c.size as f64).powi(3) / 8.0; 8], vals, out);
    };
    fn full(
        first: Option<&Tape>,
        ctx: &Ctx,
        grid: &Grid,
        c: Cell,
        n: usize,
        gauss: &(dyn Fn(Cell, &mut Vec<f64>, &mut [f64]) + Sync),
        count: &mut [usize; 2],
        out: &mut [f64],
        vals: &mut Vec<f64>,
    ) {
        if let Some(r) = first
            && c.size > 1
        {
            let (b, linear) = full_integral(r, ctx, grid, c);
            if !linear && !(b.hi - b.lo <= super::ACCURACY * mag(b)) {
                let halves: Vec<([usize; 2], Vec<f64>)> = c
                    .children()
                    .par_iter()
                    .map(|&k| {
                        let mut c_acc = [0; 2];
                        let mut s_acc = vec![0.0; n];
                        let mut v = Vec::new();
                        full(first, ctx, grid, k, n, gauss, &mut c_acc, &mut s_acc, &mut v);
                        (c_acc, s_acc)
                    })
                    .collect();
                for (m, x) in halves {
                    count[0] += m[0];
                    count[1] += m[1];
                    for (a, b) in out.iter_mut().zip(&x) {
                        *a += *b;
                    }
                }
                return;
            }
        }
        count[0] += 1;
        gauss(c, vals, out);
    }
    fn descend_into(
        tape: &Arc<Tape>,
        saved: Option<&mut Step>,
        left: &AtomicUsize,
        gs: &[Option<&Tape>],
        moments: bool,
        first: Option<&Tape>,
        ctx: &Ctx,
        grid: &Grid,
        o: V3,
        n: usize,
        cell: Cell,
        gauss: &(dyn Fn(Cell, &mut Vec<f64>, &mut [f64]) + Sync),
        count: &mut [usize; 2],
        out: &mut [f64],
    ) {
        if !grid.meets(cell) {
            return;
        }
        let mut local;
        let step = match saved {
            Some(step) if !matches!(step, Step::Check | Step::Root) => step,
            slot => {
                let b = grid.cell_box(cell);
                local = with_cell_scratch(|sc| {
                    sc.ch.clear();
                    sc.ch.resize(tape.len(), BOTH);
                    let r = eval_interval_in(tape, ctx, b, Some(&mut sc.ch), &mut sc.slots);
                    if r.clear_of_surface() {
                        return Step::Skip;
                    }
                    if r.all_inside() {
                        return Step::Full;
                    }
                    if cell.size <= 1 {
                        let any_pick = sc.ch.iter().any(|&c| c != BOTH);
                        let picked = if any_pick {
                            let kept = tape.live_into(&sc.ch, &mut sc.live);
                            (kept < tape.len()).then_some((sc.ch.as_slice(), sc.live.as_slice()))
                        } else {
                            None
                        };
                        let pts = box_samples_2(b);
                        eval_grads_at_live_in(tape, ctx, &pts, &[tape.len() - 1], picked, &mut sc.grads);
                        let sides = grid.cell_sides(cell);
                        let vol = (sides[0] * sides[1] * sides[2]) / 8.0;
                        let s = sides.map(|x| x * 0.5);
                        let w: [f64; 8] = std::array::from_fn(|p| occupancy(&sc.grads[p], s) * vol);
                        count[1] += 1;
                        add_at(gs, moments, ctx, o, &pts, &w, &mut sc.vals, out);
                        return Step::Check;
                    }
                    let sub = tape.narrowed(&sc.ch);
                    // Below the root, stop building the tree as soon as the
                    // field stops shrinking. Its whole subtree then borrows sub.
                    if slot.is_some()
                        && (matches!(slot, Some(Step::Root)) || !Arc::ptr_eq(tape, &sub))
                        && left.try_update(Relaxed, Relaxed, |n| n.checked_sub(size_of::<Split>() + size_of::<Tape>() + sub.bytes())).is_ok()
                    {
                        return Step::Split(Box::new(Split { tape: Some(sub), children: Default::default() }));
                    }
                    Step::Borrow(sub)
                });
                // An unreserved field lasts only for this descent.
                if let Some(p) = slot
                    && !matches!(local, Step::Borrow(_))
                {
                    *p = local;
                    p
                } else {
                    &mut local
                }
            }
        };
        let (sub, split) = match step {
            Step::Skip | Step::Check => return,
            Step::Root => unreachable!(),
            Step::Full => return with_cell_scratch(|sc| full(first, ctx, grid, cell, n, gauss, count, out, &mut sc.vals)),
            Step::Borrow(t) => (&*t, None),
            Step::Split(s) => {
                let sub = s.tape.as_ref().unwrap_or(tape);
                (sub, Some(&mut s.children))
            }
        };
        // Preserve the summation order, including the last eight samples.
        if cell.size <= 2 {
            for k in cell.children() {
                descend_into(sub, None, left, gs, moments, first, ctx, grid, o, n, k, gauss, count, out);
            }
        } else {
            let child = |node: Option<&mut Step>, k| {
                let mut c_acc = [0; 2];
                let mut s_acc = vec![0.0; n];
                descend_into(sub, node, left, gs, moments, first, ctx, grid, o, n, k, gauss, &mut c_acc, &mut s_acc);
                (c_acc, s_acc)
            };
            let parts: Vec<([usize; 2], Vec<f64>)> = match split {
                Some(nodes) => nodes.par_iter_mut().zip(cell.children()).map(|(p, k)| child(Some(p), k)).collect(),
                None => cell.children().par_iter().map(|&k| child(None, k)).collect(),
            };
            for (m, x) in parts {
                count[0] += m[0];
                count[1] += m[1];
                for (a, b) in out.iter_mut().zip(&x) {
                    *a += *b;
                }
            }
            if let Step::Split(s) = step
                && let Some(t) = &s.tape
                && !s.children.iter().any(|p| matches!(p, Step::Check))
            {
                left.fetch_add(size_of::<Tape>() + t.bytes(), Relaxed);
                s.tape = None;
            }
        }
    }
    let mut cells = [0; 2];
    let mut sums = vec![0.0; n];
    descend_into(shape, tree, left, gs, moments, first, ctx, grid, o, n, root, &gauss, &mut cells, &mut sums);
    Sums { sums, cells }
}

#[test]
fn partial_refinement_matches_fresh_density_and_moments() {
    use ink_core::graph::{UnOp, Var};

    let mut b = crate::test_fields::B::new();
    let xyz = [Var::X, Var::Y, Var::Z].map(|v| b.v(v));
    let thread = b.thread_iso(xyz, 2.0, 0.25);
    let bounds = b.cuboid([0.0; 3], [1.0; 3]);
    let f = b.bin(BinOp::Max, thread, bounds);
    let shape = Arc::new(b.tape(f));
    let x2 = b.un(UnOp::Square, xyz[0]);
    let rho = b.tape(x2);
    let ctx = Ctx::new(0.0, vec![]);
    let (lo, hi) = ([-1.07, -1.03, -0.98], [1.02, 1.13, 1.09]);
    let mut tree = Step::Root;
    let left = AtomicUsize::new(32 << 10);
    for h in [0.2837, 0.14185, 0.070925] {
        let (grid, root) = root_for(lo, hi, h, 1);
        let pass = |saved| sums(&shape, &[Some(&rho), None], true, &ctx, about(lo, hi), &grid, root, saved, &left);
        let fresh = pass(None);
        let reused = pass(Some(&mut tree));
        assert_eq!(fresh.cells, reused.cells);
        assert_eq!(fresh.sums, reused.sums);
    }
    assert!(matches!(tree, Step::Split(s) if s.children.iter().any(|p| matches!(p, Step::Check))));
}
