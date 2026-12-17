use super::ask::Ask;
use super::land::find;
use super::sort::falls;
use super::{Kind, Leaf};
use crate::octree::{Cell, Grid};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_interval_grad_every};
use ink_core::graph::{BinOp, UnOp};
use ink_core::interval::{G, I};
use ink_core::tape::{BOTH, Op, Tape};
use rayon::prelude::*;
use std::collections::HashMap;

pub(super) fn bridges(
    ask: &Ask,
    ctx: &Ctx,
    grid: &Grid,
    leaves: &[Leaf],
    group: &mut [usize],
    sets: &[usize],
    at: &(dyn Fn([i64; 3]) -> Option<usize> + Sync),
    between: &[(usize, &[usize])],
    next: &[Option<Vec<usize>>],
) -> Vec<(usize, usize)> {
    let n = leaves.len();
    let outside = find(group, n);
    let root: Vec<usize> = (0..n).map(|i| if leaves[i].kind == Kind::Air { find(group, i) } else { usize::MAX }).collect();
    let mut of: HashMap<usize, (Vec<usize>, Vec<usize>)> = HashMap::new();
    let mut in_set = HashMap::from([(sets[n], Some(outside))]);
    for i in (0..n).filter(|&i| root[i] != usize::MAX) {
        if root[i] != outside {
            of.entry(root[i]).or_default().0.push(i);
        }
        let g = in_set.entry(sets[i]).or_insert(Some(root[i]));
        if *g != Some(root[i]) {
            *g = None;
        }
    }
    for &(i, landing) in between {
        let mut rs: Vec<usize> = landing.iter().map(|&a| find(group, a)).filter(|&r| r != outside).collect();
        rs.sort_unstable();
        rs.dedup();
        for r in rs {
            if let Some(e) = of.get_mut(&r) {
                e.1.push(i);
            }
        }
    }
    let mut of: Vec<(usize, (Vec<usize>, Vec<usize>))> = of.into_iter().filter(|(_, (cells, _))| in_set[&sets[cells[0]]].is_none()).collect();
    of.sort_unstable_by_key(|g| g.0);
    let around = |i: usize| -> Vec<usize> {
        let c = leaves[i].cell;
        let mut out: Vec<usize> = next[i].iter().flatten().copied().filter(|&j| j < n && root[j] != usize::MAX).collect();
        for m in [1i64, 2, 4, 8] {
            for o in 0..27 {
                let d: [i64; 3] = [o % 3 - 1, o / 3 % 3 - 1, o / 9 - 1];
                let p: [i64; 3] = std::array::from_fn(|k| c.i[k] + d[k] * m * c.size + c.size / 2);
                if let Some(j) = at(p).filter(|&j| root[j] != usize::MAX && !out.contains(&j)) {
                    out.push(j);
                }
            }
        }
        out
    };
    of.par_iter_mut()
        .filter_map(|(r, (cells, seams))| {
            cells.sort_by_key(|&i| (std::cmp::Reverse(leaves[i].cell.size), i));
            [&cells[..], &seams[..]].into_iter().find_map(|seeds| {
                let mut tries = 0;
                for &s in seeds.iter().take(BRIDGE_CELLS) {
                    let near = around(s);
                    let mine: Vec<usize> = if root[s] == *r { vec![s] } else { near.iter().copied().filter(|&j| root[j] == *r).take(4).collect() };
                    for &j in near.iter().filter(|&&j| root[j] != *r) {
                        for &i in mine.iter().filter(|&&i| sets[i] == sets[j]) {
                            if air_between(ask, ctx, centre(grid, leaves[i].cell), centre(grid, leaves[j].cell)) {
                                return Some((i, j));
                            }
                            tries += 1;
                            if tries == BRIDGE_TRIES {
                                return None;
                            }
                        }
                    }
                }
                None
            })
        })
        .collect()
}

const BRIDGE_CELLS: usize = 16;
const BRIDGE_TRIES: usize = 64;
const BRIDGE_PIECES: usize = 512;

/// Split at `simplest` floats, so the pieces each side of a face flush with another are each bounded by their side.
/// A piece the field is at least 0 along is air where no 0 on it lies along faces placed flush (inside, the shape
/// either side): shown clear of the surface, on a box of some volume to one side of it, or by the field rising along
/// it.
fn air_between(ask: &Ask, ctx: &Ctx, a: V3, b: V3) -> bool {
    let span = |p: V3, q: V3| std::array::from_fn(|k| I::new(p[k].min(q[k]), p[k].max(q[k])));
    let widen = |x: I| {
        let d = x.lo.abs().max(x.hi.abs()).max(1.0) * f64::EPSILON;
        I::new(x.lo - d, x.hi + d)
    };
    let mut ch = vec![BOTH; ask.whole.len()];
    // Widened every way, so each piece's box, widened where flat, lies in it.
    let r = eval_interval(&ask.whole, ctx, span(a, b).map(widen), Some(&mut ch));
    if ask.full(r) {
        return true;
    }
    if r.all_inside() {
        return false;
    }
    let t = ask.whole.narrowed(&ch);
    let mut budget = BRIDGE_PIECES;
    let mut pieces = vec![(a, b)];
    while let Some((p, q)) = pieces.pop() {
        let bx = span(p, q);
        let r = eval_interval(&t, ctx, bx, None);
        // A box of some volume at least 0 over is air throughout; one flat across an axis is widened a float to
        // either side of it.
        let flat: Vec<usize> = (0..3).filter(|&k| bx[k].lo == bx[k].hi).collect();
        let beside = |sides: usize| {
            let mut b = bx;
            for (j, &k) in flat.iter().enumerate() {
                let w = widen(b[k]);
                b[k] = if sides >> j & 1 == 1 { I::new(b[k].lo, w.hi) } else { I::new(w.lo, b[k].hi) };
            }
            eval_interval(&t, ctx, b, None).none_inside()
        };
        // A path along zeros may cross between two solids at a point or
        // an edge. Require a strictly interior bridge for material.
        if r.clear_of_surface()
            || !ask.material && r.none_inside() && (flat.is_empty() || (0..1 << flat.len()).any(beside) || rises(&t, ctx, bx, std::array::from_fn(|k| q[k] - p[k])))
        {
            continue;
        }
        if r.all_inside() || budget == 0 {
            return false;
        }
        budget -= 1;
        let m: V3 = std::array::from_fn(|k| simplest(bx[k]));
        if m == p || m == q || !eval_interval(&t, ctx, m.map(I::point), None).none_inside() {
            return false;
        }
        pieces.extend([(p, m), (m, q)]);
    }
    true
}

/// The field is above 0 all along the segment from `p` by `d` but maybe at its ends, so a 0 there has air beside it.
fn rises(t: &Tape, ctx: &Ctx, b: [I; 3], d: V3) -> bool {
    let mut seen = vec![[None; 2]; t.len()];
    above(t, &eval_interval_grad_every(t, ctx, b), &mut seen, t.len() - 1, 1.0, d)
}

/// Value `i`, read with sign `s`: above 0 over the box, or at least 0 and rising or falling all along `d` (0 at one
/// end at most), or so by its max's or min's pieces. Each value and sign is read once, however often it is shared.
fn above(t: &Tape, every: &[G], seen: &mut [[Option<bool>; 2]], i: usize, s: f64, d: V3) -> bool {
    if let Some(known) = seen[i][(s > 0.0) as usize] {
        return known;
    }
    let (g, ins) = (&every[i], t.ssa[i]);
    let lo = if s > 0.0 { g.v.lo } else { -g.v.hi };
    let along = falls(g, s, d);
    let (a, b) = (ins.a as usize, ins.b as usize);
    let shown = lo > 0.0
        || (lo >= 0.0 && (along.lo > 0.0 || along.hi < 0.0))
        || match ins.op {
            Op::Bin(BinOp::Max | BinOp::Emax) if s > 0.0 => above(t, every, seen, a, s, d) || above(t, every, seen, b, s, d),
            Op::Bin(BinOp::Min) if s < 0.0 => above(t, every, seen, a, s, d) || above(t, every, seen, b, s, d),
            Op::Bin(BinOp::Min | BinOp::Max | BinOp::Emax) => above(t, every, seen, a, s, d) && above(t, every, seen, b, s, d),
            Op::Un(UnOp::Neg) => above(t, every, seen, a, -s, d),
            Op::Tag(_) => above(t, every, seen, a, s, d),
            _ => false,
        };
    seen[i][(s > 0.0) as usize] = Some(shown);
    shown
}

/// Between two floats with others between them, it lies strictly between them.
fn simplest(x: I) -> f64 {
    let w = x.hi - x.lo;
    let (lo, hi) = (x.lo + 0.25 * w, x.hi - 0.25 * w);
    if !(hi > lo) {
        return if x.lo == x.hi { x.lo } else { x.mid() };
    }
    let step = 2f64.powi((hi - lo).log2().floor() as i32);
    let s = (lo / step).ceil() * step;
    if s >= lo && s <= hi { s } else { x.mid() }
}

pub(super) fn centre(grid: &Grid, c: Cell) -> V3 {
    let (lo, hi) = grid.cell_bounds(c);
    std::array::from_fn(|k| 0.5 * (lo[k] + hi[k]))
}
