use super::{Cell, Grid, root_for};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval, eval_points};
use ink_core::interval::I;
use ink_core::tape::{BOTH, Tape};
use rayon::prelude::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub fn descend<R, FL, FF>(tape: &Arc<Tape>, ctx: &Ctx, grid: &Grid, cell: Cell, leaf: i64, on_leaf: &FL, on_full: &FF) -> Vec<R>
where
    R: Send,
    FL: Fn(&Arc<Tape>, Cell) -> Option<R> + Sync,
    FF: Fn(&Arc<Tape>, Cell) -> Option<R> + Sync,
{
    descend_go(tape, ctx, grid, cell, leaf, 0.0, &|| true, on_leaf, on_full)
}

pub fn descend_padded<R, FL, FF>(tape: &Arc<Tape>, ctx: &Ctx, grid: &Grid, cell: Cell, leaf: i64, pad: f64, on_leaf: &FL, on_full: &FF) -> Vec<R>
where
    R: Send,
    FL: Fn(&Arc<Tape>, Cell) -> Option<R> + Sync,
    FF: Fn(&Arc<Tape>, Cell) -> Option<R> + Sync,
{
    descend_go(tape, ctx, grid, cell, leaf, pad, &|| true, on_leaf, on_full)
}

fn descend_go<R, FL, FF>(tape: &Arc<Tape>, ctx: &Ctx, grid: &Grid, cell: Cell, leaf: i64, pad: f64, go: &(dyn Fn() -> bool + Sync), on_leaf: &FL, on_full: &FF) -> Vec<R>
where
    R: Send,
    FL: Fn(&Arc<Tape>, Cell) -> Option<R> + Sync,
    FF: Fn(&Arc<Tape>, Cell) -> Option<R> + Sync,
{
    if !grid.meets(cell) || !go() {
        return Vec::new();
    }
    let mut ch = vec![BOTH; tape.len()];
    let mut b = grid.cell_box(cell);
    if pad > 0.0 {
        let g = pad * grid.h;
        b = b.map(|i| I::new(i.lo - g, i.hi + g));
    }
    let r = eval_interval(tape, ctx, b, Some(&mut ch));
    // A cell whose minimum is exactly 0 may hold surface on a face.
    if r.clear_of_surface() {
        return Vec::new();
    }
    if r.all_inside() {
        return on_full(tape, cell).into_iter().collect();
    }
    let sub = tape.narrowed(&ch);
    if cell.size <= leaf {
        return on_leaf(&sub, cell).into_iter().collect();
    }
    let parts: Vec<Vec<R>> = cell.children().par_iter().map(|k| descend_go(&sub, ctx, grid, *k, leaf, pad, go, on_leaf, on_full)).collect();
    parts.into_iter().flatten().collect()
}

pub fn grid_inside(tape: &Arc<Tape>, ctx: &Ctx, origin: V3, h: f64, dims: [usize; 3]) -> Option<(Vec<bool>, usize)> {
    const LEAF: i64 = 8;
    let top: V3 = std::array::from_fn(|a| origin[a] + h * (dims[a].max(1) - 1) as f64);
    let (root, cell) = root_for(origin, top, h, LEAF);
    let grid = Grid { clip: (origin, top), ..root };
    let points = |c: Cell| -> Vec<usize> {
        let r: [std::ops::RangeInclusive<usize>; 3] = std::array::from_fn(|a| c.i[a] as usize..=((c.i[a] + c.size) as usize).min(dims[a] - 1));
        let mut out = Vec::new();
        for k in r[2].clone() {
            for j in r[1].clone() {
                for i in r[0].clone() {
                    out.push(ink_core::grid::index([i, j, k], dims));
                }
            }
        }
        out
    };
    let evaluated = AtomicUsize::new(0);
    let leaf = |t: &Arc<Tape>, c: Cell| -> Option<Vec<usize>> {
        let idx = points(c);
        let pts: Vec<V3> = idx.iter().map(|&n| grid.pos(ink_core::grid::ijk(n, dims).map(|v| v as i64))).collect();
        let mut vals = Vec::new();
        eval_points(t, ctx, &pts, &mut vals);
        evaluated.fetch_add(pts.len(), Relaxed);
        Some(idx.into_iter().zip(vals).filter(|(_, v)| ink_core::sign::inside(*v)).map(|(n, _)| n).collect())
    };
    let full = |_: &Arc<Tape>, c: Cell| Some(points(c));
    let mut inside = vec![false; dims.iter().product()];
    if dims.iter().all(|&d| d > 0) {
        for n in descend_go(tape, ctx, &grid, cell, LEAF, 0.0, &|| !crate::stop::reached(), &leaf, &full).into_iter().flatten() {
            inside[n] = true;
        }
    }
    (!crate::stop::reached()).then(|| (inside, evaluated.into_inner()))
}
