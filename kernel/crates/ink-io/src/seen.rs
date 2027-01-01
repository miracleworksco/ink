//! Viewing and export meshes: a field meshed and simplified, with the field's normals and its paint at triangle
//! corners, cut where paint steps (no triangle spans two paints; the mesh stays closed along the cut). Cached on
//! disk by tapes, box, context and options.

use ink_core::V3;
use ink_core::eval::{Ctx, eval_interval_plain_in};
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_kernel::mesh::{Limit, Mesh, Unresolved, mesh_whole_with_local};
use ink_kernel::octree::Local;
use std::sync::Arc;

mod cut;
mod normals;
mod paint;
#[cfg(test)]
mod tests;

use cut::{Sides, cut_paint};
use normals::{corner_normals, creased};
use paint::{Paint, beneath, split_paint};

/// Sampled at `res`, simplified to `tol` (else `tol_per_res` of res), triangles kept short along x for a strip
/// bent round arcs as tight as `bend`; res doubles while `limit` is exceeded (ink_kernel::mesh::mesh_checked).
#[derive(Clone, Copy, Debug)]
pub struct How {
    pub res: f64,
    pub limit: Limit,
    pub tol: Option<f64>,
    pub tol_per_res: f64,
    pub bend: Option<f64>,
    /// No triangle passes through another (`simplify_uncrossed`), for other programs to read as a solid.
    pub export: bool,
}

impl How {
    fn unsought(self) -> Self {
        How { limit: Limit { search: Limit::UNSOUGHT, ..self.limit }, ..self }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Viewed {
    pub verts: Vec<V3>,
    pub tris: Vec<[u32; 3]>,
    /// Three unit field normals per triangle.
    pub normals: Vec<[f32; 3]>,
    /// Where paint is read (`beneath`): each vertex's point, then the further points corners name.
    pub paint_at: Vec<V3>,
    /// Each triangle's corners' points in `paint_at`, as normals are a corner's: a vertex where a paint steps is
    /// one vertex with a point on each side of the step. Empty where every corner's is its vertex's.
    pub paint: Vec<[u32; 3]>,
    pub res: f64,
    pub tol: f64,
    /// Triangles at res, before simplification.
    pub uniform_triangles: usize,
    /// Machine instructions spent reading paint, and the field once sampled.
    pub paint_work: usize,
    pub field_work: usize,
    /// The farthest a vertex at res moved from the result (<= tol).
    pub moved: f64,
    pub unresolved: Unresolved,
    /// How far these triangles lie from the field, where an export measured it. Kept in the same file as the triangles
    /// it was measured of, under the key they are made by (the field, its inputs, box, res, tolerance and this code),
    /// so it is never read back for others. In the body's own frame: a placement adds its own error (`Meshed::off`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deviation: Option<crate::simplify::Deviation>,
    #[serde(skip)]
    pub cached: bool,
}

impl Viewed {
    pub fn mesh(&self) -> Mesh {
        Mesh { verts: self.verts.clone(), tris: self.tris.clone() }
    }

    /// Triangle `f`'s corners' points in `paint_at`.
    pub fn paint_of(&self, f: usize) -> [u32; 3] {
        self.paint.get(f).copied().unwrap_or(self.tris[f])
    }
}

pub static HITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
pub static MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A visible change in a paint value (0 to 1).
const PAINT_STEP: f64 = 1.0 / 64.0;

/// Paint is read this fraction of res beneath the surface: a paint chosen by a body's own field (zero on the
/// surface) would otherwise flip point to point; small so thin material still reads its own paint.
const BENEATH_PER_RES: f64 = 1e-3;

/// The corners a finer block must hold for its tape to be made for the surface sought at them (`corner_normals`,
/// `Local::dense`), some tens of values each. At 1, 2, 4 and 8 curves rendered within about 1% of the same cycles;
/// the swept pipe, whose corners are few, ran the fewest instructions from 4.
const SOUGHT: usize = 4;

/// Triangles across which a paint steps stay as sampled and are cut along the step (`cut_paint`).
pub fn mesh(tape: &Arc<Tape>, paint: &[Arc<Tape>], ctx: &Ctx, lo: V3, hi: V3, how: How) -> Viewed {
    mesh_with(tape, paint, ctx, lo, hi, how, true, true, false).0
}

/// As `mesh`, skipping corner normals and/or beneath-surface paint points when the caller does not
/// use them (STL, uniform-color 3MF, print-check), and optionally measuring mesh-to-field deviation
/// on the same warmed `Local` octree.
#[allow(clippy::too_many_arguments)]
pub fn mesh_with(
    tape: &Arc<Tape>,
    paint: &[Arc<Tape>],
    ctx: &Ctx,
    lo: V3,
    hi: V3,
    how: How,
    want_normals: bool,
    want_paint_at: bool,
    measure: bool,
) -> (Viewed, Option<crate::simplify::Deviation>) {
    let (key, ctx) = asked(tape, paint, ctx, lo, hi, how, want_normals, want_paint_at);
    if let Some(mut v) = key.and_then(kept) {
        // Made for what measures nothing (`ink print-check`), it is measured once and kept from then on.
        let mut dev = v.deviation.filter(|_| measure);
        if measure && dev.is_none() {
            let local = Local::new(tape, &ctx, lo, 8.0 * v.res).with_bounds(hi);
            let step = if v.tol > 0.0 { v.tol } else { v.res / 30.0 } / 4.0;
            dev = Some(crate::simplify::deviation_local(&local, &v.mesh(), v.res, step, 2.0 * v.res));
            v.deviation = dev.filter(|d| d.is_finite());
            if let Some(k) = key.filter(|_| v.deviation.is_some()) {
                ink_kernel::cache::store(KIND, k, &v);
            }
        }
        return (v, dev);
    }
    MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Drawn before for a picture alone: only what it may have missed is still to be sought.
    let whole = want_normals && want_paint_at && !measure && how.limit.search != Limit::UNSOUGHT;
    let drawn = whole.then(|| asked(tape, paint, &ctx, lo, hi, how.unsought(), true, true).0).flatten();
    if let Some(mut v) = drawn.and_then(|k| ink_kernel::cache::load::<Viewed>(KIND, k)) {
        v.unresolved = missed(tape, paint, &ctx, lo, hi, how);
        ink_kernel::cache::computed();
        if let Some(k) = key {
            ink_kernel::cache::store(KIND, k, &v);
        }
        return (v, None);
    }
    let (mut v, _, dev) = made_with(tape, paint, &ctx, lo, hi, how, want_normals, want_paint_at, measure, None);
    v.deviation = dev.filter(|d| d.is_finite());
    ink_kernel::cache::computed();
    if let Some(k) = key {
        ink_kernel::cache::store(KIND, k, &v);
    }
    (v, dev)
}

/// `mesh`'s triangles, normals and paint points for a picture alone. What they may have missed is not sought
/// (`Unresolved::unsought`), which can take more than drawing them, unless `mesh` has already kept it.
pub fn mesh_unsought(tape: &Arc<Tape>, paint: &[Arc<Tape>], ctx: &Ctx, lo: V3, hi: V3, how: How) -> Viewed {
    let (full, _) = asked(tape, paint, ctx, lo, hi, how, true, true);
    match full.and_then(kept) {
        Some(v) => v,
        None => mesh(tape, paint, ctx, lo, hi, how.unsought()),
    }
}

fn kept(key: u128) -> Option<Viewed> {
    let v = ink_kernel::cache::load::<Viewed>(KIND, key)?;
    HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    ink_kernel::cache::served();
    Some(Viewed { cached: true, ..v })
}

/// The key a mesh is kept under and the context it is made in.
#[allow(clippy::too_many_arguments)]
fn asked(tape: &Arc<Tape>, paint: &[Arc<Tape>], ctx: &Ctx, lo: V3, hi: V3, how: How, want_normals: bool, want_paint_at: bool) -> (Option<u128>, Ctx) {
    let tapes: Vec<&Tape> = std::iter::once(&**tape).chain(paint.iter().map(|t| &**t)).collect();
    ink_kernel::cache::ask_region(crate::code(), "seen mesh", &tapes, ctx, (lo, hi), |fp| {
        fp.f64(how.res).f64(how.limit.bricks as f64).f64(how.limit.search).f64(how.tol.unwrap_or(-1.0)).f64(how.tol_per_res);
        fp.f64(how.bend.unwrap_or(-1.0)).f64(how.export as u8 as f64);
        if !want_normals || !want_paint_at {
            fp.word(u64::from(want_normals) | (u64::from(want_paint_at) << 1));
        }
    })
}

/// As `mesh_with`, re-running simplification with an extra output-triangle
/// checker (e.g. world-placed STL float32 folds) without reading or writing the
/// body-local disk cache.
#[allow(clippy::too_many_arguments)]
pub fn mesh_with_check(
    tape: &Arc<Tape>,
    paint: &[Arc<Tape>],
    ctx: &Ctx,
    lo: V3,
    hi: V3,
    how: How,
    want_normals: bool,
    want_paint_at: bool,
    measure: bool,
    extra_bad: &(dyn Fn(&Mesh) -> Vec<u32> + Sync),
) -> (Viewed, Option<crate::simplify::Deviation>) {
    let (v, _, dev) = made_with(tape, paint, ctx, lo, hi, how, want_normals, want_paint_at, measure, Some(extra_bad));
    (v, dev)
}

const AREA_SAMPLES: f64 = 1000.0;

const AREA_CELLS: f64 = 2048.0;

/// Surface area in lo..hi (about two triangles per res squared) from one tangent-plane sample per crossed cell,
/// refined from 16 cells across toward AREA_SAMPLES points; a fold within a cell counts once. Cached.
pub fn surface(tape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3) -> f64 {
    ink_kernel::cache::memo_region(
        crate::code(),
        "seen surface",
        &[&**tape],
        ctx,
        (lo, hi),
        |_| {},
        |ctx| {
            let mut cells: f64 = 16.0;
            loop {
                let (found, _) = ink_kernel::feature::surface(tape, ctx, lo, hi, cells);
                let n = found.len() as f64;
                if n >= AREA_SAMPLES / 2.0 || cells >= AREA_CELLS {
                    return found.iter().map(|p| p.2).sum::<f64>();
                }
                cells = (cells * (AREA_SAMPLES / n.max(1.0)).sqrt()).min(AREA_CELLS);
            }
        },
    )
}

const KIND: &str = "meshes";

pub fn make(tape: &Arc<Tape>, paint: &[Arc<Tape>], ctx: &Ctx, lo: V3, hi: V3, how: How) -> Viewed {
    made(tape, paint, ctx, lo, hi, how).0
}

/// `make`, and the paint reads it cost (`Paint::reads`).
fn made(tape: &Arc<Tape>, paint: &[Arc<Tape>], ctx: &Ctx, lo: V3, hi: V3, how: How) -> (Viewed, [usize; 3]) {
    let (v, reads, _) = made_with(tape, paint, ctx, lo, hi, how, true, true, false, None);
    (v, reads)
}

#[allow(clippy::too_many_arguments)]
fn made_with(
    tape: &Arc<Tape>,
    paint: &[Arc<Tape>],
    ctx: &Ctx,
    lo: V3,
    hi: V3,
    how: How,
    want_normals: bool,
    want_paint_at: bool,
    measure: bool,
    extra_bad: Option<&(dyn Fn(&Mesh) -> Vec<u32> + Sync)>,
) -> (Viewed, [usize; 3], Option<crate::simplify::Deviation>) {
    assert!(paint.iter().all(|t| t.outputs().len() == 1), "each paint channel must be a single-output tape");
    let many = together(tape, paint);
    let paint_local = (!paint.is_empty()).then(|| Local::new(&many, ctx, lo, (8.0 * how.res).max(1e-3)).with_bounds(hi));
    let fits = std::sync::atomic::AtomicUsize::new(0);
    let (h, fine, unresolved, local) = sampled(tape, paint_local.as_ref(), ctx, lo, hi, how, &fits);
    let tol = how.tol.unwrap_or(how.tol_per_res * h);
    let uniform_triangles = fine.tris.len();
    let (work0, blocks0) = (local.work(), local.blocks_work());
    let field = |p: &[V3]| local.eval(p);
    let under = |p: &[V3]| beneath(&local, p, BENEATH_PER_RES * h);
    let paint = Paint { tapes: paint, many: &many, bounds: paint_local.as_ref(), ctx, under: &under, origin: lo, hi, size: 8.0 * h, reads: Default::default(), fits: &fits };
    let (fine, at) = split_paint(fine, &paint, h);
    let cut = cut_paint(fine, &at, &paint);
    let sides = Sides::new(&paint, &cut);
    let reads = |q: &[(V3, u32, u32)]| sides.read(q);
    let seams = crate::simplify::Seams { region: &cut.region, seam: &cut.seam, reads: &reads };
    // Pre-narrow crowded half-blocks only where the level-0 block tape is very large (e.g. long sweeps
    // with 1,800-3,700 ops): simplifying's field probes then read ~130-op half-block tapes instead of
    // 2,000+ ops, while sparing modest tapes (e.g. swept pipe at ~1,193 ops).
    local.dense_at(&cut.mesh.verts, -1, 16, 1536);
    let along_x = how.bend.map(|r| (8.0 * r * tol).sqrt());
    let seam_opt = (!paint.tapes.is_empty()).then_some(&seams);
    let simple = if how.export && tol > 0.0 {
        match extra_bad {
            Some(check) => crate::simplify::simplify_uncrossed_checking(&cut.mesh, tol, Some(&field), along_x, &cut.keep, seam_opt, check),
            None => crate::simplify::simplify_uncrossed(&cut.mesh, tol, Some(&field), along_x, &cut.keep, seam_opt),
        }
    } else {
        crate::simplify::simplify(&cut.mesh, tol, Some(&field), along_x, &cut.keep, seam_opt)
    };
    sides.counted(&paint);
    let moved = simple.moved.iter().fold(0.0f64, |a, &d| a.max(d));
    let (m, at, corners) = cut.closed(simple, &paint, &at);
    let normals = if want_normals {
        let dense = |p: &[V3]| local.dense(p, SOUGHT);
        corner_normals(&m, &field, &|p: &[V3]| local.grads(p), &dense, &creased(&local, ctx, &m.verts, tol.max(h * f64::EPSILON)), h)
    } else {
        Vec::new()
    };
    let paint_at = if want_paint_at || !paint.tapes.is_empty() { under(&at) } else { at };
    let deviation = measure.then(|| {
        let step = if tol > 0.0 { tol } else { h / 30.0 } / 4.0;
        crate::simplify::deviation_local(&local, &m, h, step, 2.0 * h)
    });
    let mut reads = paint.reads.get();
    reads[2] += fits.load(std::sync::atomic::Ordering::Relaxed) + paint_local.as_ref().map_or(0, |l| l.blocks_work());
    let v = Viewed {
        verts: m.verts,
        tris: m.tris,
        normals,
        paint_at,
        paint: corners,
        res: h,
        tol,
        uniform_triangles,
        paint_work: reads[1] + reads[2],
        field_work: (local.work() - work0) + (local.blocks_work() - blocks0),
        moved,
        unresolved,
        deviation: None,
        cached: false,
    };
    (v, reads, deviation)
}

/// The mesh at `how.res`, or the first of its doublings within `how.limit`, before simplification.
fn sampled<'a>(
    tape: &'a Arc<Tape>,
    paint: Option<&Local<'_>>,
    ctx: &'a Ctx,
    lo: V3,
    hi: V3,
    how: How,
    fits: &std::sync::atomic::AtomicUsize,
) -> (f64, Mesh, Unresolved, Local<'a>) {
    let (mut h, mut limit) = (how.res, how.limit);
    // Paint-uniform blocks may be drawn whole, except for a strip bent round arcs.
    let even = |b| paint_fits(paint, ctx, b, fits);
    let even = how.bend.is_none().then_some(&even as &ink_kernel::mesh::Even<'_>);
    let (fine, mut unresolved, local) = loop {
        match mesh_whole_with_local(tape, ctx, lo, hi, h, limit, how.tol.unwrap_or(how.tol_per_res * h), even) {
            Some(m) => break m,
            None => (h, limit.search) = (2.0 * h, 0.25 * limit.search),
        }
    };
    if h > how.res {
        unresolved.refused = how.res;
    }
    (h, fine, unresolved, local)
}

/// The paints as one tape. With none, the field: never read.
fn together(tape: &Arc<Tape>, paint: &[Arc<Tape>]) -> Arc<Tape> {
    if paint.is_empty() { tape.clone() } else { Arc::new(Tape::many(&paint.iter().map(|t| &**t).collect::<Vec<_>>())) }
}

/// What `mesh` may have missed, without simplifying its triangles again.
fn missed(tape: &Arc<Tape>, paint: &[Arc<Tape>], ctx: &Ctx, lo: V3, hi: V3, how: How) -> Unresolved {
    let many = together(tape, paint);
    let local = (!paint.is_empty()).then(|| Local::new(&many, ctx, lo, (8.0 * how.res).max(1e-3)).with_bounds(hi));
    sampled(tape, local.as_ref(), ctx, lo, hi, how, &Default::default()).2
}

/// Whether no paint changes by a step over b, the instructions spent added to `work`.
fn paint_fits(local: Option<&Local<'_>>, ctx: &Ctx, b: [I; 3], work: &std::sync::atomic::AtomicUsize) -> bool {
    let Some(local) = local else { return true };
    let sub = local.tape_over(&b);
    work.fetch_add(sub.work(ink_core::tape::Pass::Box), std::sync::atomic::Ordering::Relaxed);
    thread_local! {
        static PAINT_VALS: std::cell::Cell<Vec<I>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut vals = PAINT_VALS.with(std::cell::Cell::take);
    eval_interval_plain_in(&sub, ctx, b, None, &mut vals);
    let ok = sub.outputs().iter().all(|&o| {
        let r = vals[o];
        r.hi.clamp(0.0, 1.0) - r.lo.clamp(0.0, 1.0) <= PAINT_STEP
    });
    if vals.capacity() <= 65536 {
        PAINT_VALS.with(|c| c.set(vals));
    }
    ok
}

/// Sound partition version of `paint_fits` for `split_paint` boxes that straddle `local`'s level-0 grid:
/// evaluates the tiny level-0 block tapes overlapping `b` and hulls their ranges per channel.
fn paint_fits_split(local: Option<&Local<'_>>, ctx: &Ctx, b: [I; 3], work: &std::sync::atomic::AtomicUsize) -> bool {
    let Some(local) = local else { return true };
    thread_local! {
        static PAINT_VALS: std::cell::Cell<Vec<I>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut vals = PAINT_VALS.with(std::cell::Cell::take);
    let mut hull: Vec<I> = Vec::new();
    let mut ok = true;
    let covered = local.for_each_block_overlapping(&b, 8, |sub, sb| {
        if !ok {
            return;
        }
        work.fetch_add(sub.work(ink_core::tape::Pass::Box), std::sync::atomic::Ordering::Relaxed);
        eval_interval_plain_in(sub, ctx, sb, None, &mut vals);
        let outs = sub.outputs();
        if hull.is_empty() {
            hull.extend(outs.iter().map(|&o| vals[o]));
        } else {
            for (h, o) in hull.iter_mut().zip(outs) {
                let r = vals[o];
                h.lo = h.lo.min(r.lo);
                h.hi = h.hi.max(r.hi);
            }
        }
        if hull.iter().any(|r| r.hi.clamp(0.0, 1.0) - r.lo.clamp(0.0, 1.0) > PAINT_STEP) {
            ok = false;
        }
    });
    if vals.capacity() <= 65536 {
        PAINT_VALS.with(|c| c.set(vals));
    }
    if covered { ok } else { paint_fits(Some(local), ctx, b, work) }
}

fn lerp(a: V3, b: V3, s: f64) -> V3 {
    std::array::from_fn(|k| a[k] + s * (b[k] - a[k]))
}
