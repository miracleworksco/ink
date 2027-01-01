//! Rays through the exact field: every crossing of every part's surface along a view ray, front
//! to back, each with its depth and outward normal. No mesh is made.
//!
//! The picture is cut into tiles and each tile's column of depth into slabs. Interval arithmetic
//! over a slab's box proves it all air or all material, or narrows the part's tape to what can
//! matter there, so the rays of a tile share that work. A slab also carries the bounds of the
//! field's rate of change along the view: where it never rises or never falls there, each ray
//! crosses the slab's surface at most once and needs only the values at its ends. Inside any
//! other slab a ray's stretch is narrowed to where that rate lets the field reach zero from both
//! ends, and halved until its interval, or its rate's, proves it holds no crossing or exactly
//! one; that one is bracketed and polished to rounding. A crossing is never stepped over: a
//! stretch is only skipped when its interval, or its rate from a value at its end, excludes the
//! surface.

mod camera;
mod corner;
mod root;
#[cfg(test)]
mod tests;
mod tiles;

use crate::model::Model;
pub use camera::Camera;
use ink_core::V3;
use ink_core::eval::{Ctx, Region, eval_grad, eval_interval_grad, eval_interval_in, eval_interval_linear, eval_point};
use ink_core::interval::{I, add_o, meet, mul_o, sub_o};
use ink_core::sign::inside;
use ink_core::tape::Tape;
use rayon::prelude::*;
use root::{monotonic, normal, rate_along, root, window};
use std::cell::Cell;
use std::sync::Arc;
use tiles::{Found, Kind, Narrow, Tiles};

/// One crossing of a part's surface along a ray.
#[derive(Clone, Copy, Debug)]
pub struct Crossing {
    pub t: f64,
    /// Outward unit normal, from the gradient or the local boundary at a jump.
    pub n: [f32; 3],
    pub part: u16,
    /// Into material, else out of it.
    pub enter: bool,
    /// The ray starts in material here: the face a section's cutting plane makes.
    pub cut: bool,
}

/// A ray's crossings, sorted by part and then depth.
#[derive(Clone, Debug, Default)]
pub struct Hits {
    pub c: Vec<Crossing>,
}

impl Hits {
    /// The nearest crossing: what is seen.
    pub fn first(&self) -> Option<&Crossing> {
        self.c.iter().filter(|c| c.enter).min_by(|a, b| a.t.total_cmp(&b.t))
    }

    pub fn of(&self, part: u16) -> &[Crossing] {
        let a = self.c.partition_point(|c| c.part < part);
        let b = self.c.partition_point(|c| c.part <= part);
        &self.c[a..b]
    }

    /// The spans of depth in a part's material.
    pub fn material(&self, part: u16) -> Vec<(f64, f64)> {
        self.of(part).chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].t, c[1].t)).collect()
    }
}

/// A stretch of a ray: its ends' depths and values, the field's rate along it there, and how
/// many halvings to defer `eval_interval_grad` after an unproductive gradient pass.
type Stretch = ((f64, f64), (f64, f64), I, u8);

/// A stretch's `skip` marking a crossing bracket narrower than the box the kernel judges a zero
/// in (`ink_core::sign::at_box`, `Tracer::seam_edge`'s): the crossing is placed at its far end,
/// on its far end's side, as `root` places one.
const PLACED: u8 = u8::MAX;

/// What a ray reuses from the last on its thread: nothing a ray traces is allocated per ray.
#[derive(Default)]
struct Scratch {
    slots: Vec<I>,
    stack: Vec<Stretch>,
    near: Vec<(f64, u16)>,
    found: Vec<Crossing>,
}

/// How far along a ray a part is traced: in a tracer that stops at what is seen, to its first
/// crossing and no deeper than `limit`; and only between depths `lo` and `hi`.
#[derive(Clone, Copy)]
struct Reach {
    first_only: bool,
    limit: f64,
    lo: f64,
    hi: f64,
}

impl Reach {
    const ALL: Reach = Reach { first_only: false, limit: f64::INFINITY, lo: f64::NEG_INFINITY, hi: f64::INFINITY };
}

/// A zero of a narrowed tape `Tracer::value` met: where, the tape's gradient there, and whether
/// the step either side of it judged it (else the whole tape did, where the ray is).
#[derive(Clone, Copy)]
struct Zero {
    w: V3,
    g: [f64; 4],
    judged: bool,
}

thread_local! {
    /// The zeros met while a slab's crossings are found for every ray alike (`Alike`).
    static ZEROS: Cell<Option<Vec<Zero>>> = const { Cell::new(None) };
}

fn met_zero(w: V3, g: [f64; 4], judged: bool) {
    ZEROS.with(|z| {
        if let Some(mut list) = z.take() {
            list.push(Zero { w, g, judged });
            z.set(Some(list));
        }
    });
}

#[cfg(test)]
thread_local! {
    /// Under test: the zeros `Tracer::value` has asked the kernel to judge on this thread.
    pub(crate) static JUDGED: Cell<usize> = const { Cell::new(0) };
}

thread_local! {
    static SCRATCH: Cell<Scratch> = Cell::new(Scratch::default());
}

/// Compact per-tile spatial index of assembly parts for `first_only` rays: each cell stores
/// `(part_id, clipped_t0)` sorted ascending by `clipped_t0`, so `nearest` checks only the parts
/// overlapping the ray's tile and breaks immediately once `clipped_t0 > best.t`.
struct SpatialGrid {
    origin: [f64; 2],
    cell: f64,
    nx: usize,
    ny: usize,
    offsets: Vec<u32>,
    entries: Vec<(u16, f64)>,
}

impl SpatialGrid {
    fn build(model: &Model, cam: &Camera, window: ([f64; 2], [f64; 2]), cell: f64, cut: Option<f64>, pad: f64, only: Option<&[u16]>) -> Option<Self> {
        let origin = [window.0[0] - pad, window.0[1] - pad];
        let span = [window.1[0] + pad - origin[0], window.1[1] + pad - origin[1]];
        if !(span[0] > 0.0 && span[1] > 0.0 && cell > 0.0) {
            return None;
        }
        let nx = ((span[0] / cell).ceil() as usize).max(1);
        let ny = ((span[1] / cell).ceil() as usize).max(1);
        if nx.saturating_mul(ny) > 500_000 {
            return None;
        }
        let mut buckets: Vec<Vec<(u16, f64)>> = vec![Vec::new(); nx * ny];
        let eps = 1e-12 * model.extent().max(1.0);
        for (k, p) in model.parts.iter().enumerate() {
            if only.is_some_and(|only| !only.contains(&(k as u16))) {
                continue;
            }
            let (a, b, t) = cam.window(p.lo, p.hi);
            let lo = [a[0].max(window.0[0]) - pad, a[1].max(window.0[1]) - pad];
            let hi = [b[0].min(window.1[0]) + pad, b[1].min(window.1[1]) + pad];
            let t = (cut.map_or(t.0 - pad, |c| c.max(t.0 - pad)), t.1 + pad);
            if !(lo[0] < hi[0] && lo[1] < hi[1] && t.0 < t.1) {
                continue;
            }
            let bound = (p.lo.map(|x| x - pad), p.hi.map(|x| x + pad));
            let ix0 = (((lo[0] - origin[0]) / cell).floor() as isize).clamp(0, nx as isize - 1) as usize;
            let ix1 = (((hi[0] - origin[0]) / cell).floor() as isize).clamp(0, nx as isize - 1) as usize;
            let iy0 = (((lo[1] - origin[1]) / cell).floor() as isize).clamp(0, ny as isize - 1) as usize;
            let iy1 = (((hi[1] - origin[1]) / cell).floor() as isize).clamp(0, ny as isize - 1) as usize;
            for iy in iy0..=iy1 {
                let cy = (origin[1] + iy as f64 * cell, origin[1] + (iy + 1) as f64 * cell);
                let row = iy * nx;
                for ix in ix0..=ix1 {
                    let cx = (origin[0] + ix as f64 * cell, origin[0] + (ix + 1) as f64 * cell);
                    if let Some((ct0, _)) = cam.clip(cx, cy, t, bound) {
                        buckets[row + ix].push((k as u16, (ct0 - eps).max(t.0)));
                    }
                }
            }
        }
        let total: usize = buckets.iter().map(Vec::len).sum();
        let mut offsets = Vec::with_capacity(nx * ny + 1);
        let mut entries = Vec::with_capacity(total);
        offsets.push(0);
        for mut b in buckets {
            b.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            entries.extend(b);
            offsets.push(entries.len() as u32);
        }
        Some(SpatialGrid { origin, cell, nx, ny, offsets, entries })
    }

    #[inline]
    fn at(&self, p: [f64; 2]) -> Option<&[(u16, f64)]> {
        let ix = ((p[0] - self.origin[0]) / self.cell).floor();
        let iy = ((p[1] - self.origin[1]) / self.cell).floor();
        if ix < 0.0 || iy < 0.0 || ix >= self.nx as f64 || iy >= self.ny as f64 {
            return None;
        }
        let idx = iy as usize * self.nx + ix as usize;
        let a = self.offsets[idx] as usize;
        let b = self.offsets[idx + 1] as usize;
        Some(&self.entries[a..b])
    }
}

/// Stack-allocated set of assembly parts proven all-air over a picture bracket up to `limit`.
#[derive(Clone, Copy)]
pub(crate) struct ClearParts {
    pub(crate) limit: f64,
    parts: [u16; 16],
    len: u8,
}

impl ClearParts {
    #[inline]
    fn contains(&self, part: u16) -> bool {
        self.parts[..self.len as usize].contains(&part)
    }
}

/// A model seen by a camera over a window of the picture, optionally from a cutting plane on.
pub struct Tracer<'a> {
    pub cam: Camera,
    ctx: &'a Ctx,
    parts: Vec<Tiles>,
    /// Per-tile spatial index for multi-part `first_only` views.
    spatial: Option<SpatialGrid>,
    /// Each part's whole tape: what a zero of the field is judged by.
    whole: Vec<&'a Arc<Tape>>,
    /// The depth rays start at: a section's cutting plane.
    pub cut: Option<f64>,
    /// The stretch of a ray below which a sign change is taken as one crossing.
    eps: f64,
    /// Rays stop at what is seen: only the nearest crossing is found. A view without hidden
    /// edges needs no more, and an assembly's insides are never traced.
    first_only: bool,
    /// Each part's place among them nearest first along the view: of two parts seen at one
    /// depth (faces flush), the nearer-boxed is seen, whichever is traced first.
    rank: Vec<u16>,
    /// Rays slant through the model's axes and trace every crossing: a stretch's box holds far
    /// more than the stretch, and a ray may run beside a slanting face for its whole length
    /// (`clear_along`). A view that stops at what is seen (an isometric) seldom does.
    slanted: bool,
    /// A slab whose tape reads only the depth is traced once for every ray alike (`Alike`).
    reuse: bool,
    /// Tighten the rolling ball test on ambiguous stretches of a fillet.
    tighten: bool,
    /// Pre-check same-sign stretches with a midpoint evaluation before calling `eval_interval_grad`.
    mid_precheck: bool,
    /// The rays traced since it was made, whole or in part: what a test of the edge search counts.
    #[cfg(test)]
    pub rays: std::sync::atomic::AtomicUsize,
    /// The stretches `isolate` has taken up: what a test of a ray's cost counts.
    #[cfg(test)]
    steps: std::sync::atomic::AtomicUsize,
    /// The interval-gradient passes `isolate` ran.
    #[cfg(test)]
    grad_evals: std::sync::atomic::AtomicUsize,
    /// The slabs whose crossings a ray took from another's (`Alike`).
    #[cfg(test)]
    reused: std::sync::atomic::AtomicUsize,
}

pub(crate) fn crossing_precision(extent: f64) -> f64 {
    1e-9 * extent.max(1e-9)
}

impl<'a> Tracer<'a> {
    /// `tile` is the side of a tile in the picture: a few pixels of whoever casts the rays.
    pub fn new(model: &'a Model, cam: Camera, window: ([f64; 2], [f64; 2]), tile: f64, cut: Option<f64>) -> Tracer<'a> {
        Tracer::of(model, cam, window, tile, cut, false, None)
    }

    /// As `new`; `first_only` stops every ray at what is seen, and `only` traces those parts alone.
    pub fn of(model: &'a Model, cam: Camera, window: ([f64; 2], [f64; 2]), tile: f64, cut: Option<f64>, first_only: bool, only: Option<&[u16]>) -> Tracer<'a> {
        let ext = model.extent().max(1e-9);
        let pad = 1e-6 * ext;
        let mut order: Vec<u16> = (0..model.parts.len() as u16).collect();
        let near = |k: &u16| cam.window(model.parts[*k as usize].lo, model.parts[*k as usize].hi).2.0;
        order.sort_by(|a, b| near(a).total_cmp(&near(b)));
        let mut rank = vec![0u16; order.len()];
        for (r, &k) in order.iter().enumerate() {
            rank[k as usize] = r as u16;
        }
        let multi_part = model.parts.len() > 1;
        let part_tile_for = |p: &crate::model::Part, lo: [f64; 2], hi: [f64; 2]| {
            if !multi_part {
                return tile;
            }
            let half = 0.5 * tile;
            let half_tiles = (((hi[0] - lo[0]) / half).ceil() as usize).max(1).saturating_mul((((hi[1] - lo[1]) / half).ceil() as usize).max(1));
            if half_tiles <= 16384 && (p.tape.len() >= 150 || !p.tape.jumps.is_empty()) { half } else { tile }
        };
        let parts: Vec<Tiles> = if first_only {
            model
                .parts
                .iter()
                .enumerate()
                .map(|(k, p)| {
                    let (a, b, t) = cam.window(p.lo, p.hi);
                    if only.is_some_and(|only| !only.contains(&(k as u16))) {
                        return Tiles::empty(a, tile);
                    }
                    let lo = [a[0].max(window.0[0]) - pad, a[1].max(window.0[1]) - pad];
                    let hi = [b[0].min(window.1[0]) + pad, b[1].min(window.1[1]) + pad];
                    let t = (cut.map_or(t.0 - pad, |c| c.max(t.0 - pad)), t.1 + pad);
                    if !(lo[0] < hi[0] && lo[1] < hi[1] && t.0 < t.1) {
                        return Tiles::empty(lo, tile);
                    }
                    let bound = (p.lo.map(|x| x - pad), p.hi.map(|x| x + pad));
                    Tiles::new_lazy(&p.tape, lo, hi, t, bound, part_tile_for(p, lo, hi))
                })
                .collect()
        } else {
            model
                .parts
                .par_iter()
                .enumerate()
                .map(|(k, p)| {
                    let (a, b, t) = cam.window(p.lo, p.hi);
                    if only.is_some_and(|only| !only.contains(&(k as u16))) {
                        return Tiles::empty(a, tile);
                    }
                    let lo = [a[0].max(window.0[0]) - pad, a[1].max(window.0[1]) - pad];
                    let hi = [b[0].min(window.1[0]) + pad, b[1].min(window.1[1]) + pad];
                    let t = (cut.map_or(t.0 - pad, |c| c.max(t.0 - pad)), t.1 + pad);
                    if !(lo[0] < hi[0] && lo[1] < hi[1] && t.0 < t.1) {
                        return Tiles::empty(lo, tile);
                    }
                    let bound = (p.lo.map(|x| x - pad), p.hi.map(|x| x + pad));
                    Tiles::new(&p.tape, &model.ctx, &cam, lo, hi, t, bound, part_tile_for(p, lo, hi))
                })
                .collect()
        };
        let spatial = if first_only && model.parts.len() > 1 { SpatialGrid::build(model, &cam, window, tile, cut, pad, only) } else { None };
        Tracer {
            cam,
            ctx: &model.ctx,
            parts,
            spatial,
            whole: model.parts.iter().map(|p| &p.tape).collect(),
            cut,
            eps: crossing_precision(ext),
            first_only,
            rank,
            slanted: !first_only && cam.d.iter().filter(|x| **x != 0.0).count() > 1,
            reuse: true,
            tighten: true,
            mid_precheck: true,
            #[cfg(test)]
            rays: Default::default(),
            #[cfg(test)]
            steps: Default::default(),
            #[cfg(test)]
            grad_evals: Default::default(),
            #[cfg(test)]
            reused: Default::default(),
        }
    }

    /// The field at a point, by a tape narrowed to a box holding it. A shape is a regular solid:
    /// a zero with the shape on every side (two faces meeting flush, as in a union) is inside it,
    /// and reads just below zero here, as ink's own samplers read it (`ink_core::sign`). A
    /// section cut along such a seam, and the hatch rays run in its plane, see material there.
    fn value(&self, part: u16, near: &Narrow, w: V3) -> f64 {
        let v = eval_point(&near.tape, self.ctx, w);
        if v != 0.0 {
            return v;
        }
        // Nearly every zero is a root polished onto the surface: the field changes sign across
        // it, a step along its gradient either way. Only one that does not is asked of the kernel.
        // A step that stays in the narrowed tape's box is judged by it: the whole tape's value
        // there, at its cost (a plane's every root lands on its zero, twice per ray).
        let whole = self.whole[part as usize];
        let g = eval_grad(&near.tape, self.ctx, w);
        let steep = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
        if steep > 0.0 && steep.is_finite() {
            let by = 4e-9 * w.iter().fold(1.0f64, |m, x| m.max(x.abs())) / steep;
            let side = |t: f64| {
                let q = std::array::from_fn(|k| w[k] + t * g[k + 1]);
                inside(eval_point(if near.holds(q) { &near.tape } else { whole }, self.ctx, q))
            };
            if side(-by) != side(by) {
                met_zero(w, g, true);
                return v;
            }
        }
        met_zero(w, g, false);
        #[cfg(test)]
        JUDGED.with(|n| n.set(n.get() + 1));
        if ink_core::sign::at(whole, self.ctx, w, v) == Some(true) { ink_core::sign::SOLID } else { v }
    }

    /// Whether every ray through `near`'s slab (whose tape reads only the depth along `axis`)
    /// judges a zero it meets there as the ray that met it did (`Tracer::value`): by the step
    /// either side of it, whose length grows with the point's largest coordinate and so differs
    /// ray to ray. It does where the field over every step any of them takes is one-signed, with
    /// room beyond rounding, the other sign on the other side, and in the slab's box.
    fn zero_alike(&self, near: &Narrow, axis: usize, z: &Zero) -> bool {
        let Zero { w, g, judged } = *z;
        let steep = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
        if !judged || (0..3).any(|k| k != axis && g[k + 1] != 0.0) {
            return false;
        }
        // The largest coordinate's range over the slab's rays: their depth is this one's.
        let (mut lo, mut hi) = (w[axis].abs().max(1.0), w[axis].abs().max(1.0));
        for k in (0..3).filter(|&k| k != axis) {
            let b = near.bx[k];
            let least = if b.lo <= 0.0 && b.hi >= 0.0 { 0.0 } else { b.lo.abs().min(b.hi.abs()) };
            (lo, hi) = (lo.max(least), hi.max(b.lo.abs().max(b.hi.abs())));
        }
        let (by_lo, by_hi) = (4e-9 * lo / steep * (1.0 - 1e-9), 4e-9 * hi / steep * (1.0 + 1e-9));
        let room = 1e-12 * hi;
        let mut sides = [false; 2];
        for (i, way) in [-1.0, 1.0].into_iter().enumerate() {
            let (p, q) = (w[axis] + way * by_lo * g[axis + 1], w[axis] + way * by_hi * g[axis + 1]);
            // Each step's end is rounded: a few roundings wider.
            let span = I::new(p.min(q).next_down().next_down(), p.max(q).next_up().next_up());
            if !(near.bx[axis].lo <= span.lo && span.hi <= near.bx[axis].hi) {
                return false;
            }
            let mut bx = near.bx;
            bx[axis] = span;
            let r = ink_core::eval::eval_interval(&near.tape, self.ctx, bx, None);
            sides[i] = match (r.hi < -room, r.lo > room) {
                (true, _) => true,
                (_, true) => false,
                _ => return false,
            };
        }
        sides[0] != sides[1]
    }

    /// A ray traced with its thread's scratch (and counted, under test).
    fn ray<R>(&self, trace: impl FnOnce(&mut Scratch) -> R) -> R {
        #[cfg(test)]
        self.rays.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut s = SCRATCH.with(Cell::take);
        let found = trace(&mut s);
        SCRATCH.with(|c| c.set(s));
        found
    }

    /// Whether rays stop at what is seen.
    pub fn first_only(&self) -> bool {
        self.first_only
    }

    /// Every crossing along the ray through picture point `p`.
    pub fn cast(&self, p: [f64; 2]) -> Hits {
        self.cast_preferring(p, &[])
    }

    /// As `cast`; in a tracer that stops at what is seen, the parts in `prefer` (those seen
    /// beside the ray) are tried first, so the others are traced only as deep as what they show.
    pub fn cast_preferring(&self, p: [f64; 2], prefer: &[u16]) -> Hits {
        self.ray(|s| {
            let mut out = Hits::default();
            if self.first_only {
                out.c.extend(self.nearest(p, prefer, &[], None, f64::INFINITY, s));
            } else {
                for k in 0..self.parts.len() {
                    self.cast_part(k as u16, p, &mut out.c, s, Reach::ALL, None);
                }
            }
            out
        })
    }

    /// Longest material span on one instance, including concealed spans.
    /// May return None early when even an upper bound falls short of best.
    /// Reuse the ray buffer without walking the assembly or allocating a span list.
    pub(crate) fn thickness(&self, part: u16, p: [f64; 2], best: f64) -> Option<f64> {
        // A span cannot cross a slab boundary in air. Probe the same end
        // values cast_part uses. Only isolate crossings if a run can tie.
        if best > 0.0 {
            let mut start = None;
            let mut possible = false;
            self.parts[part as usize].visit_slabs(self.ctx, &self.cam, p, f64::INFINITY, |a, b, kind| {
                if matches!(kind, Kind::Empty) {
                    start = None;
                    return true;
                }
                if b - *start.get_or_insert(a) >= best {
                    possible = true;
                    return false;
                }
                if let Kind::Mixed(near, _) = kind
                    && !inside(self.value(part, near, self.cam.point(p, b)))
                {
                    start = None;
                }
                true
            });
            if !possible {
                return None;
            }
        }
        self.ray(|s| {
            let mut hits = std::mem::take(&mut s.found);
            hits.clear();
            self.cast_part(part, p, &mut hits, s, Reach::ALL, None);
            let longest = hits.as_chunks::<2>().0.iter().map(|[a, b]| b.t - a.t).reduce(f64::max);
            s.found = hits;
            longest
        })
    }

    /// The crossings along the ray through `p` strictly between depths `lo` and `hi`, given that
    /// none is near either (`Tracer::clear`): what a cast finds there, at the cost of tracing
    /// only that far.
    pub fn cast_between(&self, p: [f64; 2], lo: f64, hi: f64) -> Hits {
        self.ray(|s| {
            let mut out = Hits::default();
            for k in 0..self.parts.len() {
                self.cast_part(k as u16, p, &mut out.c, s, Reach { first_only: false, limit: f64::INFINITY, lo, hi }, None);
            }
            out
        })
    }

    /// What the ray through `p` sees, if it is nearer than `limit`: the nearest crossing into
    /// any part's material (`Hits::first` of a whole cast).
    pub fn seen(&self, p: [f64; 2], limit: f64) -> Option<Crossing> {
        self.ray(|s| self.nearest(p, &[], &[], None, limit, s))
    }

    /// As `seen`, trying `prefer` parts first (zero heap allocations).
    pub fn seen_preferring(&self, p: [f64; 2], prefer: &[u16], limit: f64) -> Option<Crossing> {
        self.ray(|s| self.nearest(p, prefer, &[], None, limit, s))
    }

    /// As `seen_preferring`, supplying optional `(part, t_pred, margin)` tangent-plane bracket
    /// hints and optional foreground parts proven all-air over the caller's bracket up to `limit`.
    pub(crate) fn seen_hinted(&self, p: [f64; 2], prefer: &[u16], hints: &[(u16, f64, f64)], clear: Option<&ClearParts>, limit: f64) -> Option<Crossing> {
        self.ray(|s| self.nearest(p, prefer, hints, clear, limit, s))
    }

    /// Identify foreground parts overlapping `[pa, pb]` up to `limit` (excluding `skip`) that are
    /// proven all-air over the entire bracket by a single interval pass per slab, so bisection
    /// rays between `pa` and `pb` can skip them whenever a crossing `<= limit` is found.
    pub(crate) fn clear_foreground(&self, pa: [f64; 2], pb: [f64; 2], skip: [u16; 2], limit: f64) -> Option<ClearParts> {
        let grid = self.spatial.as_ref()?;
        let cell_a = grid.at(pa)?;
        let x = (pa[0].min(pb[0]), pa[0].max(pb[0]));
        let y = (pa[1].min(pb[1]), pa[1].max(pb[1]));
        let mut parts = [u16::MAX; 16];
        let mut len = 0u8;
        for &(k, ct0) in cell_a {
            if ct0 > limit {
                break;
            }
            if k == skip[0] || k == skip[1] {
                continue;
            }
            if self.parts[k as usize].clear_in_front(self.ctx, &self.cam, x, y, limit) {
                parts[len as usize] = k;
                len += 1;
                if len as usize == parts.len() {
                    break;
                }
            }
        }
        (len > 0).then_some(ClearParts { limit, parts, len })
    }

    /// The nearest crossing into material along a ray, nearer than `limit`: the parts under the
    /// ray, the preferred first and then by where their slabs begin, each traced only as far as
    /// the nearest found so far (and at it, for a tie, which goes to the part ranked nearer).
    fn nearest(&self, p: [f64; 2], prefer: &[u16], hints: &[(u16, f64, f64)], clear: Option<&ClearParts>, limit: f64, s: &mut Scratch) -> Option<Crossing> {
        let (mut best, mut found): (Option<Crossing>, Vec<Crossing>) = (None, std::mem::take(&mut s.found));
        let key = |c: &Crossing| (c.t, self.rank[c.part as usize]);
        let hint_for = |part: u16| hints.iter().find(|h| h.0 == part).map(|h| (h.1, h.2));
        if let Some(cell) = self.spatial.as_ref().and_then(|g| g.at(p)) {
            let mut tried = [u16::MAX; 4];
            let mut ntried = 0usize;
            for &pk in prefer {
                if pk == u16::MAX || tried[..ntried].contains(&pk) {
                    continue;
                }
                if let Some(&(_, ct0)) = cell.iter().find(|&&(k, _)| k == pk) {
                    if ntried < tried.len() {
                        tried[ntried] = pk;
                        ntried += 1;
                    }
                    let lim = best.map_or(limit, |b| b.t);
                    if ct0 <= lim {
                        found.clear();
                        self.cast_part(pk, p, &mut found, s, Reach { first_only: true, limit: lim, lo: f64::NEG_INFINITY, hi: f64::INFINITY }, hint_for(pk));
                        if let Some(c) = found.first().copied().filter(|c| c.enter && c.t <= lim && best.is_none_or(|b| key(c) < key(&b))) {
                            best = Some(c);
                        }
                    }
                }
            }
            for &(k, ct0) in cell {
                if tried[..ntried].contains(&k) {
                    continue;
                }
                let lim = best.map_or(limit, |b| b.t);
                if ct0 > lim {
                    break;
                }
                if let Some(cl) = clear
                    && best.is_some_and(|b| b.t <= cl.limit)
                    && cl.contains(k)
                {
                    continue;
                }
                found.clear();
                self.cast_part(k, p, &mut found, s, Reach { first_only: true, limit: lim, lo: f64::NEG_INFINITY, hi: f64::INFINITY }, hint_for(k));
                if let Some(c) = found.first().copied().filter(|c| c.enter && c.t <= lim && best.is_none_or(|b| key(c) < key(&b))) {
                    best = Some(c);
                }
            }
            s.found = found;
            return best;
        }
        let mut near = std::mem::take(&mut s.near);
        near.clear();
        for (k, tiles) in self.parts.iter().enumerate() {
            let Some(t0) = tiles.min_depth_at(&self.cam, p) else { continue };
            let order_key = if prefer.contains(&(k as u16)) { f64::NEG_INFINITY } else { t0 };
            near.push((order_key, k as u16));
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for &(_, k) in &near {
            found.clear();
            let lim = best.map_or(limit, |b| b.t);
            self.cast_part(k, p, &mut found, s, Reach { first_only: true, limit: lim, lo: f64::NEG_INFINITY, hi: f64::INFINITY }, hint_for(k));
            if let Some(c) = found.first().copied().filter(|c| c.enter && c.t <= lim && best.is_none_or(|b| key(c) < key(&b))) {
                best = Some(c);
            }
        }
        (s.near, s.found) = (near, found);
        best
    }

    /// A part's crossings along a ray, as far as `reach` lets it go.
    fn cast_part(&self, k: u16, p: [f64; 2], out: &mut Vec<Crossing>, s: &mut Scratch, reach: Reach, part_hint: Option<(f64, f64)>) {
        let (o, d) = (self.cam.point(p, 0.0), self.cam.d);
        let at = |t: f64| -> V3 { std::array::from_fn(|i| o[i] + t * d[i]) };
        let facing = |enter: bool| d.map(|x| if enter { -x as f32 } else { x as f32 });
        // Whether the ray is in material so far, and the field's value where the last slab ended.
        let (mut state, mut carried): (Option<bool>, Option<(f64, f64)>) = (None, None);
        // Whether the ray was in material where a window opened: it entered before.
        let mut entered = false;
        let first = out.len();
        let last_t1 = self.parts[k as usize].visit_slabs(self.ctx, &self.cam, p, reach.limit, |slab_t0, slab_t1, kind| {
            if slab_t1 <= reach.lo {
                return true;
            }
            if slab_t0 >= reach.hi || (reach.first_only && (out.len() > first || slab_t0 > reach.limit)) {
                return false;
            }
            let (a, b) = (slab_t0.max(reach.lo), slab_t1.min(reach.hi));
            // A window opening in the slab (or at its start): the ray's state there is known (no
            // surface is near it), not a crossing.
            let opens = reach.lo > f64::NEG_INFINITY && slab_t0 <= reach.lo;
            // The normal is found only for a crossing made.
            let mut turn = |out: &mut Vec<Crossing>, now: bool, n: &dyn Fn() -> [f32; 3]| {
                if opens {
                    entered = now;
                } else if state != Some(now) && (state.is_some() || now) {
                    let cut = state.is_none() && self.cut.is_some();
                    out.push(Crossing { t: a, n: if cut { facing(true) } else { n() }, part: k, enter: now, cut });
                }
                state = Some(now);
            };
            match kind {
                Kind::Empty => {
                    turn(out, false, &|| facing(false));
                    carried = None;
                }
                Kind::Full => {
                    turn(out, true, &|| facing(true));
                    carried = None;
                }
                Kind::Mixed(near, rate) => {
                    let f = |t: f64| self.value(k, near, at(t));
                    let fa = match carried {
                        Some((t, v)) if t == a => v,
                        _ => f(a),
                    };
                    turn(out, inside(fa), &|| normal(&near.tape, self.ctx, at(a)).unwrap_or(facing(inside(fa))));
                    // A slab whose tape reads only the depth is the same function of depth along
                    // every ray through it: what a ray entering it with this value found, every
                    // other does, crossing for crossing, unless a zero it met was judged by where
                    // the ray is (`zero_alike`). The view's axis: the origin's sign along it too.
                    let alike = near.alike.as_ref().filter(|_| self.reuse && a == slab_t0 && b == slab_t1 && fa != 0.0 && fa != ink_core::sign::SOLID);
                    let axis = d.iter().position(|x| *x != 0.0).unwrap_or(0);
                    let key = (fa.to_bits(), o[axis].to_bits(), reach.first_only);
                    let fb = match alike.map(|al| al.0.get()) {
                        Some(Some(Some(found))) if found.key == key => {
                            #[cfg(test)]
                            self.reused.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            out.extend_from_slice(&found.crossings);
                            found.fb
                        }
                        Some(None) => {
                            let before = out.len();
                            ZEROS.with(|z| z.set(Some(Vec::new())));
                            let fb = f(b);
                            self.isolate(near, *rate, o, d, (a, fa), (b, fb), k, out, s, reach.first_only);
                            let zeros = ZEROS.with(Cell::take).unwrap_or_default();
                            let same = zeros.iter().all(|z| self.zero_alike(near, axis, z));
                            _ = alike.unwrap().0.set(same.then(|| Found { key, fb, crossings: out[before..].to_vec() }));
                            fb
                        }
                        _ => {
                            // Sound tangent-plane bracket hint for `first_only` rays: if a probe
                            // just past the predicted surface is inside material, the first crossing
                            // is guaranteed to lie in `[a, t_probe]`, avoiding the back side of thin
                            // walls/blades and isolating `[a, t_front]` (all air) from the tiny
                            // `[t_front, t_probe]` surface bracket.
                            if reach.first_only
                                && out.len() == first
                                && !inside(fa)
                                && let Some((t_pred, margin)) = part_hint
                            {
                                let t_probe = t_pred + margin;
                                if t_probe > a && t_probe < b && t_pred <= reach.limit + margin {
                                    let fp = f(t_probe);
                                    if inside(fp) {
                                        let t_front = (t_pred - margin).max(a);
                                        if t_front > a {
                                            let ff = f(t_front);
                                            self.isolate(near, *rate, o, d, (a, fa), (t_front, ff), k, out, s, true);
                                            if out.len() == first && !inside(ff) {
                                                self.isolate(near, *rate, o, d, (t_front, ff), (t_probe, fp), k, out, s, true);
                                            }
                                        } else {
                                            self.isolate(near, *rate, o, d, (a, fa), (t_probe, fp), k, out, s, true);
                                        }
                                        state = Some(true);
                                        carried = None;
                                        return !(reach.first_only && out.len() > first);
                                    }
                                }
                            }
                            let fb = f(b);
                            self.isolate(near, *rate, o, d, (a, fa), (b, fb), k, out, s, reach.first_only);
                            fb
                        }
                    };
                    state = Some(inside(fb));
                    carried = Some((b, fb));
                }
            }
            !(reach.first_only && out.len() > first)
        });
        // A ray that ends in material leaves it where its slabs end.
        if state == Some(true) && (out.len() > first || entered) && reach.hi == f64::INFINITY && !reach.first_only {
            let t = last_t1.unwrap_or(0.0);
            out.push(Crossing { t, n: facing(false), part: k, enter: false, cut: false });
        }
    }

    /// A part's field and its gradient (`[value, gx, gy, gz]`) at picture point `p`, depth `t`:
    /// by the tape narrowed to its slab, or its tile's column, where one holds the point.
    pub fn field(&self, part: u16, p: [f64; 2], t: f64) -> [f64; 4] {
        self.field_world(part, self.cam.point(p, t))
    }

    /// A part's field and its gradient (`[value, gx, gy, gz]`) at world point `w`:
    /// by the tape narrowed to its slab or tile column where one holds `w`, else its whole tape.
    pub fn field_world(&self, part: u16, w: V3) -> [f64; 4] {
        let (p, t) = self.cam.project(w);
        let tape = self.parts[part as usize].tape_at(&self.cam, p, t, w).unwrap_or(self.whole[part as usize]);
        eval_grad(tape, self.ctx, w)
    }

    /// Evaluate the field gradient at `w` and nearby stencil offsets using a single slab lookup:
    /// points staying inside `w`'s narrowed slab reuse its narrowed tape directly.
    pub(crate) fn local_field_eval(&self, part: u16, w: V3) -> LocalField<'_> {
        let (p, t) = self.cam.project(w);
        LocalField { ctx: self.ctx, near: self.parts[part as usize].narrow_at(p, t, w), whole: self.whole[part as usize] }
    }

    /// A polar repetition can switch from air to material at a sector boundary.
    /// There the stored normal describes the selected groove, not the boundary.
    /// Confirm one such face over the bracket before accepting its slope instead.
    pub(crate) fn same_jump(&self, pa: [f64; 2], a: Crossing, pb: [f64; 2], b: Crossing, depth: f64, crease: f64) -> bool {
        use ink_core::eval::{eval_interval_clamped, eval_interval_grad_every};
        use ink_core::graph::UnOp;
        use ink_core::interval::{div_o, dot_o, mag, mul_up};
        use ink_core::tape::Op;
        if self.whole[a.part as usize].jumps.is_empty() {
            return false;
        }
        let tiles = &self.parts[a.part as usize];
        let Some(near) = tiles.narrow_at(pa, a.t, self.cam.point(pa, a.t)) else { return false };
        let tape = &near.tape;
        if tape.jumps.is_empty() {
            return false;
        }
        let span = |i: usize| (pa[i].min(pb[i]), pa[i].max(pb[i]));
        let (x, y) = (span(0), span(1));
        // Extend the proof box past both crossings by the full depth swing.
        // Even on a steep face the front plane then stays clear of the switch.
        let margin = depth + (a.t - b.t).abs() + (x.1 - x.0).max(y.1 - y.0);
        let (front, back) = (a.t.min(b.t) - margin, a.t.max(b.t) + margin);
        if self.cut.is_some_and(|cut| cut >= front) {
            return false;
        }
        let bx = self.cam.enclosing(x, y, (front, back));
        if (0..3).any(|i| bx[i].lo < near.bx[i].lo || bx[i].hi > near.bx[i].hi) {
            return false;
        }
        let mut vals = Vec::new();
        eval_interval_clamped(tape, self.ctx, bx, &[], &mut vals);
        for &jump in &tape.jumps {
            let j = jump as usize;
            let ins = tape.ssa[j];
            if !matches!(ins.op, Op::Un(UnOp::Floor)) {
                continue;
            }
            let levels = vals[j];
            if levels.hi - levels.lo != 1.0 {
                continue;
            }
            // The field must stay strictly on opposite sides throughout the two
            // pieces. A groove ending or another feature intervening fails this.
            let mut scratch = Vec::new();
            let mut side = |level| eval_interval_clamped(tape, self.ctx, bx, &[(j, I::point(level))], &mut scratch);
            let (Some(low), Some(high)) = (side(levels.lo), side(levels.hi)) else { continue };
            if !(low.lo > 0.0 && high.hi < 0.0 || low.hi < 0.0 && high.lo > 0.0) {
                continue;
            }
            let d = eval_interval_grad_every(tape, self.ctx, bx)[ins.a as usize].d;
            let along = dot_o(&d, &self.cam.d.map(I::point));
            if !(along.lo > 0.0 && high.hi < 0.0 || along.hi < 0.0 && low.hi < 0.0) {
                continue;
            }
            // The switching level must be smooth throughout, and every tangent
            // must predict the observed change in depth within the usual budget.
            let by = self.cam.point([pb[0] - pa[0], pb[1] - pa[1]], 0.0);
            let slope = div_o(-dot_o(&d, &by.map(I::point)), along);
            let product = dot_o(&d, &d);
            if product.is_finite() && product.lo >= mul_up(crease, product.hi) && mag(sub_o(slope, I::point(b.t - a.t))) <= depth {
                // A different body or a lip on this one may hide the seam between
                // the two rays. Exclude both before ending the edge search.
                return self.parts.iter().enumerate().all(|(k, t)| k == a.part as usize || !t.may_cover(&self.cam, x, y, back))
                    && tiles.air_before(self.ctx, &self.cam, x, y, front);
            }
        }
        false
    }

    /// Whether no part's surface is within depths `t0` to `t1` of any ray between picture
    /// points `pa` and `pb`, as the rays are traced: each part is all material or all air
    /// over the box they make, slab by slab of the tiles under it (each Mixed one's narrowed
    /// interval over its share of the box), and air off its tiles and its slabs' depths.
    pub fn clear(&self, pa: [f64; 2], pb: [f64; 2], t0: f64, t1: f64) -> bool {
        let (x, y) = ((pa[0].min(pb[0]), pa[0].max(pb[0])), (pa[1].min(pb[1]), pa[1].max(pb[1])));
        self.parts.iter().all(|tiles| tiles.uniform(self.ctx, &self.cam, x, y, (t0, t1)).is_some())
    }

    /// A fillet switch can jump across zero. The gradient of the selected branch
    /// then describes a different surface: even two nearby crossings on the same
    /// smooth patch can disagree with its slope, sending the edge search down
    /// both halves of every bracket. Measure the local tangent of the sign change
    /// itself, without moving the crossing.
    fn jump_normal(&self, part: u16, near: &Narrow, w: V3, enter: bool) -> Option<[f32; 3]> {
        let cam = &self.cam;
        // Walk half a diamond in each plane containing the ray, from -d through
        // ±axis to d. Even a steep tangent stays within one trace epsilon.
        let after = |axis: V3, t: f64| {
            let p = std::array::from_fn(|k| w[k] + self.eps * ((1.0 - t.abs()) * axis[k] + t * cam.d[k]));
            let tape = if near.holds(p) { &near.tape } else { self.whole[part as usize] };
            let v = eval_point(tape, self.ctx, p);
            (v.is_finite() && v != 0.0).then_some(inside(v) == enter)
        };
        if after(cam.u, -1.0)? || !after(cam.u, 1.0)? {
            return None;
        }
        // Bisect to the precision of a stored normal. The tangent has depth
        // component t for a step 1 - |t| in the chosen picture direction.
        let direction = |axis: V3| -> Option<f64> {
            let (mut a, mut b) = (-1.0, 1.0);
            for _ in 0..=f32::MANTISSA_DIGITS {
                let m = 0.5 * (a + b);
                if after(axis, m)? { b = m } else { a = m }
            }
            let t = 0.5 * (a + b);
            Some(t / (1.0 - t.abs()))
        };
        let slope = |axis: V3| {
            let a = direction(axis)?;
            let b = -direction(axis.map(|x| -x))?;
            // On a crease the two sides do not define a single tangent.
            ((a.atan() - b.atan()).abs() < crate::edges::CREASE).then_some(0.5 * (a + b))
        };
        let (a, b) = (slope(cam.u)?, slope(cam.v)?);
        let n = ink_core::v3::unit(std::array::from_fn(|k| cam.d[k] - a * cam.u[k] - b * cam.v[k]));
        Some(n.map(|x| if enter { -x as f32 } else { x as f32 }))
    }

    /// The crossings strictly within a stretch of a ray whose ends' values are known, in order.
    ///
    /// A stretch whose field never rises or never falls holds one crossing or none, as its ends
    /// say. Any other is first narrowed to where its rate lets the field reach zero from both
    /// ends' values, which costs nothing; what is left is tried by its interval, and given its
    /// own, tighter rate and halved only where that does not decide it.
    fn isolate(&self, near: &Narrow, rate: I, o: V3, d: V3, a: (f64, f64), b: (f64, f64), part: u16, out: &mut Vec<Crossing>, s: &mut Scratch, first_only: bool) {
        let tape = &near.tape;
        let at = |t: f64| -> V3 { std::array::from_fn(|i| o[i] + t * d[i]) };
        let f = |t: f64| self.value(part, near, at(t));
        let boxed = |lo: f64, hi: f64| -> [I; 3] { std::array::from_fn(|i| add_o(I::point(o[i]), mul_o(I::new(lo, hi), I::point(d[i])))) };
        let place = |out: &mut Vec<Crossing>, a: (f64, f64), b: (f64, f64), t: f64| {
            let enter = inside(b.1);
            let w = at(t);
            // Only a fillet still off zero after polishing a terminal bracket
            // needs this. An ambiguous local sign or turn keeps the usual normal.
            let jump = b.0 - a.0 <= self.eps
                && !tape.forms.is_empty()
                && eval_point(tape, self.ctx, w).abs() > self.eps
                && tape.ssa.iter().any(|i| matches!(i.op, ink_core::tape::Op::CornerReach(..)));
            let n = (if jump { self.jump_normal(part, near, w, enter) } else { None })
                .or_else(|| normal(tape, self.ctx, w))
                .unwrap_or(d.map(|x| if enter { -x as f32 } else { x as f32 }));
            out.push(Crossing { t, n, part, enter, cut: false });
        };
        let cross = |out: &mut Vec<Crossing>, a: (f64, f64), b: (f64, f64)| {
            // The cube `ink_core::sign::at` judges a zero by: 1e-9 of the point's largest coordinate, at least 1.
            let zeros = 1e-9 * at(a.0).iter().chain(&at(b.0)).fold(1.0f64, |m, x| m.max(x.abs()));
            place(out, a, b, root(&f, a, b, zeros));
        };
        let start = out.len();
        // A seam's edge the step off its face does not place (one slanting across the ray) is
        // tried a few times a ray, not at every halving.
        let mut edge_misses = 0u8;
        let mut stack = std::mem::take(&mut s.stack);
        stack.clear();
        stack.push((a, b, rate, 0));
        while let Some((a, b, rate, skip)) = stack.pop() {
            #[cfg(test)]
            self.steps.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if first_only && out.len() > start {
                break;
            }
            if skip == PLACED {
                place(out, a, b, b.0);
                continue;
            }
            let differ = inside(a.1) != inside(b.1);
            if monotonic(rate, a.1, b.1) {
                if differ {
                    cross(out, a, b);
                }
                continue;
            }
            if b.0 - a.0 <= self.eps {
                if differ {
                    cross(out, a, b);
                } else if window(rate, a, b).is_some() {
                    // Too short to halve again, and near enough the surface to hold a sliver
                    // of material (or air): its middle is looked at once.
                    let m = 0.5 * (a.0 + b.0);
                    let fm = (m, f(m));
                    if inside(fm.1) != inside(a.1) {
                        cross(out, a, fm);
                        cross(out, fm, b);
                    }
                }
                continue;
            }
            // The part of the stretch a crossing can be in, and its ends' values.
            let (mut lo, mut hi) = (a, b);
            if differ && (a.1 == ink_core::sign::SOLID || b.1 == ink_core::sign::SOLID) {
                let (l, h, found) = self.seam_face(part, near, rate, o, d, a, b);
                if found {
                    cross(out, l, h);
                    continue;
                }
                (lo, hi) = (l, h);
                let edge = if edge_misses < 4 { self.seam_edge(part, near, o, d, lo, hi) } else { None };
                edge_misses += u8::from(edge.is_none());
                if let Some((l, h, rest)) = edge {
                    // In order along the ray: what `seam_face` cut off (where the field's
                    // rounding says it crosses), the face's stretch and the seam's (unless
                    // proven material), and the crossing between.
                    let from_lo = !inside(lo.1);
                    let parts = [
                        (lo.0 > a.0 && inside(lo.1) != inside(a.1)).then_some((a, lo, rate, 0)),
                        (l.0 > lo.0 && (from_lo || !rest)).then_some((lo, l, rate, 0)),
                        Some((l, h, rate, PLACED)),
                        (hi.0 > h.0 && (!from_lo || !rest)).then_some((h, hi, rate, 0)),
                        (hi.0 < b.0 && inside(hi.1) != inside(b.1)).then_some((hi, b, rate, 0)),
                    ];
                    stack.extend(parts.into_iter().rev().flatten());
                    continue;
                }
            }
            if !differ {
                let Some((l, h)) = window(rate, a, b) else { continue };
                let bx = boxed(l, h);
                let r = eval_interval_in(tape, self.ctx, bx, None, &mut s.slots);
                if if inside(a.1) { r.all_inside() } else { r.none_inside() } {
                    continue;
                }
                // A fillet's switch can leave the rate unbounded even well away from
                // the surface. Only discard a stretch proven on the same side throughout.
                if self.tighten && !rate.is_finite() && !tape.forms.is_empty() && corner::clear(tape, self.ctx, bx, inside(a.1), &mut s.slots) {
                    continue;
                }
                if self.slanted && self.clear_along(tape, at(l), d, h - l, inside(a.1)) {
                    continue;
                }
                // Narrowed where that saves more than its two values cost.
                let len = b.0 - a.0;
                if l - a.0 > 0.125 * len {
                    lo = (l, f(l));
                }
                if b.0 - h > 0.125 * len {
                    hi = (h, f(h));
                }
            }
            // In order along the ray, taken from the stack in that order. The ends cut off
            // hold no crossing but where the field's rounding says otherwise.
            let mut parts: [Option<Stretch>; 4] = [None; 4];
            if lo.0 > a.0 && inside(lo.1) != inside(a.1) {
                parts[0] = Some((a, lo, rate, 0));
            }
            if hi.0 < b.0 && inside(hi.1) != inside(b.1) {
                parts[3] = Some((hi, b, rate, 0));
            }
            // A point evaluation is a cheap filter only. Cancellation in the tape can
            // make its error arbitrarily large relative to the final value. Certify a
            // skip with an outward-rounded enclosure of both the midpoint and its field.
            let mut clear_at = |lo: (f64, f64), (m, value): (f64, f64), rate: I| {
                if !rate.is_finite() || !value.is_finite() {
                    return false;
                }
                let change = mul_o(rate, sub_o(I::new(lo.0, hi.0), I::point(m)));
                let clear = |v: I| {
                    let e = add_o(v, change);
                    if inside(lo.1) { e.all_inside() } else { e.none_inside() }
                };
                clear(I::point(value)) && clear(eval_interval_in(tape, self.ctx, boxed(m, m), None, &mut s.slots))
            };
            let mut mid_val = None;
            let same_ends = inside(lo.1) == inside(hi.1);
            if self.mid_precheck && same_ends && hi.0 - lo.0 > self.eps {
                let m = 0.5 * (lo.0 + hi.0);
                let fm = (m, f(m));
                if inside(fm.1) != inside(lo.1) {
                    parts[1] = Some((lo, fm, rate, 0));
                    parts[2] = Some((fm, hi, rate, 0));
                } else if !clear_at(lo, fm, rate) {
                    mid_val = Some(fm);
                }
                if mid_val.is_none() {
                    stack.extend(parts.into_iter().rev().flatten());
                    continue;
                }
            }
            // On a crossing bracket (`differ`), split at the midpoint when the front half already
            // crosses (dropping the back half for `first_only`), and when the front half stays on
            // `lo`'s side and `rate` proves it crossing-free, shrink `lo` to `fm` immediately so
            // `eval_interval_grad` and any further work only cover `[fm, hi]`.
            if differ && hi.0 - lo.0 > self.eps {
                let m = 0.5 * (lo.0 + hi.0);
                let fm = (m, f(m));
                if inside(fm.1) != inside(lo.1) {
                    let ns = skip.saturating_sub(1);
                    parts[1] = Some((lo, fm, rate, ns));
                    if !first_only {
                        parts[2] = Some((fm, hi, rate, ns));
                    }
                    stack.extend(parts.into_iter().rev().flatten());
                    continue;
                }
                if window(rate, lo, fm).is_none() {
                    lo = fm;
                } else {
                    mid_val = Some(fm);
                }
            }
            // Defer `eval_interval_grad` when an ancestor stretch failed to settle a tighter
            // slope bound, or when the Mean Value Theorem on `(lo, m, hi)` already proves no
            // sound derivative enclosure can be monotonic (or clear a grazing stretch).
            if hi.0 - lo.0 > self.eps {
                if skip > 0 {
                    let m = 0.5 * (lo.0 + hi.0);
                    let fm = mid_val.unwrap_or_else(|| (m, f(m)));
                    let ns = if same_ends && inside(fm.1) != inside(lo.1) { 0 } else { skip - 1 };
                    parts[1] = Some((lo, fm, rate, ns));
                    if !(first_only && inside(fm.1) != inside(lo.1)) {
                        parts[2] = Some((fm, hi, rate, ns));
                    }
                    stack.extend(parts.into_iter().rev().flatten());
                    continue;
                }
                if rate.is_finite() {
                    let m = 0.5 * (lo.0 + hi.0);
                    let fm = mid_val.unwrap_or_else(|| (m, f(m)));
                    let dl = fm.1 - lo.1;
                    let dr = hi.1 - fm.1;
                    let turns_here = dl * dr < 0.0;
                    // By MVT, any sound `inner` contains both `dl / half` and `dr / half`, so:
                    // - `turns_here` makes `monotonic(inner)` impossible;
                    // - on `same_ends`, `|fm| <= max(|dl|, |dr|)` also makes `clear_at(fm, inner)` impossible.
                    let cant_settle = if same_ends { inside(fm.1) == inside(lo.1) && turns_here && fm.1.abs() <= dl.abs().max(dr.abs()) } else { turns_here };
                    if cant_settle {
                        parts[1] = Some((lo, fm, rate, 0));
                        if !(first_only && inside(fm.1) != inside(lo.1)) {
                            parts[2] = Some((fm, hi, rate, 0));
                        }
                        stack.extend(parts.into_iter().rev().flatten());
                        continue;
                    }
                    mid_val = Some(fm);
                }
            }
            // The rate over what is left: within the stretch's own, and tighter for being shorter.
            #[cfg(test)]
            self.grad_evals.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let inner = meet(rate, rate_along(&eval_interval_grad(tape, self.ctx, boxed(lo.0, hi.0)), d));
            if monotonic(inner, lo.1, hi.1) || hi.0 - lo.0 <= self.eps {
                parts[1] = Some((lo, hi, inner, 0));
            } else {
                let m = 0.5 * (lo.0 + hi.0);
                let fm = mid_val.unwrap_or_else(|| (m, f(m)));
                // The mean-value form about the middle: the value there and the rate's bounds
                // enclose the stretch far tighter than its box where the ray only grazes.
                let mut clear = false;
                if same_ends && inner.lo.is_finite() && inner.hi.is_finite() && fm.1.is_finite() {
                    if lo.1 == 0.0 && hi.1 == 0.0 && fm.1 == 0.0 && inner.lo == 0.0 && inner.hi == 0.0 {
                        // Identically zero along the whole stretch, and non-seam at its ends and
                        // middle: a ray running flat along an outer face, holding no crossing.
                        clear = true;
                    } else {
                        clear = clear_at(lo, fm, inner);
                    }
                }
                if !clear {
                    let crosses_left = inside(fm.1) != inside(lo.1);
                    let ns = if same_ends && crosses_left {
                        0
                    } else if !inner.is_finite() || inner == rate {
                        3
                    } else {
                        2
                    };
                    parts[1] = Some((lo, fm, inner, ns));
                    if !(first_only && crosses_left) {
                        parts[2] = Some((fm, hi, inner, ns));
                    }
                }
            }
            stack.extend(parts.into_iter().rev().flatten());
        }
        s.stack = stack;
    }

    /// A stretch from air into a seam's material or out of it (one end `SOLID`: two faces of a
    /// union meeting flush, where the field is zero and judged inside), narrowed to where it can
    /// cross. A seam's values are no guide: the field is zero all along it, so each point halving
    /// lands on is asked of the kernel (`Tracer::value`), and one within the cube it judges a zero
    /// by of the face the seam meets reads as air only after a search of every corner of that
    /// cube. A section cut along a seam halved each of its 16,384 area chords to the face so, and
    /// took a hundred times as long as one cut beside it.
    ///
    /// From the air end the field must fall to zero, no faster than `rate` allows: the face is no
    /// nearer than that, and the stretch is cut to it. Then, where the field over the rest of the
    /// stretch, a cube's width round it across the ray, is proven no air at all (`sign::solid`),
    /// every point there is in material, and the crossing is within that cube of the face: the
    /// stretch is returned as that one bracket, with `true`. Else the narrowed stretch, `false`.
    fn seam_face(&self, part: u16, near: &Narrow, rate: I, o: V3, d: V3, a: (f64, f64), b: (f64, f64)) -> ((f64, f64), (f64, f64), bool) {
        // The values are rounded; so is the step taken from them (as `root::window`).
        const SAFE: f64 = 1.0 - 1e-9;
        let at = |t: f64| -> V3 { std::array::from_fn(|i| o[i] + t * d[i]) };
        let from_a = !inside(a.1);
        let (air, seam) = if from_a { (a, b) } else { (b, a) };
        let fall = if from_a { -rate.lo } else { rate.hi };
        if !(air.1 > 0.0 && fall > 0.0 && fall.is_finite()) {
            return (a, b, false);
        }
        let room = air.1 / fall * SAFE;
        let face = if from_a { a.0 + room } else { b.0 - room };
        if !(a.0 < face && face < b.0) {
            return (a, b, false);
        }
        let face = (face, self.value(part, near, at(face)));
        if inside(face.1) {
            return (a, b, false);
        }
        let narrowed = if from_a { (face, b) } else { (a, face) };
        // The cube `ink_core::sign::at` judges a zero by at the face, as `isolate`'s `cross` takes it.
        let zeros = 1e-9 * at(face.0).iter().fold(1.0f64, |m, x| m.max(x.abs()));
        // No wider than that once rounded, so `root` takes it as placed (`root`'s `zeros`).
        let mut inner = if from_a { face.0 + zeros } else { face.0 - zeros };
        while (inner - face.0).abs() > zeros {
            inner = if from_a { inner.next_down() } else { inner.next_up() };
        }
        if !(a.0 < inner && inner < b.0) || (inner - seam.0).abs() <= zeros {
            return (narrowed.0, narrowed.1, false);
        }
        // Across the ray, four of those cubes wide, so the box holds every point of the stretch
        // in its interior; along it, from `inner` to the seam's end.
        let (p, q) = (at(inner), at(seam.0));
        let across = 4e-9 * p.iter().chain(&q).fold(1.0f64, |m, x| m.max(x.abs()));
        let bx: [I; 3] = std::array::from_fn(|k| {
            let (lo, hi) = (p[k].min(q[k]), p[k].max(q[k]));
            if d[k] == 0.0 { I::new((lo - across).next_down(), (hi + across).next_up()) } else { I::new(lo, hi) }
        });
        let tape = if (0..3).all(|k| near.bx[k].lo <= bx[k].lo && bx[k].hi <= near.bx[k].hi) { &near.tape } else { self.whole[part as usize] };
        if !ink_core::sign::solid(tape, self.ctx, bx) {
            return (narrowed.0, narrowed.1, false);
        }
        let inner = (inner, ink_core::sign::SOLID);
        if from_a { (face, inner, true) } else { (inner, face, true) }
    }

    /// A stretch from a face's zero into a seam's material or out of it (one end `SOLID`, the
    /// other a zero with air beside it, `Tracer::value`): a cut along one block's bare face that
    /// runs on into the seam where a second, smaller block meets it flush. The field is zero all
    /// along it and its rate says nothing of where the face becomes seam, so halving to that
    /// point asks the kernel at each step (`ink_core::sign::at`, some thirty times a chord).
    ///
    /// Where the face becomes seam the other block's own surface leaves the face: a step off the
    /// face, along its normal into the air beside it, finds that surface as a plain sign change
    /// of the field (air beside the face, the other block's material beside the seam), placed in
    /// a few evaluations by its rate. That place is only a guess, checked as halving would check
    /// it: a point a few zeros' cubes past it toward the seam must read `SOLID`, proven so with
    /// the rest of the stretch beyond it where it can be (then nothing more is looked at there),
    /// and one a cube's width short of it toward the face must not. Returns those two in order
    /// along the stretch, and whether the stretch from the seam's point to its seam end is
    /// proven material. None where any step fails: the stretch is halved as before.
    fn seam_edge(&self, part: u16, near: &Narrow, o: V3, d: V3, a: (f64, f64), b: (f64, f64)) -> Option<((f64, f64), (f64, f64), bool)> {
        let at = |t: f64| -> V3 { std::array::from_fn(|i| o[i] + t * d[i]) };
        let from_a = !inside(a.1);
        let (face, seam) = if from_a { (a, b) } else { (b, a) };
        if inside(face.1) || seam.1 != ink_core::sign::SOLID {
            return None;
        }
        let whole = self.whole[part as usize];
        // The face's normal across the ray, at its end or a way in from it toward the seam where
        // that end is on an edge of the face (the field rising along the ray), either way out.
        let across = |t: f64| {
            let g = eval_grad(&near.tape, self.ctx, at(t));
            let along = g[1] * d[0] + g[2] * d[1] + g[3] * d[2];
            let n: V3 = std::array::from_fn(|k| g[k + 1] - along * d[k]);
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let steep = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
            (len > 0.5 * steep && len.is_finite()).then(|| n.map(|x| x / len))
        };
        let n = [0.0, 1.0 / 64.0, 0.125, 0.5].into_iter().find_map(|k| across(face.0 + k * (seam.0 - face.0)))?;
        // The cube `ink_core::sign::at` judges a zero by, as `isolate`'s `cross` takes it.
        let zeros = 1e-9 * at(a.0).iter().chain(&at(b.0)).fold(1.0f64, |m, x| m.max(x.abs()));
        // Off the face by two of those cubes, into the air beside it: the side where the face's
        // end is air and the seam's end material.
        let beside = |t: f64, way: f64| {
            let q: V3 = std::array::from_fn(|k| o[k] + t * d[k] + way * 2.0 * zeros * n[k]);
            eval_point(if near.holds(q) { &near.tape } else { whole }, self.ctx, q)
        };
        let way = [1.0, -1.0].into_iter().find(|&w| beside(face.0, w) > 0.0 && beside(seam.0, w) < 0.0)?;
        let beside = |t: f64| beside(t, way);
        let (fa, fb) = (beside(a.0), beside(b.0));
        let guess = root(&beside, (a.0, fa), (b.0, fb), 0.0);
        let to_seam = if from_a { 1.0 } else { -1.0 };
        let (t_face, t_seam) = (guess - to_seam * zeros, guess + to_seam * 2.0 * zeros);
        let within = |t: f64| a.0 < t && t < b.0;
        if !within(t_face) || !within(t_seam) {
            return None;
        }
        // The seam's point and everything on to the seam's end, from a cube short of it and a
        // cube's width round the ray across it (so the cube `sign::at` would judge the point by
        // is within), proven material at once (as `seam_face`'s), else that point asked alone.
        let (p, q) = (at(guess + to_seam * zeros), at(seam.0));
        let wide = 4e-9 * p.iter().chain(&q).fold(1.0f64, |m, x| m.max(x.abs()));
        let bx: [I; 3] = std::array::from_fn(|k| {
            let (lo, hi) = (p[k].min(q[k]), p[k].max(q[k]));
            if d[k] == 0.0 { I::new((lo - wide).next_down(), (hi + wide).next_up()) } else { I::new(lo, hi) }
        });
        let tape = if (0..3).all(|k| near.bx[k].lo <= bx[k].lo && bx[k].hi <= near.bx[k].hi) { &near.tape } else { whole };
        let rest = ink_core::sign::solid(tape, self.ctx, bx);
        let s = if rest { ink_core::sign::SOLID } else { self.value(part, near, at(t_seam)) };
        if !inside(s) {
            return None;
        }
        let f = self.value(part, near, at(t_face));
        if inside(f) {
            return None;
        }
        let (s, f) = ((t_seam, s), (t_face, f));
        Some(if from_a { (f, s, rest) } else { (s, f, rest) })
    }

    /// Whether a tape is proven all material (`inside`) or all air along the segment from `w`
    /// `len` along `d`, by the field's linear forms along the segment itself rather than over the
    /// box round it: a ray slanting through a model is boxed by far more than it passes, and one
    /// running beside a slanting face (a tilted hole's wall, seen along its axis) stays a hair
    /// from it for its whole length, where the box's interval is as wide as the slant makes it.
    /// The rotated coordinates are exact along it, so one evaluation proves what halving the
    /// stretch to a few thousandths of a millimetre did. Proven only with room to spare beyond
    /// rounding, so no value the ray's own points are given there can differ in sign.
    fn clear_along(&self, tape: &Tape, w: V3, d: V3, len: f64, inside: bool) -> bool {
        let r = eval_interval_linear(tape, self.ctx, &Region::Sector { c: w, r: d, q: [I::point(1.0); 3], s: I::new(0.0, len) }, None);
        let room = 1e-12 * w.iter().fold(len.abs().max(1.0), |m, x| m.max(x.abs()));
        if inside { r.hi < -room } else { r.lo > room }
    }

    /// Prove a picture segment stays inside the part at a given depth.
    pub(crate) fn solid_between(&self, part: u16, a: [f64; 2], b: [f64; 2], t: f64) -> bool {
        let d = self.cam.point(crate::geom::sub(b, a), 0.0);
        self.clear_along(self.whole[part as usize], self.cam.point(a, t), d, 1.0, true)
    }

    /// Prove the entire rectangle swept by a picture segment over a depth range is air.
    /// Bound total work even if both halves repeatedly need subdivision. An unresolved
    /// rectangle cannot certify a slot.
    pub fn air_between(&self, part: u16, a: [f64; 2], b: [f64; 2], from: f64, to: f64) -> bool {
        use crate::geom::{dist, lerp};
        let tape = self.whole[part as usize];
        let mut stack = vec![(a, b, from, to)];
        for _ in 0..4096 {
            let Some((p, q, lo, hi)) = stack.pop() else { return true };
            let span = |i: usize| (p[i].min(q[i]), p[i].max(q[i]));
            let bounds = self.cam.enclosing(span(0), span(1), (lo, hi));
            if eval_interval_linear(tape, self.ctx, &Region::Box(bounds), None).lo > 0.0 {
                continue;
            }
            let mid = lerp(p, q, 0.5);
            let t = 0.5 * (lo + hi);
            if eval_point(tape, self.ctx, self.cam.point(mid, t)) <= 0.0 {
                return false;
            }
            if dist(p, q) > hi - lo {
                stack.extend([(p, mid, lo, hi), (mid, q, lo, hi)]);
            } else {
                stack.extend([(p, q, lo, t), (p, q, t, hi)]);
            }
        }
        stack.is_empty()
    }
}

/// Reusable local evaluator bound to a single narrowed slab for fast finite-difference stencils.
pub(crate) struct LocalField<'a> {
    ctx: &'a Ctx,
    near: Option<&'a Narrow>,
    whole: &'a Tape,
}

impl<'a> LocalField<'a> {
    #[inline]
    pub(crate) fn grad(&self, w: V3) -> [f64; 4] {
        let tape = match self.near {
            Some(n) if n.holds(w) => &n.tape,
            _ => self.whole,
        };
        eval_grad(tape, self.ctx, w)
    }
}
