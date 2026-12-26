//! Cells classified on the grid, then split where a feature (material, air, or a property step)
//! is thinner than THIN cells across, to MAX_DEPTH; one still left decides no claim.
//! An oblique or curved material interface errs independent of cell size, so its claims stay unknown.

mod refine;
#[cfg(test)]
mod tests;

use crate::cells::{AIR, ALL, K, MATERIAL, MAX_DEPTH, MIN_FRACTION, PROPERTY, SLAB, THIN, cell_box, place, sample_chords};
use crate::element::sample_xi;
use crate::eval::{Ctx, eval_interval, eval_points};
use crate::occupancy::{Classified, SECANT_STEPS, at_xi, center};
use crate::octree::{Cell, descend};
use crate::slivers::{Found, material_at, material_found};
use crate::tape::Tape;
use crate::{Boundary, Refinement, RegionSel};
use crate::{memory, slivers};
use ink_core::{V3, eval, interval, v3};
use ink_kernel::mesh::find;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::mem::size_of_val;
use std::sync::Arc;

use super::parted::{barriers, hold_pieces, partable};
use super::study::Study;
use super::{SolveError, halt};
pub(super) use refine::{child_tape, refine};

/// The cells, sorted; whether the memory warning was said; missed material that changes how
/// the part connects (`slivers`); else where the walk took missed material as the part's own.
pub(super) fn classify(st: &Study) -> Result<(Vec<Classified>, bool, Option<(V3, String)>, CellMisses), SolveError> {
    let Study { s, ctx, h, ref grid, root, .. } = *st;
    enum LeafKind {
        Empty,
        Full(Cell),
        Cut(Vec<Classified>),
    }
    enum Out {
        Block(Cell),
        Leaf {
            idx: [i64; 3],
            kind: LeafKind,
            material: u64,
            walk: Option<(V3, [interval::I; 3], Arc<Tape>, Option<(bool, [interval::I; 3], [i8; 3])>)>,
            absent: Option<(V3, bool)>,
            apart: Vec<V3>,
        },
    }
    let leaf = |t: &Arc<Tape>, c: Cell| {
        if !st.in_grid(c.i) || ink_kernel::stop::reached() {
            return None;
        }
        let ctr = center(grid, c.i);
        let (pts, occ, material, raw_grads, cell_mono) = st.sampled_with_grads(t, ctr, h);
        let told = st.uncounted(t, h, &pts, &occ);
        let absent = unread(&told);
        let apart = told.apart;
        let walk = (material != u64::MAX || occ.iter().any(|o| o.0 < 1.0)).then(|| (ctr, grid.cell_box(c), t.clone(), cell_mono));
        let kind = if material == 0 {
            LeafKind::Empty
        } else if occ.iter().all(|&(o, _, _)| o == 1.0) {
            // Every sample whole is a full cell: intervals cannot prove one whose side lies on the
            // face (the field reaches 0 there), and cut-cell moments would only approximate it.
            LeafKind::Full(c)
        } else {
            LeafKind::Cut(with_property(st, st.pieces_of_with_grads(t, c.i, 0, [0; 3], h, &pts, &occ, material, raw_grads.as_deref()), ctr, h, 0))
        };
        if matches!(kind, LeafKind::Empty) && walk.is_none() && absent.is_none() && apart.is_empty() {
            return None;
        }
        Some(Out::Leaf { idx: c.i, kind, material, walk, absent, apart })
    };

    // Pause the same octree descent at 8³ blocks. Count the solid interior before
    // allocating the mesh, then sample boundary blocks in bounded batches. Resume
    // at the children with the parent's narrowed tape, exactly as descend does.
    let frontier = descend(&s.shape, ctx, grid, root, 8, &|t, c| Some((c, Some(t.clone()))), &|_, c| Some((c, None)));
    halt()?;
    let interior: f64 = frontier.iter().filter(|(_, t)| t.is_none()).map(|(c, _)| c.size.pow(3) as f64).sum();
    st.budget.check(s, memory::Cells { full: interior, cut: 0.0, surface: 0.0 })?;
    let mut counts = memory::Cells { full: 0.0, cut: 0.0, surface: 0.0 };
    let block = |_: &Arc<Tape>, c| Some(Out::Block(c));
    let resume = |(c, t): &(Cell, Option<Arc<Tape>>)| {
        let Some(t) = t else { return vec![Out::Block(*c)] };
        if c.size == 1 {
            return leaf(t, *c).into_iter().collect();
        }
        c.children().into_par_iter().flat_map_iter(|child| descend(t, ctx, grid, child, 1, &leaf, &block)).collect()
    };

    let use_flat = st.total_cells <= 8_000_000;
    let mut flat_masks: Vec<u64> = if use_flat { vec![0u64; st.total_cells as usize] } else { Vec::new() };
    let mut masks: std::collections::HashMap<[i64; 3], u64> = std::collections::HashMap::new();
    let mut to_walk: Vec<([i64; 3], V3, [interval::I; 3], Arc<Tape>, Option<(bool, [interval::I; 3], [i8; 3])>)> = Vec::new();
    let mut absent_list: Vec<(([i64; 3], u8, [u16; 3]), (V3, bool))> = Vec::new();
    let mut apart_list: Vec<V3> = Vec::new();
    let mut classified: Vec<Classified> = Vec::new();
    let mut blocks: Vec<Cell> = Vec::new();
    for batch in frontier.chunks(128) {
        let out: Vec<Out> = batch.par_iter().flat_map_iter(resume).collect();
        halt()?;
        for o in out {
            match o {
                Out::Block(b) => {
                    counts.full += b.size.pow(3) as f64;
                    if use_flat {
                        let x0 = b.i[0].max(0);
                        let x1 = (b.i[0] + b.size).min(st.dims[0]);
                        let y0 = b.i[1].max(0);
                        let y1 = (b.i[1] + b.size).min(st.dims[1]);
                        let z0 = b.i[2].max(0);
                        let z1 = (b.i[2] + b.size).min(st.dims[2]);
                        for z in z0..z1 {
                            for y in y0..y1 {
                                let row = st.lin([x0, y, z]);
                                flat_masks[row..row + (x1 - x0) as usize].fill(u64::MAX);
                            }
                        }
                    }
                    blocks.push(b);
                }
                Out::Leaf { idx, kind, material, walk, absent, apart } => {
                    if let Some(p) = absent {
                        absent_list.push(((idx, 0, [0; 3]), p));
                    }
                    if !apart.is_empty() {
                        apart_list.extend(apart);
                    }
                    if let Some((ctr, bx, t, mono)) = walk {
                        to_walk.push((idx, ctr, bx, t, mono));
                    }
                    if material != 0 {
                        if use_flat {
                            if st.in_grid(idx) {
                                flat_masks[st.lin(idx)] = material;
                            }
                        } else {
                            masks.insert(idx, material);
                        }
                    }
                    match kind {
                        LeafKind::Empty => {}
                        LeafKind::Full(c) => {
                            counts.full += 1.0;
                            if use_flat && st.in_grid(c.i) {
                                flat_masks[st.lin(c.i)] = u64::MAX;
                            }
                            blocks.push(c);
                        }
                        LeafKind::Cut(c) => {
                            counts.cut += c.iter().filter(|c| c.frac >= MIN_FRACTION).count() as f64;
                            classified.extend(c);
                        }
                    }
                }
            }
        }
        counts.surface = counts.cut;
        let scratch = size_of_val(to_walk.as_slice()) + size_of_val(classified.as_slice()) + size_of_val(apart_list.as_slice()) + size_of_val(absent_list.as_slice());
        st.budget.meshing(s, counts, scratch)?;
    }
    drop(frontier);
    let full: std::collections::HashMap<[i64; 3], i64> = if !use_flat { blocks.iter().map(|b| (b.i, b.size)).collect() } else { std::collections::HashMap::new() };
    let sizes: Vec<i64> = if !use_flat { full.values().copied().collect::<std::collections::BTreeSet<_>>().into_iter().collect() } else { Vec::new() };
    let in_full = |i: [i64; 3]| sizes.iter().any(|&z| full.get(&i.map(|v| v - v.rem_euclid(z))).is_some_and(|&b| b == z));
    let seen = |i: [i64; 3]| {
        if use_flat { st.in_grid(i) && flat_masks[st.lin(i)] != 0 } else { masks.contains_key(&i) || in_full(i) }
    };
    let cell_bits = |c: [i64; 3]| {
        if use_flat { if st.in_grid(c) { flat_masks[st.lin(c)] } else { 0 } } else { masks.get(&c).copied().unwrap_or(if in_full(c) { u64::MAX } else { 0 }) }
    };
    let lat =
        slivers::Lattice { o: center(grid, [0; 3]).map(|v| v - 0.5 * h), s: h / 4.0, cell: &cell_bits, shape: &s.shape, local: Some(&st.local), planes: slivers::Planes::new() };
    // Grid order, not descent order: what is said is the same on any number of threads.
    to_walk.sort_unstable_by_key(|w| w.0);
    let walk = |(i, ctr, cell, t, mono): &([i64; 3], V3, [interval::I; 3], Arc<Tape>, Option<(bool, [interval::I; 3], [i8; 3])>), on: bool| {
        slivers::missed_in_cell_with_monotone(t, ctx, *i, *ctr, *cell, h, &lat, on, *mono)
    };
    let walked = to_walk.par_iter().map(|w| halt().map(|()| walk(w, false))).collect::<Result<Vec<_>, _>>()?;
    let missed: Vec<([i64; 3], V3)> = to_walk.iter().zip(&walked).filter_map(|(w, m)| m.found.first().map(|&at| (w.0, at))).collect();
    let missed_at = slivers::changes_connection(missed, &seen).map(|(_, at, what)| (at, what));
    // A find sorted as a tip ended its cell's walk, so that cell is walked again past all it finds.
    let taken: Vec<V3> = if missed_at.is_some() {
        Vec::new()
    } else {
        let all = |m: slivers::Missed| m.found.into_iter().chain(m.joined);
        to_walk
            .par_iter()
            .zip(walked)
            .take_any_while(|_| !ink_kernel::stop::reached())
            .flat_map_iter(|(w, m)| if m.found.is_empty() { all(m) } else { all(walk(w, true)) })
            .collect()
    };
    halt()?;
    drop(to_walk);
    let said = memory::warn(s, h, counts, false);
    let full: Vec<Classified> = blocks
        .par_iter()
        .take_any_while(|_| !ink_kernel::stop::reached())
        .flat_map_iter(|b| {
            let mut v = Vec::new();
            for z in 0..b.size {
                for y in 0..b.size {
                    for x in 0..b.size {
                        let idx = [b.i[0] + x, b.i[1] + y, b.i[2] + z];
                        if st.in_grid(idx) {
                            v.push((idx, [0; 3], center(grid, idx)));
                        }
                    }
                }
            }
            whole_cells(st, &v, h, 0)
        })
        .collect();
    halt()?;
    classified.extend(full);
    classified.par_sort_unstable_by_key(|c| st.order(c));
    Ok((classified, said, missed_at, CellMisses { taken, branches: absent_list.into_iter().collect(), apart: sorted(apart_list) }))
}

/// The fields `classify`'s descent hands the grid cells `wanted`, each narrowed to its cell: what
/// their cut pieces keep as their own (`settle::kept` reads kept cells back with them).
pub(super) fn leaf_tapes(st: &Study, wanted: &std::collections::HashSet<[i64; 3]>) -> std::collections::HashMap<[i64; 3], Arc<Tape>> {
    let Study { s, ctx, ref grid, root, .. } = *st;
    descend(&s.shape, ctx, grid, root, 1, &|t: &Arc<Tape>, c| wanted.contains(&c.i).then(|| (c.i, t.clone())), &|_: &Arc<Tape>, _| None).into_iter().collect()
}

/// Cut pieces carry the cell's property flags; an unconfirmed piece never counts its property resolved.
fn with_property(st: &Study, mut kept: Vec<Classified>, ctr: V3, size: f64, level: u8) -> Vec<Classified> {
    let (thin, resolved) = st.property(ctr, size, level);
    for k in &mut kept {
        k.thin |= thin;
        k.resolved |= if k.unconfirmed_material { resolved & !PROPERTY } else { resolved };
    }
    kept
}

fn whole_cells(st: &Study, cells: &[([i64; 3], [u16; 3], V3)], size: f64, level: u8) -> Vec<Classified> {
    let pts: Vec<V3> = cells.iter().map(|c| c.2).collect();
    let measured = st.full_cells(&pts, size);
    cells
        .iter()
        .zip(st.coef_at(&pts).into_iter().zip(st.nu_at(&pts)))
        .zip(measured)
        .map(|(((idx, sub, ctr), (coef, nu)), (thin, resolved, thinnest))| {
            let (pt, pr) = st.property(*ctr, size, level);
            Classified {
                idx: *idx,
                frac: 1.0,
                coef,
                nu,
                moments: None,
                tape: None,
                mask: ALL,
                partial: 0,
                thin: thin | pt,
                resolved: resolved | pr,
                unconfirmed_material: false,
                level,
                sub: *sub,
                thinnest,
                lam: None,
                gap: None,
            }
        })
        .collect()
}

pub(super) fn key(c: &Classified) -> ([i64; 3], u8, [u16; 3]) {
    (c.idx, c.level, c.sub)
}

/// By cell: where its samples leave a layer out (true), or where the field's bounds are sure of
/// material no reading follows and no point of it was found.
type BranchMisses = BTreeMap<([i64; 3], u8, [u16; 3]), (V3, bool)>;

fn unread(told: &crate::uncounted::Told) -> Option<(V3, bool)> {
    told.layer.map(|p| (p, true)).or(told.unsettled.map(|p| (p, false)))
}

pub(super) struct CellMisses {
    pub(super) taken: Vec<V3>,
    pub(super) branches: BranchMisses,
    /// Points of material no reading of its sample's follows (`uncounted::Told::apart`).
    pub(super) apart: Vec<V3>,
}

/// In an order no thread's turn decides.
fn sorted(mut at: Vec<V3>) -> Vec<V3> {
    at.sort_unstable_by(|a, b| a.iter().zip(b).map(|(a, b)| a.total_cmp(b)).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal));
    at
}

/// A 512th of a sample: the sliver walk's floor (`slivers`).
pub(super) const LOST_FLOOR: f64 = 512.0;

/// A point of material in `b`, halving to `floor` the box whose middle reads least first
/// (depth-first took 12.7 s for a foil, best-first 0.05 s), pruned by interval and Lipschitz bounds.
pub(super) fn material_in(tape: &Tape, ctx: &Ctx, b: [interval::I; 3], floor: f64) -> Option<V3> {
    material_at(tape, ctx, b, floor, false)
}

/// A point of each piece of material strictly inside `b`, where the field is below zero: `b` is
/// halved until the material in each part is one convex piece or none (`slivers::convex_below`),
/// and a point of each such piece is found. `None` where a part at `floor` is not so shown, a part
/// that may hold material shows no point of it, or there are more than `most` parts: then a piece
/// may be left with no point. `None` too where no piece is found: the material the cell was taken
/// for, as a sheet where the field is zero, is then not followed at all.
pub(super) fn pieces_in(tape: &Tape, ctx: &Ctx, b: [interval::I; 3], floor: f64, most: usize) -> Option<Vec<V3>> {
    let (mut points, mut parts, mut boxes) = (Vec::new(), 0usize, vec![b]);
    while let Some(b) = boxes.pop() {
        // Where the field is nowhere below zero there is no material but faces, the box beside's.
        if !(eval_interval(tape, ctx, b, None).lo < 0.0) {
            continue;
        }
        parts += 1;
        if parts > most {
            return None;
        }
        if slivers::convex_below(tape, ctx, b) {
            match material_found(tape, ctx, b, floor, true, usize::MAX) {
                Found::At(p) => points.push(p),
                Found::Empty => {}
                Found::Undecided => return None,
            }
            continue;
        }
        let halved: Vec<usize> = (0..3).filter(|&a| b[a].hi - b[a].lo > floor).collect();
        if halved.is_empty() {
            return None;
        }
        for o in 0..1usize << halved.len() {
            let mut part = b;
            for (k, &a) in halved.iter().enumerate() {
                let m = b[a].mid();
                part[a] = if o >> k & 1 == 1 { interval::I::new(m, b[a].hi) } else { interval::I::new(b[a].lo, m) };
            }
            boxes.push(part);
        }
    }
    (!points.is_empty()).then_some(points)
}

/// A cell left with a feature thinner than its cells hold: where, its side, which phases, and about how thin.
pub(super) struct Left {
    pub(super) at: V3,
    pub(super) size: f64,
    pub(super) thin: u8,
    pub(super) width: f64,
}

/// Thin features left at the floor, with the phases left. Within THIN cells of where the phase is
/// resolved it is a taper's edge, whose error the claim's coarser grids measure, so it is not left.
pub(super) fn left_at_floor(st: &Study, cur: &[Classified]) -> Vec<Left> {
    let Study { h, ref grid, .. } = *st;
    let at_lin = |l: usize| -> std::ops::Range<usize> {
        let a = cur.partition_point(|c| st.lin(c.idx) < l);
        a..a + cur[a..].iter().take_while(|c| st.lin(c.idx) == l).count()
    };
    let resolved_at = |p: V3, phase: u8| -> bool {
        let i: [i64; 3] = std::array::from_fn(|a| ((p[a] - grid.origin[a]) / h).floor() as i64);
        st.in_grid(i)
            && at_lin(st.lin(i)).any(|k| {
                let (ctr, size) = place(grid, &cur[k]);
                cur[k].resolved & phase != 0 && (0..3).all(|a| (p[a] - ctr[a]).abs() <= 0.5 * size)
            })
    };
    let reach = THIN as i64;
    let offsets = || (-reach..=reach).flat_map(|x| (-reach..=reach).flat_map(move |y| (-reach..=reach).map(move |z| [x as f64, y as f64, z as f64])));
    cur.par_iter()
        .filter(|c| c.thin != 0)
        .filter_map(|c| {
            let (ctr, size) = place(grid, c);
            let near = |phase: u8| offsets().any(|o| resolved_at(std::array::from_fn(|a| ctr[a] + o[a] * size), phase));
            let left = [MATERIAL, AIR].into_iter().filter(|&p| c.thin & p != 0 && !near(p)).fold(0, |m, p| m | p) | c.thin & PROPERTY;
            (left != 0).then_some(Left { at: ctr, size, thin: left, width: c.thinnest.unwrap_or(0.0) })
        })
        .collect()
}
