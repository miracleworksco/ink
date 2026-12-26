//! Sharp inside corners of a solve's surface, surveyed when a stress read asks,
//! and the mask that reads stress apart within a margin of those load passes.

use crate::cells::place;
use crate::eval::{Ctx, eval_points};
use crate::numerics::max_nonfinite;
use crate::solution::{Extreme, NO_FIX, Solution};
use crate::tape::Tape;
use ink_core::interval::{I, add_dir, div_o, mul_dir, mul_o};
use ink_core::{V3, v3};
use ink_kernel::cache;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};

mod geometry;
mod groove;
mod mirror;
mod survey;

use geometry::read_back;
pub(crate) use geometry::{Geometry, Surface};
pub use survey::surface_radius;

/// Share of the part's most strain below which a cell carries no load: rounding noise
/// past a rigid hold reads ~1e-14, a lightly loaded clip ~1e-5.
pub(crate) const LOAD_FLOOR: f64 = 1e-9;

pub(crate) const BATCH: usize = 64;
const MAX_SHAPES: usize = 8;
const MAX_CREASED_PER_SHAPE: usize = 16_384;

type CreasedKey = ([u64; 3], u64);
type CreasedCache = RwLock<HashMap<CreasedKey, bool>>;
type SurfaceKey = (u128, [u64; 3], [u64; 3], u64);

fn shared_creased(shape_fp: u128) -> Arc<CreasedCache> {
    static SHAPES: OnceLock<Mutex<Vec<(u128, Arc<CreasedCache>)>>> = OnceLock::new();
    let mut list = SHAPES.get_or_init(|| Mutex::new(Vec::new())).lock().expect("creased shapes");
    if let Some(pos) = list.iter().position(|(k, _)| *k == shape_fp) {
        let entry = list.remove(pos);
        let arc = entry.1.clone();
        list.push(entry);
        return arc;
    }
    if list.len() >= MAX_SHAPES {
        list.remove(0);
    }
    let arc = Arc::new(RwLock::new(HashMap::new()));
    list.push((shape_fp, arc.clone()));
    arc
}

fn shared_surface(key: SurfaceKey, build: impl FnOnce() -> Arc<Surface>) -> Arc<Surface> {
    static SURFACES: OnceLock<Mutex<HashMap<SurfaceKey, Weak<Surface>>>> = OnceLock::new();
    let map = SURFACES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(s) = map.lock().expect("surfaces").get(&key).and_then(Weak::upgrade) {
        return s;
    }
    let built = build();
    let mut guard = map.lock().expect("surfaces");
    guard.retain(|_, w| w.strong_count() > 0);
    if let Some(existing) = guard.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    guard.insert(key, Arc::downgrade(&built));
    built
}

pub(crate) struct Blocks {
    size: f64,
    map: ink_core::hash::FxMap<[i64; 3], Vec<u32>>,
}

impl Blocks {
    fn new(size: f64, pts: impl Iterator<Item = V3>) -> Blocks {
        let mut map: ink_core::hash::FxMap<[i64; 3], Vec<u32>> = ink_core::hash::FxMap::default();
        for (i, p) in pts.enumerate() {
            map.entry(Self::key(size, p)).or_default().push(i as u32);
        }
        Blocks { size, map }
    }

    fn key(size: f64, p: V3) -> [i64; 3] {
        p.map(|v| (v / size).floor() as i64)
    }

    pub(crate) fn near(&self, p: V3) -> impl Iterator<Item = usize> + '_ {
        let k = Self::key(self.size, p);
        (0..27).flat_map(move |o| self.map.get(&[k[0] + o % 3 - 1, k[1] + o / 3 % 3 - 1, k[2] + o / 9 - 1]).into_iter().flatten().map(|&i| i as usize))
    }

    pub(crate) fn near_box(&self, lo: V3, hi: V3) -> impl Iterator<Item = usize> + '_ {
        let klo = Self::key(self.size, lo);
        let khi = Self::key(self.size, hi);
        (klo[2]..=khi[2])
            .flat_map(move |z| (klo[1]..=khi[1]).flat_map(move |y| (klo[0]..=khi[0]).flat_map(move |x| self.map.get(&[x, y, z]).into_iter().flatten().map(|&i| i as usize))))
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Corner {
    pub(crate) crease: Crease,
    pub(crate) near: Arc<[u32]>,
    pub(crate) close: Arc<[u32]>,
}

type Found = Option<Corner>;

impl Corner {
    pub(crate) fn loaded(&self, loads: &Loads) -> bool {
        self.close.iter().any(|&i| loads.loaded[i as usize])
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct Crease {
    pub(crate) at: V3,
    along: V3,
    lo: f64,
    hi: f64,
}

impl Crease {
    pub(crate) fn within(at: V3, along: Option<V3>, ctr: V3, own: f64) -> Crease {
        let point = Crease { at, along: [0.0; 3], lo: 0.0, hi: 0.0 };
        let Some(along) = along else { return point };
        let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
        for k in 0..3 {
            let (b0, b1) = (ctr[k] - 0.5 * own - at[k], ctr[k] + 0.5 * own - at[k]);
            if along[k] == 0.0 {
                if !(b0 <= 0.0 && 0.0 <= b1) {
                    return point;
                }
                continue;
            }
            let (t0, t1) = (b0 / along[k], b1 / along[k]);
            (lo, hi) = (lo.max(t0.min(t1)), hi.min(t0.max(t1)));
        }
        if lo <= hi { Crease { at, along, lo, hi } } else { point }
    }

    fn middle(&self) -> V3 {
        v3::add(self.at, v3::scale(self.along, 0.5 * (self.lo + self.hi)))
    }

    fn distance(&self, p: V3) -> f64 {
        let d = v3::sub(p, self.at);
        let t = v3::dot(d, self.along).clamp(self.lo, self.hi);
        v3::norm(v3::sub(d, v3::scale(self.along, t)))
    }

    /// Exact: the squared gap is one quadratic along the line between its crossings of
    /// the box's face planes, least at its vertex or an end.
    fn box_gap(&self, ctr: V3, half: f64) -> f64 {
        let gap = |t: f64| {
            let p = v3::add(self.at, v3::scale(self.along, t));
            (0..3).map(|a| ((p[a] - ctr[a]).abs() - half).max(0.0).powi(2)).sum::<f64>().sqrt()
        };
        let mut ts = vec![self.lo, self.hi];
        for k in 0..3 {
            if self.along[k] != 0.0 {
                for b in [ctr[k] - half, ctr[k] + half] {
                    let t = (b - self.at[k]) / self.along[k];
                    if self.lo < t && t < self.hi {
                        ts.push(t);
                    }
                }
            }
        }
        ts.sort_by(f64::total_cmp);
        let mut least = gap(self.lo).min(gap(self.hi));
        for w in ts.windows(2) {
            let mid = 0.5 * (w[0] + w[1]);
            let (mut qa, mut qb) = (0.0, 0.0);
            for k in 0..3 {
                let p = self.at[k] + self.along[k] * mid;
                let b = if p < ctr[k] - half {
                    ctr[k] - half
                } else if p > ctr[k] + half {
                    ctr[k] + half
                } else {
                    continue;
                };
                qa += self.along[k] * self.along[k];
                qb += 2.0 * self.along[k] * (self.at[k] - b);
            }
            if qa > 0.0 {
                least = least.min(gap((-qb / (2.0 * qa)).clamp(w[0], w[1])));
            }
        }
        least
    }
}

pub struct Corners {
    pub(crate) shape: Arc<Tape>,
    pub(crate) ctx: Ctx,
    strength: Option<Arc<Tape>>,
    judge: f64,
    pub(crate) margin: f64,
    /// The planes (axis, place) `shape` has its images across, where it is a whole of which the study solves a part.
    mirrors: Vec<(usize, f64)>,
    /// That whole, where this is the part: searched for corners too.
    pub(crate) whole: Option<Box<Corners>>,
    geometry: OnceLock<Geometry>,
    pub(crate) climbed: OnceLock<(Vec<(u32, V3)>, Vec<u32>)>,
    #[cfg(test)]
    unshared: bool,
}

impl Corners {
    pub fn new(shape: Arc<Tape>, ctx: Ctx, strength: Option<Arc<Tape>>, judge: f64, margin: f64) -> Corners {
        Corners {
            shape,
            ctx,
            strength,
            judge,
            margin,
            mirrors: Vec::new(),
            whole: None,
            geometry: OnceLock::new(),
            climbed: OnceLock::new(),
            #[cfg(test)]
            unshared: false,
        }
    }

    /// With `whole`, this part and its images across `mirrors` (axis, place). A corner of the whole on or beside a plane
    /// can be an outside corner of the part, or lie half in each.
    pub fn mirrored(self, whole: Arc<Tape>, mirrors: Vec<(usize, f64)>) -> Corners {
        let whole = Corners { mirrors, ..Corners::new(whole, self.ctx.clone(), self.strength.clone(), self.judge, self.margin) };
        Corners { whole: Some(Box::new(whole)), ..self }
    }

    #[cfg(test)]
    fn new_unshared(shape: Arc<Tape>, ctx: Ctx, strength: Option<Arc<Tape>>, judge: f64, margin: f64) -> Corners {
        Corners { unshared: true, ..Corners::new(shape, ctx, strength, judge, margin) }
    }

    pub(crate) fn geometry(&self, sol: &Solution) -> &Geometry {
        ink_kernel::once::get_or_compute(&self.geometry, || Geometry::new(self, sol))
    }

    fn kept(&self, sol: &Solution, shape_fp: Option<u128>) -> Option<u128> {
        if std::env::var_os("INK_NO_CACHE").is_some() {
            return None;
        }
        let mut fp = ink_core::graph::Fingerprint::default();
        fp.key(sol.key?).f64(self.judge).f64(self.margin).key(shape_fp?);
        Some(cache::key(crate::code(), fp.value()))
    }

    pub(crate) fn keep(&self) {
        let Some(geo) = self.geometry.get() else { return };
        let Some(k) = geo.kept_at else { return };
        let mut kept = geo.kept.lock().expect("kept");
        let surveyed = geo.surveyed.load(Ordering::SeqCst);
        if *kept >= surveyed {
            return;
        }
        static WRITE: Mutex<()> = Mutex::new(());
        let _write = WRITE.lock().expect("corners write");
        let n = geo.surface.cands.len();
        let mut all = cache::load("corners", k).and_then(|e| read_back(e, n, geo.n_cells)).unwrap_or_else(|| vec![None; n]);
        for (slot, f) in all.iter_mut().zip(&geo.read_back) {
            if slot.is_none() {
                slot.clone_from(f);
            }
        }
        {
            let found = geo.found.lock().expect("corners");
            for (slot, f) in all.iter_mut().zip(found.iter()) {
                if f.is_some() {
                    slot.clone_from(f);
                }
            }
        }
        let entries: Vec<(u32, Found)> = all.into_iter().enumerate().filter_map(|(c, f)| f.map(|f| (c as u32, f))).collect();
        cache::store("corners", k, &entries);
        *kept = surveyed;
    }

    pub(crate) fn survey(&self, sol: &Solution, which: &[usize]) {
        let geo = self.geometry(sol);
        let mut todo: Vec<usize> = {
            let found = geo.found.lock().expect("corners");
            which.iter().copied().filter(|&c| found[c].is_none()).collect()
        };
        todo.sort_unstable();
        todo.dedup();
        if todo.is_empty() {
            return;
        }
        let (back, todo): (Vec<usize>, Vec<usize>) = todo.into_iter().partition(|&c| geo.read_back[c].is_some());
        let (mut creases, mut compute) = (Vec::new(), Vec::new());
        {
            let shared = geo.surface.creases.lock().expect("surface creases");
            for c in todo {
                match shared[c] {
                    Some(cr) => creases.push((c, cr)),
                    None => compute.push(c),
                }
            }
        }
        if !compute.is_empty() {
            let computed: Vec<(usize, Option<Crease>)> = compute.par_iter().map(|&c| (c, geo.find_crease(&self.shape, self.judge, c))).collect();
            let mut shared = geo.surface.creases.lock().expect("surface creases");
            for &(c, cr) in &computed {
                shared[c].get_or_insert(cr);
            }
            creases.extend(computed);
        }
        let g = sol.grid();
        let out: Vec<(usize, Found)> = creases
            .into_iter()
            .map(|(c, cr)| {
                let f = cr.map(|crease| about(crease, self.margin, geo.cells.near(crease.middle()).map(|ci| (ci as u32, place(&g, &sol.cells[ci])))));
                (c, f)
            })
            .collect();
        let new = out.len();
        if new > 0 {
            cache::computed();
        }
        let mut found = geo.found.lock().expect("corners");
        let mut corners = geo.found_corners.lock().expect("found corners");
        for c in back {
            if found[c].is_none() {
                let f = geo.read_back[c].clone().expect("read back");
                if f.is_some() {
                    corners.push(c as u32);
                }
                found[c] = Some(f);
            }
        }
        for (c, f) in out {
            if found[c].is_none() {
                if f.is_some() {
                    corners.push(c as u32);
                }
                found[c] = Some(f);
            }
        }
        drop(corners);
        drop(found);
        if new > 0 {
            geo.surveyed.fetch_add(new, Ordering::SeqCst);
        }
        geo.generation.fetch_add(1, Ordering::SeqCst);
    }
}

/// Loaded rounds beside each other their cells read only in part.
pub struct UnreadRounds {
    /// The most the peak there may be, and where.
    pub most: Extreme,
    /// That round's radius, and its cells.
    pub radius: f64,
    pub cell: f64,
    pub lo: V3,
    pub hi: V3,
    /// Points of them, and how far about each is theirs.
    pub on: Vec<(V3, f64)>,
}

impl UnreadRounds {
    /// How many times the read there `most` is.
    pub fn under_read(&self) -> f64 {
        round_under_read((self.radius / self.cell).max(ROUNDS.start))
    }

    /// With all of `r`, no higher.
    fn with(mut self, r: UnreadRounds) -> UnreadRounds {
        self.lo = std::array::from_fn(|a| self.lo[a].min(r.lo[a]));
        self.hi = std::array::from_fn(|a| self.hi[a].max(r.hi[a]));
        self.on.extend(r.on);
        self
    }

    /// Cells it reads its peak on as near as any.
    pub fn read_on(&self) -> f64 {
        self.radius / ROUNDS.end
    }
}

/// How many times the read beside a loaded inside round of radius `cells` cells its peak may be. Near a notch of any
/// depth, load and shape the stress goes by the distance from its tip and its radius alone (Creager and Paris), and
/// cells read it as that field some way in: a cell and a quarter while they hold the round only in part, and less by as
/// much as they hold it better past that. Over the worst of 780 reads of ellipses (1 + 2 a / b), slots and edge notches
/// 1.5 to 25 radii deep, 0.3 to 8 cells in radius, by 4% at 2.5 cells and 7% or more elsewhere (2026-12-25).
fn round_under_read(cells: f64) -> f64 {
    let from = 1.25 * (crate::RESOLVED_RADIUS_CELLS / cells).min(1.0) + 0.5 * cells;
    2.0 * (2.0 * from / cells).sqrt() / (1.0 + 0.5 * cells / from)
}

/// The rounds asked for their peak, in cells of radius: a smaller one is a corner to them, and a larger one reads as
/// near as any peak does.
const ROUNDS: std::ops::Range<f64> = 0.2..6.0;

impl Solution {
    /// The inside rounds of `ROUNDS`, no corners and clear of the supports, whose peak may be over the `value` read at
    /// `peak`, those beside each other as one, the highest first: cells split about one peak, or a peak on a wide round,
    /// say nothing of them. Apart, the round `peak` is on, whose own grids judge it where they all peak there. Each stress
    /// is read over `scale` there, where given.
    pub fn unread_rounds(&self, value: f64, peak: Option<V3>, scale: Option<&dyn Fn(&[V3]) -> Vec<f64>>) -> (Vec<UnreadRounds>, Option<UnreadRounds>) {
        let Some(c) = self.corners.as_deref() else { return (Vec::new(), None) };
        let geo = c.geometry(self);
        let clear = |r: &&(u32, f64, V3)| self.near_support[r.0 as usize] == NO_FIX && self.cells[r.0 as usize].frac >= 0.5 && r.1.is_finite();
        let reads: Vec<&(u32, f64, V3)> = self.reads().iter().filter(clear).collect();
        let over = scale.map(|f| f(&reads.iter().map(|r| r.2).collect::<Vec<_>>()));
        let least = value / round_under_read(ROUNDS.start);
        let high: Vec<(f64, V3)> = reads.iter().enumerate().map(|(i, r)| (over.as_ref().map_or(r.1, |o| r.1 / o[i]), r.2)).filter(|h| h.0 > least).collect();
        let near = Blocks::new((1.5 * geo.surface.largest).max(f64::MIN_POSITIVE), high.iter().map(|h| h.1));
        let mut rounds: Vec<UnreadRounds> = (0..geo.surface.cands.len())
            .into_par_iter()
            .filter_map(|k| {
                let (_, ctr, own) = geo.surface.cands[k];
                let beside = |j: &usize| (0..3).all(|a| (high[*j].1[a] - ctr[a]).abs() <= 1.5 * own);
                let read = near.near(ctr).filter(beside).map(|j| high[j].0).max_by(f64::total_cmp)?;
                let (radius, at) = geo.round(&c.shape, c.judge, k, ROUNDS.end)?;
                let most = read * round_under_read((radius / own).max(ROUNDS.start));
                Some(UnreadRounds { most: Extreme { value: most, at }, radius, cell: own, lo: at, hi: at, on: vec![(at, 2.0 * own + 0.5 * radius)] })
            })
            .collect();
        // The peak's own round: from the widest at the peak, all reached a cell at a time that are no smaller to speak of.
        // A keyway in its rim or a hole beside it is another's.
        let beside = |r: &UnreadRounds, p: V3| (0..3).all(|a| (r.most.at[a] - p[a]).abs() <= 1.5 * r.cell);
        let mut front: Vec<V3> = peak.into_iter().collect();
        let own = front.first().map_or(0.0, |p| rounds.iter().filter(|r| beside(r, *p)).map(|r| r.radius).fold(0.0, f64::max));
        let mut held: Vec<UnreadRounds> = Vec::new();
        while let Some(p) = front.pop() {
            for r in rounds.extract_if(.., |r| r.radius >= 0.7 * own && beside(r, p)) {
                front.push(r.most.at);
                held.push(r);
            }
        }
        held.sort_by(|a, b| b.most.value.total_cmp(&a.most.value));
        let held = held.into_iter().reduce(UnreadRounds::with);
        rounds.retain(|r| r.most.value > value);
        rounds.sort_by(|a, b| b.most.value.total_cmp(&a.most.value).then(a.most.at.iter().zip(&b.most.at).fold(std::cmp::Ordering::Equal, |o, (x, y)| o.then(x.total_cmp(y)))));
        // Each taken with all it reaches by steps of two cells.
        let mut apart: Vec<UnreadRounds> = Vec::new();
        while !rounds.is_empty() {
            let mut one = rounds.remove(0);
            while let Some(i) = rounds.iter().position(|r| (0..3).all(|a| r.hi[a] >= one.lo[a] - 2.0 * r.cell && r.lo[a] <= one.hi[a] + 2.0 * r.cell)) {
                one = one.with(rounds.remove(i));
            }
            apart.push(one);
        }
        (apart, held)
    }
}

fn about(crease: Crease, margin: f64, cells: impl Iterator<Item = (u32, (V3, f64))>) -> Corner {
    let within = margin + crease.hi.max(-crease.lo);
    let (mut near, mut close) = (Vec::new(), Vec::new());
    for (ci, (ctr, size)) in cells {
        if (0..3).map(|a| ((crease.at[a] - ctr[a]).abs() - size).max(0.0).powi(2)).sum::<f64>() > within * within {
            continue;
        }
        near.push(ci);
        if crease.box_gap(ctr, 0.5 * size) <= margin {
            close.push(ci);
        }
    }
    Corner { crease, near: near.into(), close: close.into() }
}

#[derive(Clone)]
pub(crate) struct Loads {
    pub(crate) loaded: Vec<bool>,
    pub(crate) order: Vec<u32>,
    pub(crate) relevant: Vec<bool>,
}

fn cell_chunks(n: usize) -> impl IndexedParallelIterator<Item = std::ops::Range<usize>> {
    const SIZE: usize = 4096;
    (0..n).into_par_iter().step_by(SIZE).map(move |i| i..(i + SIZE).min(n))
}

impl Loads {
    pub(crate) fn new(sol: &Solution, corners: &Corners, geo: &Geometry) -> Loads {
        // Initialize reads (and SPR adjacency) once before parallel chunks so worker threads
        // don't race through `OnceLock` and recompute all surface stress reads N times.
        let _ = sol.reads();
        // Each read over its own material's stiffness and strength: a laminate's stiff layer
        // over its soft one's stiffness hid every steel corner beside it.
        let reads: Vec<[f64; 2]> = cell_chunks(sol.cells.len())
            .flat_map_iter(|chunk| {
                let rs: Vec<Vec<MaterialRead>> = chunk.clone().map(|i| if sol.cells[i].frac > 0.0 { sol.material_reads(i) } else { Vec::new() }).collect();
                let ys = corners.strength.as_ref().map(|t| {
                    let mut at = Vec::new();
                    eval_points(t, &corners.ctx, &rs.iter().flatten().map(|r| r.at).collect::<Vec<_>>(), &mut at);
                    at
                });
                let mut k = 0;
                chunk.zip(rs).map(move |(i, r)| {
                    let mult = sol.cells[i].mult;
                    let strain = most(r.iter().map(|r| r.value / (r.coef * mult)));
                    let used = ys.as_ref().map_or(0.0, |ys| most(r.iter().zip(&ys[k..]).map(|(r, &y)| used(r.value, y, r.yield_))));
                    k += r.len();
                    [strain, used]
                })
            })
            .collect();
        let peaks = [0, 1].map(|col| reads.iter().map(|r| r[col]).filter(|v| v.is_finite()).fold(0.0, f64::max));
        let share = reads
            .into_iter()
            .enumerate()
            .map(|(i, r)| if sol.cells[i].frac <= 0.0 || sol.near_support[i] != NO_FIX { 0.0 } else { most_share(r.into_iter().zip(peaks)) })
            .collect();
        Self::from_share(sol, geo, share)
    }

    /// Band-wide conservative load mask over `u(dp) = u_0 + sum_k dp_k * u_k` with `|dp_k| <= |w_k|`.
    /// Because stress (hence von Mises strain and yield utilization) is a seminorm linear in `u`,
    /// the triangle inequality bounds every cell's read from above and the reverse triangle
    /// inequality bounds the global peak from below across the entire band box.
    /// Returns `None` if any basis solution's cells or per-location reads do not align with nominal.
    pub(crate) fn over(sol: &Solution, rates: &[(f64, &Solution)], corners: &Corners, geo: &Geometry) -> Option<Loads> {
        let active: Vec<(f64, &Solution)> = rates.iter().copied().filter(|&(w, _)| w != 0.0).collect();
        if active.is_empty() {
            return Some(Self::new(sol, corners, geo));
        }
        let compatible_lam = |a: Option<&crate::laminate::Laminate>, b: Option<&crate::laminate::Laminate>| match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.n.map(f64::to_bits) == b.n.map(f64::to_bits)
                    && a.d.map(f64::to_bits) == b.d.map(f64::to_bits)
                    && a.fa.to_bits() == b.fa.to_bits()
                    && (a.a.0.to_bits(), a.a.1.to_bits()) == (b.a.0.to_bits(), b.a.1.to_bits())
                    && (a.b.0.to_bits(), a.b.1.to_bits()) == (b.b.0.to_bits(), b.b.1.to_bits())
                    && a.yields.map(|y| y.map(f64::to_bits)) == b.yields.map(|y| y.map(f64::to_bits))
            }
            _ => false,
        };
        let compatible_cell = |a: &crate::cells::SimCell, b: &crate::cells::SimCell| {
            a.idx == b.idx
                && a.nodes == b.nodes
                && a.level == b.level
                && a.sub == b.sub
                && a.mask == b.mask
                && a.frac.to_bits() == b.frac.to_bits()
                && a.mult.to_bits() == b.mult.to_bits()
                && a.coef.to_bits() == b.coef.to_bits()
                && a.nu.to_bits() == b.nu.to_bits()
                && a.material.as_deref().map(|m| m.map(f64::to_bits)) == b.material.as_deref().map(|m| m.map(f64::to_bits))
                && compatible_lam(a.lam.as_deref(), b.lam.as_deref())
        };
        if !sol.surface_points.is_sorted_by_key(|p| p.0)
            || active.iter().any(|&(w, r)| {
                !w.is_finite()
                    || r.physics != sol.physics
                    || r.h.to_bits() != sol.h.to_bits()
                    || r.origin.map(f64::to_bits) != sol.origin.map(f64::to_bits)
                    || r.dims != sol.dims
                    || r.depth != sol.depth
                    || r.cells.len() != sol.cells.len()
                    || r.node_idx != sol.node_idx
                    || r.near_support != sol.near_support
                    || r.u.len() != sol.u.len()
                    || r.held.len() != sol.held.len()
                    || !r.held.iter().zip(&sol.held).all(|(a, b)| a.0 == b.0)
                    || r.surface_points.len() != sol.surface_points.len()
                    || !r.surface_points.iter().zip(sol.surface_points.iter()).all(|(a, b)| a.0 == b.0 && a.1.map(f64::to_bits) == b.1.map(f64::to_bits))
                    || !r.cells.iter().zip(&sol.cells).all(|(rc, sc)| compatible_cell(rc, sc))
            })
        {
            return None;
        }
        let _ = sol.spr_adj();
        for &(_, r) in &active {
            let _ = r.spr_adj();
        }
        let bounds: Option<Vec<[f64; 4]>> = cell_chunks(sol.cells.len())
            .map(|chunk| {
                let rs0: Vec<Vec<MaterialReadBounds>> = chunk.clone().map(|i| if sol.cells[i].frac > 0.0 { sol.material_reads_bounded(i) } else { Vec::new() }).collect();
                let ys = corners.strength.as_ref().map(|t| {
                    let mut at = Vec::new();
                    eval_points(t, &corners.ctx, &rs0.iter().flatten().map(|r| r.at).collect::<Vec<_>>(), &mut at);
                    at
                });
                let mut k = 0;
                let mut out = Vec::with_capacity(chunk.len());
                for (i, r0) in chunk.zip(rs0) {
                    let n = r0.len();
                    let y_slice = ys.as_deref().map(|ys| &ys[k..k + n]);
                    k += n;
                    if n == 0 {
                        out.push([0.0; 4]);
                        continue;
                    }
                    let mult = sol.cells[i].mult;
                    let rsk: Vec<(f64, Vec<MaterialReadBounds>)> = active.iter().map(|&(w, r)| (w.abs(), r.material_reads_bounded(i))).collect();
                    let aligned = rsk.iter().all(|(_, rk)| rk.len() == n && r0.iter().zip(rk).all(|(a, b)| a.same_location(b)));
                    if !aligned {
                        return None;
                    }
                    let (strain_hi, strain_lo) = cell_band(&r0, &rsk, |r, _| ratio_band(r.lo, r.hi, mul_o(I::point(r.coef), I::point(mult))));
                    let (used_hi, used_lo) = match y_slice {
                        Some(ys) => cell_band(&r0, &rsk, |r, j| used_band(r.lo, r.hi, ys[j], r.yield_)),
                        None => (0.0, 0.0),
                    };
                    out.push([strain_hi, strain_lo, used_hi, used_lo]);
                }
                Some(out)
            })
            .try_reduce(Vec::new, |mut acc, mut part| {
                acc.append(&mut part);
                Some(acc)
            });
        let bounds = bounds?;
        let most_lo = |hi_col: usize, lo_col: usize| -> f64 {
            sol.cells.iter().zip(&bounds).filter(|(c, b)| c.frac > 0.0 && b[hi_col].is_finite() && b[lo_col].is_finite()).map(|(_, b)| b[lo_col]).fold(0.0_f64, f64::max)
        };
        let strain_most_lo = most_lo(0, 1);
        let used_most_lo = corners.strength.as_ref().map(|_| most_lo(2, 3));
        let share: Vec<f64> = (0..sol.cells.len())
            .map(|i| {
                if sol.cells[i].frac <= 0.0 || sol.near_support[i] != NO_FIX {
                    return 0.0;
                }
                let s = load_share_over(bounds[i][0], strain_most_lo);
                match used_most_lo {
                    Some(u_lo) => s.max(load_share_over(bounds[i][2], u_lo)),
                    None => s,
                }
            })
            .collect();
        Some(Self::from_share(sol, geo, share))
    }

    fn from_share(sol: &Solution, geo: &Geometry, share: Vec<f64>) -> Loads {
        let loaded: Vec<bool> = share.iter().map(|&s| s > 0.0).collect();
        let mut blocks: HashMap<[i64; 3], f64> = HashMap::new();
        for (i, &s) in share.iter().enumerate().filter(|(_, s)| **s > 0.0) {
            let k = Blocks::key(geo.reach, sol.cell_center(i));
            let b = blocks.entry(k).or_insert(0.0);
            *b = b.max(s);
        }
        let priority: Vec<f64> = geo
            .surface
            .cands
            .iter()
            .map(|c| {
                let k = Blocks::key(geo.reach, c.1);
                (0..27).filter_map(|o| blocks.get(&[k[0] + o % 3 - 1, k[1] + o / 3 % 3 - 1, k[2] + o / 9 - 1])).fold(0.0, |m: f64, &v| m.max(v))
            })
            .collect();
        let relevant: Vec<bool> = priority.iter().map(|&p| p > 0.0).collect();
        let mut order: Vec<u32> = (0..geo.surface.cands.len() as u32).filter(|&c| relevant[c as usize]).collect();
        order.sort_by(|&a, &b| priority[b as usize].total_cmp(&priority[a as usize]).then(a.cmp(&b)));
        Loads { loaded, order, relevant }
    }
}

/// Outward-rounded `[hi, lo]` bounds on a cell's peak seminorm read over `|dp_k| <= w_k`,
/// given location-aligned outward-rounded reads across nominal and every rate solution.
fn cell_band(r0: &[MaterialReadBounds], rsk: &[(f64, Vec<MaterialReadBounds>)], val: impl Fn(&MaterialReadBounds, usize) -> (f64, f64)) -> (f64, f64) {
    const PAD_UP: f64 = 1.0 + 1e-12;
    const PAD_DN: f64 = 1.0 - 1e-12;
    let (mut hi_max, mut lo_max) = (0.0_f64, 0.0_f64);
    for (j, m0) in r0.iter().enumerate() {
        let (v0_hi, v0_lo) = val(m0, j);
        let delta = rsk.iter().fold(0.0_f64, |acc, (w, rk)| {
            let (vk_hi, _) = val(&rk[j], j);
            add_dir(acc, mul_dir(*w, vk_hi, true), true)
        });
        let hi = mul_dir(add_dir(v0_hi, delta, true), PAD_UP, true);
        let lo = if hi.is_finite() { mul_dir(add_dir(v0_lo, -delta, false).max(0.0), PAD_DN, false) } else { 0.0 };
        hi_max = max_nonfinite(hi_max, hi);
        lo_max = lo_max.max(lo);
    }
    (hi_max, lo_max)
}

fn ratio_band(v_lo: f64, v_hi: f64, den: I) -> (f64, f64) {
    if v_lo.is_nan() || v_hi.is_nan() || !den.is_finite() || !(den.lo > 0.0) {
        return (f64::INFINITY, 0.0);
    }
    let v_lo = v_lo.max(0.0);
    let v_hi = v_hi.max(0.0);
    if !v_hi.is_finite() {
        return (f64::INFINITY, 0.0);
    }
    if v_hi == 0.0 {
        return (0.0, 0.0);
    }
    let hi = div_o(I::point(v_hi), den).hi;
    let lo = if v_lo == 0.0 { 0.0 } else { div_o(I::point(v_lo), den).lo.max(0.0) };
    (hi, lo)
}

fn used_band(v_lo: f64, v_hi: f64, field: f64, own: Option<f64>) -> (f64, f64) {
    let (f_hi, f_lo) = ratio_band(v_lo, v_hi, I::point(field));
    match own {
        Some(own) => {
            let (o_hi, o_lo) = ratio_band(v_lo, v_hi, I::point(own));
            (f_hi.max(o_hi), f_lo.max(o_lo))
        }
        None => (f_hi, f_lo),
    }
}

fn load_share_over(hi: f64, most_lo: f64) -> f64 {
    if !hi.is_finite() {
        f64::INFINITY
    } else if hi > mul_dir(LOAD_FLOOR, most_lo, false) {
        if most_lo > 0.0 { hi / most_lo } else { f64::INFINITY }
    } else {
        0.0
    }
}

pub(crate) struct MaterialRead {
    pub(crate) at: V3,
    pub(crate) value: f64,
    pub(crate) coef: f64,
    pub(crate) yield_: Option<f64>,
}

pub(crate) struct MaterialReadBounds {
    pub(crate) at: V3,
    pub(crate) layer: Option<u8>,
    pub(crate) lo: f64,
    pub(crate) hi: f64,
    pub(crate) coef: f64,
    pub(crate) yield_: Option<f64>,
}

impl MaterialReadBounds {
    fn same_location(&self, other: &Self) -> bool {
        self.at.iter().zip(other.at).all(|(a, b)| a.to_bits() == b.to_bits())
            && self.layer == other.layer
            && self.coef.to_bits() == other.coef.to_bits()
            && self.yield_.map(f64::to_bits) == other.yield_.map(f64::to_bits)
    }
}

/// NaN reads as unbounded (`f64::max` would drop it).
fn most(vs: impl Iterator<Item = f64>) -> f64 {
    vs.fold(0.0, max_nonfinite)
}

fn over(v: f64, strength: f64) -> f64 {
    if strength > 0.0 { v / strength } else { f64::INFINITY }
}

fn used(v: f64, field: f64, own: Option<f64>) -> f64 {
    most(std::iter::once(over(v, field)).chain(own.map(|own| over(v, own))))
}

fn most_share(reads: impl Iterator<Item = (f64, f64)>) -> f64 {
    reads.map(|(v, most)| load_share(v, most)).fold(0.0, f64::max)
}

fn load_share(strain: f64, most: f64) -> f64 {
    if !strain.is_finite() {
        f64::INFINITY
    } else if strain > LOAD_FLOOR * most {
        strain / most
    } else {
        0.0
    }
}

#[derive(Clone, Default)]
pub(crate) struct Mask {
    margin: f64,
    near: ink_core::hash::FxMap<u32, Vec<Crease>>,
}

impl Mask {
    pub(crate) fn any(&self) -> bool {
        !self.near.is_empty()
    }

    pub(crate) fn count(&self, i: usize) -> usize {
        self.near.get(&(i as u32)).map_or(0, Vec::len)
    }

    pub(crate) fn reads(&self, i: usize, p: V3) -> bool {
        self.near.get(&(i as u32)).is_none_or(|xs| xs.iter().all(|x| x.distance(p) >= self.margin))
    }
}

#[derive(Clone, Default)]
pub(crate) struct LeftOut {
    taken: usize,
    generation: usize,
    pub(crate) mask: Arc<Mask>,
}

#[derive(Default)]
pub(crate) struct Left(pub(crate) Mutex<LeftOut>, pub(crate) OnceLock<Option<V3>>, pub(crate) OnceLock<Option<(V3, f64)>>);

impl Clone for Left {
    fn clone(&self) -> Left {
        Left(Mutex::new(self.0.lock().expect("left out").clone()), self.1.clone(), self.2.clone())
    }
}

impl LeftOut {
    pub(crate) fn take_in(&mut self, geo: &Geometry, loads: &Loads, margin: f64) -> bool {
        let generation = geo.generation.load(Ordering::SeqCst);
        if generation == self.generation {
            return false;
        }
        let found = geo.found.lock().expect("corners");
        let corners = geo.found_corners.lock().expect("found corners");
        let mut grew = false;
        while self.taken < corners.len() {
            let c = corners[self.taken] as usize;
            self.taken += 1;
            if let Some(Some(corner)) = &found[c]
                && corner.loaded(loads)
            {
                let mask = Arc::make_mut(&mut self.mask);
                mask.margin = margin;
                for &i in corner.near.iter() {
                    mask.near.entry(i).or_default().push(corner.crease);
                }
                grew = true;
            }
        }
        self.generation = generation;
        grew
    }
}

#[cfg(test)]
mod survey_tests;
#[cfg(test)]
mod tests;
