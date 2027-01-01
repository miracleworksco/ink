//! One (segment, mover, obstacle) proof setup, cell assessment, and split-axis selection.
//!
//! The cells are boxes in a rigid search frame: the obstacle's own frame when it is turned off
//! the world axes, the world otherwise. A box handed to a field is the cell mapped into that
//! field's frame, and a box turned by an angle no axis matches grows by up to about 1.7x on
//! every map. A keyed shaft turned 3.6 degrees has its 0.015 mm keyway clearance swamped by
//! that growth until the cells reach the tolerance; seen from the shaft, the keyway runs along
//! an axis and so does the key sliding in it, and the obstacle's map is the identity. A rigid
//! frame is an isometry, so what is proven in it holds in the world, and witnesses are mapped
//! back to the world before they leave the pair.

use super::body::{Body, Need, Tolerance, Work};
use super::geom::{aabb_expand_out, expand_local, padded, unit_stable};
use super::hull::{ExemptZone, HelixHull, StationaryZone};
use super::path::{Segment, in_frame};
use super::{BALL_COVER_EVALS, PAD_MM};
use crate::rigid::{IntervalRigid, RigidTransform};
use crate::scene::{AssemblyScene, SweptZone};
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::eval_interval_in;
use ink_core::graph::BinOp;
use ink_core::interval::{self, I};
use ink_core::tape::Tape;
use ink_core::v3::scale;

/// A proven block: a point (or the midpoint of a pair) at segment travel `s`; in the search
/// frame inside the pair, in the world once out of it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Hit {
    pub(super) s: f64,
    pub(super) point: V3,
    /// Negative: depth inside both bodies. Positive: a gap below the required clearance.
    pub(super) gap: f64,
}

#[derive(Clone)]
pub(super) struct Outcome {
    /// Segment travel proven clear of violations from 0; the segment's length when all of it is.
    pub(super) certified: f64,
    /// Segment travel proven strictly disjoint (`ob_lo > 0 || mv_lo > 0`, never relying on the
    /// contact tolerance) from 0; always `<= certified`. Used to certify first-contact ordering
    /// across competing obstacles.
    pub(super) strict_clear: f64,
    pub(super) hit: Option<Hit>,
    /// Some travel could be neither proven clear nor tied to a proven block.
    pub(super) unresolved: bool,
    pub(super) exhausted: bool,
    pub(super) n_evals: usize,
}

impl Outcome {
    /// A pair no run has started on: nothing is proven, and there is budget to spend.
    pub(super) fn unstarted() -> Self {
        Self { certified: 0.0, strict_clear: 0.0, hit: None, unresolved: true, exhausted: true, n_evals: 0 }
    }

    /// Not proven clear of the obstacle.
    pub(super) fn open(&self) -> bool {
        self.hit.is_some() || self.exhausted || self.unresolved
    }
}

pub(super) enum Verdict {
    /// Proven strictly clear (`ob_lo > 0 || mv_lo > 0`, or AABB-disjoint, or clearance satisfied).
    Clear,
    /// Proven clear of deep overlap only via `Need::Contact` spatial tolerance (`<= tol.certify`);
    /// zero-depth contact is NOT ruled out in this cell.
    ClearByTolerance,
    /// Not proven clear: the cell cut down to where the mover can be, how far each body's
    /// lower bound (obstacle, mover) and the exempt zone's upper bound fall short of the value
    /// that would prove the cell clear, and whether the whole cell is blocked.
    Open { x: Aabb, short: [f64; 3], engulfed: bool },
}

/// How far a lower bound is from the floor that proves a cell clear, kept finite.
fn short_of(floor: f64, lo: f64) -> f64 {
    let d = floor - lo;
    if d.is_nan() { 1e300 } else { d.clamp(0.0, 1e300) }
}

/// Points proven to block at one travel: one point inside both bodies, or a point in each
/// closer together than the required clearance.
pub(super) struct Witness {
    pub(super) on_mover: V3,
    pub(super) on_obstacle: V3,
    /// Negative: depth inside both bodies. Positive: the distance between the two points.
    pub(super) gap: f64,
}

/// Entries of a rotation this close to 0 or ±1 make it a quarter-turn map, which turns a
/// box into a box: no growth to take out by changing frame.
const AXIS_ALIGNED_EPS: f64 = 1e-12;

/// Largest departure from orthonormal a pose may have to be a search frame: the frame change
/// takes `R^T` as `R^-1`, which `PAD_MM` covers only to rounding.
pub(super) const FRAME_MAX_SKEW: f64 = 1e-12;

/// The rigid frame (search to world) a pair is proven in: the obstacle's own when it is turned
/// off the world axes, which makes the obstacle's map the identity and lines the mover up with
/// it wherever the two are aligned to each other; the world otherwise, which keeps proofs that
/// need no frame change exactly as they were. Only a proper rotation is a frame: a mirror would
/// turn every rotation and helix of the path the other way.
pub(crate) fn search_frame(obstacle_pose: &RigidTransform) -> RigidTransform {
    let aligned = obstacle_pose.r.iter().flatten().all(|v| v.abs() <= AXIS_ALIGNED_EPS || (v.abs() - 1.0).abs() <= AXIS_ALIGNED_EPS);
    let rigid = obstacle_pose.det() > 0.5 && obstacle_pose.orthogonality_error() <= FRAME_MAX_SKEW && obstacle_pose.t.iter().all(|t| t.is_finite());
    if aligned || !rigid { RigidTransform::IDENTITY } else { *obstacle_pose }
}

/// One (segment, mover, obstacle) proof, set up in its search frame.
pub(super) struct Pair<'a> {
    /// The segment as seen from the search frame.
    pub(super) seg: Segment,
    pub(super) mover: Body<'a>,
    /// Outward-rounded enclosure of the mover's pose at the start of the segment, in the search frame.
    base: IntervalRigid,
    pub(super) obstacle: Body<'a>,
    /// The obstacle's pose in the search frame (the identity when the frame is its own), and
    /// its midpoint for the witness search.
    obstacle_pose: IntervalRigid,
    pub(super) obstacle_mid: RigidTransform,
    /// Search frame to world.
    pub(super) search: RigidTransform,
    pub(super) need: Need,
    pub(super) tol: Tolerance,
    speed: f64,
    /// Where the obstacle's bounds meet the box the mover sweeps (grown by the reach), in the search frame.
    pub(super) root: Aabb,
    /// Where overlap is allowed (a seated or threaded catalog fastener's own zone).
    pub(super) exempt_zone: Option<StationaryZone>,
    /// Mover index and the pair's local declarations.
    pub(super) declared: Option<(usize, &'a [SweptZone])>,
    /// The mover's rotational hull, for a helical segment about the mover's own axis.
    pub(super) hull: Option<HelixHull>,
    /// How far a witness moves in the world per unit of travel when the pair is proven with its
    /// roles swapped (see [`Pair::swapped`]); nothing otherwise.
    pub(super) carry: V3,
    /// The mover is a tool, which mostly leaves along its own shaft: worth asking whether the
    /// obstacle stays out of the column it sweeps ([`Pair::column`]).
    pub(super) tool: bool,
}

impl<'a> Pair<'a> {
    /// Set up the proof of `mover` (at `base`, in the world, at the start of `seg`) against
    /// `obstacle` at `obstacle_pose`. `None` when the obstacle's bounds stay beyond the need's
    /// reach of the box the mover sweeps. `speed` balances travel against space when splitting;
    /// a fastener mover turning on its own axis (`fastener_mover`, with a zone) is proven
    /// against its solid of revolution instead.
    pub(super) fn new(
        seg: &Segment,
        mover: Body<'a>,
        base: &IntervalRigid,
        obstacle: Body<'a>,
        obstacle_pose: &RigidTransform,
        need: Need,
        tol: Tolerance,
        speed: f64,
        exempt_zone: Option<ExemptZone>,
        fastener_mover: bool,
    ) -> Option<Self> {
        let search = search_frame(obstacle_pose);
        let seg = seg.in_frame(&search);
        let base = in_frame(&search, base);
        let obstacle_pose = in_frame(&search, &IntervalRigid::from_rigid(obstacle_pose));
        let bounds = obstacle_pose.apply_aabb(&obstacle.shape.local_aabb);
        let swept = seg.frame(&base, I::new(0.0, seg.length)).apply_aabb(&mover.shape.local_aabb);
        let root = bounds.intersect(&aabb_expand_out(&swept, need.reach() + PAD_MM))?;
        let exempt_zone = exempt_zone.map(|ez| {
            let base = if search == RigidTransform::IDENTITY { IntervalRigid::from_rigid(&ez.pose) } else { IntervalRigid::relative(&ez.pose, &search) };
            let anchor = match ez.local {
                Some(local) => base.compose(&IntervalRigid::from_rigid(&local)),
                None => base,
            };
            StationaryZone { anchor, zone: ez.zone }
        });
        let hull = (fastener_mover && exempt_zone.is_some()).then(|| seg.helix()).flatten().and_then(|(origin, axis)| HelixHull::new(&base, origin, axis, &mover.shape.tape));
        // The hull takes the turn out of the proof; travel then moves points at the axial rate
        // only, which is what balancing travel against space should see.
        let speed = if hull.is_some() { 1.0 } else { speed };
        let obstacle_mid = obstacle_pose.mid_rigid();
        Some(Self { seg, mover, base, obstacle, obstacle_pose, obstacle_mid, search, need, tol, speed, root, exempt_zone, declared: None, hull, carry: [0.0; 3], tool: false })
    }

    /// This pair proves the motion of another with the roles swapped: the obstacle there moves
    /// along `dir` while this pair's mover stays put, and this pair moves the other way past it.
    /// Relative motion is all a pair proves, so the answer is the same; a witness found at
    /// travel `s` is carried `s * dir` back into the world where the other moves.
    pub(super) fn swapped(mut self, dir: V3) -> Self {
        self.carry = dir;
        self
    }

    /// This pair's mover is a tool (see [`Pair::tool`]).
    pub(super) fn of_tool(mut self) -> Self {
        self.tool = true;
        self
    }

    pub(super) fn frame(&self, s: I) -> IntervalRigid {
        self.seg.frame(&self.base, s)
    }

    /// The search-frame box `x` in the mover's frame over the sweep, enclosed with outward-rounded
    /// interval arithmetic.
    pub(super) fn mover_local(&self, frame: &IntervalRigid, x: &Aabb) -> [I; 3] {
        padded(frame.inv_apply_box(&x.to_intervals()))
    }

    /// The search-frame box `x` in the obstacle's frame.
    pub(super) fn obstacle_local(&self, x: &Aabb) -> [I; 3] {
        padded(self.obstacle_pose.inv_apply_box(&x.to_intervals()))
    }

    pub(super) fn with_contacts(mut self, scene: &'a AssemblyScene, m: usize, o: usize) -> Self {
        let Some(contact) = scene.swept_contact_pair(m, o) else { return self };
        // The zone bounds and any time-dependent solves belong to the loaded scene.
        if self.need != Need::Contact || (self.mover.ctx.t != scene.ctx.t && contact.zone_deforms) {
            return self;
        }
        let zones = contact.swept_zones(scene);
        if !zones.is_empty() {
            self.declared = Some((m, zones));
        }
        self
    }

    /// [`Self::with_contacts`] for a pair a retention lift leaves: its declared zones bounded by
    /// the other part's body ([`ContactPairTapes::released_swept_zones`]).
    ///
    /// [`ContactPairTapes::released_swept_zones`]: crate::scene::ContactPairTapes::released_swept_zones
    pub(super) fn with_released_contacts(mut self, scene: &'a AssemblyScene, m: usize, o: usize) -> Self {
        let Some(contact) = scene.swept_contact_pair(m, o) else { return self };
        if self.need != Need::Contact || (self.mover.ctx.t != scene.ctx.t && contact.zone_deforms) {
            return self;
        }
        let zones = contact.released_swept_zones(scene, (m.min(o), m.max(o)));
        if !zones.is_empty() {
            self.declared = Some((m, zones));
        }
        self
    }

    /// Union of allowed regions over the entire space-time cell. A relation's optional
    /// second field intersects its first, each in the frame of its own part.
    fn zone_range(&self, frame: &IntervalRigid, x: &Aabb, work: &mut Work) -> Option<I> {
        let mut range = self.exempt_zone.as_ref().map(|z| z.eval_box(x));
        if let Some((m, zones)) = self.declared {
            let mut eval = |tape: &Tape, moving: bool| {
                let local = if moving { self.mover_local(frame, x) } else { self.obstacle_local(x) };
                work.n_evals += 1;
                eval_interval_in(tape, self.mover.ctx, local, None, &mut work.slots)
            };
            for z in zones {
                let mut term = eval(&z.a, z.anchor == m);
                if let Some(b) = &z.b {
                    term = interval::bin(BinOp::Max, term, eval(b, z.anchor != m)).0;
                }
                range = Some(range.map_or(term, |r| interval::bin(BinOp::Min, r, term).0));
            }
        }
        range
    }

    /// The witness cube must lie outside every allowed region at this exact travel.
    pub(super) fn outside_exempt_zone(&self, p: V3, s: f64, work: &mut Work) -> bool {
        if self.declared.is_none() && self.exempt_zone.is_none() {
            return true;
        }
        let cube = aabb_expand_out(&Aabb::new(p, p), self.tol.witness + PAD_MM);
        self.zone_range(&self.frame(I::point(s)), &cube, work).is_none_or(|z| z.lo > 0.0)
    }

    /// Scale-invariant spatial erosion check: if translating `local` by any vector `v` of
    /// outward-rounded Euclidean length `<= tol.certify` lands strictly outside `body`
    /// (`sign_range.0 > 0`), then every point in `local` is within `tol.certify` of the
    /// exterior and therefore has geometric penetration depth `<= tol.certify`.
    fn clear_by_shift(&self, body: Body, local: &[I; 3], hi: f64, work: &mut Work) -> bool {
        let c = self.tol.certify;
        let ext = [local[0].hi - local[0].lo, local[1].hi - local[1].lo, local[2].hi - local[2].lo];
        let min_ext = ext[0].min(ext[1]).min(ext[2]);
        // If the entire box is strictly inside the solid and thicker than 2*c in every axis,
        // its midpoint stays inside the box under every shift of length <= c.
        if hi < 0.0 && min_ext > 2.0 * c {
            return false;
        }
        let step = c * (1.0 - 1e-12);
        let try_shift = |v: V3, work: &mut Work| -> bool {
            let n2_up =
                interval::add_up(interval::add_up(interval::mul_up(v[0].abs(), v[0].abs()), interval::mul_up(v[1].abs(), v[1].abs())), interval::mul_up(v[2].abs(), v[2].abs()));
            if !(interval::sqrt_up(n2_up) <= c) {
                return false;
            }
            let shifted = std::array::from_fn(|k| interval::add_o(local[k], I::point(v[k])));
            body.sign_range(&shifted, work).0 > 0.0
        };
        let mid = [local[0].mid(), local[1].mid(), local[2].mid()];
        work.n_evals += 1;
        let g = body.shape.eval_local_grad(mid, body.ctx);
        if let Some(u) = unit_stable([g[1], g[2], g[3]]) {
            if try_shift(scale(u, step), work) {
                return true;
            }
            // Near a thin edge or concave corner the midpoint gradient may not point along the
            // thinnest direction; try ±step on the thinnest axis when the box is thin enough.
            if min_ext <= c {
                let axis = (0..3).min_by(|&a, &b| ext[a].total_cmp(&ext[b])).unwrap_or(0);
                for sign in [1.0, -1.0] {
                    let mut v = [0.0; 3];
                    v[axis] = sign * step;
                    if try_shift(v, work) {
                        return true;
                    }
                }
            }
        } else {
            // Gradient is zero or non-finite at a surface seam/symmetry axis: try axis shifts.
            for k in 0..3 {
                for sign in [1.0, -1.0] {
                    let mut v = [0.0; 3];
                    v[k] = sign * step;
                    if try_shift(v, work) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Try to prove the cell clear. `thorough` also tries the proof that costs many
    /// evaluations; ranking a split does without it.
    pub(super) fn assess(&self, s: I, x: &Aabb, thorough: bool, work: &mut Work) -> Verdict {
        let frame = self.frame(s);
        let swept = frame.apply_aabb(&self.mover.shape.local_aabb);
        let Some(x) = x.intersect(&aabb_expand_out(&swept, self.need.reach() + PAD_MM)) else {
            return Verdict::Clear;
        };
        // Wholly inside the zone where this pair may overlap.
        let zone_hi = self.zone_range(&frame, &x, work).map_or(f64::NAN, |z| z.hi);
        if zone_hi < 0.0 {
            return Verdict::Clear;
        }
        // How far the zone is from covering the cell; nothing when there is no zone.
        let zone_short = if zone_hi.is_nan() { 0.0 } else { short_of(0.0, -zone_hi) };
        let obs_local = self.obstacle_local(&x);
        let (ob_lo, ob_hi) = self.obstacle.sign_range(&obs_local, work);
        if ob_lo > 0.0 {
            return Verdict::Clear;
        }
        match self.need {
            Need::Contact => {
                // Ranking a split of a hull pair judges the mover by its hull alone: a slice of
                // the cell at one travel or height is often clear of the turning mover itself,
                // which would rank a split that settles nothing as one that settles everything.
                let rank_by_hull = !thorough && self.hull.is_some();
                let (mv_local, mut mv_lo, mv_hi) = if rank_by_hull {
                    ([I::point(0.0); 3], 0.0, f64::INFINITY)
                } else {
                    let mv_local = self.mover_local(&frame, &x);
                    let (mv_lo, mv_hi) = self.mover.sign_range(&mv_local, work);
                    if mv_lo > 0.0 {
                        return Verdict::Clear;
                    }
                    (mv_local, mv_lo, mv_hi)
                };
                if let Some((clear, lo)) = self.hull_bound(s, &x, work) {
                    if clear {
                        return Verdict::Clear;
                    }
                    // Rank splits by the hull's bound alone: it does not tighten as the turn
                    // narrows, so it never draws splits along the travel the hull ignores.
                    mv_lo = lo;
                }
                if self.clear_by_shift(self.obstacle, &obs_local, ob_hi, work) || (!rank_by_hull && self.clear_by_shift(self.mover, &mv_local, mv_hi, work)) {
                    return Verdict::ClearByTolerance;
                }
                let engulfed = ob_hi < 0.0 && mv_hi < 0.0;
                Verdict::Open { x, short: [short_of(f64::MIN_POSITIVE, ob_lo), short_of(f64::MIN_POSITIVE, mv_lo), zone_short], engulfed }
            }
            Need::Clearance(c) => {
                // A mover point within `gap` of the cell lies in the cell grown by `gap` each
                // way, so no mover there proves the cell. The grown box overshoots the true
                // neighbourhood at its corners; once the cell is no wider than the gap in two
                // directions, where that overshoot is what decides, the corners are carved off.
                let gap = c - self.tol.certify;
                let grown = aabb_expand_out(&x, gap + PAD_MM);
                let (mv_lo, mv_hi) = self.mover.sign_range(&self.mover_local(&frame, &grown), work);
                if mv_lo > 0.0 {
                    return Verdict::Clear;
                }
                let mut ext = x.extents();
                ext.sort_by(f64::total_cmp);
                if thorough && ext[1] <= gap {
                    let mut budget = BALL_COVER_EVALS;
                    if self.mover_beyond(&frame, &x, gap, grown, &mut budget, work) {
                        return Verdict::Clear;
                    }
                }
                let short = [short_of(f64::MIN_POSITIVE, ob_lo), short_of(f64::MIN_POSITIVE, mv_lo), zone_short];
                Verdict::Open { x, short, engulfed: ob_hi < 0.0 && mv_hi < 0.0 }
            }
        }
    }

    /// No mover within `gap` of the cell `x`, as far as `region` goes: each part of the
    /// region is either at least `gap` from the cell or proven free of the mover. Splitting
    /// stops where it would cost more than `budget`; that is "not proven", never "clear".
    fn mover_beyond(&self, frame: &IntervalRigid, x: &Aabb, gap: f64, region: Aabb, budget: &mut usize, work: &mut Work) -> bool {
        if region.gap_down(x) > gap {
            return true;
        }
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        if self.mover.sign_range(&self.mover_local(frame, &region), work).0 > 0.0 {
            return true;
        }
        // Only distance from the cell finishes a part the mover reaches into, and a part gains
        // distance only where it lies off the cell. So: split along the axis with the most
        // region off the cell, at the cell's face while the region still straddles one (the
        // part alongside the cell is never split along it, however long the cell), then in
        // half.
        let beyond = |k: usize| {
            let above = region.hi[k] - region.lo[k].max(x.hi[k]);
            let below = region.hi[k].min(x.lo[k]) - region.lo[k];
            above.max(below)
        };
        let axis = (0..3).max_by(|&a, &b| beyond(a).total_cmp(&beyond(b))).unwrap_or(0);
        if !(beyond(axis) > self.tol.atom) {
            return false;
        }
        let inside = |v: f64| region.lo[axis] < v && v < region.hi[axis];
        let cut = if inside(x.hi[axis]) {
            x.hi[axis]
        } else if inside(x.lo[axis]) {
            x.lo[axis]
        } else {
            region.lo[axis] + 0.5 * (region.hi[axis] - region.lo[axis])
        };
        if !(region.lo[axis] < cut && cut < region.hi[axis]) {
            return false;
        }
        let (mut near, mut far) = (region, region);
        (near.hi[axis], far.lo[axis]) = (cut, cut);
        self.mover_beyond(frame, x, gap, near, budget, work) && self.mover_beyond(frame, x, gap, far, budget, work)
    }

    /// Is `p` proven inside the mover at travel `s`, by the spatial margin a block needs?
    /// For `Need::Contact`, proves the entire local cube `[p_loc - w, p_loc + w]` (which
    /// encloses the Euclidean ball `B(p, w)`) is strictly negative — 100% scale-invariant.
    pub(super) fn in_mover(&self, p: V3, s: f64, work: &mut Work) -> Option<f64> {
        let mut local = self.mover_local(&self.frame(I::point(s)), &Aabb::new(p, p));
        let margin = self.margin();
        if margin > 0.0 {
            local = expand_local(local, margin);
        }
        let (_, hi) = self.mover.sign_range(&local, work);
        (hi < 0.0).then_some(-margin)
    }

    pub(super) fn in_obstacle(&self, p: V3, work: &mut Work) -> Option<f64> {
        let mut local = self.obstacle_local(&Aabb::new(p, p));
        let margin = self.margin();
        if margin > 0.0 {
            local = expand_local(local, margin);
        }
        let (_, hi) = self.obstacle.sign_range(&local, work);
        (hi < 0.0).then_some(-margin)
    }

    fn margin(&self) -> f64 {
        match self.need {
            Need::Contact => self.tol.witness,
            Need::Clearance(_) => 0.0,
        }
    }

    /// The dimension to split; `None` when every dimension is an atom.
    ///
    /// When the cell's centre is proven clear, a dimension is free if the line through the
    /// centre along it is proven clear too: the proof there does not need that dimension
    /// refined, so the widest of the others is split. A thin ring leaving a bore is the case
    /// this is for: the proof is the radial gap, and splitting along the travel or the axis
    /// only peels slivers off the ring's faces.
    ///
    /// Otherwise each dimension is collapsed to its midpoint. One body's bound reaching its
    /// floor proves a cell, so the collapse that brings the nearer body closest wins; when
    /// none moves it (the bound is pinned by solid elsewhere in the cell), the one that moves
    /// both bounds most, however little: a dimension the bounds ignore is split only when
    /// they ignore them all, and then the widest.
    pub(super) fn split_axis(&self, s: I, x: &Aabb, short: [f64; 3], work: &mut Work) -> Option<usize> {
        let ext = x.extents();
        let width = [ext[0], ext[1], ext[2], (s.hi - s.lo) * self.speed];
        let splittable = |d: usize| {
            if !(width[d] > self.tol.atom) {
                return false;
            }
            let (lo, hi) = if d == 3 { (s.lo, s.hi) } else { (x.lo[d], x.hi[d]) };
            let mid = lo + 0.5 * (hi - lo);
            lo < mid && mid < hi
        };
        let widest = |keep: &dyn Fn(usize) -> bool| (0..4).filter(|&d| splittable(d) && keep(d)).max_by(|&a, &b| width[a].total_cmp(&width[b]).then(b.cmp(&a)));
        let center = x.center();
        let point = Aabb::new(center, center);
        let mut clear = |s: I, x: &Aabb| matches!(self.assess(s, x, false, work), Verdict::Clear | Verdict::ClearByTolerance);

        if clear(I::point(s.mid()), &point) {
            let mut free = [false; 4];
            for d in 0..3 {
                let mut line = point;
                (line.lo[d], line.hi[d]) = (x.lo[d], x.hi[d]);
                free[d] = clear(I::point(s.mid()), &line);
            }
            free[3] = clear(s, &point);
            if let Some(d) = widest(&|d| !free[d]) {
                return Some(d);
            }
        }

        let mut best: [Option<(usize, f64)>; 2] = [None; 2];
        for d in (0..4).filter(|&d| splittable(d)) {
            let (mut sd, mut xd) = (s, *x);
            if d == 3 {
                sd = I::point(s.mid());
            } else {
                (xd.lo[d], xd.hi[d]) = (center[d], center[d]);
            }
            let left = match self.assess(sd, &xd, false, work) {
                Verdict::Clear | Verdict::ClearByTolerance => [0.0; 3],
                Verdict::Open { short, .. } => short,
            };
            // Measure fractional shortfall reduction so field scaling never biases axis choice.
            let frac = |k: usize| {
                if short[k] > 0.0 { ((short[k] - left[k]) / short[k]).clamp(0.0, 1.0) } else { 0.0 }
            };
            let (g0, g1, g2) = (frac(0), frac(1), frac(2));
            let gains = [g0.max(g1).max(g2), g0 + g1 + g2];
            for (best, gain) in best.iter_mut().zip(gains) {
                if best.is_none_or(|(b, g)| gain > g || (gain == g && width[d] > width[b])) {
                    *best = Some((d, gain));
                }
            }
        }
        match best {
            [Some((d, gain)), _] if gain >= 0.05 => Some(d),
            [_, Some((d, gain))] if gain > 1e-6 => Some(d),
            _ => widest(&|_| true),
        }
    }
}
