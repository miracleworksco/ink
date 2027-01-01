//! Shared exact-SDF probes for the DFM checks: surface sampling with analytic normals,
//! interval-certified ray marching, concave-radius probes, inscribed-ball thickness, and
//! spatial clustering. Everything here works in world coordinates on one placed part.

use crate::octree::SdfOctree;
use crate::rigid::RigidTransform;
use crate::scene::{AssemblyScene, LocalShape};
use crate::types::Aabb;
use crate::wall::seg_box;
pub(crate) use ink::v3::{add, cross, dot, norm, scale, sub};
use ink_core::V3;
use ink_core::eval::{Ctx, eval_grad, eval_interval_in, eval_point};
use ink_core::interval::I;
use rustc_hash::FxHashMap;

/// Final width of the bracket around a ray crossing, in mm.
pub(super) const CROSSING_MM: f64 = 1e-6;

#[inline]
pub(crate) fn axpy(p: V3, s: f64, d: V3) -> V3 {
    [p[0] + s * d[0], p[1] + s * d[1], p[2] + s * d[2]]
}
#[inline]
pub(crate) fn dist(a: V3, b: V3) -> f64 {
    norm(sub(a, b))
}
/// Kept local rather than `ink::v3::direction`: lengths at or below `1e-12` count as zero,
/// and the scale is `1 / n` multiplied in.
pub(crate) fn normalize(a: V3) -> Option<V3> {
    let n = norm(a);
    (n > 1e-12 && n.is_finite()).then(|| scale(a, 1.0 / n))
}

/// Orthonormal pair `(u, v)` perpendicular to unit `n`, with `u × v = n`.
pub(crate) fn basis(n: V3) -> (V3, V3) {
    let a = if n[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let u = normalize(cross(a, n)).unwrap_or([0.0, 1.0, 0.0]);
    let v = cross(n, u);
    (u, v)
}

/// One Newton-projected surface point with its exact analytic outward unit normal (world frame).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Sample {
    pub p: V3,
    pub n: V3,
    /// Normal turns by more than 25 degrees within a few microns: a sharp edge or crease.
    pub crease: bool,
}

/// Exact world-frame SDF of one placed part.
pub(crate) struct PartField<'a> {
    shape: &'a LocalShape,
    /// Cached local octree when `!shape.depends_on_t` (avoids per-eval `OnceLock` loads).
    oct: Option<&'a SdfOctree>,
    pose: RigidTransform,
    ctx: &'a Ctx,
    pub name: String,
    /// World AABB of the part.
    pub aabb: Aabb,
    pub diag: f64,
    /// Smallest uncertified march step (mm).
    min_step: f64,
}

impl<'a> PartField<'a> {
    pub fn new(scene: &'a AssemblyScene, part_idx: usize) -> Self {
        let part = &scene.parts[part_idx];
        let shape = &scene.shapes[part.shape_id];
        // Build the narrowed-tape octree once so every probe below runs on short sub-tapes.
        let oct = shape.octree(&scene.ctx);
        let local = oct.tight_aabb().unwrap_or(shape.local_aabb);
        let aabb = part.pose.apply_aabb(&local);
        let diag = aabb.diag().max(1e-6);
        let oct_ref = (!shape.depends_on_t).then_some(oct);
        Self { shape, oct: oct_ref, pose: part.pose, ctx: &scene.ctx, name: part.name.clone(), aabb, diag, min_step: (2e-4 * diag).clamp(2e-3, 0.02) }
    }

    #[inline]
    fn f_local(&self, p_local: V3) -> f64 {
        let t = self.oct.map_or(&self.shape.tape, |oct| oct.tape_at(p_local, &self.shape.tape));
        eval_point(t, self.ctx, p_local)
    }

    #[inline]
    fn interval_local(&self, b: &Aabb, slots: &mut Vec<I>) -> I {
        let t = self.oct.map_or(&self.shape.tape, |oct| oct.tape_over(b, &self.shape.tape));
        eval_interval_in(t, self.ctx, b.to_intervals(), None, slots)
    }

    /// Can a prism in world coordinates contain a surface? The three vectors
    /// span its half edges. Bound it in the shape's frame to avoid pose slack.
    pub(super) fn may_cross(&self, center: V3, edges: [V3; 3], slots: &mut Vec<I>) -> bool {
        let center = self.pose.inv_apply_point(center);
        let half = edges.into_iter().fold([CROSSING_MM; 3], |e, v| add(e, self.pose.inv_apply_vec(v).map(f64::abs)));
        let interval = self.interval_local(&Aabb::new(sub(center, half), add(center, half)), slots);
        !(interval.lo > 0. || interval.hi < 0.)
    }

    #[inline]
    pub fn f(&self, p: V3) -> f64 {
        self.f_local(self.pose.inv_apply_point(p))
    }

    /// `(f, unit outward normal)` at `p`; `None` where the gradient vanishes.
    #[inline]
    pub fn grad(&self, p: V3) -> (f64, Option<V3>) {
        let p_local = self.pose.inv_apply_point(p);
        let t = self.oct.map_or(&self.shape.tape, |oct| oct.tape_at(p_local, &self.shape.tape));
        let g = eval_grad(t, self.ctx, p_local);
        let wg = self.pose.apply_vec([g[1], g[2], g[3]]);
        (g[0], normalize(wg))
    }

    #[inline]
    pub fn normal(&self, p: V3) -> Option<V3> {
        self.grad(p).1
    }

    /// Damped Newton projection onto `f = 0`.
    pub fn project(&self, mut p: V3, max_step: f64) -> Option<(V3, V3)> {
        let tol = 1e-9 * self.diag.max(1.0);
        for _ in 0..40 {
            let (f, n) = self.grad(p);
            let n = n?;
            if !f.is_finite() {
                return None;
            }
            if f.abs() <= tol {
                return Some((p, n));
            }
            p = axpy(p, -f.clamp(-max_step, max_step), n);
        }
        None
    }

    /// First sign change along `o + t d` for `t` in `[t0, t_max]`, starting outside the material
    /// (`from_inside = false`: first entry into solid) or inside it (`true`: first exit).
    ///
    /// Each step is certified by an outward-rounded interval enclosure over the segment's box, so
    /// no feature thicker than `min_step` can be stepped over; the crossing is bisected to 1e-6 mm.
    pub fn march(&self, o: V3, d: V3, t0: f64, t_max: f64, from_inside: bool, slots: &mut Vec<I>) -> Option<f64> {
        self.march_near(o, d, t0, t_max, from_inside, f64::INFINITY, slots)
    }

    /// [`Self::march`], given up where the line gets further than `near` from the surface.
    #[allow(clippy::too_many_arguments)]
    fn march_near(&self, o: V3, d: V3, t0: f64, t_max: f64, from_inside: bool, near: f64, slots: &mut Vec<I>) -> Option<f64> {
        let ol = self.pose.inv_apply_point(o);
        let dl = self.pose.inv_apply_vec(d);
        // Fast exact-interval whole-segment rejection: proves no crossing anywhere in [t0, t_max]
        // in 1 interval eval instead of stepping from tiny boundary f(o) across empty air/solid.
        if t_max > t0 {
            let iv = self.interval_local(&seg_box(ol, dl, t0, t_max), slots);
            let lo = if from_inside { -iv.hi } else { iv.lo };
            if lo > 0.0 {
                return None;
            }
        }
        let s = if from_inside { -1.0 } else { 1.0 };
        let g = |t: f64| s * self.f_local(axpy(ol, t, dl));
        let mut t = t0;
        let mut gt = g(t);
        if !(gt > 0.0) {
            return Some(t);
        }
        let (mut steps, mut last) = (0usize, 0.0);
        while t < t_max && gt <= near && steps < 20_000 {
            steps += 1;
            // Along a surface it hugs, a certified step is often longer than the gap is wide.
            let mut dt = (0.9 * gt).max(2.0 * last).max(self.min_step).min(t_max - t);
            while dt > self.min_step {
                let iv = self.interval_local(&seg_box(ol, dl, t, t + dt), slots);
                let lo = if from_inside { -iv.hi } else { iv.lo };
                if lo > 0.0 {
                    break;
                }
                dt *= 0.5;
            }
            let t1 = t + dt;
            let g1 = g(t1);
            if !(g1 > 0.0) {
                let (mut lo, mut hi) = (t, t1);
                while hi - lo > CROSSING_MM {
                    let m = 0.5 * (lo + hi);
                    if g(m) > 0.0 {
                        lo = m;
                    } else {
                        hi = m;
                    }
                }
                return Some(hi);
            }
            t = t1;
            gt = g1;
            last = dt;
        }
        None
    }

    /// Where a line from `o`, in the material, leaves it along `d`, within `reach`. For a line that
    /// hugs a surface, which [`Self::march`] follows in steps as short as it is close: spans are
    /// certified whole where they can be, else stepped by `step`, which a narrower slot can hide in.
    pub fn leaves(&self, o: V3, d: V3, reach: f64, step: f64, slots: &mut Vec<I>) -> Option<f64> {
        let (ol, dl) = (self.pose.inv_apply_point(o), self.pose.inv_apply_vec(d));
        let (mut t, mut dt) = (0.0, 32.0 * step);
        while t < reach {
            if dt > step {
                let certain = self.interval_local(&seg_box(ol, dl, t, t + dt), slots).hi < 0.0;
                (t, dt) = if certain { (t + dt, 2.0 * dt) } else { (t, 0.5 * dt) };
            } else if self.f_local(axpy(ol, t + step, dl)) < 0.0 {
                (t, dt) = (t + step, 2.0 * step);
            } else {
                let (mut lo, mut hi) = (t, t + step);
                while hi - lo > CROSSING_MM {
                    let m = 0.5 * (lo + hi);
                    if self.f_local(axpy(ol, m, dl)) < 0.0 { lo = m } else { hi = m }
                }
                return Some(hi);
            }
        }
        None
    }

    /// Every stretch of metal along `o + t d`, `t` from 0 to `len`. Stretches are certified whole;
    /// where a surface is hugged they are read at both ends of `step`, which a thinner feature can
    /// hide in.
    pub fn metal(&self, o: V3, d: V3, len: f64, step: f64, slots: &mut Vec<I>) -> Vec<(f64, f64)> {
        let (ol, dl) = (self.pose.inv_apply_point(o), self.pose.inv_apply_vec(d));
        let solid = |t: f64| self.f_local(axpy(ol, t, dl)) < 0.0;
        let mut turns: Vec<f64> = Vec::new();
        let (mut now, mut todo) = (false, vec![(0.0, len)]);
        while let Some((a, b)) = todo.pop() {
            let iv = self.interval_local(&seg_box(ol, dl, a, b), slots);
            let all = if iv.lo > 0.0 {
                Some(false)
            } else if iv.hi < 0.0 {
                Some(true)
            } else {
                None
            };
            if let Some(is) = all {
                if is != now {
                    turns.push(a);
                }
                now = is;
            } else if b - a > step {
                let m = 0.5 * (a + b);
                todo.extend([(m, b), (a, m)]);
            } else if solid(b) != now {
                let (mut lo, mut hi) = (a, b);
                while hi - lo > CROSSING_MM {
                    let m = 0.5 * (lo + hi);
                    if solid(m) == now { lo = m } else { hi = m }
                }
                turns.push(hi);
                now = !now;
            }
        }
        if now {
            turns.push(len);
        }
        turns.as_chunks::<2>().0.iter().map(|t| (t[0], t[1])).collect()
    }

    /// [`Self::march`] returns the upper end of its crossing bracket. Interpolate the zero so two
    /// such bounds don't push a measured span past a limit.
    pub fn refine_crossing(&self, origin: V3, dir: V3, hi: f64) -> f64 {
        let lo = (hi - CROSSING_MM).max(0.0);
        let (a, c) = (self.f(axpy(origin, lo, dir)), self.f(axpy(origin, hi, dir)));
        if a * c <= 0.0 && a != c { lo + (hi - lo) * a / (a - c) } else { hi }
    }

    /// Interval-certified earliest non-air point along `o + [t0, t1] * d`.
    /// Never steps over thin walls (even sub-micron): a span is skipped ONLY when outward-rounded
    /// interval arithmetic proves `f > 0` across the entire segment box.
    pub(super) fn first_non_air(&self, o: V3, d: V3, t0: f64, t1: f64, slots: &mut Vec<I>) -> Option<f64> {
        if !(t1 > t0) {
            return None;
        }
        let ol = self.pose.inv_apply_point(o);
        let dl = self.pose.inv_apply_vec(d);
        let mut stack = vec![(t0, t1)];
        let mut splits = 0usize;
        while let Some((a, b)) = stack.pop() {
            if self.interval_local(&seg_box(ol, dl, a, b), slots).lo > 0.0 {
                continue;
            }
            let w = b - a;
            if w <= 1e-7 || splits >= 256 {
                return Some(a);
            }
            let m = 0.5 * (a + b);
            if m == a || m == b {
                return Some(a);
            }
            splits += 1;
            stack.push((m, b));
            stack.push((a, m));
        }
        None
    }

    /// Is `o + t d` air from 0 to `t1`? As [`Self::first_non_air`], but one point in metal settles
    /// it, and the skin of no thickness a cut leaves that ends flush with a face is not metal.
    pub fn clear(&self, o: V3, d: V3, t1: f64, slots: &mut Vec<I>) -> bool {
        let (ol, dl) = (self.pose.inv_apply_point(o), self.pose.inv_apply_vec(d));
        let mut stack = vec![(0.0, t1)];
        let mut splits = 0usize;
        while let Some((a, b)) = stack.pop() {
            if b <= a || self.interval_local(&seg_box(ol, dl, a, b), slots).lo > 0.0 {
                continue;
            }
            let m = 0.5 * (a + b);
            if splits >= 256 || !(self.f_local(axpy(ol, m, dl)) >= 0.0) {
                return false;
            }
            splits += 1;
            if b - a > 1e-7 {
                stack.extend([(m, b), (a, m)]);
            }
        }
        true
    }

    /// From surface point `p` (normal `n`), a point up to `offset` out from it, in the air it faces.
    /// Interval-certified, stopping midway across a narrower slot, so it never jumps through a wall
    /// into air on the far side, however thin.
    pub fn stand_off(&self, p: V3, n: V3, offset: f64, slots: &mut Vec<I>) -> Option<V3> {
        let start = (1e-6_f64).min(0.25 * offset);
        let Some(hit) = self.first_non_air(p, n, start, offset, slots) else { return Some(axpy(p, offset, n)) };
        let q = axpy(p, 0.5 * hit, n);
        (0.5 * hit > 1e-6 && self.f(q) > 0.0).then_some(q)
    }

    /// Does a ray from `o`, in air, along unit `d` get out of the part's box without meeting material?
    pub fn escapes(&self, o: V3, d: V3, slots: &mut Vec<I>) -> bool {
        self.clear(o, d, self.exit_distance(o, d), slots)
    }

    /// The same from surface point `p` (normal `n`), stood off it by `offset`.
    pub fn ray_escapes(&self, p: V3, n: V3, d: V3, offset: f64, slots: &mut Vec<I>) -> bool {
        self.stand_off(p, n, offset, slots).is_some_and(|o| self.escapes(o, d, slots))
    }

    /// Distance along `d` from `o` until the ray leaves the part's (slightly grown) AABB.
    pub fn exit_distance(&self, o: V3, d: V3) -> f64 {
        let b = self.aabb.expand(1e-3);
        let mut t_exit = f64::INFINITY;
        for k in 0..3 {
            if d[k].abs() > 1e-12 {
                let t1 = (b.lo[k] - o[k]) / d[k];
                let t2 = (b.hi[k] - o[k]) / d[k];
                t_exit = t_exit.min(t1.max(t2));
            }
        }
        t_exit.clamp(0.0, 2.0 * self.diag)
    }

    /// Concave-radius probe: from surface point `p` (normal `n`), step `delta` into the air and
    /// march along tangent `t` (up to `l_max`), staying within ~`delta` of the surface. If the
    /// line meets material again, the surface curves (or creases) back towards it: for a concave
    /// circular arc of radius `R` the hit normal `n2` satisfies `1 - n·n2 = delta / R` exactly,
    /// so `R = delta / (1 - n·n2)`; a sharp concave crease reads as `R ≈ delta`.
    pub fn concave_probe(&self, p: V3, n: V3, t: V3, delta: f64, l_max: f64, slots: &mut Vec<I>) -> Option<ConcaveHit> {
        let q = axpy(p, delta, n);
        let fq = self.f(q);
        // A positive field multiplier changes neither the circle nor its
        // normals. Compare the guard against the observed field change.
        // Reject a probe that already crossed onto an unrelated face.
        if !(fq > 0.0) {
            return None;
        }
        let near = if fq > 0.5 * delta && fq < 1.5 * delta {
            1.6 * delta
        } else {
            let halfway = self.f(axpy(p, 0.5 * delta, n));
            if (2. * halfway - fq).abs() > 1e-3 * fq {
                return None;
            }
            1.6 * fq
        };
        let s = self.march_near(q, t, 0.0, l_max, false, near, slots)?;
        if s < 1e-4 {
            return None;
        }
        // Guard: the line must hug the surface all the way (no excursion into open air, which
        // would mean it left this face and met some unrelated material). Check midpoint first
        // to reject non-hugging excursions in 1–2 evaluations instead of scanning from one end.
        const GUARD_ORDER: [usize; 15] = [8, 4, 12, 2, 6, 10, 14, 1, 3, 5, 7, 9, 11, 13, 15];
        for k in GUARD_ORDER {
            if self.f(axpy(q, s * k as f64 / 16.0, t)) > near {
                return None;
            }
        }
        let h = axpy(q, s, t);
        let n2 = self.normal(h)?;
        let c = dot(n, n2);
        if c >= 1.0 - 1e-12 {
            return None;
        }
        let radius = (delta / (1.0 - c)).min(1e6);
        Some(ConcaveHit { radius, hit: h, hit_normal: n2, dist: s, is_sharp: false })
    }

    /// [`Self::concave_probe`] at a coarse offset, refined at `fine_delta` (<= 0.002 mm when
    /// `delta >= 0.02`). On any true circular fillet (`R >= 0.1 mm`), `R` is scale-invariant; on a
    /// sharp crease of any opening angle up to ~167° (`1 - n·n2 > 0.025`), both probes hit the
    /// same opposing face and the apparent radius scales linearly with `delta` (`fine/coarse < 0.25`).
    pub fn concave_radius(&self, p: V3, n: V3, t: V3, delta: f64, l_max: f64, slots: &mut Vec<I>) -> Option<ConcaveHit> {
        let Some(coarse) = self.concave_probe(p, n, t, delta, l_max, slots) else {
            // The offset can land across the centre or even beyond the far
            // wall of a small hole. Probe from halfway across the actual gap.
            // A narrow slot or crease must still pass the whole circle test.
            if self.f(axpy(p, delta, n)) > 0.5 * delta {
                return None;
            }
            let gap = self.march(p, n, CROSSING_MM, 2. * delta, false, slots)?;
            let round = self.concave_probe(p, n, t, 0.5 * gap, gap, slots)?;
            return self.is_full_round(&round, n, t).then_some(round);
        };
        let fine_delta = (0.04 * delta).min(0.25 * coarse.radius).clamp(5e-4, 0.002_f64.min(0.25 * delta));
        let mut read = coarse;
        if let Some(mut fine) = self.concave_probe(p, n, t, fine_delta, coarse.dist + 4.0 * delta, slots) {
            let same_face = dot(coarse.hit_normal, fine.hit_normal) > 0.99;
            let real_turn = 1.0 - dot(n, fine.hit_normal) > 0.025;
            fine.is_sharp = (same_face || fine.radius <= 2.5 * fine_delta) && real_turn && fine.radius < 0.25 * coarse.radius;
            read = fine;
        }
        // `delta / (1 - n·n2)` holds from a `p` on the arc or on a flat that runs into it. From a round
        // that bends away first, the gap widens before the arc closes it and the radius reads small.
        // So read it from the arc: probe back from the hit, then once more should that lie past the far end.
        let (mut from, mut m, mut along) = (read.hit, read.hit_normal, t);
        for _ in 0..if read.is_sharp { 0 } else { 2 } {
            let Some(back) = normalize(axpy(scale(along, -1.0), dot(along, m), m)) else { break };
            let Some(h) = self.concave_probe(from, m, back, fine_delta, read.dist + 4.0 * delta, slots) else { break };
            read.radius = h.radius;
            (from, m, along) = (h.hit, h.hit_normal, back);
        }
        Some(read)
    }

    /// True if the concave arc of radius `r` through `hit` (normal `n2` towards its centre) is a
    /// full round hole: material boundary all the way round its axis (a drilled/punched hole).
    pub fn is_full_round(&self, hit: &ConcaveHit, n: V3, t: V3) -> bool {
        let r = hit.radius;
        if hit.is_sharp || r <= CROSSING_MM {
            return false;
        }
        let c = axpy(hit.hit, r, hit.hit_normal);
        if self.f(c) < 0.5 * r {
            return false;
        }
        let axis = normalize(cross(n, hit.hit_normal)).or_else(|| normalize(cross(t, n)));
        let Some(axis) = axis else { return false };
        let (u, v) = basis(axis);
        let tol = (0.06 * r).max(CROSSING_MM);
        (0..12).all(|k| {
            let a = k as f64 * std::f64::consts::TAU / 12.0;
            let q = add(c, add(scale(u, r * a.cos()), scale(v, r * a.sin())));
            self.f(q).abs() < tol
        })
    }

    /// A slot can lie between every line of a sheet section, or be too
    /// shallow to trip a mill's depth rule. Check the opposing faces at
    /// the surface samples directly. Require flat patches on both sides
    /// so a hole, fillet or sharp V is not mistaken for a parallel slot.
    pub(super) fn narrow_slot(&self, samples: &[Sample], limit: f64, is_cut: impl Fn(V3, V3, V3) -> bool) -> Option<super::DfmDiagnostic> {
        let mut slots = Vec::new();
        let mut best = None;
        let mut cap = limit;
        // On a small rectangular opening the projections may all land
        // on corners. Step onto the adjacent flat before crossing the gap.
        let probes = samples.iter().flat_map(|&Sample { p, n, crease }| {
            let (u, v) = basis(n);
            let offsets = [u, v, scale(u, -1.), scale(v, -1.)];
            let adjacent = offsets.into_iter().take(if crease { 4 } else { 0 }).filter_map(move |d| {
                let step = 4. * CROSSING_MM;
                self.project(axpy(p, step, d), step)
            });
            std::iter::once((p, n)).chain(adjacent)
        });
        for (p, n) in probes {
            if self.f(axpy(p, cap, n)) > 0. {
                continue;
            }
            let Some(t) = self.march(p, n, CROSSING_MM, cap, false, &mut slots) else { continue };
            let w = self.refine_crossing(p, n, t);
            if w <= CROSSING_MM || w >= cap - CROSSING_MM {
                continue;
            }
            let q = axpy(p, w, n);
            let mid = axpy(p, 0.5 * w, n);
            if self.f(mid) <= 0. || !self.normal(q).is_some_and(|m| dot(n, m) < -1. + 1e-8) {
                continue;
            }
            let (u, v) = basis(n);
            if [u, v].into_iter().all(|d| {
                [-0.25 * w, 0.25 * w].into_iter().any(|step| {
                    let a = axpy(p, step, d);
                    let b = axpy(q, step, d);
                    self.f(a).abs() <= CROSSING_MM
                        && self.f(b).abs() <= CROSSING_MM
                        && self.normal(a).is_some_and(|m| dot(n, m) > 1. - 1e-8)
                        && self.normal(b).is_some_and(|m| dot(n, m) < -1. + 1e-8)
                })
            }) && is_cut(p, q, n)
            {
                best = Some(mid);
                cap = w;
            }
        }
        best.map(|mid| {
            super::diag(
                super::DfmSeverity::Warning,
                "slot_tool_unknown",
                &self.name,
                "slot narrower than the smallest listed round cut",
                cap,
                limit,
                "mm",
                mid,
                format!("Slot or rectangular cut {:.5} mm wide at {}. A round-hole limit does not establish whether the shop can cut this slot.", cap, super::fmt_pt(mid)),
                "Confirm the slot width and tool with the shop or widen the slot.",
            )
        })
    }

    /// Diameter of the largest ball inside the material that touches surface point `p` (normal
    /// `n`), capped at `cap`: the local wall thickness at `p` including junction thickening.
    pub fn ball_thickness(&self, p: V3, n: V3, cap: f64) -> f64 {
        let ok = |s: f64| -self.f(axpy(p, -s, n)) >= 0.98 * s - 1e-4;
        let mut lo = 0.0;
        let mut hi = (0.02 * cap).max(1e-3);
        while ok(hi) {
            lo = hi;
            hi *= 1.3;
            if hi >= 0.5 * cap {
                if ok(0.5 * cap) {
                    return cap;
                }
                hi = 0.5 * cap;
                break;
            }
        }
        for _ in 0..30 {
            let m = 0.5 * (lo + hi);
            if ok(m) {
                lo = m;
            } else {
                hi = m;
            }
        }
        2.0 * lo
    }

    /// Chord through the material from inside point `m` along `±d`: `(back, forward)` distances to
    /// the surface, each capped at `cap`.
    pub fn chord(&self, m: V3, d: V3, cap: f64, slots: &mut Vec<I>) -> (f64, f64) {
        let fwd = self.march(m, d, 0.0, cap, true, slots).unwrap_or(cap);
        let back = self.march(m, scale(d, -1.0), 0.0, cap, true, slots).unwrap_or(cap);
        (back, fwd)
    }
}

/// Result of [`PartField::concave_probe`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct ConcaveHit {
    pub radius: f64,
    pub hit: V3,
    pub hit_normal: V3,
    pub dist: f64,
    /// True when the apparent radius scales linearly with probe offset (a sharp crease of any angle).
    pub is_sharp: bool,
}

/// Single-linkage clusters of `points` (indices), linking points closer than `radius`.
pub(crate) fn cluster(points: &[V3], radius: f64) -> Vec<Vec<usize>> {
    let r = radius.max(1e-9);
    let mut grid: FxHashMap<[i64; 3], Vec<usize>> = FxHashMap::default();
    let mut parent: Vec<usize> = (0..points.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for (i, &p) in points.iter().enumerate() {
        let k: [i64; 3] = std::array::from_fn(|a| (p[a] / r).floor() as i64);
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    for &j in grid.get(&[k[0] + dx, k[1] + dy, k[2] + dz]).into_iter().flatten() {
                        if dist(p, points[j]) <= r {
                            let a = find(&mut parent, i);
                            parent[a] = find(&mut parent, j);
                        }
                    }
                }
            }
        }
        grid.entry(k).or_default().push(i);
    }
    let mut groups: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for i in 0..points.len() {
        groups.entry(find(&mut parent, i)).or_default().push(i);
    }
    let mut out: Vec<Vec<usize>> = groups.into_values().collect();
    out.sort_by_key(|g| g[0]);
    out
}

/// Typical spacing (mm) between `n` samples spread over a part of diagonal `diag`.
pub(crate) fn cluster_radius(diag: f64, n: usize) -> f64 {
    // Spacing scales as sqrt(area / n). On tiny parts the size cap takes precedence over the 0.3 mm floor.
    (3.0 * diag / (n.max(1) as f64).sqrt()).max(0.3).min(0.08 * diag.max(1.0))
}
