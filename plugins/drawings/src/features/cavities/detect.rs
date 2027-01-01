//! Slots, pockets and closed grooves found in a view's fitted curves and certified against the
//! field by probes just inside and just outside their walls and down their interiors, and a
//! slot by a proof that it is air from end to end.

use super::super::RoundKind;
use super::super::rounds::probe;
use super::walls::{MergedArc, Walls, canonical, merge_co_circular_arcs, merge_collinear_lines, segment_coverage};
use super::{CutoutProfile, PocketItem, SlotItem};
use crate::geom::*;
use crate::trace::Tracer;
use crate::view::View;
use std::f64::consts::FRAC_PI_4;

/// The parts a view's curves are of, each seen and then hidden where it has both.
fn parts_seen(view: &View) -> Vec<(u16, bool)> {
    let mut parts: Vec<(u16, bool)> = view.curves.iter().map(|c| (c.part, c.visible)).collect();
    parts.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    parts.dedup();
    parts
}

/// What a wall's station, a point a hair inside it and one a hair outside, says it is (`probe`).
fn probed(tracer: &Tracer, (pin, pout): (P, P), part: u16, least: f64, tol: f64) -> Vec<RoundKind> {
    probe(&tracer.cast(pin), &tracer.cast(pout), part, tracer.cam.d, least, tol)
}

/// A rectangle's long axis, turned one way (`canonical`), and its length and width.
fn major(ux: P, uy: P, len_x: f64, len_y: f64) -> (P, f64, f64) {
    let (u, length, width) = if len_x >= len_y { (ux, len_x, len_y) } else { (uy, len_y, len_x) };
    (canonical(u), length, width)
}

/// Detect and certify all obround/stadium slots in `view` (both axis-aligned and angled,
/// through and blind, near-side and far-side).
pub fn detect_slots(view: &View, tracer: &Tracer, ext: f64) -> Vec<SlotItem> {
    let arc_tol = (1e-3 * ext).max(1e-3);
    let line_tol = (2.0 * view.h).max(1e-3 * ext);
    let probe_tol = 1e-5 * ext;
    let mut out: Vec<SlotItem> = Vec::new();

    for (part, visible) in parts_seen(view) {
        let mut raw_arcs = Vec::new();
        let mut raw_lines = Vec::new();
        for c in &view.curves {
            if c.part != part || c.visible != visible {
                continue;
            }
            match c.prim {
                Prim::Arc { c, r, a0, a1 } if r >= 0.5 * view.h && r <= 0.45 * ext => raw_arcs.push((c, r, a0, a1)),
                Prim::Line { a, b } if dist(a, b) > 1e-6 => raw_lines.push((a, b)),
                _ => {}
            }
        }
        if raw_arcs.len() < 2 || raw_lines.len() < 2 {
            continue;
        }
        let arcs = merge_co_circular_arcs(&raw_arcs, arc_tol);
        let semis: Vec<&MergedArc> = arcs.iter().filter(|a| a.sweep() >= 155.0_f64.to_radians() && a.sweep() <= 205.0_f64.to_radians()).collect();
        if semis.len() < 2 {
            continue;
        }
        let lines = merge_collinear_lines(&raw_lines, line_tol);
        let dir_cos = 15.0_f64.to_radians().cos();

        for i in 0..semis.len() {
            for j in i + 1..semis.len() {
                let (ai, aj) = (semis[i], semis[j]);
                let r = 0.5 * (ai.r + aj.r);
                if (ai.r - aj.r).abs() > (5e-3 * r).max(arc_tol) {
                    continue;
                }
                let cc = dist(ai.c, aj.c);
                if cc < 0.15 * r || cc > ext {
                    continue;
                }
                let u = unit(sub(aj.c, ai.c));
                let n = perp(u);
                let bi = [ai.mid_angle().cos(), ai.mid_angle().sin()];
                let bj = [aj.mid_angle().cos(), aj.mid_angle().sin()];
                if dot(bi, mul(u, -1.0)) < dir_cos || dot(bj, u) < dir_cos {
                    continue;
                }
                let wall_tol = (2.0 * view.h).max(1e-2 * r).max(1e-3 * ext);
                let cov_pos = segment_coverage(&lines, add(ai.c, mul(n, r)), add(aj.c, mul(n, r)), wall_tol);
                let cov_neg = segment_coverage(&lines, sub(ai.c, mul(n, r)), sub(aj.c, mul(n, r)), wall_tol);
                if cov_pos < 0.65 || cov_neg < 0.65 {
                    continue;
                }

                // Certify against the exact 3D SDF field at 6 perimeter stations.
                let mid = lerp(ai.c, aj.c, 0.5);
                let by = (1e-3 * r).max(1e-6 * ext);
                let least = 5.0 * by;
                let (s45, c45) = FRAC_PI_4.sin_cos();
                let stations: [(P, P); 6] = [
                    (add(mid, mul(n, r - by)), add(mid, mul(n, r + by))),
                    (sub(mid, mul(n, r - by)), sub(mid, mul(n, r + by))),
                    (add(ai.c, mul(add(mul(u, -c45), mul(n, s45)), r - by)), add(ai.c, mul(add(mul(u, -c45), mul(n, s45)), r + by))),
                    (add(ai.c, mul(sub(mul(u, -c45), mul(n, s45)), r - by)), add(ai.c, mul(sub(mul(u, -c45), mul(n, s45)), r + by))),
                    (add(aj.c, mul(add(mul(u, c45), mul(n, s45)), r - by)), add(aj.c, mul(add(mul(u, c45), mul(n, s45)), r + by))),
                    (add(aj.c, mul(sub(mul(u, c45), mul(n, s45)), r - by)), add(aj.c, mul(sub(mul(u, c45), mul(n, s45)), r + by))),
                ];
                let probes: Vec<_> = stations.iter().map(|&s| probed(tracer, s, part, least, probe_tol)).collect();
                for walls in Walls::agreed(probes, 5, probe_tol, r) {
                    let (mut from, mut to, near, far) = (walls.from, walls.to, walls.near, walls.far);

                    // Verify slot interior is clear air over `(from, to)` (and refine blind flat floor).
                    let center_hits = tracer.cast(mid);
                    let center_mat = center_hits.material(part);
                    let inner_tol = (5.0 * by).max(1e-3 * ext);
                    if center_mat.iter().any(|&(s0, s1)| s0 < to - inner_tol && s1 > from + inner_tol) {
                        continue;
                    }
                    // Separate vents can share both wall lines and even a buried channel.
                    // Require continuous air along the slot from mid-depth through every open
                    // face, including the uncertainty in the opening depth. Avoid a blind floor.
                    let half = 0.5 * (from + to);
                    let start = if near { from - probe_tol } else { half };
                    let end = if far { to + probe_tol } else { half };
                    if !tracer.air_between(part, ai.c, aj.c, start, end) {
                        continue;
                    }
                    // The floor where it is the slot's own; with none, its walls' feet where they agree.
                    match walls.floor(&center_hits, part, tracer.cam.d, inner_tol, r).filter(|t| walls.rounds_into(*t, &stations, tracer, part, inner_tol, r)) {
                        Some(t) if near => to = t,
                        Some(t) => from = t,
                        None if (walls.deep - if near { to } else { from }).abs() > probe_tol => continue,
                        None => {}
                    }

                    let (c1, c2) = if ai.c[0] < aj.c[0] - 1e-6 || ((ai.c[0] - aj.c[0]).abs() <= 1e-6 && ai.c[1] < aj.c[1]) { (ai.c, aj.c) } else { (aj.c, ai.c) };
                    if out.iter().any(|s| {
                        s.part == part
                            && dist(s.c1, c1) <= arc_tol
                            && dist(s.c2, c2) <= arc_tol
                            && (s.r - r).abs() <= arc_tol
                            && (s.span.0 - from).abs() <= inner_tol
                            && (s.span.1 - to).abs() <= inner_tol
                    }) {
                        continue;
                    }
                    let through = near && far;
                    out.push(SlotItem { c1, c2, r, through, depth: (!through).then_some(to - from), far_side: !near, span: (from, to), visible, part });
                }
            }
        }
    }
    out
}

/// Detect and certify interior prismatic pockets (rectangular and rounded-rectangular cavities,
/// through or blind, near-side or far-side) in `view`.
pub fn detect_pockets(view: &View, tracer: &Tracer, slots: &[SlotItem], ext: f64) -> Vec<PocketItem> {
    let view_w = view.hi[0] - view.lo[0];
    let view_h = view.hi[1] - view.lo[1];
    let line_tol = (2.0 * view.h).max(1e-3 * ext);
    let arc_tol = (1e-3 * ext).max(1e-3);
    let probe_tol = 1e-5 * ext;
    let mut out: Vec<PocketItem> = Vec::new();

    for (part, visible) in parts_seen(view) {
        let mut raw_lines = Vec::new();
        let mut raw_arcs = Vec::new();
        for c in &view.curves {
            if c.part != part || c.visible != visible {
                continue;
            }
            match c.prim {
                Prim::Line { a, b } if dist(a, b) > 1e-6 => raw_lines.push((a, b)),
                Prim::Arc { c, r, a0, a1 } if r >= 0.25 && r <= 0.45 * ext => raw_arcs.push((c, r, a0, a1)),
                _ => {}
            }
        }
        if raw_lines.len() < 4 {
            continue;
        }
        let lines = merge_collinear_lines(&raw_lines, line_tol);
        if lines.len() < 4 {
            continue;
        }
        let arcs = merge_co_circular_arcs(&raw_arcs, arc_tol);
        let corner_arcs: Vec<&MergedArc> = arcs.iter().filter(|a| a.sweep() >= 65.0_f64.to_radians() && a.sweep() <= 115.0_f64.to_radians()).collect();

        // Collect pairs of parallel opposite wall segments: `(u_dir, c_mid, sep, t_lo, t_hi)`.
        let mut pairs: Vec<(P, P, f64, f64, f64)> = Vec::new();
        for i in 0..lines.len() {
            let (a0, a1) = lines[i];
            let la = dist(a0, a1);
            if la < 2.0 * view.h {
                continue;
            }
            let u = canonical(unit(sub(a1, a0)));
            let n = perp(u);
            for j in i + 1..lines.len() {
                let (b0, b1) = lines[j];
                let lb = dist(b0, b1);
                if lb < 2.0 * view.h {
                    continue;
                }
                let ub = unit(sub(b1, b0));
                if cross(u, ub).abs() > 0.02 {
                    continue;
                }
                let sep = dot(sub(b0, a0), n).abs();
                if sep < 2.0 * view.h || sep > 0.99 * view_w.max(view_h) {
                    continue;
                }
                // Check longitudinal alignment along `u`.
                let (ta0, ta1) = (dot(a0, u), dot(a1, u));
                let (ta_lo, ta_hi) = (ta0.min(ta1), ta0.max(ta1));
                let (tb0, tb1) = (dot(b0, u), dot(b1, u));
                let (tb_lo, tb_hi) = (tb0.min(tb1), tb0.max(tb1));
                let ov = (ta_hi.min(tb_hi) - ta_lo.max(tb_lo)).max(0.0);
                let max_l = la.max(lb);
                if ov < 0.85 * max_l {
                    continue;
                }
                let mid_a = lerp(a0, a1, 0.5);
                let mid_b = lerp(b0, b1, 0.5);
                let mid = lerp(mid_a, mid_b, 0.5);
                let span_lo = ta_lo.max(tb_lo);
                let span_hi = ta_hi.min(tb_hi);
                pairs.push((u, mid, sep, span_lo, span_hi));
            }
        }

        // Pair orthogonal parallel-wall pairs to form closed rectangular / rounded-rectangular loops.
        let corner_tol = (3.0 * view.h).max((1e-2 * ext).min(0.15));
        let mut loops: Vec<Loop> = Vec::new();
        for i in 0..pairs.len() {
            let (ux, mid_x, sep_y, tx_lo, tx_hi) = pairs[i];
            let seg_x = tx_hi - tx_lo;
            for j in i + 1..pairs.len() {
                let (uy, mid_y, sep_x, ty_lo, ty_hi) = pairs[j];
                if dot(ux, uy).abs() > 0.02 {
                    continue;
                }
                let seg_y = ty_hi - ty_lo;
                // The rectangle's exact centre along `ux` comes from pair `j`'s walls (which are
                // perpendicular to `ux`), and along `uy` from pair `i`'s walls!
                let cx = dot(mid_y, ux);
                let cy = dot(mid_x, uy);
                let centre = add(mul(ux, cx), mul(uy, cy));
                // Check both pairs actually bracket this same rectangle!
                let x_wall_mid = 0.5 * (tx_lo + tx_hi);
                let y_wall_mid = 0.5 * (ty_lo + ty_hi);
                if (x_wall_mid - cx).abs() > corner_tol || (y_wall_mid - cy).abs() > corner_tol {
                    continue;
                }
                // Full extents: `sep_x` along `ux`, `sep_y` along `uy`.
                let (len_x, len_y) = (sep_x, sep_y);
                let min_side = len_x.min(len_y);
                if min_side < 2.5 * view.h {
                    continue;
                }
                // Reject the view's outer silhouette box.
                let (ext_u, ext_v) = if ux[0].abs() > 0.98 { (view_w, view_h) } else { (view_h, view_w) };
                if (ux[0].abs() > 0.98 || ux[1].abs() > 0.98) && len_x >= 0.97 * ext_u && len_y >= 0.97 * ext_v {
                    continue;
                }
                // A slot owns this centre: no pocket here, but a groove may be round it.
                let slot_owned = slots.iter().any(|s| s.part == part && dist(s.centre(), centre) <= corner_tol);

                // Determine whether corners are sharp (`corner_r = 0`) or rounded (`corner_r > 0`).
                let dx_gap = 0.5 * (len_x - seg_x);
                let dy_gap = 0.5 * (len_y - seg_y);
                let corner_r = if dx_gap.abs() <= corner_tol && dy_gap.abs() <= corner_tol {
                    0.0
                } else if dx_gap > corner_tol && dy_gap > corner_tol && (dx_gap - dy_gap).abs() <= corner_tol && dx_gap < 0.48 * min_side {
                    let rc_est = 0.5 * (dx_gap + dy_gap);
                    // Verify 4 quarter-circle corner arcs of radius `rc_est`.
                    let mut matched_r = Vec::new();
                    for sx in [-1.0_f64, 1.0] {
                        for sy in [-1.0_f64, 1.0] {
                            let arc_c = add(centre, add(mul(ux, sx * (0.5 * len_x - rc_est)), mul(uy, sy * (0.5 * len_y - rc_est))));
                            if let Some(a) = corner_arcs.iter().find(|a| dist(a.c, arc_c) <= corner_tol && (a.r - rc_est).abs() <= corner_tol) {
                                matched_r.push(a.r);
                            }
                        }
                    }
                    if matched_r.len() < 4 {
                        continue;
                    }
                    matched_r.iter().sum::<f64>() / 4.0
                } else {
                    continue;
                };
                loops.push(Loop { centre, ux, uy, len_x, len_y, corner_r });
                if slot_owned {
                    continue;
                }

                // Certify against the exact 3D SDF field at all 4 wall midpoints!
                let (hx, hy) = (0.5 * len_x, 0.5 * len_y);
                let by = (1e-3 * min_side).max(1e-6 * ext);
                let least = 5.0 * by;
                // Each wall is read at its middle and two thirds of the way out either way, for openings
                // through it (a connector's, to the rim) leave less wall or none: the tallest reading is the cavity.
                let read = |f: f64| {
                    let sides = [(ux, hx, hy), (mul(ux, -1.0), hx, hy), (uy, hy, hx), (mul(uy, -1.0), hy, hx)];
                    let stations: [(P, P); 4] = sides.map(|(out, half, along)| [half - by, half + by].map(|d| add(centre, add(mul(out, d), mul(perp(out), f * along)))).into());
                    let found = Walls::agreed(stations.iter().map(|&s| probed(tracer, s, part, least, probe_tol)).collect(), 4, probe_tol, 0.5 * min_side);
                    (stations, found.iter().map(|w| w.to - w.from).sum::<f64>(), found)
                };
                let middle = read(0.0);
                let shorter = middle.1;
                let (stations, tall, found) = [2.0 / 3.0, -2.0 / 3.0].map(read).into_iter().fold(middle, |a, b| if b.1 > a.1 + probe_tol { b } else { a });
                let beside = tall > shorter;
                for walls in found {
                    let (mut from, mut to, near, far) = (walls.from, walls.to, walls.near, walls.far);

                    // Verify recessed flat floor (for blind pockets) or open air (for through cutouts)
                    // down rays at the middle and half way to each wall and corner: nine, so a hole
                    // through the floor at the middle (a port into a channel) leaves the floor
                    // enough rays.
                    let inner_tol = (5.0 * by).max(1e-3 * ext);
                    let samples: Vec<P> =
                        [0.0, 0.25, -0.25].into_iter().flat_map(|fx| [0.0, 0.25, -0.25].map(|fy| add(centre, add(mul(ux, fx * len_x), mul(uy, fy * len_y))))).collect();
                    let mut air_ok = 0usize;
                    let mut floor_ts = Vec::new();
                    let mut columns = Vec::new();
                    for &sp in &samples {
                        let hits = tracer.cast(sp);
                        let mat = hits.material(part);
                        if !mat.iter().any(|&(s0, s1)| s0 < to - inner_tol && s1 > from + inner_tol) {
                            air_ok += 1;
                        }
                        floor_ts.push(walls.floor(&hits, part, tracer.cam.d, inner_tol, 0.5 * min_side));
                        columns.push(mat);
                    }
                    if 2 * air_ok <= samples.len() {
                        continue;
                    }
                    let through = near && far;
                    if !through {
                        // One flat floor, met by at least 3 rays and by most of those that meet any
                        // material where it lies: a ray with air through the floor's level is a hole
                        // through the floor, which says nothing against it.
                        let met = |t: f64| floor_ts.iter().flatten().filter(|o| (*o - t).abs() <= probe_tol).copied().collect::<Vec<f64>>();
                        let pierced = |t: f64| columns.iter().filter(|mat| !mat.iter().any(|&(s0, s1)| s0 < t + inner_tol && s1 > t - inner_tol)).count();
                        let Some(floor) = floor_ts.iter().flatten().map(|t| met(*t)).filter(|l| l.len() >= 3).find(|l| 2 * l.len() > samples.len() - pierced(l[0])) else {
                            continue;
                        };
                        let floor = floor.iter().sum::<f64>() / floor.len() as f64;
                        if !walls.rounds_into(floor, &stations, tracer, part, inner_tol, 0.5 * min_side) {
                            continue;
                        }
                        if near {
                            to = floor;
                        } else {
                            from = floor;
                        }
                    }

                    let (u, length, width) = major(ux, uy, len_x, len_y);
                    if out.iter().any(|p| {
                        p.part == part
                            && dist(p.centre, centre) <= corner_tol
                            && (p.length - length).abs() <= corner_tol
                            && (p.width - width).abs() <= corner_tol
                            && (p.span.0 - from).abs() <= inner_tol
                            && (p.span.1 - to).abs() <= inner_tol
                    }) {
                        continue;
                    }
                    out.push(PocketItem {
                        centre,
                        u,
                        length,
                        width,
                        corner_r,
                        through,
                        depth: (!through).then_some(to - from),
                        far_side: !near,
                        span: (from, to),
                        visible,
                        part,
                        broken: beside,
                        ring: None,
                        profile: None,
                    });
                }
            }
        }
        // Closed grooves: a loop round a smaller one about its centre, an even width from it. A
        // groove is its outline's callout: a pocket of that outline (its floor read past an
        // island narrow enough for most rays to miss) gives way to it.
        for o in &loops {
            for i in &loops {
                let Some(item) = groove(o, i, view, tracer, part, visible, corner_tol, ext) else { continue };
                let outline = |p: &PocketItem| {
                    p.part == part && dist(p.centre, item.centre) <= corner_tol && (p.length - item.length).abs() <= corner_tol && (p.width - item.width).abs() <= corner_tol
                };
                if !out.iter().any(|p| p.ring.is_some() && outline(p)) {
                    out.retain(|p| !outline(p));
                    out.push(item);
                }
            }
        }
    }
    detect_panel_cutouts(view, tracer, slots, ext, &mut out);
    out
}

/// Detect and certify D-flat, double-D, and keyed circular panel cutouts in `view` against the
/// exact 3D SDF field (e.g., USB-C / barrel-jack D-flats, BNC double-Ds, and 22 mm keyed E-stop
/// cutouts).
fn detect_panel_cutouts(view: &View, tracer: &Tracer, slots: &[SlotItem], ext: f64, out: &mut Vec<PocketItem>) {
    use std::f64::consts::TAU;
    let arc_tol = (1e-3 * ext).max(1e-3);
    let line_tol = (2.0 * view.h).max(1e-3 * ext);
    let probe_tol = 1e-5 * ext;

    for (part, visible) in parts_seen(view) {
        let mut raw_arcs = Vec::new();
        let mut raw_lines = Vec::new();
        for c in &view.curves {
            if c.part != part || c.visible != visible {
                continue;
            }
            match c.prim {
                Prim::Arc { c, r, a0, a1 } if r >= 0.5 * view.h && r <= 0.45 * ext => raw_arcs.push((c, r, a0, a1)),
                Prim::Line { a, b } if dist(a, b) > 1e-6 => raw_lines.push((a, b)),
                _ => {}
            }
        }
        if raw_arcs.is_empty() || raw_lines.is_empty() {
            continue;
        }
        let arcs = merge_co_circular_arcs(&raw_arcs, arc_tol);
        let lines = merge_collinear_lines(&raw_lines, line_tol);
        // A cutout already found there, or this arc's own circle certified whole. A round of
        // another radius about the same centre owns nothing: a hub's keyed bore is concentric
        // with the hub's rim, and was left without a callout for it.
        let owned = |c: P, r: f64, out: &[PocketItem]| {
            slots.iter().any(|s| s.part == part && dist(s.centre(), c) <= line_tol)
                || out.iter().any(|p| p.part == part && dist(p.centre, c) <= line_tol)
                || view.rounds.iter().any(|rd| rd.part == part && dist(rd.c, c) <= arc_tol && (rd.r - r).abs() <= arc_tol)
        };

        // Helper to certify a candidate cutout's perimeter stations and interior air/floor.
        let certify = |stations: &[(P, P)], need: usize, r: f64, air_pts: &[P]| -> Option<(f64, f64, bool, bool)> {
            let by = (1e-3 * r).max(1e-6 * ext);
            let least = 5.0 * by;
            let probes: Vec<_> = stations.iter().map(|&s| probed(tracer, s, part, least, probe_tol)).collect();
            for walls in Walls::agreed(probes, need, probe_tol, r) {
                let (mut from, mut to, near, far) = (walls.from, walls.to, walls.near, walls.far);
                let inner_tol = (5.0 * by).max(1e-3 * ext);
                let mut air_ok = true;
                let mut floor_ts = Vec::new();
                for &ap in air_pts {
                    let hits = tracer.cast(ap);
                    if hits.material(part).iter().any(|&(s0, s1)| s0 < to - inner_tol && s1 > from + inner_tol) {
                        air_ok = false;
                        break;
                    }
                    if let Some(f) = walls.floor(&hits, part, tracer.cam.d, inner_tol, r) {
                        floor_ts.push(f);
                    }
                }
                if !air_ok {
                    continue;
                }
                if !(near && far) {
                    let Some(&f0) = floor_ts.first() else { continue };
                    if !floor_ts.iter().all(|f| (*f - f0).abs() <= probe_tol) || !walls.rounds_into(f0, stations, tracer, part, inner_tol, r) {
                        continue;
                    }
                    if near {
                        to = f0;
                    } else {
                        from = f0;
                    }
                }
                return Some((from, to, near, far));
            }
            None
        };

        // 1. Single D-flat and Keyed circular cutouts (one major arc > 180°).
        for arc in &arcs {
            let sweep = arc.sweep();
            if sweep < 185.0_f64.to_radians() || sweep > 355.0_f64.to_radians() || owned(arc.c, arc.r, out) {
                continue;
            }
            let (c, r) = (arc.c, arc.r);
            let (a0, a1) = arc.ends();
            let p0 = polar(c, r, a0);
            let p1 = polar(c, r, a1);
            let chord = dist(p0, p1);
            if chord < 1.5 * view.h {
                continue;
            }
            let gap_mid = a1 + 0.5 * (TAU - sweep);
            let u = [gap_mid.cos(), gap_mid.sin()];
            let side = perp(u);
            let d_chord = 0.5 * (dot(sub(p0, c), u) + dot(sub(p1, c), u));
            let by = (1e-3 * r).max(1e-6 * ext);
            let arc_stations = |frac: f64| {
                let ang = a0 + frac * sweep;
                (polar(c, r - by, ang), polar(c, r + by, ang))
            };

            // 1a. D-flat: straight chord closing `p0..p1`.
            let chord_tol = (2.5 * view.h).max(1e-2 * r).max(arc_tol);
            if d_chord > 0.05 * r && d_chord < 0.99 * r && segment_coverage(&lines, p0, p1, chord_tol) >= 0.70 {
                let flat_mid = add(c, mul(u, d_chord));
                let stations = [
                    arc_stations(0.25),
                    arc_stations(0.50),
                    arc_stations(0.75),
                    (add(add(flat_mid, mul(side, 0.25 * chord)), mul(u, -by)), add(add(flat_mid, mul(side, 0.25 * chord)), mul(u, by))),
                    (add(sub(flat_mid, mul(side, 0.25 * chord)), mul(u, -by)), add(sub(flat_mid, mul(side, 0.25 * chord)), mul(u, by))),
                ];
                if let Some((from, to, near, far)) = certify(&stations, 4, r, &[c]) {
                    let through = near && far;
                    let dia = 2.0 * r;
                    let across_flat = r + d_chord;
                    out.push(PocketItem {
                        centre: c,
                        u,
                        length: dia,
                        width: across_flat,
                        corner_r: 0.0,
                        through,
                        depth: (!through).then_some(to - from),
                        far_side: !near,
                        span: (from, to),
                        visible,
                        part,
                        broken: false,
                        ring: None,
                        profile: Some(CutoutProfile::DFlat { dia, across_flat }),
                    });
                    continue;
                }
            }

            // 1b. Keyed circular cutout: two parallel side walls along `u` extending radially
            //     outward from `p0, p1` to a perpendicular end wall at `d_key > r`.
            if sweep < 240.0_f64.to_radians() || chord > 1.2 * r {
                continue;
            }
            let half_k = 0.5 * chord;
            let wall_tol = (2.5 * view.h).max(1.5e-2 * r).max(arc_tol);
            let mut pos_wall: Option<(f64, f64, f64)> = None; // (t_min, t_max, s_off)
            let mut neg_wall: Option<(f64, f64, f64)> = None;
            for &(la, lb) in &lines {
                let d_line = unit(sub(lb, la));
                if cross(d_line, u).abs() > 0.03 {
                    continue;
                }
                let sa = dot(sub(la, c), side);
                let sb = dot(sub(lb, c), side);
                let s_off = 0.5 * (sa + sb);
                let (t0, t1) = (dot(sub(la, c), u), dot(sub(lb, c), u));
                let (t_lo, t_hi) = (t0.min(t1), t0.max(t1));
                if t_hi <= r + view.h || t_lo > r + wall_tol {
                    continue;
                }
                if (s_off - half_k).abs() <= wall_tol && pos_wall.is_none_or(|w| t_hi - t_lo > w.1 - w.0) {
                    pos_wall = Some((t_lo, t_hi, s_off));
                } else if (s_off + half_k).abs() <= wall_tol && neg_wall.is_none_or(|w| t_hi - t_lo > w.1 - w.0) {
                    neg_wall = Some((t_lo, t_hi, s_off));
                }
            }
            let (Some(pw), Some(nw)) = (pos_wall, neg_wall) else { continue };
            let key_w = pw.2 - nw.2;
            let side_max = pw.1.max(nw.1);
            // Find the closing end wall perpendicular to `u` at `d_key >= side_max - wall_tol`.
            let end_wall = lines
                .iter()
                .filter_map(|&(la, lb)| {
                    let d_line = unit(sub(lb, la));
                    if dot(d_line, u).abs() > 0.03 {
                        return None;
                    }
                    let d_key = 0.5 * (dot(sub(la, c), u) + dot(sub(lb, c), u));
                    if d_key <= r + 0.5 * view.h || d_key < side_max - wall_tol || d_key > side_max + 0.65 * key_w + wall_tol {
                        return None;
                    }
                    let (sa, sb) = (dot(sub(la, c), side), dot(sub(lb, c), side));
                    let (s_lo, s_hi) = (sa.min(sb), sa.max(sb));
                    let len = s_hi - s_lo;
                    if len < 0.25 * key_w || (0.5 * (s_lo + s_hi)).abs() > wall_tol || s_lo < nw.2 - wall_tol || s_hi > pw.2 + wall_tol {
                        return None;
                    }
                    Some(d_key)
                })
                .min_by(|a, b| (a - side_max).abs().total_cmp(&(b - side_max).abs()));
            let Some(d_key) = end_wall else { continue };
            let t_mid_p = 0.5 * (pw.0.max(d_chord) + pw.1);
            let t_mid_n = 0.5 * (nw.0.max(d_chord) + nw.1);
            let p_pos = add(c, add(mul(u, t_mid_p), mul(side, pw.2)));
            let p_neg = add(c, add(mul(u, t_mid_n), mul(side, nw.2)));
            let p_end = add(c, mul(u, d_key));
            let stations = [
                arc_stations(0.25),
                arc_stations(0.50),
                arc_stations(0.75),
                (sub(p_pos, mul(side, by)), add(p_pos, mul(side, by))),
                (add(p_neg, mul(side, by)), sub(p_neg, mul(side, by))),
                (sub(p_end, mul(u, by)), add(p_end, mul(u, by))),
            ];
            let key_air = add(c, mul(u, 0.5 * (d_chord + d_key)));
            if let Some((from, to, near, far)) = certify(&stations, 5, r, &[c, key_air]) {
                let through = near && far;
                let dia = 2.0 * r;
                let overall_height = r + d_key;
                out.push(PocketItem {
                    centre: c,
                    u,
                    length: dia,
                    width: overall_height,
                    corner_r: 0.0,
                    through,
                    depth: (!through).then_some(to - from),
                    far_side: !near,
                    span: (from, to),
                    visible,
                    part,
                    broken: false,
                    ring: None,
                    profile: Some(CutoutProfile::Keyed { dia, key_width: key_w, overall_height }),
                });
            }
        }

        // 2. Double-D cutouts (two opposite co-circular arcs joined by two parallel flats).
        for i in 0..arcs.len() {
            let ai = &arcs[i];
            if ai.sweep() < 40.0_f64.to_radians() || ai.sweep() > 175.0_f64.to_radians() || owned(ai.c, ai.r, out) {
                continue;
            }
            for j in i + 1..arcs.len() {
                let aj = &arcs[j];
                if dist(ai.c, aj.c) > arc_tol || (ai.r - aj.r).abs() > arc_tol || (ai.sweep() - aj.sweep()).abs() > 5.0_f64.to_radians() {
                    continue;
                }
                let mid_diff = (aj.mid_angle() - ai.mid_angle() - std::f64::consts::PI).rem_euclid(TAU);
                if mid_diff.min(TAU - mid_diff) > 5.0_f64.to_radians() {
                    continue;
                }
                let (c, r) = (lerp(ai.c, aj.c, 0.5), 0.5 * (ai.r + aj.r));
                let (i0, i1) = ai.ends();
                let (j0, j1) = aj.ends();
                let (pi0, pi1, pj0, pj1) = (polar(c, r, i0), polar(c, r, i1), polar(c, r, j0), polar(c, r, j1));
                let chord_tol = (2.5 * view.h).max(1e-2 * r).max(arc_tol);
                let (f1, f2) = if segment_coverage(&lines, pi1, pj0, chord_tol) >= 0.70 && segment_coverage(&lines, pj1, pi0, chord_tol) >= 0.70 {
                    ((pi1, pj0), (pj1, pi0))
                } else {
                    continue;
                };
                let u_arc = [ai.mid_angle().cos(), ai.mid_angle().sin()];
                let u = perp(u_arc);
                let d1 = dot(sub(f1.0, c), u).abs();
                let d2 = dot(sub(f2.0, c), u).abs();
                if (d1 - d2).abs() > chord_tol || d1 <= 0.1 * r || d1 >= 0.99 * r {
                    continue;
                }
                let by = (1e-3 * r).max(1e-6 * ext);
                let m1 = lerp(f1.0, f1.1, 0.5);
                let m2 = lerp(f2.0, f2.1, 0.5);
                let n1 = unit(sub(m1, c));
                let n2 = unit(sub(m2, c));
                let stations = [
                    (polar(c, r - by, ai.mid_angle()), polar(c, r + by, ai.mid_angle())),
                    (polar(c, r - by, aj.mid_angle()), polar(c, r + by, aj.mid_angle())),
                    (sub(m1, mul(n1, by)), add(m1, mul(n1, by))),
                    (sub(m2, mul(n2, by)), add(m2, mul(n2, by))),
                ];
                if let Some((from, to, near, far)) = certify(&stations, 4, r, &[c]) {
                    let through = near && far;
                    let dia = 2.0 * r;
                    let across_flats = d1 + d2;
                    out.push(PocketItem {
                        centre: c,
                        u: canonical(u),
                        length: dia,
                        width: across_flats,
                        corner_r: 0.0,
                        through,
                        depth: (!through).then_some(to - from),
                        far_side: !near,
                        span: (from, to),
                        visible,
                        part,
                        broken: false,
                        ring: None,
                        profile: Some(CutoutProfile::DoubleD { dia, across_flats }),
                    });
                    break;
                }
            }
        }
    }
}

/// A closed rectangular or rounded-rectangular outline found in a view's lines and arcs.
#[derive(Clone, Copy, Debug)]
struct Loop {
    centre: P,
    ux: P,
    uy: P,
    len_x: f64,
    len_y: f64,
    corner_r: f64,
}

/// The closed groove between loop `o` and loop `i` inside it, about one centre an even width
/// apart, as the field reads it: `o`'s walls a blind hole's, `i`'s an island's standing from the
/// groove's floor to the face it opens on (so no boss in a pocket, nor a step down within one),
/// and a flat floor down the groove's middle that its outer walls run into.
fn groove(o: &Loop, i: &Loop, view: &View, tracer: &Tracer, part: u16, visible: bool, corner_tol: f64, ext: f64) -> Option<PocketItem> {
    if dist(o.centre, i.centre) > corner_tol {
        return None;
    }
    let (ilx, ily) = if dot(o.ux, i.ux).abs() >= 0.999 {
        (i.len_x, i.len_y)
    } else if dot(o.ux, i.uy).abs() >= 0.999 {
        (i.len_y, i.len_x)
    } else {
        return None;
    };
    let (gx, gy) = (0.5 * (o.len_x - ilx), 0.5 * (o.len_y - ily));
    let ring = 0.5 * (gx + gy);
    if gx.min(gy) < 2.0 * view.h || (gx - gy).abs() > corner_tol {
        return None;
    }
    let probe_tol = 1e-5 * ext;
    let by = (1e-3 * ring).max(1e-6 * ext);
    let least = 5.0 * by;
    // Each wall's midpoint at half sizes `(hx, hy)`, a hair inside it and a hair outside.
    let stations = |hx: f64, hy: f64| -> [(P, P); 4] {
        let at = |d: P, h: f64| (add(o.centre, mul(d, h - by)), add(o.centre, mul(d, h + by)));
        [at(o.ux, hx), at(mul(o.ux, -1.0), hx), at(o.uy, hy), at(mul(o.uy, -1.0), hy)]
    };
    let outer = stations(0.5 * o.len_x, 0.5 * o.len_y);
    let probes: Vec<_> = outer.iter().map(|&s| probed(tracer, s, part, least, probe_tol)).collect();
    let walls = Walls::agreed(probes, 4, probe_tol, 0.5 * ring).into_iter().next()?;
    let (near, far) = (walls.near, walls.far);
    if near == far {
        return None;
    }
    let opening = if near { walls.from } else { walls.to };
    // The island's walls: material a hair inside them standing from the face to the floor.
    let island = stations(0.5 * ilx, 0.5 * ily);
    let stands = island.iter().all(|&s| match probed(tracer, s, part, least, probe_tol)[0] {
        RoundKind::Boss { from, to } => {
            let (face, foot) = if near { (from, to) } else { (to, from) };
            (face - opening).abs() <= probe_tol && (foot - walls.deep).abs() <= 0.5 * ring
        }
        _ => false,
    });
    if !stands {
        return None;
    }
    // Its floor, down the middle of the groove at each wall.
    let middle = stations(0.5 * o.len_x - 0.5 * ring, 0.5 * o.len_y - 0.5 * ring);
    let inner_tol = (5.0 * by).max(1e-3 * ext);
    let floors: Vec<f64> = middle
        .iter()
        .filter_map(|&(p, _)| {
            let hits = tracer.cast(p);
            let clear = !hits.material(part).iter().any(|&(s0, s1)| s0 < walls.to - inner_tol && s1 > walls.from + inner_tol);
            walls.floor(&hits, part, tracer.cam.d, inner_tol, 0.5 * ring).filter(|_| clear)
        })
        .collect();
    let floor = floors.iter().copied().find(|t| floors.iter().filter(|o| (*o - t).abs() <= probe_tol).count() >= 3)?;
    if !walls.rounds_into(floor, &outer, tracer, part, inner_tol, 0.5 * ring) {
        return None;
    }
    let span = if near { (opening, floor) } else { (floor, opening) };
    let (u, length, width) = major(o.ux, o.uy, o.len_x, o.len_y);
    Some(PocketItem {
        centre: o.centre,
        u,
        length,
        width,
        corner_r: o.corner_r,
        through: false,
        depth: Some(span.1 - span.0),
        far_side: !near,
        span,
        visible,
        part,
        broken: false,
        ring: Some(ring),
        profile: None,
    })
}
