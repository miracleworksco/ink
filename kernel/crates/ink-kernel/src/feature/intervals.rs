use ink_core::eval::{Ctx, eval_interval};
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use rayon::prelude::*;
use std::sync::Arc;

/// Each box's bounds read on the tape simplified over an octree cell holding it: the same bounds,
/// but a long tape is read whole only near the root.
pub fn intervals_over(tape: &Arc<Tape>, ctx: &Ctx, boxes: &[[I; 3]]) -> Vec<I> {
    let out: Vec<_> = boxes.iter().map(|_| std::sync::OnceLock::new()).collect();
    interval_visit(tape, ctx, boxes, &|| false, &|i, v| {
        out[i].set(v).unwrap();
    });
    out.into_iter().map(|v| v.into_inner().unwrap()).collect()
}

pub(super) fn interval_visit(tape: &Arc<Tape>, ctx: &Ctx, boxes: &[[I; 3]], done: &(impl Fn() -> bool + Sync), visit: &(impl Fn(usize, I) + Sync)) {
    fn split(tape: &Arc<Tape>, ctx: &Ctx, boxes: &[[I; 3]], cell: [I; 3], idx: Vec<usize>, done: &(impl Fn() -> bool + Sync), visit: &(impl Fn(usize, I) + Sync)) {
        if done() {
            return;
        }
        let mut ch = vec![BOTH; tape.len()];
        counted(tape);
        eval_interval(tape, ctx, cell, Some(&mut ch));
        let sub = tape.narrowed(&ch);
        let mid = cell.map(|x| x.mid());
        let cut: [bool; 3] = std::array::from_fn(|a| {
            let widest = idx.iter().map(|&i| boxes[i][a].hi - boxes[i][a].lo).fold(0.0, f64::max);
            cell[a].hi - cell[a].lo > 2.0 * widest && cell[a].lo < mid[a] && mid[a] < cell[a].hi
        });
        let octant = |b: &[I; 3]| -> Option<usize> {
            if !cut.iter().any(|&c| c) {
                return None;
            }
            (0..3).filter(|&a| cut[a]).try_fold(0, |o, a| {
                if b[a].hi <= mid[a] {
                    Some(o)
                } else if b[a].lo >= mid[a] {
                    Some(o | 1 << a)
                } else {
                    None
                }
            })
        };
        let mut parts: Vec<Vec<usize>> = vec![Vec::new(); 8];
        let mut here = Vec::new();
        for i in idx {
            match octant(&boxes[i]) {
                Some(o) => parts[o].push(i),
                None => here.push(i),
            }
        }
        for p in parts.iter_mut().filter(|p| p.len() == 1) {
            here.append(p);
        }
        parts.into_par_iter().enumerate().filter(|(_, p)| !p.is_empty()).for_each(|(o, p)| {
            let c: [I; 3] = std::array::from_fn(|a| match (cut[a], o >> a & 1) {
                (false, _) => cell[a],
                (true, 0) => I::new(cell[a].lo, mid[a]),
                _ => I::new(mid[a], cell[a].hi),
            });
            split(&sub, ctx, boxes, c, p, done, visit);
        });
        let read = |&i: &usize| {
            if !done() {
                counted(&sub);
                visit(i, eval_interval(&sub, ctx, boxes[i], None));
            }
        };
        if sub.len() >= 4096 {
            here.par_iter().for_each(read);
        } else {
            here.iter().for_each(read);
        }
    }
    if !boxes.is_empty() {
        let cell: [I; 3] = std::array::from_fn(|a| boxes.iter().map(|b| b[a]).reduce(|x, y| I::new(x.lo.min(y.lo), x.hi.max(y.hi))).unwrap());
        split(tape, ctx, boxes, cell, (0..boxes.len()).collect(), done, visit);
    }
}

#[cfg(test)]
thread_local!(pub(super) static READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn counted(_tape: &Tape) {
    #[cfg(test)]
    READ.with(|r| r.set(r.get() + _tape.len()));
}
