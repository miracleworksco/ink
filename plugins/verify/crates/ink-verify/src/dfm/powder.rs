//! Powder drains. Temporarily close each undersized round passage at one
//! cross section. A new sealed room depends on those holes to empty. Closing
//! an ordinary through bore once leaves both halves open to the outside.

use super::{
    DfmDiagnostic, DfmSeverity, PartCtx,
    bore::{Passage, Rim},
    diag,
    geom::{CROSSING_MM, PartField, Sample, axpy, basis, dot, norm, normalize, scale, sub},
};
use ink_core::{
    V3,
    graph::{UnOp, Var},
    tape::Tape,
};
use std::sync::Arc;

pub(super) const OPEN: &str = "powder_escape_unresolved";
// Protolabs, Design Rules for 3D Printing, p. 1, SLS and MJF, read 2026-12-25.
// https://www.protolabs.com/media/viknghfd/pl_3dp_design_rules_en.pdf
const DIAMETER: f64 = 5.0;

pub(super) fn check(ctx: &PartCtx, field: &PartField, samples: &[Sample], rims: &[Arc<Rim>], pfx: &str) -> Option<DfmDiagnostic> {
    let part = &ctx.scene.parts[ctx.idx];
    let shape = &ctx.scene.shapes[part.shape_id];
    let center = part.pose.apply_point(shape.local_aabb.center());
    let rule = format!("Protolabs {pfx} powder escape holes at least {DIAMETER} mm across");
    let fix = "Open the hollow to the outside with a round hole at least 5 mm across, or make the part solid.";
    let open = |at: V3, why: &str| {
        diag(DfmSeverity::Warning, OPEN, &part.name, &rule, 1., 0., "count", at, why, "Inspect the openings with the print shop. Confirm that the powder can be emptied.")
    };
    let Some(v) = super::print3d::enclosed_air(ctx, &shape.tape) else {
        return Some(open(center, "The part has no proven bounds for a cavity check."));
    };
    if v.at_least > 0 {
        return Some(diag(
            DfmSeverity::Error,
            format!("{pfx}_trapped_powder"),
            &part.name,
            &rule,
            v.at_least as f64,
            0.,
            "count",
            v.at.filter(|_| v.count().is_some()).map_or(center, |p| part.pose.apply_point(p)),
            "Sealed cavities trap unsintered powder.",
            fix,
        ));
    }
    if v.count() != Some(0) {
        return Some(open(center, "Could not rule out a sealed hollow."));
    }
    let passages = |rims: &[Arc<Rim>]| -> (Vec<_>, Vec<_>) { rims.iter().filter_map(|r| r.passage(field)).partition(|hole| 2. * hole.radius + 2. * CROSSING_MM < DIAMETER) };
    let (mut holes, mut wide) = passages(rims);
    let mut unknown = room(ctx, field, samples, &wide);
    // A thin skin can yield samples on only one of two equal vents.
    // Continue the same sequence once without repeating the cavity check.
    if unknown.is_some() && !wide.is_empty() {
        let opts = crate::types::WallOptions { n_samples: ctx.opts.n_samples.saturating_mul(2), seed: ctx.opts.seed, at_time_s: ctx.scene.ctx.t, ..Default::default() };
        if let Ok(walls) = crate::wall::WallMeasurements::new(ctx.scene, opts)
            && let Ok(placed) = walls.part(ctx.idx, None)
        {
            let more = placed.surface_samples();
            (holes, wide) = passages(&super::bore::trace_bores(field, &more).0);
            unknown = room(ctx, field, &more, &wide);
        }
    }
    if let Some(hole) = holes.iter().max_by(|x, y| x.radius.total_cmp(&y.radius)) {
        let (at, r) = (hole.center, hole.radius);
        let capped = cap(ctx, &holes);
        let closed = capped.as_ref().and_then(|t| super::print3d::enclosed_air(ctx, t));
        if let Some(v) = closed
            && v.at_least > 0
        {
            if !v.at.filter(|_| v.count().is_some()).is_some_and(|p| wider(ctx, capped.as_ref().unwrap(), p, r, samples, field)) {
                return Some(open(at, "Closing the small passages trapped air. This can also happen where bores cross. Check whether a wider hollow needs a powder exit."));
            }
            return Some(diag(
                DfmSeverity::Error,
                format!("{pfx}_narrow_escape"),
                &part.name,
                &rule,
                2. * r,
                DIAMETER,
                "mm",
                at,
                format!("Closing the round holes under 5 mm seals a hollow. The largest of the holes closed measures {:.3} mm.", 2. * r),
                fix,
            ));
        }
        if closed.and_then(|v| v.count()).is_none() {
            return Some(open(center, "Could not tell whether a hollow depends on the small holes to empty."));
        }
    }
    if let Some((at, gap)) = neck(field, samples) {
        return Some(open(at, &format!("An opening {gap:.2} mm wide leads to a wider space. The 5 mm hole rule gives no limit for this slot.")));
    }
    if let Some(p) = unknown {
        return Some(open(p, "Air inside the part appears surrounded by walls. Could not connect this space to a round vent at least 5 mm across. Check its exit to the outside."));
    }
    None
}

/// A thin disk lying entirely within each bore wall. Keep the test in the
/// body's local frame and release the graph before counting voids.
fn cap(ctx: &PartCtx, holes: &[Passage]) -> Option<Arc<Tape>> {
    let part = &ctx.scene.parts[ctx.idx];
    let fields = ctx.scene.fields.as_ref()?;
    let mut g = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
    let mut solid = fields.shapes[part.shape_id];
    for &Passage { center: p, axis, radius: r, .. } in holes {
        let p = part.pose.inv_apply_point(p);
        let axis = part.pose.inv_apply_vec(axis);
        let mut h = g.constant(0.);
        let mut q = h;
        for (i, v) in [Var::X, Var::Y, Var::Z].into_iter().enumerate() {
            let (x, c, n) = (g.var(v), g.constant(p[i]), g.constant(axis[i]));
            let d = g.sub(x, c);
            let projection = g.mul(d, n);
            h = g.add(h, projection);
            let sq = g.un(UnOp::Square, d);
            q = g.add(q, sq);
        }
        let half = g.constant(0.025);
        let abs = g.un(UnOp::Abs, h);
        let slab = g.sub(abs, half);
        let rr = g.constant((r + 0.025).powi(2));
        let ball = g.sub(q, rr);
        let disk = g.max(ball, slab);
        solid = g.min(solid, disk);
    }
    Some(Arc::new(Tape::new(&g, solid)))
}

/// Flat lips that flare into a wider pocket. The shop gives a round
/// diameter, so leave the slot open for a decision. A plain open slot
/// has no roof past its lips. A blind pocket ends with its walls.
fn neck(field: &PartField, samples: &[Sample]) -> Option<(V3, f64)> {
    let mut slots = vec![];
    let eps = 0.05;
    for s in samples.iter().filter(|s| !s.crease) {
        let a = axpy(s.p, eps, s.n);
        let Some(t) = field.march(a, s.n, 0., DIAMETER, false, &mut slots) else { continue };
        let gap = field.refine_crossing(a, s.n, t) + eps;
        if gap >= DIAMETER || gap <= eps {
            continue;
        }
        let b = axpy(s.p, gap, s.n);
        let (u, v) = basis(s.n);
        if [u, v].into_iter().any(|d| [-eps, eps].iter().any(|&x| field.normal(axpy(s.p, x, d)).is_none_or(|n| dot(n, s.n) < 1. - 1e-9))) {
            continue;
        }
        if !field.normal(b).is_some_and(|n| dot(n, s.n) < -0.999) {
            continue;
        }
        let mid = axpy(s.p, gap * 0.5, s.n);
        for (along, across) in [(u, v), (v, u)] {
            let reach = field.diag * 2.;
            let hit = |o, d, slots: &mut Vec<_>| field.march(o, d, 0., reach, false, slots);
            let ways = [along, scale(along, -1.)].map(|d| hit(mid, d, &mut slots));
            let (d, floor) = match ways {
                [None, Some(t)] => (scale(along, -1.), t),
                [Some(t), None] => (along, t),
                _ => continue,
            };
            let ends = [axpy(s.p, -eps, s.n), axpy(b, eps, s.n)].map(|p| field.leaves(p, d, reach, eps, &mut slots));
            let [Some(l), Some(r)] = ends else { continue };
            let end = l.max(r) + eps;
            if end >= floor {
                continue;
            }
            let room = axpy(mid, end, d);
            if [-1., 1.].iter().any(|&sign| hit(room, scale(across, sign), &mut slots).is_none()) {
                continue;
            }
            if [-1., 1.].iter().all(|&sign| field.f(axpy(room, sign * (gap * 0.5 + eps), s.n)) > 0.) {
                return Some((mid, gap));
            }
        }
    }
    None
}

/// The wall of a chamber can be much easier to sample than its vent.
/// Look from inside along all six local axes. This can raise a question
/// about an unseen exit but cannot by itself establish a trap.
fn room(ctx: &PartCtx, field: &PartField, samples: &[Sample], wide: &[Passage]) -> Option<V3> {
    let mut slots = vec![];
    let pose = ctx.scene.parts[ctx.idx].pose;
    let axes = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].map(|d| pose.apply_vec(d));
    let reach = 2. * field.diag;
    // A chamber sees the inner lip of a vent, not necessarily its centre
    // inside the wall. Trace from there out along the bore to open air.
    let mut exits = Vec::new();
    for hole in wide {
        for (lip, sign) in hole.lips.into_iter().zip([1., -1.]) {
            let out = scale(hole.axis, sign);
            if field.f(lip) > 0. && field.march(lip, out, 0., reach, false, &mut slots).is_none() {
                exits.push(lip);
            }
        }
    }
    for s in samples.iter().filter(|s| !s.crease) {
        let start = axpy(s.p, 0.05, s.n);
        let Some(t) = field.march(start, s.n, 0., reach, false, &mut slots) else { continue };
        let mid = axpy(start, 0.5 * t, s.n);
        if axes.iter().all(|&a| [-1., 1.].iter().all(|&sign| field.march(mid, scale(a, sign), 0., reach, false, &mut slots).is_some()))
            && !exits.iter().any(|&exit| {
                let span = sub(exit, mid);
                normalize(span).is_none_or(|dir| field.march(mid, dir, 0., norm(span), false, &mut slots).is_none())
            })
        {
            return Some(mid);
        }
    }
    None
}

/// A junction of intersecting drills also closes when plugged. Require
/// a cube wider than the holes, connected through air to the sealed point.
fn wider(ctx: &PartCtx, tape: &Tape, p: V3, r: f64, samples: &[Sample], field: &PartField) -> bool {
    use ink_core::{eval::eval_interval, interval::I};
    let pose = ctx.scene.parts[ctx.idx].pose;
    let clear = |a: V3, b: V3, pad: f64| {
        let bounds = std::array::from_fn(|i| I::new(a[i].min(b[i]) - pad, a[i].max(b[i]) + pad));
        eval_interval(tape, &ctx.scene.ctx, bounds, None).lo > 0.
    };
    if clear(p, p, r) {
        return true;
    }
    let mut slots = vec![];
    for s in samples.iter().filter(|s| !s.crease) {
        let a = axpy(s.p, 0.05, s.n);
        let Some(t) = field.march(a, s.n, 0., 2. * field.diag, false, &mut slots) else { continue };
        let q = pose.inv_apply_point(axpy(a, t * 0.5, s.n));
        if !clear(q, q, r) {
            continue;
        }
        // The box around a slanted path can include the wall. Shorter
        // spans can still certify every point of that same path.
        let line = |k: usize| axpy(p, k as f64 / 16., super::geom::sub(q, p));
        if clear(p, q, 0.) || (0..16).all(|k| clear(line(k), line(k + 1), 0.)) {
            return true;
        }
    }
    false
}
