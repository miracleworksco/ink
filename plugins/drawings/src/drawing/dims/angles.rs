//! General angles between a view's straight edges that are no chamfer's, slot's or pocket's,
//! the arc placed on the air side.

use super::super::{Composer, Placed};
use super::radii::ChamferFeature;
use crate::edges::NONE;
use crate::geom::*;
use crate::text::number;
use std::f64::consts::TAU;

impl Composer {
    /// Dimension clean general angles between non-chamfer, non-slot, non-pocket straight edges
    /// in a single orthographic view, placing the arc on the air side and skipping duplicate
    /// parallel faces.
    // A NaN angle is not skipped as out of range, as `contains` would skip it.
    #[allow(clippy::manual_range_contains)]
    pub(super) fn dimension_view_angles(&mut self, v: &Placed, chamfers: &[ChamferFeature], ext: f64) {
        let view_span = (v.view.hi[0] - v.view.lo[0]).max(v.view.hi[1] - v.view.lo[1]);
        let tol = (3.0 * v.view.h).max((1e-2 * ext).clamp(0.02, 0.15));
        let is_chamfer_line = |a: P, b: P| chamfers.iter().any(|ch| (dist(a, ch.a) <= tol && dist(b, ch.b) <= tol) || (dist(a, ch.b) <= tol && dist(b, ch.a) <= tol));
        let is_cavity_line = |a: P, b: P| {
            let mid = lerp(a, b, 0.5);
            let in_slot = v.view.slots.iter().any(|s| {
                let n = perp(s.axis());
                let along = dot(sub(mid, s.c1), s.axis());
                let cc = dist(s.c1, s.c2);
                along >= -tol && along <= cc + tol && (dot(sub(mid, s.c1), n).abs() - s.r).abs() <= tol
            });
            let in_pocket = v.view.pockets.iter().any(|p| {
                if let Some(prof) = p.profile {
                    return dist(mid, p.centre) <= prof.dia().max(p.width) + tol;
                }
                let vp = perp(p.u);
                let dx = dot(sub(mid, p.centre), p.u).abs();
                let dy = dot(sub(mid, p.centre), vp).abs();
                p.walls().into_iter().any(|(hx, hy)| ((dx - hx).abs() <= tol && dy <= hy + tol) || ((dy - hy).abs() <= tol && dx <= hx + tol))
            });
            in_slot || in_pocket
        };

        let lines: Vec<(P, P, f64)> = v
            .view
            .curves
            .iter()
            .filter(|c| c.visible)
            .filter_map(|c| {
                let Prim::Line { a, b } = c.prim else { return None };
                let l = dist(a, b);
                if l * v.scale < 6.0 || l < 0.08 * view_span {
                    return None;
                }
                if is_chamfer_line(a, b) || is_cavity_line(a, b) {
                    return None;
                }
                Some((a, b, l))
            })
            .collect();
        if lines.len() < 2 {
            return;
        }
        let is_hv = |d: P| d[0].abs() < 0.035 || d[1].abs() < 0.035;
        let is_air = |vp: P| -> bool {
            let scan = &v.view.scan;
            if scan.nx == 0 || scan.ny == 0 {
                return true;
            }
            let ix = ((vp[0] - scan.origin[0]) / scan.pitch[0]).round() as isize;
            let iy = ((vp[1] - scan.origin[1]) / scan.pitch[1]).round() as isize;
            if ix < 0 || ix >= scan.nx as isize || iy < 0 || iy >= scan.ny as isize {
                return true;
            }
            scan.seen[iy as usize * scan.nx + ix as usize] == NONE
        };

        // Candidate general angles: `(hv_ref, min_len, vertex_view, r1, r2, ext1_mm, ext2_mm, ang_deg, angled_dir)`.
        let mut cands: Vec<(bool, f64, P, P, P, f64, f64, f64, P)> = Vec::new();
        for i in 0..lines.len() {
            let (a0, a1, la) = lines[i];
            let ua = unit(sub(a1, a0));
            let ca = Carrier::Line { p: a0, d: ua };
            for j in i + 1..lines.len() {
                let (b0, b1, lb) = lines[j];
                let ub = unit(sub(b1, b0));
                // At least one line must be genuinely non-cardinal, and they must not be
                // parallel (<= 5°) or perpendicular (89°..91°).
                if is_hv(ua) && is_hv(ub) {
                    continue;
                }
                let cos_ab = dot(ua, ub).abs();
                if cos_ab > 5.0_f64.to_radians().cos() || cos_ab < 1.0_f64.to_radians().sin() {
                    continue;
                }
                let cb = Carrier::Line { p: b0, d: ub };
                let Some(vertex) = ca.meet(&cb, lerp(a0, b0, 0.5), 0.0) else { continue };
                let max_gap = (4.0 * v.view.h).max(0.15 * la.min(lb));
                let (near_a, far_a, d1_out) = if dist(vertex, a0) <= dist(vertex, a1) { (a0, a1, ua) } else { (a1, a0, mul(ua, -1.0)) };
                let (near_b, far_b, d2_out) = if dist(vertex, b0) <= dist(vertex, b1) { (b0, b1, ub) } else { (b1, b0, mul(ub, -1.0)) };
                let (gap_a, gap_b) = (dist(vertex, near_a), dist(vertex, near_b));
                if gap_a > max_gap || gap_b > max_gap {
                    continue;
                }
                // Vertex must lie at or behind the nearer endpoint of BOTH segments (true corner
                // or filleted corner, never a mid-segment crossing).
                if dot(sub(near_a, vertex), d1_out) < -tol || dot(sub(near_b, vertex), d2_out) < -tol {
                    continue;
                }
                let (far_dist_a, far_dist_b) = (dot(sub(far_a, vertex), d1_out), dot(sub(far_b, vertex), d2_out));
                if far_dist_a <= 0.5 * la || far_dist_b <= 0.5 * lb {
                    continue;
                }
                let hv_ref = is_hv(d1_out) || is_hv(d2_out);
                let angled_dir = if !is_hv(d1_out) { d1_out } else { d2_out };
                let direct_ang = dot(d1_out, d2_out).clamp(-1.0, 1.0).acos().to_degrees();

                // Extension line starts past the actual visible edge (so we never overdraw a thin
                // DIMENSION line on top of a thick VISIBLE edge), or 2 mm from `vertex` for a
                // virtual extended cardinal ray.
                let ext_a = far_dist_a * v.scale + 1.5;
                let ext_b = far_dist_b * v.scale + 1.5;
                let mut wedges: Vec<(P, P, f64, f64, f64)> = Vec::new();
                if direct_ang > 91.0 && hv_ref {
                    if is_hv(d1_out) {
                        wedges.push((mul(d1_out, -1.0), d2_out, 2.0, ext_b, 180.0 - direct_ang));
                    } else {
                        wedges.push((mul(d2_out, -1.0), d1_out, 2.0, ext_a, 180.0 - direct_ang));
                    }
                }
                wedges.push((d1_out, d2_out, ext_a, ext_b, direct_ang));

                let fillet_clear = gap_a.max(gap_b);
                for (r1, r2, e1, e2, deg) in wedges {
                    if deg < 5.0 || deg > 175.0 || (deg - 90.0).abs() <= 1.0 {
                        continue;
                    }
                    let bis = unit(add(r1, r2));
                    let probe_d = (3.5 * v.view.h).max(fillet_clear + 2.5 * v.view.h).max(0.05 * la.min(lb));
                    if is_air(add(vertex, mul(bis, probe_d))) && is_air(add(vertex, mul(bis, 2.0 * probe_d))) {
                        cands.push((hv_ref, la.min(lb), vertex, r1, r2, e1, e2, deg, angled_dir));
                        break;
                    }
                }
            }
        }
        // Prefer H/V-referenced angles and longer structural edges.
        cands.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));

        let mut placed = 0usize;
        let mut done_dirs: Vec<P> = Vec::new();
        for (_, min_len, vertex_v, r1, r2, e1, e2, deg, angled_dir) in cands {
            if placed >= 2 {
                break;
            }
            if done_dirs.iter().any(|&d| dot(d, angled_dir).abs() >= 1.5_f64.to_radians().cos()) {
                continue;
            }
            let vertex_s = v.at(vertex_v);
            let a_r1 = -r1[1].atan2(r1[0]);
            let a_r2 = -r2[1].atan2(r2[0]);
            let diff = (a_r2 - a_r1 + std::f64::consts::PI).rem_euclid(TAU) - std::f64::consts::PI;
            let (a0, a1, ext_start) = if diff >= 0.0 { (a_r1, a_r1 + diff, [e1, e2]) } else { (a_r2, a_r2 - diff, [e2, e1]) };
            let label = format!("{}\u{b0}", number(deg, 1));
            let base_r = (0.45 * min_len * v.scale).clamp(7.0, 20.0);
            let ok = [base_r, base_r + 5.0, base_r + 10.0, (base_r - 3.0).max(5.5)]
                .into_iter()
                .any(|r_arc| self.try_angular_dimension(vertex_s, a0, a1, r_arc, ext_start, &label, None))
                || [base_r, base_r + 4.5, (base_r - 3.0).max(5.5)].into_iter().any(|r_arc| self.try_angular_dimension(vertex_s, a0, a1, r_arc, ext_start, &label, Some(v)));
            if ok {
                done_dirs.push(angled_dir);
                placed += 1;
            }
        }
    }
}
