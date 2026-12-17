use super::{air_beside, crossing_cell, newton, surface, surface_tolerance};
use crate::octree::Local;
use crate::query::{Side, crossing_bracket, ray_candidate_within, segment_box};
use crate::stop::Stopped;
use ink_core::V3;
use ink_core::eval::{Ctx, Region, eval_grad, eval_interval, eval_interval_grad, eval_interval_linear, eval_point, eval_points};
use ink_core::graph::UnOp;
use ink_core::interval::{self, I, add_dir, add_o, add_up, div_o, meet, mul_o, mul_up, sub_o, un};
use ink_core::sign::inside;
use ink_core::tape::{BOTH, Tape};
use ink_core::v3::{add, direction, dot, scale, sub};
use rayon::prelude::*;
use std::collections::HashSet;
use std::sync::Arc;

/// Thinnest wall by inward rays from surface samples: (where, upper end of its distance interval).
/// Features thinner than a quarter grid step (`max_extent / cells / 4`) may be missed.
/// A ray stops past the thinnest found so far, so the answer equals tracing every ray in full.
pub fn thickness(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64) -> Result<Option<(V3, f64)>, Stopped> {
    if crate::stop::reached() {
        return Err(Stopped);
    }
    let (pts, h) = thickness_samples(shape, ctx, lo, hi, cells);
    let local = Local::new(shape, ctx, sub(lo, [h; 3]), 4.0 * h);
    thinnest(&local, &pts, h, ray_reach(lo, hi, h))
}

/// `thickness`, kept in the answer cache: asked and answered here, so its key holds the code that answers.
pub fn thickness_kept(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64) -> Result<Option<(V3, f64)>, Stopped> {
    crate::cache::memo_region(crate::code(), "thickness", &[shape], ctx, (lo, hi), |fp| _ = fp.f64(cells), |c| thickness(shape, c, lo, hi, cells))
}

pub(super) fn ray_reach(lo: V3, hi: V3, h: f64) -> f64 {
    let widths = std::array::from_fn(|k| add_dir(hi[k], -lo[k], true));
    add_up(interval::norm(widths), mul_up(4.0, h))
}

pub(super) fn thickness_samples(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, cells: f64) -> (Vec<(V3, V3, f64)>, f64) {
    let ext = crate::query::max_extent(lo, hi);
    let h = ext / cells;
    let diag = ray_reach(lo, hi, h);
    if let Some(pts) = extrusion_samples(shape, ctx, lo, hi, ext, h, diag) {
        return (pts, h);
    }
    surface(shape, ctx, lo, hi, cells)
}

pub(super) fn extrusion_samples(shape: &Arc<Tape>, ctx: &Ctx, lo: V3, hi: V3, ext: f64, h: f64, diag: f64) -> Option<Vec<(V3, V3, f64)>> {
    if !(h > 0.0 && h.is_finite() && diag.is_finite() && lo.iter().chain(hi.iter()).all(|x| x.is_finite())) {
        return None;
    }
    let pad = [lo[0] - h, lo[1] - h, lo[2] - h];
    let padhi = [hi[0] + h, hi[1] + h, hi[2] + h];
    let read = shape.space_read();
    if let Some(axis) = (0..3).find(|&k| !read[k])
        && read.iter().any(|&r| r)
    {
        let first_slice = 0.5 * (pad[axis] + (pad[axis] + h).min(padhi[axis]));
        return Some(surface_profile(shape, ctx, Frame::world(axis), (pad, padhi), ext, h, first_slice));
    }
    let tol = surface_tolerance(ext);
    let (entry_reach, eps) = (1e-3 * h, 0.05 * h);
    let mut found: Vec<(Frame, Arc<Tape>, CertifiedSpan)> = Vec::new();
    for k in 0..3 {
        let reach_box: [I; 3] = std::array::from_fn(|j| if j == k { I::new(pad[k], padhi[k]) } else { I::new((lo[j] - diag).next_down(), (hi[j] + diag).next_up()) });
        let ta = crate::query::signed(shape, ctx, reach_box);
        let cs = ta.conjuncts_in(true);
        if !cs.iter().all(|c| c.2 & (1 << k) == 0 || c.2 == (1 << k)) {
            continue;
        }
        let mut profile_terms = Vec::new();
        let mut span_terms = Vec::new();
        let mut profile_axes = 0u8;
        for &(i, below, axes) in &cs {
            if axes == (1 << k) {
                span_terms.push((i, below));
            } else {
                profile_terms.push((i, below));
                profile_axes |= axes;
            }
        }
        if profile_terms.is_empty() || span_terms.is_empty() || profile_axes == 0 {
            continue;
        }
        let span = ta.cone_terms(&span_terms);
        if !crate::scope::read_params(&span, ctx).is_empty() || crate::scope::spans_t(&span, ctx) {
            continue;
        }
        let frame = Frame::world(k);
        if let Some(c) = certify_span(&span, ctx, &frame, [0.0; 2], I::new(pad[k], padhi[k]), h, tol, entry_reach, eps, 0.0) {
            found.push((frame, Arc::new(ta.cone_terms(&profile_terms)), c));
        }
    }
    if found.is_empty() {
        found = super::tilted::extrusions(shape, ctx, (pad, padhi), h, diag, 0.25 * entry_reach, |span, frame, line, s, lean| {
            certify_span(span, ctx, frame, line, s, h, tol, entry_reach, eps, lean)
        });
        if !found.is_empty() && !box_faces_clear(shape, ctx, pad, padhi, h) {
            return None;
        }
    }
    // The longest first: its profile is the least to sample. One whose caps leave the box gives
    // way to the next.
    found.sort_by(|a, b| (b.2.z1 - b.2.z0).total_cmp(&(a.2.z1 - a.2.z0)));
    let within = |p: V3| (0..3).all(|k| pad[k] <= p[k] && p[k] <= padhi[k]);
    found.into_iter().find_map(|(frame, profile, c)| {
        let (z0, z1) = (c.z0, c.z1);
        let z_mid = I::new(z0, z1).mid();
        let mut pts = surface_profile(&profile, ctx, frame, (pad, padhi), ext, h, z_mid);
        // The projected sampling rectangle can also see components wholly outside the box.
        if frame.axis.is_none() && !pts.iter().all(|s| within(s.0) && within(frame.at(s.0, z0)) && within(frame.at(s.0, z1))) {
            return None;
        }
        let p_in = cap_point(&profile, ctx, &frame, (pad, padhi), h, z_mid, (z0, z1), entry_reach, &pts)?;
        let caps = [(z0, -1.0), (z1, 1.0)].map(|(z, side)| (frame.at(p_in, z), frame.axis_normal(side), 0.0));
        // Each cap has this one ray: one that cannot bracket its entry would drop the cap unseen.
        caps.iter().all(|&(p, n, _)| enters(shape, ctx, p, n, entry_reach)).then(|| {
            pts.extend(caps);
            pts
        })
    })
}

/// A wall entering or leaving the padded box along its actual generator meets a box face.
/// Prove all six faces are air on the original capped solid, including disconnected pieces
/// that have no sample on the middle slice. An unresolved face uses spatial sampling.
fn box_faces_clear(shape: &Tape, ctx: &Ctx, lo: V3, hi: V3, h: f64) -> bool {
    let bounds: [I; 3] = std::array::from_fn(|k| I::new(lo[k], hi[k]));
    let mut pending = Vec::new();
    for k in 0..3 {
        for side in [lo[k], hi[k]] {
            let mut face = bounds;
            face[k] = I::point(side);
            pending.push(face);
        }
    }
    // A certificate must stay cheaper than walking the surface. Splitting a face preserves
    // coverage, so either limit only decides when to fall back.
    for _ in 0..4096 {
        let Some(face) = pending.pop() else { return true };
        let range = eval_interval(shape, ctx, face, None);
        if range.clear_of_surface() {
            continue;
        }
        if range.all_inside() {
            return false;
        }
        let widths = face.map(|i| i.hi - i.lo);
        let k = (0..3).max_by(|&i, &j| widths[i].total_cmp(&widths[j])).unwrap();
        let mid = face[k].mid();
        if widths[k] <= 0.125 * h || !(face[k].lo < mid && mid < face[k].hi) {
            return false;
        }
        let (mut left, mut right) = (face, face);
        left[k].hi = mid;
        right[k].lo = mid;
        pending.extend([left, right]);
    }
    false
}

/// Whether the ray into the solid from `p` against its normal `n` brackets its entry as
/// `thinnest` asks of it: outside `reach` before `p`, and inside `reach` past it.
fn enters(shape: &Tape, ctx: &Ctx, p: V3, n: V3, reach: f64) -> bool {
    let at = |t: f64| eval_interval(shape, ctx, segment_box(p, scale(n, -1.0), t, t), None);
    at(-reach).clear_of_surface() && at(reach).all_inside()
}

/// Where a profile is sampled: `e[0]` and `e[1]` span its plane and `e[2]` is the extrusion's
/// axis. A world axis is written coordinate by coordinate, so its points and boxes are exact.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Frame {
    pub(crate) e: [V3; 3],
    pub(crate) axis: Option<usize>,
}

impl Frame {
    fn world(axis: usize) -> Frame {
        let [u, v] = across(axis);
        let e = |k: usize| std::array::from_fn(|j| if j == k { 1.0 } else { 0.0 });
        Frame { e: [e(u), e(v), e(axis)], axis: Some(axis) }
    }

    /// The point at (a, b) in the plane and s along the axis.
    fn point(&self, a: f64, b: f64, s: f64) -> V3 {
        if let Some(k) = self.axis {
            let [u, v] = across(k);
            let mut p = [0.0; 3];
            (p[u], p[v], p[k]) = (a, b, s);
            return p;
        }
        let e = &self.e;
        std::array::from_fn(|k| e[0][k] * a + e[1][k] * b + e[2][k] * s)
    }

    /// (a, b, s) of a point.
    pub(super) fn coords(&self, p: V3) -> V3 {
        if let Some(k) = self.axis {
            let [u, v] = across(k);
            return [p[u], p[v], p[k]];
        }
        self.e.map(|e| dot(p, e))
    }

    /// `p` moved along the axis to s.
    fn at(&self, p: V3, s: f64) -> V3 {
        let mut q = p;
        self.pin(&mut q, s);
        q
    }

    fn pin(&self, q: &mut V3, s: f64) {
        match self.axis {
            Some(k) => q[k] = s,
            None => *q = add(*q, scale(self.e[2], s - dot(*q, self.e[2]))),
        }
    }

    fn axis_normal(&self, side: f64) -> V3 {
        match self.axis {
            Some(k) => std::array::from_fn(|j| if j == k { side } else { 0.0 }),
            None => scale(self.e[2], side),
        }
    }

    /// A world box holding every point with a in `a`, b in `b` and s in `s`.
    pub(super) fn hull(&self, a: I, b: I, s: I) -> [I; 3] {
        if let Some(k) = self.axis {
            let [u, v] = across(k);
            let mut r = [I::point(0.0); 3];
            (r[u], r[v], r[k]) = (a, b, s);
            return r;
        }
        let e = &self.e;
        std::array::from_fn(|k| add_o(add_o(mul_o(I::point(e[0][k]), a), mul_o(I::point(e[1][k]), b)), mul_o(I::point(e[2][k]), s)))
    }

    /// The span's value over the axis's line through (a, b) at s: a turned coordinate is
    /// collected into one linear form, so the box around a tilted line costs no width.
    pub(super) fn range(&self, span: &Tape, ctx: &Ctx, line: [f64; 2], s: I) -> I {
        let b = self.hull(I::point(line[0]), I::point(line[1]), s);
        let plain = eval_interval(span, ctx, b, None);
        match self.axis {
            Some(_) => plain,
            None => meet(plain, eval_interval_linear(span, ctx, &Region::Box(b), None)),
        }
    }

    /// The slope along the axis over the line through (a, b) at s.
    fn slope(&self, span: &Tape, ctx: &Ctx, line: [f64; 2], s: I) -> I {
        let d = eval_interval_grad(span, ctx, self.hull(I::point(line[0]), I::point(line[1]), s)).d;
        match self.axis {
            Some(k) => d[k],
            None => (0..3).filter(|&k| self.e[2][k] != 0.0).fold(I::point(0.0), |acc, k| add_o(acc, mul_o(d[k], I::point(self.e[2][k])))),
        }
    }

    /// The surface's normal where it crosses the square at (a, b) of side h in the plane at s.
    fn crossing(&self, ctr: [f64; 2], s: f64, h: f64, q: V3, g: [f64; 4], tol: f64) -> Option<V3> {
        if self.axis.is_some() {
            return crossing_cell(self.point(ctr[0], ctr[1], s), h, q, g, tol);
        }
        let grad = [g[1], g[2], g[3]];
        let gf = self.e.map(|e| dot(grad, e));
        crossing_cell([ctr[0], ctr[1], s], h, self.coords(q), [g[0], gf[0], gf[1], gf[2]], tol)?;
        direction(grad)
    }

    /// The ranges of (a, b, s) over a box.
    pub(super) fn ranges(&self, (lo, hi): (V3, V3)) -> (V3, V3) {
        if self.axis.is_some() {
            return (self.coords(lo), self.coords(hi));
        }
        let ranges = super::tilted::coordinate_ranges(self, (lo, hi));
        (ranges.map(|r| r.lo), ranges.map(|r| r.hi))
    }

    fn plane_of(&self, padded: (V3, V3)) -> ([f64; 2], [f64; 2]) {
        let (a, b) = self.ranges(padded);
        ([a[0], a[1]], [b[0], b[1]])
    }
}

/// Both the point-bisected roots `(z0, z1)` — approximate ray-entry positions on the reference
/// line that thickness sampling plants caps at — and the certified outer brackets
/// `(outer_lo, outer_hi)` — `b0.lo` and `b1.hi`, proven strictly air everywhere outside
/// across the whole box, so no solid point can lie beyond them. Proofs needing a sound outer
/// enclosure of the solid along the axis (clearance slab separation, through-hole cap drop)
/// must use the outer brackets; the bisected roots can round inward.
pub(crate) struct CertifiedSpan {
    pub z0: f64,
    pub z1: f64,
    pub outer_lo: f64,
    pub outer_hi: f64,
}

pub(crate) fn certify_span(span: &Tape, ctx: &Ctx, frame: &Frame, line: [f64; 2], s: I, h: f64, tol: f64, entry_reach: f64, eps: f64, lean: f64) -> Option<CertifiedSpan> {
    let (lo_k, hi_k) = (s.lo, s.hi);
    // The span reads one coordinate, which along the axis moves by at most `lean` between this
    // line and any other across the box: what holds on the line over a stretch that much longer
    // at either end holds over the stretch on every line.
    let fat = |x: I| add_o(x, I::new(-lean, lean));
    let range = |x: I| frame.range(span, ctx, line, fat(x));
    let slope = |x: I| frame.slope(span, ctx, line, fat(x));
    let whole = range(I::new(lo_k, hi_k));
    if whole.lo > 0.0 || whole.hi < 0.0 {
        return None;
    }
    let widen = |up: bool| {
        let b = find_span_end(&range, I::new(lo_k, hi_k), up, 0.25 * tol)?;
        let w = (0.25 * tol).max(b.hi - b.lo);
        Some(I::new((b.lo - w).next_down(), (b.hi + w).next_up()))
    };
    let (b0, b1) = (widen(true)?, widen(false)?);
    if !b0.is_finite() || !b1.is_finite() {
        return None;
    }
    if !(lo_k < b0.lo && b0.hi < b1.lo && b1.hi < hi_k) {
        return None;
    }
    if !(b0.lo - entry_reach >= lo_k && b1.hi + eps <= hi_k) {
        return None;
    }
    if !(range(I::new(lo_k, b0.lo)).lo > 0.0) {
        return None;
    }
    if !(range(I::new(b1.hi, hi_k)).lo > 0.0) {
        return None;
    }
    if !(range(I::new(b0.hi, b1.lo)).hi < 0.0) {
        return None;
    }
    if !(slope(b0).hi < 0.0) {
        return None;
    }
    if !(slope(b1).lo > 0.0) {
        return None;
    }
    let at = |z: f64| eval_point(span, ctx, frame.point(line[0], line[1], z));
    let z0 = bisect_span_root(&at, b0.lo, b0.hi, false);
    let z1 = bisect_span_root(&at, b1.lo, b1.hi, true);
    if !(z1 - z0 >= h) {
        return None;
    }
    let z_mid = I::new(z0, z1).mid();
    let cap_lo = I::new((z0 - 0.5 * h).max(lo_k), (z0 + 0.5 * h).min(z_mid - 1e-6 * h));
    let cap_hi = I::new((z1 - 0.5 * h).max(z_mid + 1e-6 * h), (z1 + 0.5 * h).min(hi_k));
    if !(cap_lo.lo < cap_lo.hi && slope(cap_lo).hi < 0.0) {
        return None;
    }
    if !(cap_hi.lo < cap_hi.hi && slope(cap_hi).lo > 0.0) {
        return None;
    }
    let iz = ((z_mid - lo_k) / h - 0.5).round() as i64;
    let z_cell = lo_k + (iz as f64 + 0.5) * h;
    if !(b0.hi < z_cell && z_cell < b1.lo) {
        return None;
    }
    Some(CertifiedSpan { z0, z1, outer_lo: b0.lo, outer_hi: b1.hi })
}

fn find_span_end(range: &impl Fn(I) -> I, x: I, up: bool, tol: f64) -> Option<I> {
    if range(x).lo > 0.0 {
        return None;
    }
    let m = x.mid();
    if x.hi - x.lo <= tol || !(x.lo < m && m < x.hi) {
        return Some(x);
    }
    let (l, h) = (I::new(x.lo, m), I::new(m, x.hi));
    let (first, then) = if up { (l, h) } else { (h, l) };
    find_span_end(range, first, up, tol).or_else(|| find_span_end(range, then, up, tol))
}

fn bisect_span_root(at: &impl Fn(f64) -> f64, mut lo: f64, mut hi: f64, rising: bool) -> f64 {
    for _ in 0..64 {
        let mid = I::new(lo, hi).mid();
        if !(lo < mid && mid < hi) {
            break;
        }
        let v = at(mid);
        if !v.is_finite() {
            break;
        }
        if (v < 0.0) == rising {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    I::new(lo, hi).mid()
}

/// The profile's surface in the plane at `slice`, over all of it the box is seen in along the
/// axis.
fn surface_profile(profile: &Arc<Tape>, ctx: &Ctx, frame: Frame, padded: (V3, V3), ext: f64, h: f64, slice: f64) -> Vec<(V3, V3, f64)> {
    const B: i64 = 4;
    let (pad, padhi) = frame.plane_of(padded);
    let ext_uv = (padhi[0] - pad[0]).max(padhi[1] - pad[1]).max(h);
    let n = ((ext_uv / h).ceil() as i64).max(1);
    let mut size = B;
    while size < n || pad[0] + h * (size as f64) < padhi[0] || pad[1] + h * (size as f64) < padhi[1] {
        match size.checked_mul(2) {
            Some(s) if s <= 1 << 62 => size = s,
            _ => break,
        }
    }
    let tol = surface_tolerance(ext);
    struct Plane<'a> {
        ctx: &'a Ctx,
        frame: Frame,
        pad: [f64; 2],
        padhi: [f64; 2],
        h: f64,
        tol: f64,
        slice: f64,
    }
    fn descend_2d(tape: &Arc<Tape>, p: &Plane, bi: [i64; 2], size: i64) -> Vec<(V3, V3, f64)> {
        let (ctx, frame, pad, padhi, h, tol, slice) = (p.ctx, &p.frame, p.pad, p.padhi, p.h, p.tol, p.slice);
        let blo = [(pad[0] + h * bi[0] as f64).max(pad[0]), (pad[1] + h * bi[1] as f64).max(pad[1])];
        let bhi = [(pad[0] + h * (bi[0] + size) as f64).min(padhi[0]), (pad[1] + h * (bi[1] + size) as f64).min(padhi[1])];
        if blo[0] > bhi[0] || blo[1] > bhi[1] {
            return Vec::new();
        }
        let mut ch = vec![BOTH; tape.len()];
        let b = frame.hull(I::new(blo[0] - h, bhi[0] + h), I::new(blo[1] - h, bhi[1] + h), I::point(slice));
        let r = eval_interval(tape, ctx, b, Some(&mut ch));
        if r.clear_of_surface() || r.all_inside() {
            return Vec::new();
        }
        let sub_tape = tape.narrowed(&ch);
        if size > B {
            let half = size / 2;
            let children = [[bi[0], bi[1]], [bi[0] + half, bi[1]], [bi[0], bi[1] + half], [bi[0] + half, bi[1] + half]];
            return children.par_iter().flat_map(|&c| descend_2d(&sub_tape, p, c, half)).collect();
        }
        let mut boxes = Vec::with_capacity((B * B) as usize);
        let mut coords = Vec::with_capacity((B * B) as usize);
        for iy in 0..B {
            for ix in 0..B {
                let a = [(pad[0] + h * (bi[0] + ix) as f64).max(pad[0]), (pad[1] + h * (bi[1] + iy) as f64).max(pad[1])];
                let c = [(pad[0] + h * (bi[0] + ix + 1) as f64).min(padhi[0]), (pad[1] + h * (bi[1] + iy + 1) as f64).min(padhi[1])];
                if a[0] <= c[0] && a[1] <= c[1] {
                    boxes.push((a, c));
                    coords.push((ix as usize, iy as usize));
                }
            }
        }
        if boxes.is_empty() {
            return Vec::new();
        }
        let mut q: Vec<V3> = boxes.iter().map(|(a, c)| frame.point(0.5 * (a[0] + c[0]), 0.5 * (a[1] + c[1]), slice)).collect();
        let g = newton(&sub_tape, ctx, &mut q, tol, |q| frame.pin(q, slice));
        let n1 = (B + 1) as usize;
        let corners: Vec<V3> = (0..n1 * n1).map(|i| frame.point(pad[0] + h * (bi[0] + (i % n1) as i64) as f64, pad[1] + h * (bi[1] + (i / n1) as i64) as f64, slice)).collect();
        let mut fc = Vec::new();
        eval_points(&sub_tape, ctx, &corners, &mut fc);
        let mut out = Vec::new();
        for (((q, gr), (a, c)), (cx, cy)) in q.iter().zip(&g).zip(&boxes).zip(&coords) {
            let f = frame.coords(*q);
            let outside = (0..4).all(|k| !inside(fc[(cy + (k >> 1)) * n1 + cx + (k & 1)]));
            let strictly_in = f[0] > a[0] + 1e-9 * h && f[0] < c[0] - 1e-9 * h && f[1] > a[1] + 1e-9 * h && f[1] < c[1] - 1e-9 * h;
            if outside && !strictly_in {
                continue;
            }
            if f[0] < blo[0] - h || f[0] > bhi[0] + h || f[1] < blo[1] - h || f[1] > bhi[1] + h {
                continue;
            }
            if let Some(n) = frame.crossing([0.5 * (a[0] + c[0]), 0.5 * (a[1] + c[1])], slice, h, *q, *gr, tol) {
                out.push((*q, n, 0.0));
            }
        }
        air_beside(&sub_tape, ctx, &mut out, tol);
        out
    }
    let plane = Plane { ctx, frame, pad, padhi, h, tol, slice };
    descend_2d(profile, &plane, [0, 0], size)
}

/// A point inside the profile whose caps both lie in the box, for the caps' one ray each. In a
/// tilted frame it is inside by `reach` all round: the ray runs along the frame's axis, within
/// half of that of the profile's own line through the point.
fn cap_point(profile: &Tape, ctx: &Ctx, frame: &Frame, padded: (V3, V3), h: f64, slice: f64, (z0, z1): (f64, f64), reach: f64, pts: &[(V3, V3, f64)]) -> Option<V3> {
    let (pad, padhi) = frame.plane_of(padded);
    let room = if frame.axis.is_some() { 0.0 } else { reach };
    let in_box = |p: V3| (0..3).all(|k| padded.0[k] <= p[k] && p[k] <= padded.1[k]);
    let mut tried = HashSet::new();
    let mut check_cell = |iu: i64, iv: i64| -> Option<V3> {
        if !tried.insert((iu, iv)) {
            return None;
        }
        let cu = pad[0] + (iu as f64 + 0.5) * h;
        let cv = pad[1] + (iv as f64 + 0.5) * h;
        if cu < pad[0] || cu > padhi[0] || cv < pad[1] || cv > padhi[1] {
            return None;
        }
        let p = frame.point(cu, cv, slice);
        let caps_in = in_box(frame.at(p, z0)) && in_box(frame.at(p, z1));
        let around = frame.hull(I::new(cu - room, cu + room), I::new(cv - room, cv + room), I::point(slice));
        (p.iter().all(|x| x.is_finite()) && caps_in && eval_interval(profile, ctx, around, None).hi < 0.0).then_some(p)
    };
    let cell_of = |p: V3| {
        let f = frame.coords(p);
        (((f[0] - pad[0]) / h).floor() as i64, ((f[1] - pad[1]) / h).floor() as i64)
    };
    for &(q, n, _) in pts {
        for step in [0.5 * h, 0.0, h] {
            let (iu, iv) = cell_of(sub(q, scale(n, step)));
            if let Some(p) = check_cell(iu, iv) {
                return Some(p);
            }
        }
    }
    let (iu, iv) = cell_of(scale(add(padded.0, padded.1), 0.5));
    check_cell(iu, iv)
}

const SPREAD: [usize; 4] = [1024, 64, 4, 1];

fn across(axis: usize) -> [usize; 2] {
    match axis {
        0 => [1, 2],
        1 => [0, 2],
        _ => [0, 1],
    }
}

pub(super) fn ray_length(dir: V3) -> I {
    un(UnOp::Sqrt, dir.into_iter().fold(I::point(0.0), |s, x| add_o(s, un(UnOp::Square, I::point(x)))))
}

pub(super) fn crossing_distance(entry: I, exit: I, length: I) -> I {
    mul_o(sub_o(exit, entry), length)
}

pub(super) fn thinnest(local: &Local, pts: &[(V3, V3, f64)], h: f64, diag: f64) -> Result<Option<(V3, f64)>, Stopped> {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    let ctx = local.ctx();
    // Positive floats order as their bits.
    let best = AtomicU64::new(f64::INFINITY.to_bits());
    let stopped = AtomicBool::new(false);
    let eps = 0.05 * h;
    let entry_reach = 1e-3 * h;
    let ray = |i: usize| -> (Option<f64>, f64) {
        if stopped.load(Relaxed) || crate::stop::reached() {
            stopped.store(true, Relaxed);
            return (None, 0.0);
        }
        let (p, n, _) = pts[i];
        let dir = scale(n, -1.0);
        let length = ray_length(dir);
        let best_so_far = f64::from_bits(best.load(Relaxed));
        let stop = if best_so_far.is_finite() { add_o(I::point(entry_reach), div_o(I::point(best_so_far), I::point(length.lo))).hi.min(diag) } else { diag };
        let Some(t) = ray_candidate_within(local, p, dir, (entry_reach, diag), Side::Outside, eps, stop) else {
            return (None, stop);
        };
        let reach = (t + eps).min(diag);
        if t > stop {
            return (None, reach);
        }
        // A wall's far side faces back at the ray (within 60 degrees); an exit through a neighbouring
        // face measures a corner, not a wall.
        let q = sub(p, scale(n, t));
        let g = eval_grad(&local.tape_over(&q.map(I::point)), ctx, q);
        let gl = (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt();
        if (gl > 0.0 && (g[1] * n[0] + g[2] * n[1] + g[3] * n[2]) / gl > -0.5) || t < 0.25 * h {
            return (None, reach);
        }
        let Some(entry) = crossing_bracket(local, p, dir, 0.0, I::new(-entry_reach, entry_reach), Side::Inside) else {
            return (None, reach);
        };
        let Some(exit) = crossing_bracket(local, p, dir, t, I::new((t - eps).max(entry_reach), reach), Side::Outside) else {
            return (None, reach);
        };
        let upper = crossing_distance(entry, exit, length).hi;
        if !upper.is_finite() {
            return (None, reach);
        }
        best.fetch_min(upper.to_bits(), Relaxed);
        (Some(upper), reach)
    };
    let (order, groups) = alike(pts);
    let group = |g: usize| &order[groups[g].clone()];
    let mut first = vec![(None, 0.0); groups.len()];
    for (k, &every) in SPREAD.iter().enumerate() {
        let these: Vec<usize> = (0..groups.len()).step_by(every).filter(|&i| SPREAD[..k].iter().all(|&s| i % s != 0)).collect();
        let got: Vec<(Option<f64>, f64)> = these.par_iter().map(|&g| ray(group(g)[0])).collect();
        these.into_iter().zip(got).for_each(|(g, r)| first[g] = r);
    }
    let mut each: Vec<Option<f64>> = vec![None; pts.len()];
    (0..groups.len()).for_each(|g| each[group(g)[0]] = first[g].0);
    let many: Vec<usize> = (0..groups.len()).filter(|&g| groups[g].len() > 1).collect();
    let got: Vec<Vec<(usize, Option<f64>)>> = many.par_iter().map(|&g| share(local, pts, group(g), first[g], &ray, entry_reach, 4.0 * h)).collect();
    got.into_iter().flatten().for_each(|(i, t)| each[i] = t);
    if stopped.into_inner() {
        return Err(Stopped);
    }
    Ok(pts.iter().zip(each).filter_map(|(s, t)| Some((s.0, t?))).min_by(|a, b| a.1.total_cmp(&b.1)))
}

fn alike(pts: &[(V3, V3, f64)]) -> (Vec<usize>, Vec<std::ops::Range<usize>>) {
    // `+ 0.0` keys -0 and 0 alike.
    let key = |i: usize| {
        let (p, n, _) = pts[i];
        (n.map(|x| (x + 0.0).to_bits()), std::array::from_fn::<_, 3, _>(|k| (n[k] != 0.0).then(|| p[k].to_bits())))
    };
    let mut order: Vec<usize> = (0..pts.len()).collect();
    order.par_sort_unstable_by(|&i, &j| key(i).cmp(&key(j)).then(i.cmp(&j)));
    let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
    for (k, &i) in order.iter().enumerate() {
        match groups.last_mut() {
            Some(g) if key(order[g.start]) == key(i) => g.end = k + 1,
            _ => groups.push(k..k + 1),
        }
    }
    groups.sort_unstable_by_key(|g| order[g.start]);
    (order, groups)
}

/// The first ray's answer is shared where the field's sign over the box the rays span reads none of
/// the axes they lie apart along: each then meets the surface where the first does.
fn share(
    local: &Local,
    pts: &[(V3, V3, f64)],
    members: &[usize],
    first: (Option<f64>, f64),
    ray: &(dyn Fn(usize) -> (Option<f64>, f64) + Sync),
    entry_reach: f64,
    block: f64,
) -> Vec<(usize, Option<f64>)> {
    let n = pts[members[0]].1;
    let dir = scale(n, -1.0);
    let apart: Vec<usize> = (0..3).filter(|&k| n[k] == 0.0).collect();
    let same = |these: &[usize], reach: f64| {
        if these.len() == 1 {
            return true;
        }
        let mut b = [I::new(f64::INFINITY, f64::NEG_INFINITY); 3];
        for &i in these {
            let r = segment_box(pts[i].0, dir, -entry_reach, reach);
            for k in 0..3 {
                b[k] = I::new(b[k].lo.min(r[k].lo), b[k].hi.max(r[k].hi));
            }
        }
        local.count_ray_evals(1);
        b.iter().all(|x| x.lo.is_finite() && x.hi.is_finite()) && {
            let read = crate::query::signed(&local.tape_over(&b), local.ctx(), b).space_read();
            !apart.iter().any(|&k| read[k])
        }
    };
    if same(members, first.1) {
        return members.iter().map(|&i| (i, first.0)).collect();
    }
    let mut blocks: std::collections::BTreeMap<Vec<i64>, Vec<usize>> = Default::default();
    for &i in members {
        blocks.entry(apart.iter().map(|&k| (pts[i].0[k] / block).floor() as i64).collect()).or_default().push(i);
    }
    let blocks: Vec<Vec<usize>> = blocks.into_values().collect();
    blocks
        .par_iter()
        .flat_map_iter(|these| {
            let r = if these[0] == members[0] { first } else { ray(these[0]) };
            let shared = same(these, r.1);
            let rest = these[1..].iter().map(move |&i| (i, if shared { r.0 } else { ray(i).0 }));
            std::iter::once((these[0], r.0)).chain(rest).collect::<Vec<_>>()
        })
        .collect()
}
