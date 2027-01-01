//! Step 4: what each fix holds, cell by cell: a mirror's plane, a film's or face's
//! surface, a contact's normal, a field's region.

use crate::cells::{Placed, place};
use crate::element::full_moments;
use crate::eval::{Ctx, eval_interval};
use crate::hold;
use crate::occupancy::{Classified, surface_normals, unit_normal, unit_plane};
use crate::octree::Grid;
use crate::report::{Coverage, Gather, NamedMessage, Subject, SurfaceMeasure, Warning};
use crate::surface::{Facet, ON_SURFACE, RIM, facet_in_cells, facet_samples, lattice_surface, polyhedral_surface, region_cut, six_points, split_cells, surface_measure};
use crate::tape::Tape;
use crate::{Boundary, RegionSel};
use ink_core::interval::I;
use ink_core::{V3, v3};
use rayon::prelude::*;

use super::SolveError;
use super::settle::{Cells, surface_cell, surface_cell_or_centre};
use super::study::Study;

mod field;
mod mirror;
mod surface;

use field::field_holds;
use mirror::mirror_fix;
use surface::{film_fix, surface_fix};

/// A fix's hold in one cell. Field regions hold by Nitsche on the held/free boundary (a
/// penalty over held samples read a cantilever 3.1% stiff); a mirror keeps a surface penalty.
pub(super) struct Clamp {
    pub(super) cell: usize,
    pub(super) fix: usize,
    pub(super) t: std::sync::Arc<hold::Terms>,
    /// Held volume (mm^3) and int N_i over it per held axis (first fix only): no mass there.
    pub(super) vol: f64,
    pub(super) hn: [[f64; 8]; 3],
    /// A fix holding this one's free motions on shared material.
    pub(super) other: Option<usize>,
    pub(super) whole: bool,
    /// The spring keeping held nodes from floating; it is no hold of the part (`mechanisms`).
    pub(super) spring: Option<(f64, [f64; 64])>,
}

/// Cross-fix coupling in one cell: energy w_a^T kww w_b (w_a, w_b at the cell's nodes), fix_a < fix_b.
pub(super) struct Cross {
    pub(super) cell: usize,
    pub(super) fix_a: usize,
    pub(super) fix_b: usize,
    pub(super) kww: Vec<f64>,
}

pub(super) fn clamp(cell: usize, fix: usize, t: hold::Terms) -> Clamp {
    Clamp { cell, fix, t: std::sync::Arc::new(t.tie()), vol: 0.0, hn: [[0.0; 8]; 3], other: None, whole: false, spring: None }
}

/// A fix's held material in one cell and the free material's boundary with it.
pub(super) struct HeldPart {
    pub(super) cell: usize,
    pub(super) fix: usize,
    pub(super) m: [f64; 64],
    pub(super) g: Vec<f64>,
    pub(super) g_abs: Vec<f64>,
    pub(super) vol: f64,
    pub(super) hn: [[f64; 8]; 3],
    pub(super) traces: Vec<hold::Trace>,
    /// The sample each trace of a field's lies in.
    pub(super) samples: Vec<usize>,
    /// Each trace's lender (usize::MAX: none).
    pub(super) lenders: Vec<usize>,
    /// Every material sample wholly held, decided by samples: moments less held parts left
    /// 0.07% of a cell at a bore, its unheld nodes thrown 0.4 mm.
    pub(super) whole: bool,
}

fn held_part(ne: usize, cell: usize, fix: usize, traces: Vec<hold::Trace>) -> HeldPart {
    HeldPart { cell, fix, m: [0.0; 64], g: vec![0.0; ne], g_abs: vec![0.0; ne], vol: 0.0, hn: [[0.0; 8]; 3], traces, samples: Vec::new(), lenders: Vec::new(), whole: false }
}

/// Bit k: `CellHolds::fixes[k]`.
pub(super) type FixMask = u64;

const MAX_CELL_FIXES: usize = (FixMask::BITS - 1) as usize;

/// `field_holds` enumerates all `2^m` inside/outside subsets of a sample's crossings.
const MAX_SAMPLE_CROSSING: usize = 12;

/// A cell's material split once by every region reaching it, so material two fixes hold
/// counts once (per-fix splits read a re-held clamp 1.5% stiff).
pub(super) struct CellHolds {
    pub(super) fixes: Vec<usize>,
    /// Coefficient-weighted moments per region combination (0: free).
    pub(super) pieces: Vec<(FixMask, [f64; 27])>,
    /// Held samples: combination, xi, volume, point.
    pub(super) held: Vec<(FixMask, V3, f64, V3)>,
    /// A laminate's: each combination's volume and its material a's.
    pub(super) shares: Vec<(FixMask, f64, f64)>,
}

/// The part's surface, meshed on demand: as the mesher draws it for holds and stress reads, and conforming
/// to the part's faces and rims for the pressure and convection integrated over it.
pub(super) struct Surfaces {
    pub(super) split: Vec<([i64; 3], u8)>,
    /// The pressure loads' exact surface (lattice or polyhedral) and its points.
    pub(super) pressure: Option<(Vec<Facet>, Vec<V3>)>,
    pub(super) facets: Option<Vec<Facet>>,
    pub(super) samples: Option<Vec<V3>>,
    /// Samples projected only on facets in blocks that some fix region may touch (with the mask).
    pub(super) fix_samples: Option<(Vec<V3>, Vec<bool>)>,
    /// The conforming facets, and their samples.
    pub(super) conforming: (Option<Vec<Facet>>, Option<Vec<V3>>),
    pub(super) measures: Vec<SurfaceMeasure>,
}

impl Surfaces {
    pub(super) fn new(st: &Study, cells: &Cells) -> Self {
        let Study { s, ctx, dims, .. } = *st;
        let pressure = s.loads.iter().any(|l| l.pressure.is_some()).then(|| lattice_surface(s, ctx).or_else(|| polyhedral_surface(s, ctx))).flatten().map(|facets| {
            let points = facet_samples(&facets);
            (facets, points)
        });
        Surfaces { split: split_cells(&cells.classified, dims), pressure, facets: None, samples: None, fix_samples: None, conforming: (None, None), measures: Vec::new() }
    }

    pub(super) fn conforming(&mut self, st: &Study) -> &[Facet] {
        self.conforming.0.get_or_insert_with(|| st.conforming_surface(&self.split))
    }

    pub(super) fn conforming_sampled(&mut self, st: &Study) -> (&[Facet], &[V3]) {
        let facets = self.conforming.0.get_or_insert_with(|| st.conforming_surface(&self.split));
        (facets, self.conforming.1.get_or_insert_with(|| st.sample_faces(facets)))
    }

    pub(super) fn sampled(&mut self, st: &Study, exact_pressure: bool) -> (&[Facet], &[V3]) {
        if exact_pressure && let Some((facets, samples)) = &self.pressure {
            return (facets, samples);
        }
        let facets = self.facets.get_or_insert_with(|| st.whole_surface(&self.split));
        let samples = self.samples.get_or_insert_with(|| st.sample_faces(facets));
        (facets, samples)
    }

    /// Samples for fix-only queries (`fix_footprints`, `supports`): reuses `samples` if already
    /// built, otherwise projects only facets whose `8h` spatial block some non-mirror fix may touch.
    pub(super) fn sampled_for_fixes(&mut self, st: &Study) -> (&[Facet], &[V3], Option<&[bool]>) {
        if self.samples.is_some() {
            let (f, s) = self.sampled(st, false);
            return (f, s, None);
        }
        let regions: Option<Vec<&Tape>> =
            st.s.fixes.iter().filter(|fx| !matches!(fx.boundary, Boundary::Mirror { .. })).map(|fx| if let RegionSel::Field(t) = &fx.region { Some(&**t) } else { None }).collect();
        let Some(regions) = regions else {
            let (f, s) = self.sampled(st, false);
            return (f, s, None);
        };
        let facets = self.facets.get_or_insert_with(|| st.whole_surface(&self.split));
        let (samples, active) = self.fix_samples.get_or_insert_with(|| {
            let mask = fix_block_mask(facets, &regions, st.ctx, st.h);
            let pts = st.sample_faces_where(facets, &mask);
            (pts, mask)
        });
        (facets, samples, Some(active))
    }

    /// Sample only where a fix's region may reach. Returns true if the saved
    /// surface must be discarded before a later whole-part read.
    /// A sample lies within half a step of its facet and its region's corners within 1.5 (`surface_samples`,
    /// `RegionSel::on_surface`), so a block whose box grown by two steps the region's bounds keep
    /// above 1e-9 h (both reads' tie) holds no facet any of them counts. Each kept facet is read as the
    /// whole surface's is, in its order.
    pub(super) fn only_near_fixes(&mut self, st: &Study) -> bool {
        let Study { s, ctx, h, .. } = *st;
        let regions: Option<Vec<&Tape>> =
            s.fixes.iter().filter(|fx| !matches!(fx.boundary, Boundary::Mirror { .. })).map(|fx| if let RegionSel::Field(t) = &fx.region { Some(&**t) } else { None }).collect();
        let Some(regions) = regions.filter(|_| self.facets.is_none()) else { return false };
        let facets = st.whole_surface_near(&self.split, &regions);
        let mask = fix_block_mask(&facets, &regions, ctx, h);
        let kept: Vec<Facet> = facets.into_iter().zip(mask).filter_map(|(f, keep)| keep.then_some(f)).collect();
        self.samples = Some(st.sample_faces(&kept));
        self.facets = Some(kept);
        true
    }

    pub(super) fn measure<T: Placed>(&mut self, st: &Study, cells: &[T], name: &str, kind: &str, subject: Subject, covered: &Coverage, region: &RegionSel) -> &mut SurfaceMeasure {
        let Study { s, ctx, dims, ref grid, .. } = *st;
        let m = SurfaceMeasure::of(name, kind, Some(subject), covered, surface_measure(&s.shape, Some(&st.local), ctx, grid, dims, cells, &self.split, region));
        self.measures.push(m);
        self.measures.last_mut().expect("just pushed")
    }
}

fn fix_block_mask(facets: &[Facet], regions: &[&Tape], ctx: &Ctx, h: f64) -> Vec<bool> {
    if facets.is_empty() || regions.is_empty() {
        return vec![false; facets.len()];
    }
    let block = 8.0 * h;
    let key = |f: &Facet| f.at.map(|v| (v / block).floor() as i64);
    let mut boxes: ink_core::hash::FxMap<[i64; 3], [(f64, f64); 3]> = ink_core::hash::FxMap::default();
    for f in facets {
        let grow = 2.0 * f.step;
        let b = boxes.entry(key(f)).or_insert([(f64::INFINITY, f64::NEG_INFINITY); 3]);
        for (a, side) in b.iter_mut().enumerate() {
            *side = f.corners.iter().fold(*side, |(lo, hi), p| (lo.min(p[a] - grow), hi.max(p[a] + grow)));
        }
    }
    let reached: ink_core::hash::FxMap<[i64; 3], bool> =
        boxes.into_par_iter().map(|(k, b)| (k, regions.iter().any(|t| !(eval_interval(t, ctx, b.map(|(lo, hi)| I::new(lo, hi)), None).lo > 1e-9 * h)))).collect();
    facets.iter().map(|f| reached[&key(f)]).collect()
}

#[derive(Default)]
pub(super) struct Holds {
    pub(super) clamps: Vec<Clamp>,
    pub(super) cross: Vec<Cross>,
    /// (fix, cell, point)
    pub(super) film_points: Vec<(usize, usize, V3)>,
    /// Sorted by cell, then fix.
    pub(super) held_parts: Vec<HeldPart>,
    pub(super) field: Vec<usize>,
    /// Per fix, the axes whose free motions are shared across a mirror (bit per axis).
    pub(super) shared_free: Vec<u8>,
    pub(super) tables: std::collections::HashMap<usize, CellHolds>,
    /// Precomputed surface footprints for fixes that already ran `on_surface` during `hold_fixes`
    /// (`film_fix` / `surface_fix`), so `fix_footprints` avoids recomputing `on_surface`.
    pub(super) surface_gathers: Vec<Option<Gather>>,
    pub(super) notes: Vec<Warning>,
}

fn contradiction(s: &crate::Setup, a: usize, b: Option<usize>, at: V3, x: f64, y: f64) -> SolveError {
    let tail = format!(
        "' hold the same material near {:?} mm on one axis at different values ({x} and {y}): they contradict each other; hold it by one, or give them the same value",
        at.map(|v| (v * 1000.0).round() / 1000.0)
    );
    let msg = match b {
        Some(b) => NamedMessage::with_two("fixes '", Subject::Fix(a), "' and '", Subject::Fix(b), tail),
        None => NamedMessage::with_subject("fixes '", Subject::Fix(a), format!("' and ''{tail}")),
    };
    SolveError::named(s, msg)
}

/// `fc`'s own face normal at `p`: `n_pt` only if it connects smoothly to the centroid's `n_q`
/// (keeps a coarse bore's radial normal, rejects a 60° wedge's adjacent face); else stepped off it.
fn contact_normal_at(shape: &Tape, ctx: &Ctx, p: V3, q: V3, n_pt: Option<V3>, n_q: Option<V3>, fc: &Facet, face_normal: Option<V3>) -> V3 {
    let face_ok = |n: V3| face_normal.is_none_or(|fnm| v3::dot(n, fnm) >= RIM);
    let nq_valid = n_q.filter(|&nq| face_ok(nq) && v3::dot(nq, fc.normal) > ON_SURFACE);
    let smooth_with = |p_at: V3, n: V3, nq: V3| -> bool {
        if v3::dot(n, nq) >= RIM {
            return true;
        }
        // Each 1/3 step turns < ~24.5°: a probe on a 60° crease's bisector cannot bridge faces,
        // while a curved bore (up to ~73° across a facet) passes.
        const SMOOTH_STEP: f64 = 0.91;
        let p1: V3 = std::array::from_fn(|k| (2.0 * p_at[k] + q[k]) / 3.0);
        let p2: V3 = std::array::from_fn(|k| (p_at[k] + 2.0 * q[k]) / 3.0);
        let gs = surface_normals(shape, ctx, &[p1, p2]);
        matches!(gs.as_slice(), [Some(n1), Some(n2)] if v3::dot(n, *n1) >= SMOOTH_STEP && v3::dot(*n1, *n2) >= SMOOTH_STEP && v3::dot(*n2, nq) >= SMOOTH_STEP)
    };
    let tight_ok = |p_at: V3, n: V3| {
        face_ok(n)
            && v3::dot(n, fc.normal) > ON_SURFACE
            && match nq_valid {
                Some(nq) => smooth_with(p_at, n, nq),
                None => v3::dot(n, fc.normal) >= RIM,
            }
    };
    if let Some(n) = n_pt
        && tight_ok(p, n)
    {
        return n;
    }
    let mut loose_hit: Option<V3> = None;
    if let Some(mut cur_n) = n_pt {
        let mut cur_p = p;
        let step = 0.25 * fc.step.max(1e-6);
        for _ in 0..2 {
            let candidates = [
                v3::sub(cur_p, v3::scale(cur_n, step)),
                v3::add(cur_p, v3::scale(cur_n, step)),
                v3::sub(cur_p, v3::scale(cur_n, 4.0 * step)),
                v3::add(cur_p, v3::scale(cur_n, 4.0 * step)),
            ];
            let gs = surface_normals(shape, ctx, &candidates);
            if let Some((_, Some(good))) = candidates.iter().zip(&gs).find(|&(&cp, g)| g.is_some_and(|g| tight_ok(cp, g))) {
                return *good;
            }
            if loose_hit.is_none() {
                loose_hit = gs.iter().flatten().copied().find(|&g| face_ok(g) && v3::dot(g, fc.normal) > ON_SURFACE);
            }
            if let Some((&cand_p, Some(g))) = candidates.iter().zip(&gs).find(|(_, g)| g.is_some_and(|g| v3::dot(g, cur_n).abs() < 0.9)) {
                cur_p = cand_p;
                cur_n = *g;
            } else {
                break;
            }
        }
    }
    if let Some(nq) = nq_valid {
        return nq;
    }
    if let Some(n) = n_pt
        && face_ok(n)
        && v3::dot(n, fc.normal) > ON_SURFACE
    {
        return n;
    }
    if let Some(g) = loose_hit {
        return g;
    }
    n_q.filter(|n| face_ok(*n) && (face_normal.is_some() || v3::dot(*n, fc.normal) > ON_SURFACE)).unwrap_or(fc.normal)
}

/// Where a surface integral's points land: the cell taking each along its normal, or else its
/// facet centre's.
pub(super) struct Landing<'a, T> {
    pub(super) cells: &'a [T],
    pub(super) at: &'a (dyn Fn([i64; 3]) -> std::ops::Range<usize> + Sync),
    pub(super) grid: &'a Grid,
    pub(super) finest: u8,
}

impl<T: Placed> Landing<'_, T> {
    pub(super) fn in_cells(&self, piece: &Facet, normal: V3) -> Vec<Facet> {
        let leaf = |p: V3| surface_cell(self.cells, self.at, self.grid, self.finest, p, normal, None).map(|(ci, _)| place(self.grid, &self.cells[ci]).1);
        facet_in_cells(piece, self.grid.origin, self.grid.h, &leaf)
    }

    pub(super) fn facet<'f>(&'f self, fc: &'f Facet, q: V3) -> Landed<'f, T> {
        Landed { on: self, fc, q, centre: None, area: 0.0 }
    }
}

/// A facet's points landing, and the area landed or otherwise taken.
pub(super) struct Landed<'f, T> {
    on: &'f Landing<'f, T>,
    fc: &'f Facet,
    q: V3,
    centre: Option<Option<(usize, V3, f64)>>,
    pub(super) area: f64,
}

impl<T: Placed> Landed<'_, T> {
    pub(super) fn cell(&mut self, p: V3, n: V3, centre: bool) -> Option<(usize, V3)> {
        let Landing { cells, at, grid, finest } = *self.on;
        surface_cell_or_centre(cells, at, grid, finest, p, n, self.fc.normal, self.q, centre, &mut self.centre)
    }

    pub(super) fn land(&mut self, p: V3, n: V3, weight: f64, centre: bool) -> Option<(usize, V3)> {
        let found = self.cell(p, n, centre);
        if found.is_some() {
            self.area += weight;
        }
        found
    }

    pub(super) fn covered(&self) -> Option<(Facet, f64)> {
        (self.area > 0.0).then_some((*self.fc, self.area / self.fc.area))
    }
}

/// Facet `fc` within its cells, cut along a field region's zero when partly in it, and what brings the pieces
/// to its share `reg`. `None` if the cut disagrees with it.
fn region_pieces(st: &Study, land: &Landing<Classified>, fc: &Facet, reg: f64, region: &RegionSel, carried: &dyn Fn(V3) -> V3) -> Option<(Vec<Facet>, f64)> {
    if reg >= 1.0 {
        return Some((land.in_cells(fc, fc.normal), 1.0));
    }
    let RegionSel::Field(rt) = region else { return None };
    let (within, by) = region_cut(rt, st.ctx, fc, fc.area * reg, carried, 1e-9 * st.h)?;
    Some((within.iter().flat_map(|p| land.in_cells(p, fc.normal)).collect(), by))
}

fn quadrature(pieces: Option<&(Vec<Facet>, f64)>, fc: &Facet, reg: f64, q: V3) -> Vec<(V3, f64)> {
    match pieces {
        Some((ps, by)) => ps.iter().flat_map(six_points).map(|(p, w)| (p, w * by)).collect(),
        None => vec![(q, fc.area * reg)],
    }
}

pub(super) fn hold_fixes(st: &Study, cells: &Cells, surf: &mut Surfaces) -> Result<Holds, SolveError> {
    let s = st.s;
    let mut out = Holds { shared_free: vec![0u8; s.fixes.len()], surface_gathers: vec![None; s.fixes.len()], ..Default::default() };
    let classified_at = |idx: [i64; 3]| cells.classified_at(st, idx);
    let finest = cells.classified.iter().map(|c| c.level).max().unwrap_or(0);
    let land = Landing { cells: &cells.classified, at: &classified_at, grid: &st.grid, finest };
    for (fi, fx) in s.fixes.iter().enumerate() {
        super::halt()?;
        match fx.boundary {
            Boundary::Mirror { axis, at } => mirror_fix(st, cells, fi, axis, at, &mut out)?,
            _ if fx.film.is_some() => film_fix(st, &land, surf, fi, &mut out)?,
            _ if (fx.normal && st.ndof == 3) || matches!(fx.region, RegionSel::Face { .. }) => surface_fix(st, &land, surf, fi, &mut out)?,
            _ => out.field.push(fi),
        }
    }
    super::halt()?;
    out.tables = field_holds(st, cells, &out.field, &mut out.held_parts)?;
    out.held_parts.sort_by_key(|p| (p.cell, p.fix));
    Ok(out)
}

impl Holds {
    /// A rigid field fix holding cell `ci_cls` on axis `d` when `at` lies strictly outside all
    /// of them (scale-invariant by the region's gradient); `None` if any holds `at`.
    pub(super) fn held_free_at(&self, st: &Study, ci_cls: usize, d: usize, at: V3) -> Option<usize> {
        let Study { s, ctx, h, ref distributing, .. } = *st;
        let held_parts = &self.held_parts;
        let on = &held_parts[held_parts.partition_point(|p| p.cell < ci_cls)..held_parts.partition_point(|p| p.cell <= ci_cls)];
        let mut holding: Option<usize> = None;
        for p in on {
            let fi = p.fix;
            let fx = &s.fixes[fi];
            if !fx.dofs[d] || distributing[fi] || fx.normal || fx.film.is_some() || matches!(fx.boundary, Boundary::Mirror { .. }) {
                continue;
            }
            let RegionSel::Field(rt) = &fx.region else { continue };
            let g = crate::eval::eval_grads(rt, ctx, &[at])[0];
            let held = match unit_plane(&g) {
                Some((_, d)) => -d <= 1e-9 * h,
                None => g[0].is_finite() && g[0] <= 0.0,
            };
            if held {
                return None;
            }
            holding.get_or_insert(fi);
        }
        holding
    }
}

/// Whether region face point `q` (plane `g`) is on or past the part's face `m`, facing within
/// 60°, by signed distances to float rounding only: any thicker free lip must be traced.
fn on_face(q: V3, g: &[f64; 4], r: &[f64; 4], m: &[f64; 4], sub: f64) -> bool {
    let (Some(ng), Some((nm, dm))) = (unit_normal(g), unit_plane(m)) else {
        return false;
    };
    let dr = match unit_plane(r) {
        Some((_, d)) => d,
        None if r[0] == 0.0 => 0.0,
        None => return false,
    };
    let rounding = 64.0 * f64::EPSILON * (v3::norm(q) + sub);
    dm - dr <= rounding && v3::dot(ng, nm) > 0.5
}

pub(super) fn material_of(c: &Classified) -> [f64; 27] {
    c.moments.unwrap_or(full_moments().map(|v| v * c.coef))
}

/// A cut cell's coefficient at each sample's material point, in cell coordinates (in mm, a
/// sliver read another bar's across a gap); with no solid point, the cell's own, never air's.
fn sample_coefs(st: &Study, c: &Classified, at: &[Option<V3>]) -> Vec<f64> {
    let (idx, pts): (Vec<usize>, Vec<V3>) = at.iter().enumerate().filter_map(|(i, q)| q.map(|q| (i, q))).unzip();
    let mut co = vec![c.coef; at.len()];
    for (i, k) in idx.into_iter().zip(st.coef_at(&pts)) {
        co[i] = k;
    }
    co
}

pub(super) fn add(to: &mut Vec<(FixMask, [f64; 27])>, mask: FixMask, m: [f64; 27], w: f64) {
    match to.iter_mut().find(|p| p.0 == mask) {
        Some(p) => p.1.iter_mut().zip(m).for_each(|(a, b)| *a += w * b),
        None => to.push((mask, m.map(|v| w * v))),
    }
}

#[cfg(test)]
mod tests;
