use super::contour::{EDGES, Saddle, face_center, face_key, faces, patches, qef, refine_crossings};
use super::proof::{CROSSED, Proofs, unshown};
use super::report::Ran;
use super::samples::Samples;
use crate::octree::{Cell, Grid};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grads, eval_interval};
use ink_core::interval::I;
use ink_core::sign::inside;
use ink_core::tape::{Pass, Tape};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

pub(super) const B: i64 = 8;
pub(super) const N: usize = B as usize + 1;

pub(super) struct Brick {
    pub(super) i0: [i64; 3],
    pub(super) vals: Vec<f64>,
    pub(super) patches: Vec<([i64; 3], u16, V3, V3)>,
    pub(super) saddles: Vec<Saddle>,
    pub(super) open: Vec<(u16, u8)>,
    pub(super) zeros: Vec<V3>,
    pub(super) thin: Vec<f64>,
    pub(super) tape: Option<Arc<Tape>>,
    pub(super) untried: Vec<(u16, u8)>,
}

#[inline]
pub(super) fn vidx(i: usize, j: usize, k: usize) -> usize {
    ink_core::grid::index([i, j, k], [N; 3])
}

pub(super) fn cell_of(i0: [i64; 3], k: u16) -> [i64; 3] {
    let (b, k) = (B as u16, k);
    [i0[0] + (k % b) as i64, i0[1] + (k / b % b) as i64, i0[2] + (k / (b * b)) as i64]
}

/// Use identical endpoints when narrowing a tape and checking its domain later.
/// Adding the cell size to a rounded world position can give a different last bit.
pub(super) fn padded_box(grid: &Grid, cell: Cell) -> [I; 3] {
    let pad = 0.5 * grid.h;
    grid.cell_box(cell).map(|i| I::new(i.lo - pad, i.hi + pad))
}

pub(super) fn brick(
    tape: &Arc<Tape>,
    whole: &Tape,
    ctx: &Ctx,
    grid: &Grid,
    c: Cell,
    meshed: Option<&(dyn Fn([i64; 3]) -> bool + Sync)>,
    (sampled, most): (&AtomicUsize, usize),
    ran: Option<&Ran>,
    root_focused: bool,
) -> Option<Brick> {
    let check = ran.is_some();
    let own = grid.cell_box(c);
    let near = {
        let mut ch = vec![ink_core::tape::BOTH; tape.len()];
        eval_interval(tape, ctx, own, Some(&mut ch));
        let near = if ch.iter().any(|&x| x != ink_core::tape::BOTH) { Arc::new(tape.simplify(&ch)) } else { tape.clone() };
        let simplified = if Arc::ptr_eq(&near, tape) { 0 } else { tape.simplify_work(&near) };
        _ = ran.map(|r| r.boxes.fetch_add(tape.work(Pass::Box) + simplified, Relaxed));
        near
    };
    let i0 = c.i;
    let mut pts = Vec::with_capacity(N * N * N);
    for k in 0..N {
        for j in 0..N {
            for i in 0..N {
                pts.push(grid.pos([i0[0] + i as i64, i0[1] + j as i64, i0[2] + k as i64]));
            }
        }
    }
    let meshed_given = meshed.is_some();
    let cells_meshed: Vec<bool> =
        (0..(B * B * B) as usize).map(|q| meshed.is_none_or(|m| m([i0[0] + q as i64 % B, i0[1] + q as i64 / B % B, i0[2] + q as i64 / (B * B)]))).collect();
    let meshed = |c: [usize; 3]| cells_meshed[c[0] + B as usize * (c[1] + B as usize * c[2])];
    let mut corner = vec![false; N * N * N];
    for (q, _) in cells_meshed.iter().enumerate().filter(|m| *m.1) {
        let (i, j, k) = (q % B as usize, q / B as usize % B as usize, q / (B * B) as usize);
        for c in 0..8 {
            corner[vidx(i + (c & 1), j + ((c >> 1) & 1), k + ((c >> 2) & 1))] = true;
        }
    }
    let at: Vec<usize> = (0..N * N * N).filter(|&q| corner[q]).collect();
    if at.is_empty() || sampled.fetch_add(at.len(), Relaxed) + at.len() > most {
        return None;
    }
    let taken: Vec<V3> = at.iter().map(|&q| pts[q]).collect();
    let mut got = Vec::new();
    let padded_domain = padded_box(grid, c);
    let samples = Samples::new(&near, whole, ctx, own, ran).with_padded(tape, padded_domain);
    let mut zeros = samples.drawn(&taken, &mut got);
    if !check {
        zeros.clear();
    }
    let mut vals = vec![f64::NAN; N * N * N];
    for (&q, v) in at.iter().zip(got) {
        vals[q] = v;
    }
    let mut mixed: Vec<([usize; 3], [bool; 8])> = Vec::new();
    // Each face of the brick's cells by its axis and lower corner, where a centre is read: its place in `centers`.
    let mut face_at = vec![u32::MAX; 3 * N * N * N];
    let face_slot = |(g, axis): ([i64; 3], usize)| axis * N * N * N + vidx((g[0] - i0[0]) as usize, (g[1] - i0[1]) as usize, (g[2] - i0[2]) as usize);
    let mut centers: Vec<V3> = Vec::new();
    for k in 0..B as usize {
        for j in 0..B as usize {
            for i in 0..B as usize {
                if !meshed([i, j, k]) {
                    continue;
                }
                let corner = |c: usize| vals[vidx(i + (c & 1), j + ((c >> 1) & 1), k + ((c >> 2) & 1))];
                let ins: [bool; 8] = std::array::from_fn(|c| inside(corner(c)));
                if ins.iter().all(|&v| v) || ins.iter().all(|&v| !v) {
                    continue;
                }
                for f in faces() {
                    let r = f.ring.map(|c| ins[c]);
                    if r[0] == r[2] && r[1] == r[3] && r[0] != r[1] {
                        let key = face_key([i0[0] + i as i64, i0[1] + j as i64, i0[2] + k as i64], f);
                        let at = &mut face_at[face_slot(key)];
                        if *at == u32::MAX {
                            *at = centers.len() as u32;
                            centers.push(face_center(grid, key));
                        }
                    }
                }
                mixed.push(([i, j, k], ins));
            }
        }
    }
    let (mut open, mut thin, mut searched, mut untried) = (Vec::new(), Vec::new(), None, Vec::new());
    if let Some(ran) = ran {
        let mut crossed = vec![false; (B * B * B) as usize];
        for (c, _) in &mixed {
            crossed[c[0] + B as usize * (c[1] + B as usize * c[2])] = true;
        }
        let mut p = Proofs { settled: !zeros.is_empty(), meshed: meshed_given.then_some(&cells_meshed[..]), root_focused, ..Default::default() };
        unshown(tape, ctx, grid, &pts, &vals, &crossed, [0; 3], B as usize, false, false, 16, &mut p);
        ran.tapes.fetch_add(p.tapes, Relaxed);
        ran.boxes.fetch_add(p.read, Relaxed);
        p.open.sort_unstable_by_key(|o| o.0);
        (open, thin) = p.open.into_iter().map(|(k, state, t)| ((k, state), t)).unzip();
        untried = p.untried;
        searched = (open.iter().any(|o: &(u16, u8)| o.1 & CROSSED == 0) || !untried.is_empty()).then(|| tape.clone());
    }
    if mixed.is_empty() {
        thin.resize(open.len(), 0.0);
        return (!open.is_empty() || !zeros.is_empty()).then(|| Brick {
            i0,
            vals: Vec::new(),
            patches: Vec::new(),
            saddles: Vec::new(),
            open,
            zeros,
            thin,
            tape: searched,
            untried,
        });
    }
    let mut center_vals = Vec::new();
    let open_centres = samples.drawn(&centers, &mut center_vals);
    if check {
        zeros.extend(open_centres);
    }

    let mut saddles = Vec::new();
    let mut owners: Vec<([i64; 3], u16, usize, usize)> = Vec::new();
    // Adjacent patches share the same grid edge, bracket, and normal.
    let mut edge_ids = vec![usize::MAX; 3 * N * N * N];
    let mut crossings = Vec::new();
    let mut brackets: Vec<(V3, f64, V3, f64)> = Vec::new();
    for ([i, j, k], ins) in &mixed {
        let cell = [i0[0] + *i as i64, i0[1] + *j as i64, i0[2] + *k as i64];
        let corner = |c: usize| vidx(i + (c & 1), j + ((c >> 1) & 1), k + ((c >> 2) & 1));
        let fc = |fi: usize| inside(center_vals[face_at[face_slot(face_key(cell, &faces()[fi]))] as usize]);
        for mask in patches(ins, fc) {
            let start = crossings.len();
            for (e, &(a, b)) in EDGES.iter().enumerate() {
                if mask & (1 << e) == 0 {
                    continue;
                }
                let axis = (a ^ b).trailing_zeros() as usize;
                let (a, b) = (corner(a), corner(b));
                let id = &mut edge_ids[3 * a + axis];
                if *id == usize::MAX {
                    *id = brackets.len();
                    let (pa, va, pb, vb) = (pts[a], vals[a], pts[b], vals[b]);
                    brackets.push(if inside(va) { (pa, va, pb, vb) } else { (pb, vb, pa, va) });
                }
                crossings.push(*id);
            }
            // A loop visiting a face twice needs at least six crossings.
            // Save its two arcs on the positive side only, including across bricks.
            if mask.count_ones() >= 6 {
                for axis in 0..3 {
                    let fi = 2 * axis + 1;
                    let f = &faces()[fi];
                    if f.covered(mask) {
                        let edges = f.edges.map(|e| crossings[start + (mask & ((1 << e) - 1)).count_ones() as usize]);
                        saddles.push((cell, axis, edges, fc(fi) == ins[f.ring[0]]));
                    }
                }
            }
            owners.push((cell, mask, start, crossings.len() - start));
        }
    }
    let (cross, steps) = refine_crossings(&samples, &mut brackets);
    if check {
        zeros.extend(steps);
    }
    let saddles = saddles.into_iter().map(|(cell, axis, edges, matches_zero)| Saddle::new(cell, axis, edges.map(|id| cross[id]), matches_zero)).collect();
    let grads = eval_grads(&near, ctx, &cross);
    if let Some(ran) = ran {
        ran.points.fetch_add(cross.len() * near.work(Pass::Gradient), Relaxed);
    }
    let cross: Vec<_> = crossings.iter().map(|&edge| cross[edge]).collect();
    let grads: Vec<_> = crossings.iter().map(|&edge| grads[edge]).collect();
    let placed: Vec<(V3, V3)> = owners.iter().map(|&(cell, _, s, n)| qef(&cross[s..s + n], &grads[s..s + n], grid.pos(cell), grid.h)).collect();
    let patches = owners.iter().zip(placed).map(|(&(cell, mask, _, _), (v, q))| (cell, mask, v, q)).collect();
    thin.resize(open.len(), 0.0);
    Some(Brick { i0, vals, patches, saddles, open, zeros, thin, tape: searched, untried })
}
