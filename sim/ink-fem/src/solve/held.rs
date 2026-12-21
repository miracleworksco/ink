//! The held cells' terms: traction lent across cells (`Lent`), free slivers behind a hold, the lips it
//! leaves, and each cell's free stiffness with its holds' terms.

use crate::buckle::HeldGeometry;
use crate::cells::{MIN_FRACTION, cell_box, locate, place, rounded};
use crate::eval::eval_interval;
use crate::hold;
use crate::occupancy::{Classified, at_xi};
use crate::report::{HeldIssue, NamedMessage, Subject};
use crate::{Physics, RegionSel};
use ink_core::{V3, eval, interval, v3};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::OnceLock;

use super::SolveError;
use super::holds::{CellHolds, Clamp, Cross, FixMask, HeldPart, Holds, material_of};
use super::settle::Cells;
use super::study::Study;

mod lend;
mod lip;
mod terms;

use lend::{lend, slivers_behind};
use lip::{dropped_lip_load, inert, thin_lip};

// A held region keeps its free axes' stiffness and, on held ones, ALPHA's spring to the held value,
// as void keeps ALPHA of the material: no node is left without stiffness.

struct Reads<'a> {
    st: &'a Study<'a>,
    cells: &'a Cells,
    tables: &'a HashMap<usize, CellHolds>,
    slivers: OnceLock<HashMap<usize, Slivers>>,
}

/// Shares of the cell's free quadrature that stay free or go to an untraced hold.
#[derive(Debug)]
struct Slivers {
    remaining: f64,
    held: Vec<(usize, f64)>,
}

impl Reads<'_> {
    /// Cell ci's material (coefficient-weighted moments) in the region combinations `keep` takes, with its
    /// untraced slivers' shares; all of it where no region reaches.
    fn material_where(&self, ci: usize, keep: &dyn Fn(&[usize], FixMask) -> bool) -> [f64; 27] {
        let Reads { tables, ref slivers, .. } = *self;
        let classified = &self.cells.classified;
        let Some(t) = tables.get(&ci) else { return material_of(&classified[ci]) };
        let mut f = [0.0; 27];
        let slivers = slivers.get().and_then(|s| s.get(&ci));
        for (mask, m) in t.pieces.iter().filter(|p| keep(&t.fixes, p.0)) {
            let weight = if *mask == 0 { slivers.map_or(1.0, |s| s.remaining) } else { 1.0 };
            f.iter_mut().zip(m).for_each(|(f, v)| *f += weight * v);
        }
        for (fi, weight) in slivers.into_iter().flat_map(|s| &s.held) {
            if t.fixes.iter().position(|f| f == fi).is_some_and(|b| keep(&t.fixes, (1 as FixMask) << b)) {
                f.iter_mut().zip(t.pieces[0].1).for_each(|(f, v)| *f += weight * v);
            }
        }
        f
    }

    fn free_of(&self, ci: usize) -> [f64; 27] {
        self.material_where(ci, &|_, mask| mask == 0)
    }

    /// Per axis: a fix moving the material with free motions where one holds it, else the first.
    fn owners(&self, t: &CellHolds, mask: FixMask) -> [Option<usize>; 3] {
        let Study { s, ndof, .. } = *self.st;
        let holding = |d: usize| (0..t.fixes.len()).filter(move |&b| d < ndof && mask >> b & 1 == 1 && s.fixes[t.fixes[b]].dofs[d]).map(|b| t.fixes[b]);
        std::array::from_fn(|d| holding(d).find(|&f| !s.fixes[f].free.is_empty()).or_else(|| holding(d).next()))
    }

    /// Material no region holding one of `axes` holds: a hold's edge sees that of the axes it holds there.
    fn free_on(&self, axes: [bool; 3]) -> impl Fn(&[usize], FixMask) -> bool + '_ {
        let Study { s, ndof, .. } = *self.st;
        move |fixes: &[usize], mask: FixMask| (0..fixes.len()).all(|b| mask >> b & 1 == 0 || !(0..ndof).any(|d| axes[d] && s.fixes[fixes[b]].dofs[d]))
    }

    fn phys_of(&self, c: &Classified) -> Physics {
        let s = self.st.s;
        match s.physics {
            Physics::Elastic { .. } => Physics::Elastic { nu: c.nu },
            p => p,
        }
    }

    fn share(&self, k: usize, axes: [bool; 3]) -> f64 {
        let classified = &self.cells.classified;
        self.material_where(k, &self.free_on(axes))[0] / (8.0 * classified[k].coef)
    }

    /// The cell a piece's free normal exits into (probed from a hair inside the cell).
    fn over(&self, ci: usize, t: &hold::Trace) -> Option<usize> {
        let (st, classified, grid) = (self.st, &self.cells.classified, &self.st.grid);
        let (ctr, size) = place(grid, &classified[ci]);
        let q = at_xi(ctr, size, t.xi);
        let exit = free_exit(t, size);
        let probe: V3 = std::array::from_fn(|a| q[a] + 1e-9 * (ctr[a] - q[a]) - t.n[a] * (exit + 1e-6 * size));
        let idx: [i64; 3] = std::array::from_fn(|a| ((probe[a] - grid.origin[a]) / grid.h).floor() as i64);
        locate(classified, self.cells.classified_at(st, idx), grid, probe).map(|x| x.0)
    }
}

/// `lo` and `hi` (`inside` at `lo` and not at `hi`) after 40 halvings.
fn halved(mut lo: f64, mut hi: f64, inside: impl Fn(f64) -> bool) -> (f64, f64) {
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if inside(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo, hi)
}

fn parts_in(held_parts: &[HeldPart], ci: usize) -> &[HeldPart] {
    &held_parts[held_parts.partition_point(|p| p.cell < ci)..held_parts.partition_point(|p| p.cell <= ci)]
}

fn axis(d: usize) -> [bool; 3] {
    std::array::from_fn(|a| a == d)
}

fn trace_axes(t: &hold::Trace) -> [bool; 3] {
    std::array::from_fn(|d| t.p[d][d] != 0.0)
}

fn trace_mask(axes: [bool; 3]) -> usize {
    usize::from(axes[0]) | (usize::from(axes[1]) << 1) | (usize::from(axes[2]) << 2)
}

fn free_exit(t: &hold::Trace, size: f64) -> f64 {
    (0..3).filter(|&a| t.n[a] != 0.0).map(|a| 0.5 * size * (1.0 + t.n[a].signum() * t.xi[a]) / t.n[a].abs()).fold(f64::INFINITY, f64::min).max(0.0)
}

/// The free material a lip may hold beyond what its traces' depths account for (two quadratures; a flat lip
/// agrees to 1e-9). A backstop: a fin beside the lip has so far always been caught first (own share, lenders).
const LIP_VOLUME: f64 = 1.25;

/// Depth along -n from `q` where the part's face first closes a lip within `exit`, facing the hold square-on.
/// Bisection may land on a far face past an air gap (a cap over the lip), so intervals prove the part solid
/// along the trace up to a thousandth of the depth short of it. What lies past it is for `clear_past` to
/// prove, across the whole cell.
fn lip_end(st: &Study, q: V3, n: V3, exit: f64) -> Option<f64> {
    let Study { ctx, .. } = *st;
    let at = |d: f64| v3::sub(q, v3::scale(n, d));
    let end = at(exit);
    let seg_box: [interval::I; 3] = std::array::from_fn(|k| interval::I::new(q[k].min(end[k]), q[k].max(end[k])));
    let t = st.local.tape_over(&seg_box);
    let inside = |d: f64| eval::eval_point(&t, ctx, at(d)) <= 0.0;
    if !inside(0.0) || inside(exit) {
        return None;
    }
    let d = halved(0.0, exit, inside).1;
    let g = crate::eval::eval_grads(&t, ctx, &[at(d)])[0];
    let (a, b) = (q, at(d * (1.0 - 1e-3)));
    let segment = std::array::from_fn(|k| interval::I::new(a[k].min(b[k]), a[k].max(b[k])));
    (v3::direction([g[1], g[2], g[3]]).is_some_and(|out| -v3::dot(out, n) > 1.0 - 1e-4) && proven_solid(&t, ctx, segment, 16)).then_some(d)
}

/// Whether the part is proven to fill `b` by intervals, halving `b` at most `depth` deep.
fn proven_solid(t: &crate::tape::Tape, ctx: &crate::eval::Ctx, b: [interval::I; 3], depth: u32) -> bool {
    let v = eval_interval(t, ctx, b, None);
    v.hi <= 0.0 || (depth > 0 && v.lo <= 0.0 && halves(b).into_iter().all(|h| proven_solid(t, ctx, h, depth - 1)))
}

/// Halves of `b` across its widest axis.
fn halves(b: [interval::I; 3]) -> [[interval::I; 3]; 2] {
    let a = (0..3).max_by(|&i, &j| (b[i].hi - b[i].lo).total_cmp(&(b[j].hi - b[j].lo))).expect("an axis");
    let mid = b[a].mid();
    let (mut lo, mut hi) = (b, b);
    lo[a].hi = mid;
    hi[a].lo = mid;
    [lo, hi]
}

/// Whether the part is proven absent from `b` by intervals, halving `b` at most `depth` deep.
fn proven_empty(t: &crate::tape::Tape, ctx: &crate::eval::Ctx, b: [interval::I; 3], depth: u32) -> bool {
    let v = eval_interval(t, ctx, b, None);
    v.lo > 0.0 || (depth > 0 && v.hi > 0.0 && halves(b).into_iter().all(|h| proven_empty(t, ctx, h, depth - 1)))
}

/// Whether the part leaves the whole cell empty past its lip: the lip's traces share one free normal along
/// a grid axis and start on one plane, and intervals prove no part in the slab of the cell from `end` (the
/// thickest trace's depth, and a hair) past that plane to the cell's wall — between traces as on them.
fn clear_past(st: &Study, ctr: V3, size: f64, qs: &[V3], n: V3, end: f64) -> bool {
    let Some(a) = (0..3).find(|&a| n[a].abs() == 1.0) else { return false };
    if qs.iter().any(|q| (q[a] - qs[0][a]).abs() > 1e-9 * size) {
        return false;
    }
    let (from, to) = (qs[0][a] - n[a] * (end + 1e-9 * size), ctr[a] - n[a] * 0.5 * size);
    if n[a] * (from - to) <= 0.0 {
        return false;
    }
    let mut b = cell_box(ctr, size);
    b[a] = interval::I::new(from.min(to), from.max(to));
    let t = st.local.tape_over(&b);
    proven_empty(&t, st.ctx, b, 12)
}

/// Whether region `r` may reach the part's free material of `fix` anywhere in box `b`, by intervals halving
/// `b` at most `depth` deep: where unproven either way, it may.
fn may_reach(st: &Study, r: &RegionSel, fix: usize, b: [interval::I; 3], depth: u32) -> bool {
    let t = st.local.tape_over(&b);
    may_reach_with(st, &t, r, fix, b, depth)
}

fn may_reach_with(st: &Study, shape: &crate::tape::Tape, r: &RegionSel, fix: usize, b: [interval::I; 3], depth: u32) -> bool {
    let Study { s, ctx, .. } = *st;
    let held = match &s.fixes[fix].region {
        RegionSel::Field(t) => eval_interval(t, ctx, b, None).hi <= 0.0,
        RegionSel::Face { .. } => false,
    };
    if held || !r.touches_plane(ctx, b) || eval_interval(shape, ctx, b, None).lo > 0.0 {
        return false;
    }
    depth == 0 || halves(b).into_iter().any(|h| may_reach_with(st, shape, r, fix, h, depth - 1))
}

// A traced piece's traction is read partly in a neighbour as its own free share vanishes; its held value and
// test function stay its own cell's (consistent), and each cell's constant is twice what the tractions read
// in it take of its free energy (positive definite, bounded however little is free).
pub(super) struct Lent {
    pub(super) from: usize,
    pub(super) to: usize,
    pub(super) fix: usize,
    pub(super) t: hold::Trace,
    /// The neighbour's share of the piece's boundary.
    pub(super) w: f64,
    /// The neighbour's traction on the held axes, `ndof` x `ne`.
    pub(super) pf: Vec<f64>,
}

#[derive(Clone)]
pub(super) enum ThinLip {
    Acted(HeldIssue),
    Idle { fix: usize, thin: f64, at: V3, area: f64, limit: f64, two_cells: f64, held_by: Option<usize> },
}

pub(super) struct HeldCells {
    pub(super) lent: Vec<Lent>,
    pub(super) free_matrix: HashMap<usize, Vec<f64>>,
    pub(super) free_material: HashMap<usize, HeldGeometry>,
    pub(super) held_edge: f64,
    pub(super) thin_lip: Option<ThinLip>,
    pub(super) absorbed_note: Option<HeldIssue>,
}

pub(super) fn held_cells(st: &Study, cells: &Cells, holds: &mut Holds) -> Result<HeldCells, SolveError> {
    let Study { s, ref grid, .. } = *st;
    let Holds { ref mut held_parts, ref tables, .. } = *holds;
    let (lent, absorbed, behind, thin_lip, absorbed_note, _) = prepare_held(st, cells, held_parts, tables, grid)?;
    finish_held(st, cells, holds, lent, absorbed, behind, thin_lip, absorbed_note, s, grid)
}

pub(super) fn held_cells_setup(st: &Study, cells: &mut Cells, holds: &mut Holds) -> Result<HeldCells, SolveError> {
    let Study { s, ref grid, .. } = *st;
    let Holds { ref mut held_parts, ref tables, .. } = *holds;
    let (lent, absorbed, behind, thin_lip, absorbed_note, wholly_held) = prepare_held(st, cells, held_parts, tables, grid)?;
    decouple_held_barriers(st, cells, held_parts, &wholly_held);
    super::halt()?;
    let held = finish_held(st, cells, holds, lent, absorbed, behind, thin_lip, absorbed_note, s, grid)?;
    // A film's points are read again only in the cells keeping free material beside a hold (`connect`).
    holds.film_points.retain(|p| held.free_material.contains_key(&p.1));
    holds.film_points.shrink_to_fit();
    Ok(held)
}

fn prepare_held(
    st: &Study,
    cells: &Cells,
    held_parts: &mut [HeldPart],
    tables: &HashMap<usize, CellHolds>,
    grid: &crate::octree::Grid,
) -> Result<(Vec<Lent>, HashMap<usize, f64>, HashMap<usize, Slivers>, Option<ThinLip>, Option<HeldIssue>, Vec<bool>), SolveError> {
    let classified = &cells.classified;
    let reads = Reads { st, cells, tables, slivers: OnceLock::new() };
    let (lent, untraced) = lend(&reads, held_parts);
    super::halt()?;
    // Free material under MIN_FRACTION that no neighbour lends to is held whole with the region (kept, an
    // end's load hung on such a sliver and its nodes ran to 0.18 mm).
    let absorbed: HashMap<usize, f64> = held_parts
        .chunk_by(|a, b| a.cell == b.cell)
        .filter(|on| on.iter().any(|p| p.vol > 0.0) && on.iter().all(|p| p.traces.is_empty()))
        .filter_map(|on| {
            let (ci, c) = (on[0].cell, &classified[on[0].cell]);
            let free = reads.free_of(ci)[0];
            (free > 1e-9 * material_of(c)[0] && free < MIN_FRACTION * 8.0 * c.coef).then(|| (ci, free / (8.0 * c.coef) * place(grid, c).1.powi(3)))
        })
        .collect();
    let (behind, behind_vol) = slivers_behind(&reads, held_parts, &untraced, &absorbed);
    reads.slivers.set(behind).expect("set once");
    super::halt()?;
    // A lip thinner than a sample between a hold's edge and the part's face shares its cell's one field: what
    // acts on its face is read wrong with grids that agree, so the study is unsettled; an idle lip is said.
    let thin_lip = thin_lip(&reads, held_parts, &untraced, &absorbed);
    // Said only above a cell volume's rounding (a rod held under its own face said 1.4e-16 mm^3).
    let held_free: f64 = absorbed.values().chain(behind_vol.values()).sum();
    let absorbed_note = (held_free > 64.0 * f64::EPSILON * grid.h.powi(3)).then(|| {
        let ci = *absorbed.keys().chain(behind_vol.keys()).min().expect("a cell");
        let fix = held_parts.iter().find(|p| p.cell == ci).map_or(0, |p| p.fix);
        HeldIssue::AbsorbedSlivers { fix, volume: held_free, cells: absorbed.len() + behind_vol.len(), at: rounded(place(grid, &classified[ci]).0) }
    });
    let mut wholly_held = vec![false; classified.len()];
    for on in held_parts.chunk_by(|a, b| a.cell == b.cell) {
        let ci = on[0].cell;
        if absorbed.contains_key(&ci) || reads.free_of(ci)[0] <= 1e-9 * material_of(&classified[ci])[0] {
            wholly_held[ci] = true;
        }
    }
    let behind = reads.slivers.into_inner().expect("set above");
    Ok((lent, absorbed, behind, thin_lip, absorbed_note, wholly_held))
}

fn finish_held(
    st: &Study,
    cells: &Cells,
    holds: &mut Holds,
    lent: Vec<Lent>,
    absorbed: HashMap<usize, f64>,
    behind: HashMap<usize, Slivers>,
    thin_lip: Option<ThinLip>,
    absorbed_note: Option<HeldIssue>,
    s: &crate::Setup,
    grid: &crate::octree::Grid,
) -> Result<HeldCells, SolveError> {
    let Holds { ref mut clamps, ref mut cross, ref held_parts, ref tables, .. } = *holds;
    let classified = &cells.classified;
    let reads = Reads { st, cells, tables, slivers: OnceLock::from(behind) };
    let held_edge: f64 = held_parts.iter().flat_map(|p| p.traces.iter().map(|t| t.w)).sum();
    let mut lent_to: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, l) in lent.iter().enumerate() {
        lent_to.entry(l.to).or_default().push(i);
    }
    // Nodes only held material reaches are held hard per axis (PENALTY, lumped) only when every
    // adjoining cell holds that axis: ALPHA alone gave way to other loads, while combining axes
    // across different fixes would pin a free direction.
    let inert = inert(&reads, held_parts, &absorbed);
    let mut with_holds: Vec<usize> = held_parts.iter().map(|p| p.cell).chain(lent.iter().map(|l| l.to)).collect();
    with_holds.sort_unstable();
    with_holds.dedup();
    let cell_terms = CellTerms { reads: &reads, held_parts, lent: &lent, lent_to: &lent_to, absorbed: &absorbed, inert: &inert };
    // Each cell's constant is twice its bound; an unbounded one (singular eigenproblem) is refused by name.
    let first: Vec<Built> = with_holds.par_iter().map(|&ci| super::halt().map(|()| cell_terms.build(ci, None))).collect::<Result<_, _>>()?;
    let constants: HashMap<usize, f64> = first.iter().map(|x| (x.0, 2.0 * x.4)).collect();
    if let Some(&ci) = with_holds.iter().find(|ci| !constants[ci].is_finite()) {
        let fix = held_parts.iter().find(|p| p.cell == ci).map(|p| p.fix).or_else(|| lent_to.get(&ci).map(|l| lent[l[0]].fix)).unwrap_or(0);
        return Err(SolveError::named(
            s,
            NamedMessage::with_subject(
                "fix '",
                Subject::Fix(fix),
                format!(
                    "' holds the part to an edge near {:?} mm in a cell whose free material cannot bound its hold's strength: give the hold a region whose edge lies in the part's free material, or refine (res r)",
                    rounded(place(grid, &classified[ci]).0)
                ),
            ),
        ));
    }
    let built: Vec<Built> = first.into_par_iter().map(|x| super::halt().map(|()| if x.5 { x } else { cell_terms.build(x.0, Some(&constants)) })).collect::<Result<_, _>>()?;
    let mut free_matrix: HashMap<usize, Vec<f64>> = HashMap::new();
    let mut free_material: HashMap<usize, HeldGeometry> = HashMap::new();
    for (ci, kf, cls, crs, _, _) in built {
        if let Some((kf, geometry)) = kf {
            free_matrix.insert(ci, kf);
            free_material.insert(ci, geometry);
        }
        clamps.extend(cls);
        cross.extend(crs);
    }
    let thin_lip = match thin_lip {
        Some(ThinLip::Acted(_)) => thin_lip,
        _ => dropped_lip_load(&reads, holds, &absorbed).or(thin_lip),
    };
    Ok(HeldCells { lent, free_matrix, free_material, held_edge, thin_lip, absorbed_note })
}

/// Decouple nodes shared across a face, edge or corner strictly inside rigid field hold(s) covering
/// every DOF when both adjoining cells carry free material. Without this, free cells on opposite
/// sides of a thin held slab share the node plane inside the hold and leak linear Nitsche
/// extrapolation (including large spurious compression on an unloaded side) across the rigid barrier.
fn decouple_held_barriers(st: &Study, cells: &mut Cells, held_parts: &[HeldPart], wholly_held: &[bool]) {
    let Study { s, ctx, ndof, h, lo, ref distributing, .. } = *st;
    let all_dofs: u8 = (1u8 << ndof) - 1;
    let barrier_fixes: Vec<(usize, &crate::tape::Tape, u8)> = s
        .fixes
        .iter()
        .enumerate()
        .filter(|&(fi, fx)| !distributing[fi] && !fx.normal && fx.film.is_none() && !matches!(fx.boundary, crate::Boundary::Mirror { .. }))
        .filter_map(|(fi, fx)| {
            let mask = (0..ndof).fold(0u8, |m, d| m | (u8::from(fx.dofs[d]) << d));
            if mask == 0 {
                return None;
            }
            match &fx.region {
                RegionSel::Field(t) => Some((fi, &**t, mask)),
                RegionSel::Face { .. } => None,
            }
        })
        .collect();
    if barrier_fixes.iter().fold(0u8, |m, &(_, _, mask)| m | mask) != all_dofs {
        return;
    }
    let nc = cells.classified.len();
    let mut cell_fixes: Vec<Vec<usize>> = vec![Vec::new(); nc];
    let mut cell_dofs: Vec<u8> = vec![0; nc];
    for p in held_parts {
        if wholly_held[p.cell] || p.vol <= 0.0 || p.traces.is_empty() {
            continue;
        }
        if let Some(bi) = barrier_fixes.iter().position(|&(fi, _, _)| fi == p.fix)
            && !cell_fixes[p.cell].contains(&bi)
        {
            cell_fixes[p.cell].push(bi);
            cell_dofs[p.cell] |= barrier_fixes[bi].2;
        }
    }
    let has_barrier: Vec<bool> = cell_dofs.iter().map(|&m| m == all_dofs).collect();
    let barrier_cells: Vec<usize> = has_barrier.iter().enumerate().filter_map(|(ci, &b)| b.then_some(ci)).collect();
    if barrier_cells.len() < 2 {
        return;
    }

    let depth = cells.depth;
    let step = h / (1i64 << depth) as f64;
    let classified = &cells.classified;
    let blocked = |ci: usize, cj: usize| -> bool {
        if !has_barrier[ci] || !has_barrier[cj] {
            return false;
        }
        let (li, si) = crate::cells::lattice(&classified[ci], depth);
        let (lj, sj) = crate::cells::lattice(&classified[cj], depth);
        let mut shared = [interval::I::point(0.0); 3];
        for a in 0..3 {
            let a0 = li[a].max(lj[a]);
            let a1 = (li[a] + si).min(lj[a] + sj);
            if a0 > a1 {
                return false;
            }
            let p0 = lo[a] + a0 as f64 * step;
            let p1 = lo[a] + a1 as f64 * step;
            shared[a] = interval::I::new(p0, p1);
        }
        let mut covered = 0u8;
        for &bi in &cell_fixes[ci] {
            if cell_fixes[cj].contains(&bi) && eval_interval(barrier_fixes[bi].1, ctx, shared, None).hi < 0.0 {
                covered |= barrier_fixes[bi].2;
                if covered == all_dofs {
                    return true;
                }
            }
        }
        false
    };
    // Fast pre-check over only the few barrier cells so normal studies (no two free cells
    // straddling a rigid hold) skip re-numbering and union-find completely.
    let mut node_to_cells: HashMap<u32, Vec<usize>> = HashMap::new();
    let push_node = |map: &mut HashMap<u32, Vec<usize>>, n: u32, ci: usize| {
        let entry = map.entry(n).or_default();
        if !entry.contains(&ci) {
            entry.push(ci);
        }
    };
    for &ci in &barrier_cells {
        for &n in &cells.cell_nodes[ci] {
            push_node(&mut node_to_cells, n, ci);
        }
    }
    for (n, masters) in &cells.hang {
        if let Some(cs) = node_to_cells.get(n).cloned() {
            for &(m, _) in masters {
                for &ci in &cs {
                    push_node(&mut node_to_cells, m, ci);
                }
            }
        }
    }
    let mut found_barrier = false;
    'search: for list in node_to_cells.values() {
        for a in 0..list.len() {
            for b in a + 1..list.len() {
                if blocked(list[a], list[b]) {
                    found_barrier = true;
                    break 'search;
                }
            }
        }
    }
    if !found_barrier {
        return;
    }

    let mut mat_parent: Vec<u32> = (0..cells.node_idx.len() as u32).collect();
    for nodes in &cells.cell_nodes {
        let r0 = ink_kernel::mesh::find(&mut mat_parent, nodes[0]);
        for &n in &nodes[1..] {
            let r = ink_kernel::mesh::find(&mut mat_parent, n);
            mat_parent[r as usize] = r0;
        }
    }
    for (n, masters) in &cells.hang {
        let r0 = ink_kernel::mesh::find(&mut mat_parent, *n);
        for &(m, _) in masters {
            let r = ink_kernel::mesh::find(&mut mat_parent, m);
            mat_parent[r as usize] = r0;
        }
    }
    let material_comp: Vec<u32> = (0..nc).map(|ci| ink_kernel::mesh::find(&mut mat_parent, cells.cell_nodes[ci][0])).collect();

    let num = crate::cells::number_with_barriers(classified, st.dims, depth, &cells.taken_pairs, cells.taken_alone, Some((&has_barrier, &blocked)));
    cells.cell_nodes = num.cell_nodes;
    cells.node_idx = num.node_idx;
    cells.hang = num.hang;
    cells.material_comp = material_comp;
}

/// A cell, its free stiffness and geometry, its clamps, its cross-fix couplings, its bound, and whether it is final.
type Built = (usize, Option<(Vec<f64>, HeldGeometry)>, Vec<Clamp>, Vec<Cross>, f64, bool);

struct CellTerms<'a> {
    reads: &'a Reads<'a>,
    held_parts: &'a [HeldPart],
    lent: &'a [Lent],
    lent_to: &'a HashMap<usize, Vec<usize>>,
    absorbed: &'a HashMap<usize, f64>,
    inert: &'a [[bool; 3]],
}
