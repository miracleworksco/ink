//! Check closed cuts in a mid-thickness section of each flange. A narrow ligament
//! between a slot and a bend may have no surface samples at all. Use the bend
//! tangent measured elsewhere along the same bend and verify it at the cut.

use super::{BendRec, DfmDiagnostic, DfmSeverity, PartCtx, PartField, axpy, basis, cross, diag, dot, fmt_pt, scale};
use crate::dfm::geom::{dist, sub};
use crate::rigid::RigidTransform;
use crate::types::Aabb;
use ink_core::{V3, tape::Tape};
use ink_kernel::query::Loop;
use rayon::prelude::*;
use std::sync::Arc;

fn contains(pts: &[[f64; 2]], [x, y]: [f64; 2]) -> bool {
    pts.iter().zip(pts.iter().cycle().skip(1)).filter(|(a, b)| (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0]).count() % 2 == 1
}

pub(super) fn check(
    ctx: &PartCtx,
    field: &PartField,
    samples: &[super::Sample],
    laser: super::laser::Laser<'_>,
    bends: &[BendRec],
    chords: impl Iterator<Item = crate::types::WallSpot>,
    findings: &mut Vec<DfmDiagnostic>,
    small_cuts: &mut Vec<DfmDiagnostic>,
    out: &mut Vec<DfmDiagnostic>,
) {
    let t = laser.t;
    let Some(fields) = &ctx.scene.fields else { return };
    let part = &ctx.scene.parts[ctx.idx];
    let limit = 2.5 * t;
    let mut edges = Vec::new();
    let mut planes: Vec<(V3, V3, Vec<&BendRec>)> = Vec::new();
    let same = |n: V3, p: V3, m: V3, q: V3| dot(n, m).abs() > 1.0 - 1e-9 && dot(sub(p, q), n).abs() < 1e-4 * t;
    // One section per plane and one reference arc per tangent and radius.
    for b in bends.iter().rev() {
        if let Some((_, _, lines)) = planes.iter_mut().find(|(n, p, _)| same(*n, *p, b.n, b.edge)) {
            if !lines.iter().any(|a| {
                (a.radius - b.radius).abs() < 1e-4 * t && dot(a.n, b.n) > 1.0 - 1e-9 && dot(a.dir, b.dir) > 1.0 - 1e-9 && dot(sub(a.tangent, b.tangent), a.dir).abs() < 1e-4 * t
            }) {
                lines.push(b);
            }
        } else {
            planes.push((b.n, b.edge, vec![b]));
        }
    }
    // A flat blank or a short lip may have no bend probe. A gauge-long
    // chord locates its midplane. Verify a flat patch wider than a cut
    // wall so neither cut walls nor the changing normals on a bend add slices.
    for c in chords {
        if (c.thickness_mm - t).abs() > 1e-5 * t || dot(c.normal_a, c.normal_b) > -1.0 + 1e-9 {
            continue;
        }
        let n = c.normal_a;
        let mid = axpy(c.point_a, -0.5 * t, n);
        if planes.iter().any(|(m, p, _)| same(n, mid, *m, *p)) {
            continue;
        }
        let (u, v) = basis(n);
        if [u, v].iter().all(|&d| {
            [-0.75, 0.75].iter().all(|&s| {
                let (f, m) = field.grad(axpy(c.point_a, s * t, d));
                f.abs() < 1e-6 * t && m.is_some_and(|m| dot(m, n) > 1.0 - 1e-9)
            })
        }) {
            planes.push((n, mid, Vec::new()));
        }
    }
    // A gap after folding is not a cut. Both lips must belong to the
    // same flat, with air through the gap and outside both sheet faces.
    if let Some(minimum) = ctx.rules.sendcutsend_5052.iter().map(|r| r.hole).reduce(f64::min) {
        out.extend(field.narrow_slot(samples, minimum, |p, q, n| {
            planes.iter().any(|&(axis, origin, _)| {
                let offset = dot(sub(origin, p), axis);
                if offset.abs() > 0.5 * t || dot(axis, n).abs() > 1e-6 {
                    return false;
                }
                let mid = axpy(axpy(p, 0.5, sub(q, p)), offset, axis);
                let left = axpy(axpy(p, offset, axis), -0.15 * t, n);
                let right = axpy(axpy(q, offset, axis), 0.15 * t, n);
                [-t, t].into_iter().all(|z| {
                    field.f(axpy(mid, 0.45 * z, axis)) > 0. && [left, right].into_iter().all(|a| field.f(axpy(a, 0.45 * z, axis)) < 0. && field.f(axpy(a, 0.60 * z, axis)) > 0.)
                })
            })
        }));
    }
    let prepared: Vec<(RigidTransform, f64, f64, Arc<Tape>, Aabb, Vec<&BendRec>)> = {
        let mut g = fields.graph.lock().unwrap_or_else(|e| e.into_inner());
        let shape_node = fields.shapes[part.shape_id];
        planes
            .into_iter()
            .map(|(normal, mid, lines)| {
                let at = dot(mid, normal);
                let (u, v) = basis(normal);
                let frame = RigidTransform::from_rt([u, v, normal], [0.0; 3]);
                // Also resolve bridges on flat stock where a coarse slice can split the contour.
                let pitch = (t / 16.0).max(field.diag / 8192.0);
                let pose = frame.compose(&part.pose);
                let r = pose.r.map(|row| row.map(|x| g.constant(x)));
                let tr = pose.t.map(|x| g.constant(x));
                let f = crate::fields::placed(&mut g, shape_node, r, tr);
                let tape = Arc::new(Tape::new(&g, f));
                let bounds = frame.apply_aabb(&field.aabb);
                (frame, at, pitch, tape, bounds, lines)
            })
            .collect()
    };

    let existing_findings = &*findings;
    let per_plane: Vec<(Vec<DfmDiagnostic>, Vec<DfmDiagnostic>, Vec<DfmDiagnostic>)> = prepared
        .into_par_iter()
        .map(|(frame, at, pitch, tape, bounds, lines)| {
            // A coarse cell can split one blank, or join a cut to
            // its neighbour. In the latter case the reconstructed
            // contour runs through metal where a rim should be.
            let section = |step| {
                let loops = ink_kernel::query::slice(&tape, &ctx.scene.ctx, 2, at, bounds.lo, bounds.hi, step);
                let rims = loops.iter().map(|l| contour(field, &frame, at, t, step, l)).collect::<Vec<_>>();
                (loops, rims)
            };
            let (mut loops, mut rims) = section(pitch);
            let mut pitch = pitch;
            if loops.iter().filter(|l| l.closed && l.area > 0.).nth(1).is_some() || rims.iter().any(|pts| crosses_stock(field, pts, t, frame.r[2])) {
                pitch /= 4.;
                (loops, rims) = section(pitch);
            }
            let mut p_edges = Vec::new();
            let mut p_small = Vec::new();

            let mut p_findings = Vec::new();
            check_edges(ctx, field, &frame, at, laser, pitch, &loops, &rims, &mut p_edges);
            check_small_cutouts(field, &frame, at, laser, pitch, &loops, &mut p_small);
            check_narrow_notches(field, &frame, at, t, pitch, &loops, &mut p_small);
            if !lines.is_empty() {
                // Negative winding excludes edge notches and open reliefs.
                for cut in loops.iter().filter(|l| l.closed && l.area < 0.0) {
                    // Keep the more specific diameter and centre for an already reported round bore.
                    if existing_findings.iter().any(|d| {
                        let [x, y, z] = frame.apply_point(d.location_mm);
                        (z - at).abs() < t && contains(&cut.pts, [x, y])
                    }) {
                        continue;
                    }
                    let points: Vec<_> = cut.pts.iter().map(|&[x, y]| frame.inv_apply_point([x, y, at])).collect();
                    if let Some((distance, edge)) = lines.iter().filter_map(|b| clearance(field, &points, b, t, pitch, limit)).min_by(|a, b| a.0.total_cmp(&b.0)) {
                        p_findings.push(diag(
                            DfmSeverity::Error,
                            "sheet_hole_to_bend",
                            &field.name,
                            format!("cutout edge >= 2.5 t = {limit:.4} mm past the bend zone (Ink's sheet-holes-near-bends)"),
                            distance,
                            limit,
                            "mm",
                            edge,
                            format!("Cutout edge at {} is {distance:.3} mm from the bend zone, under the {limit:.4} mm minimum.", fmt_pt(edge)),
                            format!(
                                "Move the entire cutout outside the bend zone, leaving at least {:.3} mm of straight stock, or add a relief through the bend line.",
                                super::repair_mm(limit)
                            ),
                        ));
                    } else if ctx.scene.native_sheet(ctx.idx, ctx.brake_profile()).is_none() {
                        // On non-native / post-cut folded sheets, also enforce the 4.0 t rule for
                        // elongated slots running parallel to a bend (matching native sheet checks).
                        let slot_limit = 4.0 * t;
                        let parallel_hit = lines
                            .iter()
                            .filter(|b| {
                                let along = cross(b.n, b.dir);
                                let (mut a_lo, mut a_hi) = (f64::INFINITY, f64::NEG_INFINITY);
                                let (mut p_lo, mut p_hi) = (f64::INFINITY, f64::NEG_INFINITY);
                                for &pt in &points {
                                    let va = dot(pt, along);
                                    let vp = dot(pt, b.dir);
                                    a_lo = a_lo.min(va);
                                    a_hi = a_hi.max(va);
                                    p_lo = p_lo.min(vp);
                                    p_hi = p_hi.max(vp);
                                }
                                let span_along = a_hi - a_lo;
                                let span_perp = p_hi - p_lo;
                                span_along > 1.25 * span_perp && span_along > 2.0 * t
                            })
                            .filter_map(|b| clearance(field, &points, b, t, pitch, slot_limit))
                            .min_by(|a, b| a.0.total_cmp(&b.0));
                        if let Some((distance, edge)) = parallel_hit {
                            p_findings.push(diag(
                                DfmSeverity::Error,
                                "sheet_slot_to_bend",
                                &field.name,
                                format!("slot parallel to bend >= 4.0 t = {slot_limit:.4} mm past the bend zone"),
                                distance,
                                slot_limit,
                                "mm",
                                edge,
                                format!(
                                    "Elongated slot parallel to bend at {} is {distance:.3} mm from the bend zone, under the {slot_limit:.4} mm (4.0 t) minimum: the slot wall will bow and distort when bent.",
                                    fmt_pt(edge)
                                ),
                                format!(
                                    "Move the slot at least {:.3} mm further from the bend zone (leaving >= {:.3} mm of straight stock), rotate the slot perpendicular to the bend, or add a bend relief.",
                                    super::repair_mm(slot_limit - distance),
                                    super::repair_mm(slot_limit)
                                ),
                            ));
                        }
                    }
                }
            }
            (p_edges, p_small, p_findings)
        })
        .collect();

    for (p_edges, p_small, p_findings) in per_plane {
        edges.extend(p_edges);
        small_cuts.extend(p_small);
        findings.extend(p_findings);
    }
    out.extend(super::sort_take(edges, ctx.opts.max_findings_per_check));
}

/// Measure square to the bend at the same station along it. The infinite
/// extension past a bend end or across a relief must not count as a bend.
fn clearance(field: &PartField, points: &[V3], b: &BendRec, t: f64, pitch: f64, limit: f64) -> Option<(f64, V3)> {
    let along = cross(b.n, b.dir);
    let gap = |p| dot(sub(b.tangent, p), b.dir);
    let on_bend = |p| b.covers_station(field, p, t);
    let mut best = limit;
    let mut closest = None;
    for (&p, &q) in points.iter().zip(points.iter().cycle().skip(1)) {
        let d = gap(p);
        if d < 0.0 || d > best + 2.0 * pitch {
            continue;
        }
        // The cut itself can interrupt the arc. Check for the remaining
        // bend immediately beside the crossing in the section.
        if gap(q) < 0.0 {
            let crossing = axpy(p, d / (d - gap(q)), sub(q, p));
            if on_bend(axpy(crossing, pitch, along)) || on_bend(axpy(crossing, -pitch, along)) {
                return Some((0.0, crossing));
            }
        }
        // Refine the section's interpolated vertex on the actual wall.
        let Some((edge, normal)) = field.project(p, pitch) else { continue };
        // A sharp corner between grid crossings can be closer than either
        // endpoint. Intersect the adjacent wall tangents, then project back
        // onto the real cut so an arc cannot acquire a fictitious corner.
        let corner = field.project(q, pitch).and_then(|(other, n)| {
            let tangent = cross(b.n, normal);
            let turn = dot(tangent, n);
            if turn.abs() < 1e-8 {
                return None;
            }
            let step = dot(sub(other, edge), n) / turn;
            let vertex = axpy(edge, step, tangent);
            if step.abs() > 2.0 * pitch || gap(vertex) >= gap(edge).min(gap(other)) {
                return None;
            }
            field.project(vertex, pitch)
        });
        // The gradient at a crease can belong to either wall. Test
        // for stock immediately towards the bend instead.
        for point in std::iter::once(edge).chain(corner.map(|(p, _)| p)) {
            let distance = gap(point);
            if distance >= 0.0
                && distance < best
                && on_bend(point)
                && field.f(axpy(point, (0.5 * distance).min(1e-5 * t), b.dir)) < 0.0
                && field.f(axpy(point, 0.5 * distance, b.dir)) < 0.0
            {
                best = distance;
                closest = Some((best, point));
            }
        }
    }
    closest
}

/// The section supplies starting points only. Slide along each wall towards
/// the other, projecting back onto the solid after each tangent step. For
/// an installation distance the first point stays at the hole centre.
fn closest(field: &PartField, mut a: V3, mut b: V3, pitch: f64, fixed: bool) -> Option<(f64, V3, V3)> {
    let slide = |p, q, step| {
        let (p, n) = field.project(p, pitch)?;
        let d = sub(q, p);
        Some(field.project(axpy(p, step, axpy(d, -dot(d, n), n)), pitch)?.0)
    };
    if !fixed {
        a = field.project(a, pitch)?.0;
    }
    b = field.project(b, pitch)?.0;
    let mut step = 0.5;
    for _ in 0..24 {
        let p = if fixed { a } else { slide(a, b, step)? };
        let q = slide(b, a, step)?;
        let gain = dist(a, b) - dist(p, q);
        if gain < 0.0 {
            step *= 0.5;
        } else {
            (a, b) = (p, q);
            if gain < 1e-9 {
                break;
            }
        }
    }
    Some((dist(a, b), a, b))
}

fn crosses_stock(field: &PartField, pts: &[V3], t: f64, n: V3) -> bool {
    pts.iter().zip(pts.iter().cycle().skip(1)).any(|(&p, &q)| {
        let d = sub(q, p);
        let mid = axpy(p, 0.5, d);
        if field.f(mid) >= -1e-7 * t {
            return false;
        }
        // A chord on a rounded outside corner naturally cuts into the
        // metal. The arc must run the right way at both ends, and lie
        // between the chord and both tangent lines. Otherwise reslice.
        let Some((u, v)) = field.normal(p).zip(field.normal(q)) else {
            return true;
        };
        let outward = cross(d, n);
        let (a, b) = (dot(outward, u), dot(outward, v));
        if a <= 0. || b <= 0. || dot(u, v) <= 0. {
            return true;
        }
        let rise = (-dot(d, u) / a).min(dot(d, v) / b) * 0.5;
        rise <= 0. || field.f(axpy(mid, rise, outward)) < -1e-7 * t
    })
}

/// Project section samples to the solid and restore sharp vertices that
/// fell between samples, including the narrow ends of closed cutouts.
fn contour(field: &PartField, frame: &RigidTransform, at: f64, t: f64, pitch: f64, l: &Loop) -> Vec<V3> {
    if !l.closed {
        return Vec::new();
    }
    let mut pts = Vec::new();
    let world = |[x, y]: [f64; 2]| frame.inv_apply_point([x, y, at]);
    let project = |&xy: &[f64; 2]| field.project(world(xy), pitch);
    let mut prev = l.pts.last().and_then(project);
    let n = frame.r[2];
    for sample in l.pts.iter().map(project) {
        let before = prev;
        prev = sample;
        let Some((p, m)) = sample else {
            continue;
        };
        let Some((q, k)) = before else {
            pts.push(p);
            continue;
        };
        let tangent = cross(n, k);
        let denom = dot(tangent, m);
        if denom.abs() > 1e-3 {
            let tip = axpy(q, dot(sub(p, q), m) / denom, tangent);
            // A narrow V may end many grid steps past the last
            // sample. Its two straight sides must reach their meeting
            // point on the original boundary, including between samples.
            let reaches = |a| [0.25, 0.5, 0.75].into_iter().all(|u| field.f(axpy(a, u, sub(tip, a))).abs() < 1e-7 * t);
            if field.f(tip).abs() < 1e-7 * t && reaches(p) && reaches(q) {
                pts.push(tip);
            }
        }
        pts.push(p);
    }
    pts.dedup_by(|a, b| dist(*a, *b) < 1e-7 * t);
    if pts.len() > 1 && dist(pts[0], pts[pts.len() - 1]) < 1e-7 * t {
        pts.pop();
    }
    pts
}

/// An ordinary corner is not a bridge. Require a local minimum
/// on both arcs with sheet stock between them.
fn bridge(field: &PartField, n: V3, t: f64, pitch: f64, pts: &[V3]) -> Option<(f64, V3)> {
    let count = pts.len();
    if count < 4 {
        return None;
    }
    let neighbours = |i| [pts[(i + count - 1) % count], pts[(i + 1) % count]];
    let mut best = None;
    let mut limit = t;
    let mut order: Vec<_> = (0..count).collect();
    order.sort_by(|&i, &j| pts[i][0].total_cmp(&pts[j][0]));
    for (idx, &i) in order.iter().enumerate() {
        let a = pts[i];
        for &j in &order[idx + 1..] {
            let b = pts[j];
            if b[0] - a[0] > limit + pitch {
                break;
            }
            let gap = dist(a, b);
            let apart = i.abs_diff(j);
            if gap >= limit + pitch || apart.min(count - apart) < 2 || gap < 1e-6 {
                continue;
            }
            if neighbours(i).iter().any(|&p| dist(p, b) < gap - 1e-7) || neighbours(j).iter().any(|&p| dist(p, a) < gap - 1e-7) {
                continue;
            }
            let mid = axpy(a, 0.5, sub(b, a));
            if field.f(mid) >= 0. || [-0.5, 0.5].iter().any(|&s| field.f(axpy(mid, s * t, n)).abs() > 1e-5 * t) {
                continue;
            }
            // A chord round an ordinary corner shortens continuously
            // towards its vertex. Demand a local minimum on each side.
            if let Some((w, x, y)) = closest(field, a, b, pitch, false)
                && w > 1e-6
                && w < limit
                && w <= gap + 1e-6
                && dist(x, a) < 2. * pitch
                && dist(y, b) < 2. * pitch
                && field.normal(x).zip(field.normal(y)).is_some_and(|(u, v)| dot(u, v) < -0.9999 && dot(u, sub(y, x)) < -0.9999 * w)
                && field.f(axpy(x, 0.5, sub(y, x))) < 0.
            {
                limit = w;
                best = Some((w, x));
                continue;
            }
            let toward = |i, p, q| neighbours(i).iter().any(|&z| dot(sub(z, p), sub(q, p)) > 1e-6 * gap * dist(z, p));
            // At a sharp tip no single normal exists. Keep the vertex
            // fixed and project onto the opposite wall between samples.
            // On the tip side neither incident edge may shorten the gap.
            for (k, p, q) in [(i, a, b), (j, b, a)] {
                if let Some((w, _, foot)) = closest(field, p, q, pitch, true)
                    && w > 1e-6
                    && w < limit
                    && dist(foot, q) < 2. * pitch
                    && !toward(k, p, foot)
                    && field.normal(foot).is_some_and(|u| dot(u, sub(foot, p)) > 0.999999 * w)
                    && field.f(axpy(p, 0.5, sub(foot, p))) < 0.
                {
                    limit = w;
                    best = Some((w, p));
                }
            }
            if gap >= limit || toward(i, a, b) || toward(j, b, a) {
                continue;
            }
            limit = gap;
            best = Some((gap, mid));
        }
    }
    best
}

fn check_edges(
    ctx: &PartCtx,
    field: &PartField,
    frame: &RigidTransform,
    at: f64,
    laser: super::laser::Laser<'_>,
    pitch: f64,
    loops: &[Loop],
    contours: &[Vec<V3>],
    edges: &mut Vec<DfmDiagnostic>,
) {
    let t = laser.t;
    if let Some((gap, mid)) =
        contours.iter().zip(loops).filter(|(_, l)| l.area > 0.).filter_map(|(pts, _)| bridge(field, frame.r[2], t, pitch, pts)).min_by(|a, b| a.0.total_cmp(&b.0))
    {
        edges.extend(laser.web(&field.name, mid, gap, true));
    }
    let mut web = None::<(f64, V3)>;
    if !loops.iter().any(|l| l.closed && l.area < 0.0) {
        return;
    }
    let world = |[x, y]: [f64; 2]| frame.inv_apply_point([x, y, at]);
    // Cull whole runs of contour vertices before comparing nearby rims.
    let mut runs = Vec::new();
    for (i, l) in contours.iter().enumerate() {
        for pts in l.chunks(32) {
            let bounds = pts.iter().fold(Aabb::empty(), |bb, &p| bb.union(&Aabb::new(p, p)));
            runs.push((bounds, i, pts));
        }
    }
    runs.sort_unstable_by(|a, b| a.0.lo[0].total_cmp(&b.0.lo[0]));
    let reach = 2. * t + 2.0 * pitch;
    for (k, &(a, i, ps)) in runs.iter().enumerate() {
        for &(b, j, qs) in &runs[k + 1..] {
            if b.lo[0] > a.hi[0] + reach {
                break;
            }
            if i == j || (loops[i].area >= 0.0 && loops[j].area >= 0.0) || a.gap_sq(&b) > reach * reach {
                continue;
            }
            let mut best = None;
            for &p in ps {
                for &q in qs {
                    let d = dot(sub(p, q), sub(p, q));
                    if d > reach * reach {
                        continue;
                    }
                    // A grid cell can span the entire gap. A sample of the
                    // outside edge may then project onto the cut itself.
                    // Exclude such pairs before choosing the nearest one.
                    if best.is_none_or(|(prev, _, _)| d < prev) && field.f(axpy(p, 0.5, sub(q, p))) < -1e-7 * t {
                        best = Some((d, p, q));
                    }
                }
            }
            let Some((_, p, q)) = best else { continue };
            // Sliding a sharp tip along one of its flanks can
            // leave the closest point behind. Also try each endpoint
            // fixed, and the original pair for two opposing tips.
            let candidates =
                [Some((dist(p, q), p, q)), closest(field, p, q, pitch, false), closest(field, p, q, pitch, true), closest(field, q, p, pitch, true).map(|(w, b, a)| (w, a, b))];
            for (width, a, b) in candidates.into_iter().flatten() {
                if width <= 1e-6 || dist(p, a) > 2. * pitch || dist(q, b) > 2. * pitch || width >= web.map_or(2. * t, |w| w.0) {
                    continue;
                }
                let mid = axpy(a, 0.5, sub(b, a));
                let n = frame.r[2];
                if [0.25, 0.5, 0.75].into_iter().all(|u| field.f(axpy(a, u, sub(b, a))) < -1e-7 * t) && [-0.5, 0.5].iter().all(|&s| field.f(axpy(mid, s * t, n)).abs() < 1e-5 * t) {
                    web = Some((width, a));
                }
            }
        }
    }

    if let Some((gap, point)) = web {
        edges.extend(laser.web(&field.name, point, gap, false));
    }
    for part in &ctx.scene.parts {
        let Some(mount) = &part.sheet_mount else { continue };
        let limit = mount.edge_min;
        let seat = frame.compose(&part.pose.compose(&mount.frame));
        let [x, y, z] = seat.t;
        if ((z - at).abs() - 0.5 * t).abs() > 1e-5 * t || seat.r[2][2].abs() < 1.0 - 1e-8 {
            continue;
        }
        let center = world([x, y]);
        let Some(own) = loops.iter().position(|l| l.closed && l.area < 0.0 && contains(&l.pts, [x, y])) else { continue };
        // Two sheets may share a face. Match the mounting bore, not
        // the screw clearance in the neighbouring sheet. Project back
        // to the wall so interpolation cannot shrink a nominal bore.
        let rim = &loops[own].pts;
        if !rim.iter().step_by((rim.len() / 8).max(1)).all(|&p| {
            field.project(world(p), pitch).is_some_and(|(q, _)| {
                let diameter = 2.0 * dist(q, center);
                diameter >= mount.hole_min - 1e-5 * t && diameter <= mount.hole_max + 1e-5 * t
            })
        }) {
            continue;
        }
        // A bend also leaves an outline in this section. Only a cut
        // wall runs square through the gauge. Skip the mounting bore.
        let point = Aabb::new(center, center);
        let mut nearest = None;
        for &(bounds, i, pts) in &runs {
            if i == own || bounds.gap_sq(&point) > (limit + 2.0 * pitch).powi(2) {
                continue;
            }
            let Some(p) = pts.iter().copied().min_by(|&p, &q| dist(p, center).total_cmp(&dist(q, center))) else { continue };
            if !field.normal(p).is_some_and(|n| dot(n, frame.r[2]).abs() < 1e-6) {
                continue;
            }
            let Some((d, _, edge)) = closest(field, center, p, pitch, true) else { continue };
            if d > 0.5 * mount.hole_max
                && d < nearest.map_or(limit - 1e-6 * t, |(distance, _)| distance)
                && (frame.apply_point(edge)[2] - at).abs() < 1e-5 * t
                && dist(edge, p) <= 2.0 * pitch
            {
                nearest = Some((d, edge));
            }
        }
        if let Some((distance, edge)) = nearest {
            edges.push(diag(
                DfmSeverity::Error,
                "sheet_edge_distance",
                &field.name,
                format!("{} requires at least {limit:.3} mm from hole centre to sheet edge", part.name),
                distance,
                limit,
                "mm",
                center,
                format!("{} is centred only {distance:.3} mm from the sheet edge at {}.", part.name, fmt_pt(edge)),
                format!("Leave at least {limit:.3} mm from the hole centre to every other cut or free edge."),
            ));
        }
    }
}

/// Check every closed cutout loop in a sheet mid-plane against the laser-cutting minimum
/// hole/slot width (`>= 1.0 t`, general guidance) using exact SDF marching.
fn check_small_cutouts(field: &PartField, frame: &RigidTransform, at: f64, laser: super::laser::Laser, pitch: f64, loops: &[Loop], small_cuts: &mut Vec<DfmDiagnostic>) {
    let t = laser.t;
    let world = |[x, y]: [f64; 2]| frame.inv_apply_point([x, y, at]);
    let sheet_n = frame.r[2];
    let mut slots = Vec::new();
    for cut in loops.iter().filter(|l| l.closed && l.area < 0.0 && l.pts.len() >= 3) {
        // Minimum oriented caliper width across 16 directions in the sheet plane.
        let mut best_w = f64::INFINITY;
        let mut best_dir = [1.0_f64, 0.0];
        for k in 0..16 {
            let a = k as f64 * std::f64::consts::PI / 16.0;
            let d = [a.cos(), a.sin()];
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            for &[x, y] in &cut.pts {
                let p = x * d[0] + y * d[1];
                lo = lo.min(p);
                hi = hi.max(p);
            }
            if hi - lo < best_w {
                best_w = hi - lo;
                best_dir = d;
            }
        }
        if best_w > t + 3.0 * pitch {
            continue;
        }
        // Locate an interior seed inside the closed cutout loop.
        let n_pts = cut.pts.len() as f64;
        let avg = [cut.pts.iter().map(|p| p[0]).sum::<f64>() / n_pts, cut.pts.iter().map(|p| p[1]).sum::<f64>() / n_pts];
        let seed_2d = if contains(&cut.pts, avg) && field.f(world(avg)) > 0.0 {
            Some(avg)
        } else {
            let step = (cut.pts.len() / 12).max(1);
            cut.pts.iter().step_by(step).find_map(|&p| {
                let p3 = world(p);
                let n3 = field.normal(p3)?;
                let cand = axpy(p3, (0.25 * best_w).min(0.25 * t), n3);
                let [cx, cy, _] = frame.apply_point(cand);
                (contains(&cut.pts, [cx, cy]) && field.f(world([cx, cy])) > 0.0).then_some([cx, cy])
            })
        };
        let Some(c2) = seed_2d else { continue };
        let mut c3 = world(c2);
        let dir3 = frame.inv_apply_vec([best_dir[0], best_dir[1], 0.0]);
        let perp3 = frame.inv_apply_vec([-best_dir[1], best_dir[0], 0.0]);
        // Center `c3` inside the cutout along both `perp3` and `dir3` so a slightly off-center
        // polygon centroid cannot shorten the chord of an exact 1.0 t round hole.
        for _ in 0..2 {
            if let (Some(hp), Some(hm)) = (field.march(c3, perp3, 0.0, 2.0 * t, false, &mut slots), field.march(c3, scale(perp3, -1.0), 0.0, 2.0 * t, false, &mut slots)) {
                let tp = field.refine_crossing(c3, perp3, hp);
                let tm = field.refine_crossing(c3, scale(perp3, -1.0), hm);
                let shifted = axpy(c3, 0.5 * (tp - tm), perp3);
                if field.f(shifted) > 0.0 {
                    c3 = shifted;
                }
            }
            if let (Some(ha), Some(hb)) = (field.march(c3, dir3, 0.0, 2.0 * t, false, &mut slots), field.march(c3, scale(dir3, -1.0), 0.0, 2.0 * t, false, &mut slots)) {
                let ta = field.refine_crossing(c3, dir3, ha);
                let tb = field.refine_crossing(c3, scale(dir3, -1.0), hb);
                let shifted = axpy(c3, 0.5 * (ta - tb), dir3);
                if field.f(shifted) > 0.0 {
                    c3 = shifted;
                }
            }
        }
        let Some(hi_a) = field.march(c3, dir3, 0.0, 2.0 * t, false, &mut slots) else { continue };
        let Some(hi_b) = field.march(c3, scale(dir3, -1.0), 0.0, 2.0 * t, false, &mut slots) else { continue };
        let ta = field.refine_crossing(c3, dir3, hi_a);
        let tb = field.refine_crossing(c3, scale(dir3, -1.0), hi_b);
        let width = ta + tb;
        if !(width > 0.01 && width < t * (1.0 - 1e-3)) {
            continue;
        }
        let pa = axpy(c3, ta, dir3);
        let pb = axpy(c3, -tb, dir3);
        // Both walls must be perpendicular through-cut walls in this sheet plane.
        let walls_ok = field.normal(pa).is_some_and(|n| dot(n, sheet_n).abs() < 0.25) && field.normal(pb).is_some_and(|n| dot(n, sheet_n).abs() < 0.25);
        if !walls_ok {
            continue;
        }
        let mid = axpy(c3, 0.5 * (ta - tb), dir3);
        let through_air = [-0.45 * t, 0.45 * t].iter().all(|&z| field.f(axpy(mid, z, sheet_n)) > 0.0);
        if !through_air {
            continue;
        }
        let round = (0..16).all(|i| {
            let angle = i as f64 * std::f64::consts::PI / 8.;
            let q = axpy(axpy(mid, width * 0.5 * angle.cos(), dir3), width * 0.5 * angle.sin(), perp3);
            field.f(q).abs() < 1e-5 * t
        });
        small_cuts.extend(laser.cut(&field.name, mid, width, round));
    }
}

/// Check open edge notches / relief slits on outer perimeter contours (`area > 0`) against the
/// laser-cutting minimum notch width (`>= 1.0 t`, OSH Cut / SendCutSend).
///
/// Requires BOTH opposing walls to lie on the same outer 2D contour loop and belong to this
/// `t`-thick sheet plane (`±0.60 t` air outside both walls) so folded corner seams between
/// adjacent perpendicular flanges never false-positive.
fn check_narrow_notches(field: &PartField, frame: &RigidTransform, at: f64, t: f64, pitch: f64, loops: &[Loop], small_cuts: &mut Vec<DfmDiagnostic>) {
    let world = |[x, y]: [f64; 2]| frame.inv_apply_point([x, y, at]);
    let sheet_n = frame.r[2];
    let mut slots = Vec::new();
    let mut hits: Vec<(f64, V3)> = Vec::new();
    let max_reach = t * (1.0 - 1e-3);

    for outer in loops.iter().filter(|l| l.closed && l.area > 0.0 && l.pts.len() >= 6) {
        // Build quick 2D bounds over chunks of this outer loop so we can confirm `p_b` lands back
        // on the SAME outer loop (ruling out a separate folded wall's loop across a seam).
        let chunks: Vec<(Aabb, &[[f64; 2]])> = outer
            .pts
            .chunks(32)
            .map(|pts| {
                let bb = pts.iter().fold(Aabb::empty(), |bb, &[x, y]| bb.union(&Aabb::new([x, y, at], [x, y, at])));
                (bb, pts)
            })
            .collect();
        let on_same_loop = |q2: [f64; 2]| -> bool {
            let tol = (3.0 * pitch).max(0.15 * t);
            let qbb = Aabb::new([q2[0], q2[1], at], [q2[0], q2[1], at]);
            chunks.iter().any(|(bb, pts)| {
                bb.gap_sq(&qbb) <= tol * tol
                    && pts.iter().any(|&[x, y]| {
                        let dx = x - q2[0];
                        let dy = y - q2[1];
                        dx * dx + dy * dy <= tol * tol
                    })
            })
        };

        let stride = (outer.pts.len() / 256).max(1);
        for &p2 in outer.pts.iter().step_by(stride) {
            let Some((p, n)) = field.project(world(p2), pitch) else { continue };
            if dot(n, sheet_n).abs() >= 0.25 {
                continue; // not a perpendicular cut wall
            }
            let start = axpy(p, 1e-3, n);
            if !(field.f(start) > 0.0) {
                continue;
            }
            let Some(hit_t) = field.march(start, n, 0.0, max_reach, false, &mut slots) else { continue };
            let width = field.refine_crossing(start, n, hit_t) + 1e-3;
            if !(width > 0.01 && width < max_reach) {
                continue;
            }
            let pb = axpy(p, width, n);
            let Some(nb) = field.normal(pb) else { continue };
            if dot(nb, sheet_n).abs() >= 0.25 || dot(n, nb) > -0.95 {
                continue;
            }
            let mid = axpy(p, 0.5 * width, n);
            if ![-0.45 * t, 0.0, 0.45 * t].iter().all(|&z| field.f(axpy(mid, z, sheet_n)) > 0.0) {
                continue;
            }
            // Confirm both opposing walls are flat `t`-thick sheet stock in THIS plane
            // (air at ±0.60 t along sheet_n behind both walls, not a perpendicular folded wall).
            let flat_wall = |pt: V3, wn: V3| {
                let inside = axpy(pt, -0.15 * t, wn);
                field.f(inside) < 0.0 && [-0.60 * t, 0.60 * t].iter().all(|&z| field.f(axpy(inside, z, sheet_n)) > 0.0)
            };
            if !flat_wall(p, n) || !flat_wall(pb, nb) {
                continue;
            }
            let [bx, by, _] = frame.apply_point(pb);
            if !on_same_loop([bx, by]) {
                continue;
            }
            hits.push((width, mid));
        }
    }

    if hits.is_empty() {
        return;
    }
    let pts: Vec<V3> = hits.iter().map(|h| h.1).collect();
    for g in crate::dfm::geom::cluster(&pts, (2.0 * t).max(1.0)) {
        let &(width, mid) = g.iter().map(|&i| &hits[i]).min_by(|a, b| a.0.total_cmp(&b.0)).expect("non-empty");
        small_cuts.push(diag(
            DfmSeverity::Warning,
            "sheet_narrow_notch",
            &field.name,
            format!("check notches narrower than one thickness ({t:.3} mm)"),
            width,
            t,
            "mm",
            mid,
            format!("Open edge notch at {} is only {width:.3} mm wide, in {t:.3} mm stock. Ask your shop about the kerf and heat at this gap.", fmt_pt(mid)),
            format!("Widen this edge notch or bend relief slot to at least {:.3} mm (1.0 t).", super::repair_mm(t)),
        ));
    }
}
