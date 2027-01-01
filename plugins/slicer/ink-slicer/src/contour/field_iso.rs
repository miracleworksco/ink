//! Concentric iso-contours of the exact 2D slice field by 2D Hermite dual contouring.

mod dual;
mod prims;

use super::ContourLoop;
use super::field::{PrimBbox, PrimBvh, SliceField2D, Which};
use super::geom::point_in_loop;
use super::hidden::resolve_hidden;
pub(super) use dual::{CUT_TOL, restore_cut_corners};
use dual::{
    extract_iso_contours_2d_field, extract_iso_contours_2d_field_with_inside, refine_loop_chords_2d,
};
use prims::unit_from;

impl SliceField2D {
    /// Extract exact concentric iso-contours `d_2d(x, y) = level` (typically `level < 0`)
    /// using 1-Lipschitz quadtree pruning + 2D Hermite Dual Contouring (crisp 90° corners!)
    /// + exact projection onto `d_2d = level`.
    ///
    /// Strips of wall region narrower than the `h` grid are re-extracted on finer grids
    /// (`super::hidden`).
    pub fn extract_iso_contours(&self, level: f64, h: f64) -> Vec<ContourLoop> {
        if self.prims.is_empty() {
            return Vec::new();
        }
        let abs_lvl = level.abs();
        let may_cross = |c: [f64; 2], half_diag: f64| -> bool {
            let max_d = half_diag + abs_lvl + 1e-6;
            let Some(d) = self.boundary_distance_within(c, max_d) else {
                return false;
            };
            if d < abs_lvl - half_diag - 1e-6 {
                return false;
            }
            let dc = if self.is_inside_c0(c) { -d } else { d };
            (dc - level).abs() <= half_diag + 1e-6
        };
        let eval_c0 = |p: [f64; 2]| self.eval_c0(p);
        let grad_c0 = |p: [f64; 2]| self.eval_grad_c0(p);
        let eval_in = |p: [f64; 2]| self.eval_c0_known_inside(p);
        let grad_in = |p: [f64; 2]| self.eval_grad_c0_known_inside(p);
        let extract = |lo: [f64; 2], hi: [f64; 2], step: f64, found: &mut Vec<[f64; 2]>| {
            extract_iso_contours_2d_field_with_inside(
                lo,
                hi,
                level,
                step,
                None,
                Some(found),
                may_cross,
                &eval_c0,
                &grad_c0,
                Some((&eval_in, &grad_in)),
            )
        };
        let pad = level.abs() + 2.0 * h;
        let mut hidden = Vec::new();
        let loops = extract(
            [self.blo[0] - pad, self.blo[1] - pad],
            [self.bhi[0] + pad, self.bhi[1] + pad],
            h,
            &mut hidden,
        );
        if hidden.is_empty() {
            return loops;
        }
        resolve_hidden(h, 0.5 * h, loops, hidden, true, |(lo, hi), step, found| {
            let m = 2.0 * step;
            extract([lo[0] - m, lo[1] - m], [hi[0] + m, hi[1] + m], step, found)
        })
    }

    /// Extract exact compensated internal hole contours at `base_level - hole_comp` for the
    /// holes that survive in `raw_holes`. Holes are grouped by their immediately enclosing
    /// `C_0` parent outer loop so nested annuli never interfere with each other while sibling
    /// holes in the same solid region share one exact 1-Lipschitz signed distance field (built
    /// from fitted `PrimGeom` lines and arcs) that naturally handles both close ligaments and
    /// merged inner-wall loops without resurrecting vanished holes.
    pub fn extract_compensated_hole_contours(
        &self,
        raw_holes: &[ContourLoop],
        base_level: f64,
        wall_width: f64,
        hole_comp: f64,
        h: f64,
    ) -> Vec<ContourLoop> {
        if raw_holes.is_empty() || self.c0_loops.is_empty() {
            return Vec::new();
        }
        let n_loops = self.c0_loops.len();
        let mut loop_has_prims = vec![false; n_loops];
        let mut loop_lo = vec![[f64::INFINITY; 2]; n_loops];
        let mut loop_hi = vec![[f64::NEG_INFINITY; 2]; n_loops];
        for pb in &self.prims {
            if pb.loop_id < n_loops {
                loop_has_prims[pb.loop_id] = true;
                pb.extend_grid_bounds(&mut loop_lo[pb.loop_id], &mut loop_hi[pb.loop_id]);
            }
        }

        let outer_ids: Vec<usize> = (0..n_loops)
            .filter(|&id| !self.c0_loops[id].is_hole() && loop_has_prims[id])
            .collect();
        let in_loop = |p: [f64; 2], lid: usize| -> bool {
            p[0] >= loop_lo[lid][0]
                && p[0] <= loop_hi[lid][0]
                && p[1] >= loop_lo[lid][1]
                && p[1] <= loop_hi[lid][1]
                && self.bvh_ray_inside_loop(p, lid)
        };
        let enclosing_outer = |p: [f64; 2]| -> Option<usize> {
            outer_ids
                .iter()
                .copied()
                .filter(|&oid| in_loop(p, oid))
                .min_by(|&a, &b| {
                    self.c0_loops[a]
                        .signed_area
                        .abs()
                        .partial_cmp(&self.c0_loops[b].signed_area.abs())
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        };

        // Match each raw_hole to its enclosing parent outer loop.
        let raw_with_parent: Vec<(&ContourLoop, Option<usize>)> = raw_holes
            .iter()
            .filter(|rh| !rh.pts.is_empty())
            .map(|rh| (rh, enclosing_outer(rh.pts[0])))
            .collect();

        let mut regions: Vec<(Option<usize>, Vec<usize>)> = Vec::new();
        let mut vanished: Vec<(Option<usize>, usize)> = Vec::new();
        for (lid, lp) in self.c0_loops.iter().enumerate() {
            if !lp.is_hole() || lp.pts.is_empty() || !loop_has_prims[lid] {
                continue;
            }
            let rep = lp.pts[0];
            let pid = enclosing_outer(rep);
            let survives = raw_with_parent
                .iter()
                .any(|&(rh, rpid)| rpid == pid && point_in_loop(rep, &rh.pts));
            if !survives {
                vanished.push((pid, lid));
                continue;
            }
            if let Some(entry) = regions.iter_mut().find(|(k, _)| *k == pid) {
                entry.1.push(lid);
            } else {
                regions.push((pid, vec![lid]));
            }
        }
        if regions.is_empty() {
            return Vec::new();
        }

        let base_d = (-base_level).max(0.05);
        let target_d = (base_d + hole_comp).max(0.05);
        let pad = target_d.max(base_d) + 2.0 * h;

        let mut out_loops = Vec::new();
        let mut is_hole_mask = vec![false; n_loops];
        let mut is_nbr_mask = vec![false; n_loops];
        for (parent_id, hole_ids) in regions {
            is_hole_mask.fill(false);
            is_nbr_mask.fill(false);
            for &hid in &hole_ids {
                is_hole_mask[hid] = true;
            }
            let mut has_nbrs = hole_ids.len() > 1;
            for &(pid, lid) in &vanished {
                if pid == parent_id {
                    is_nbr_mask[lid] = true;
                    has_nbrs = true;
                }
            }
            let mut blo = [f64::INFINITY; 2];
            let mut bhi = [f64::NEG_INFINITY; 2];
            let mut roi_boxes: Vec<([f64; 2], [f64; 2])> = Vec::with_capacity(hole_ids.len());
            for &hid in &hole_ids {
                let elo = [loop_lo[hid][0] - pad, loop_lo[hid][1] - pad];
                let ehi = [loop_hi[hid][0] + pad, loop_hi[hid][1] + pad];
                blo[0] = blo[0].min(elo[0]);
                blo[1] = blo[1].min(elo[1]);
                bhi[0] = bhi[0].max(ehi[0]);
                bhi[1] = bhi[1].max(ehi[1]);
                roi_boxes.push((elo, ehi));
            }

            let hole_prims: Vec<PrimBbox> = self
                .prims
                .iter()
                .copied()
                .filter(|pb| pb.is_hole && is_hole_mask[pb.loop_id])
                .collect();
            if hole_prims.is_empty() {
                continue;
            }
            let hole_bvh = PrimBvh::build(&hole_prims);
            let mut per_hole_idx: Vec<Vec<u32>> = vec![Vec::new(); n_loops];
            for (idx, pb) in hole_prims.iter().enumerate() {
                per_hole_idx[pb.loop_id].push(idx as u32);
            }
            let has_vanished_nbr = vanished.iter().any(|&(pid, _)| pid == parent_id);
            let nbr_storage: Option<(Vec<PrimBbox>, PrimBvh)> = if has_nbrs && has_vanished_nbr {
                let prims: Vec<PrimBbox> = self
                    .prims
                    .iter()
                    .copied()
                    .filter(|pb| {
                        pb.is_hole && (is_hole_mask[pb.loop_id] || is_nbr_mask[pb.loop_id])
                    })
                    .collect();
                let bvh = PrimBvh::build(&prims);
                Some((prims, bvh))
            } else {
                None
            };
            let (nbr_prims, nbr_bvh): (&[PrimBbox], &PrimBvh) = match &nbr_storage {
                Some((prims, bvh)) => (prims.as_slice(), bvh),
                None => (hole_prims.as_slice(), &hole_bvh),
            };

            let outer_reach = target_d + base_d + wall_width + 2.0;
            let outer_reach_sq = outer_reach * outer_reach;
            let inner_box_lo = [blo[0] - h, blo[1] - h];
            let inner_box_hi = [bhi[0] + h, bhi[1] + h];
            let mut outer_crosses_box = parent_id.is_none();
            let mut local_outer_prims: Vec<PrimBbox> = Vec::new();
            if let Some(oid) = parent_id {
                let olo = [blo[0] - outer_reach, blo[1] - outer_reach];
                let ohi = [bhi[0] + outer_reach, bhi[1] + outer_reach];
                for &pb in &self.prims {
                    if pb.is_hole || pb.loop_id != oid {
                        continue;
                    }
                    if pb.hi[0] >= inner_box_lo[0]
                        && pb.lo[0] <= inner_box_hi[0]
                        && pb.hi[1] >= inner_box_lo[1]
                        && pb.lo[1] <= inner_box_hi[1]
                    {
                        outer_crosses_box = true;
                    }
                    if pb.hi[0] >= olo[0]
                        && pb.lo[0] <= ohi[0]
                        && pb.hi[1] >= olo[1]
                        && pb.lo[1] <= ohi[1]
                    {
                        local_outer_prims.push(pb);
                    }
                }
            }
            let local_outer_bvh = if local_outer_prims.is_empty() {
                None
            } else {
                Some(PrimBvh::build(&local_outer_prims))
            };

            let in_hole_loop = |p: [f64; 2], lid: usize| -> bool {
                if p[0] < loop_lo[lid][0]
                    || p[0] > loop_hi[lid][0]
                    || p[1] < loop_lo[lid][1]
                    || p[1] > loop_hi[lid][1]
                {
                    return false;
                }
                let idxs = &per_hole_idx[lid];
                if idxs.len() <= 24 {
                    let (px, py) = (p[0], p[1]);
                    let mut inside = false;
                    for &idx in idxs {
                        let pb = &hole_prims[idx as usize];
                        if py >= pb.lo[1] - 1e-12
                            && py <= pb.hi[1] + 1e-12
                            && px <= pb.hi[0] + 1e-12
                            && pb.prim.ray_toggles(px, py)
                        {
                            inside = !inside;
                        }
                    }
                    inside
                } else {
                    hole_bvh.ray_inside_loop(&hole_prims, p, lid)
                }
            };
            let in_parent_loop = |p: [f64; 2], oid: usize| -> bool {
                if !outer_crosses_box
                    && p[0] >= inner_box_lo[0]
                    && p[0] <= inner_box_hi[0]
                    && p[1] >= inner_box_lo[1]
                    && p[1] <= inner_box_hi[1]
                {
                    return true;
                }
                in_loop(p, oid)
            };
            let nearest_parent_loop =
                |p: [f64; 2], oid: usize, max_d2: f64| -> Option<(f64, [f64; 2])> {
                    if max_d2 <= outer_reach_sq
                        && p[0] >= blo[0]
                        && p[0] <= bhi[0]
                        && p[1] >= blo[1]
                        && p[1] <= bhi[1]
                    {
                        return local_outer_bvh.as_ref().and_then(|bvh| {
                            bvh.nearest(&local_outer_prims, p, Which::Outers, &|_| true, max_d2)
                                .map(|(d2, q, _)| (d2, q))
                        });
                    }
                    self.bvh_nearest_outer_loop(p, oid, max_d2)
                };

            let eval_hole_field_from_h1 = |p: [f64; 2], h1_d2: f64, h1_id: usize| -> f64 {
                let d_h1 = h1_d2.sqrt();
                let in_h1 = in_hole_loop(p, h1_id);
                let s_h1 = if in_h1 { -d_h1 } else { d_h1 };

                if hole_comp >= 0.0 {
                    let a_val = base_d - s_h1;
                    let mut b_val = target_d - s_h1;
                    if let Some(oid) = parent_id {
                        let in_out = in_h1 || in_parent_loop(p, oid);
                        if !in_out {
                            if let Some((od2, _)) = nearest_parent_loop(p, oid, f64::INFINITY) {
                                let t_out = -od2.sqrt() - (base_d + wall_width);
                                b_val = b_val.min(t_out);
                            }
                        } else {
                            let max_s_out = b_val + base_d + wall_width;
                            if max_s_out > 0.0 {
                                let max_d2 = max_s_out * max_s_out * (1.0 + 1e-9);
                                if let Some((od2, _)) = nearest_parent_loop(p, oid, max_d2) {
                                    let t_out = od2.sqrt() - (base_d + wall_width);
                                    b_val = b_val.min(t_out);
                                }
                            }
                        }
                    }
                    if has_nbrs && b_val > a_val {
                        let max_h2 = 2.0 * b_val + s_h1 + wall_width;
                        if max_h2 > 0.0 {
                            let max_d2 = max_h2 * max_h2 * (1.0 + 1e-9);
                            if let Some((h2_d2, _, _)) = nbr_bvh.nearest(
                                nbr_prims,
                                p,
                                Which::Holes,
                                &|pb| pb.loop_id != h1_id,
                                max_d2,
                            ) {
                                let t_nbr = 0.5 * (h2_d2.sqrt() - s_h1 - wall_width);
                                b_val = b_val.min(t_nbr);
                            }
                        }
                    }
                    a_val.max(b_val)
                } else {
                    let t_norm = target_d - s_h1;
                    let s_out = if let Some(oid) = parent_id {
                        if let Some((od2, _)) = nearest_parent_loop(p, oid, f64::INFINITY) {
                            let d_o = od2.sqrt();
                            if in_h1 || in_parent_loop(p, oid) {
                                d_o
                            } else {
                                -d_o
                            }
                        } else {
                            f64::INFINITY
                        }
                    } else {
                        f64::INFINITY
                    };
                    s_out.min(t_norm)
                }
            };

            let eval_hole_field = |p: [f64; 2]| -> f64 {
                let Some((h1_d2, _, h1_idx)) =
                    hole_bvh.nearest(&hole_prims, p, Which::Holes, &|_| true, f64::INFINITY)
                else {
                    return -1e6;
                };
                eval_hole_field_from_h1(p, h1_d2, hole_prims[h1_idx].loop_id)
            };

            let eval_and_grad = |p: [f64; 2]| -> (f64, [f64; 2]) {
                let Some((h1_d2, h1_q, h1_idx)) =
                    hole_bvh.nearest(&hole_prims, p, Which::Holes, &|_| true, f64::INFINITY)
                else {
                    return (-1e6, [1.0, 0.0]);
                };
                let h1_id = hole_prims[h1_idx].loop_id;
                let d_h1 = h1_d2.sqrt();
                let u_h1 = unit_from(p, h1_q, d_h1);
                let in_h1 = in_hole_loop(p, h1_id);
                let (s_h1, g_h1) = if in_h1 {
                    (-d_h1, [-u_h1[0], -u_h1[1]])
                } else {
                    (d_h1, u_h1)
                };

                let (val, raw_g) = if hole_comp >= 0.0 {
                    let a_val = base_d - s_h1;
                    let g_norm = [-g_h1[0], -g_h1[1]];
                    let t_norm = target_d - s_h1;
                    let (mut b_val, mut g_b) = (t_norm, g_norm);

                    // Only query outer wall within the exact bound where `t_out < b_val`.
                    if let Some(oid) = parent_id {
                        let in_out = in_h1 || in_parent_loop(p, oid);
                        if !in_out {
                            if let Some((od2, oq)) = nearest_parent_loop(p, oid, f64::INFINITY) {
                                let d_o = od2.sqrt();
                                let s_out = -d_o;
                                let t_out = s_out - (base_d + wall_width);
                                if t_out < b_val {
                                    b_val = t_out;
                                    let u_o = unit_from(p, oq, d_o);
                                    g_b = [-u_o[0], -u_o[1]];
                                }
                            }
                        } else {
                            let max_s_out = b_val + base_d + wall_width;
                            if max_s_out > 0.0 {
                                let max_d2 = max_s_out * max_s_out * (1.0 + 1e-9);
                                if let Some((od2, oq)) = nearest_parent_loop(p, oid, max_d2) {
                                    let d_o = od2.sqrt();
                                    let t_out = d_o - (base_d + wall_width);
                                    if t_out < b_val {
                                        b_val = t_out;
                                        g_b = unit_from(p, oq, d_o);
                                    }
                                }
                            }
                        }
                    }

                    // Only query sibling/vanished holes within the exact bound where `t_nbr < b_val`.
                    if has_nbrs && b_val > a_val {
                        let max_h2 = 2.0 * b_val + s_h1 + wall_width;
                        if max_h2 > 0.0 {
                            let max_d2 = max_h2 * max_h2 * (1.0 + 1e-9);
                            if let Some((h2_d2, h2_q, _)) = nbr_bvh.nearest(
                                nbr_prims,
                                p,
                                Which::Holes,
                                &|pb| pb.loop_id != h1_id,
                                max_d2,
                            ) {
                                let d_h2 = h2_d2.sqrt();
                                let t_nbr = 0.5 * (d_h2 - s_h1 - wall_width);
                                if t_nbr < b_val {
                                    b_val = t_nbr;
                                    let g_h2 = unit_from(p, h2_q, d_h2);
                                    g_b = [0.5 * (g_h2[0] - g_h1[0]), 0.5 * (g_h2[1] - g_h1[1])];
                                }
                            }
                        }
                    }

                    if a_val > b_val {
                        (a_val, g_norm)
                    } else {
                        (b_val, g_b)
                    }
                } else {
                    let t_norm = target_d - s_h1;
                    let (s_out, g_out) = if let Some(oid) = parent_id {
                        if let Some((od2, oq)) = nearest_parent_loop(p, oid, f64::INFINITY) {
                            let d_o = od2.sqrt();
                            let u_o = unit_from(p, oq, d_o);
                            if in_h1 || in_parent_loop(p, oid) {
                                (d_o, u_o)
                            } else {
                                (-d_o, [-u_o[0], -u_o[1]])
                            }
                        } else {
                            (f64::INFINITY, [0.0, 0.0])
                        }
                    } else {
                        (f64::INFINITY, [0.0, 0.0])
                    };
                    if s_out < t_norm {
                        (s_out, g_out)
                    } else {
                        (t_norm, [-g_h1[0], -g_h1[1]])
                    }
                };

                let gl = raw_g[0].hypot(raw_g[1]);
                let n = if gl > 1e-12 {
                    [raw_g[0] / gl, raw_g[1] / gl]
                } else {
                    [1.0, 0.0]
                };
                (val, n)
            };

            let may_cross_hole = |c: [f64; 2], hd: f64| -> bool {
                if hole_comp >= 0.0 {
                    let max_d = target_d + hd + 1e-6;
                    let Some((h1_d2, _, h1_idx)) =
                        hole_bvh.nearest(&hole_prims, c, Which::Holes, &|_| true, max_d * max_d)
                    else {
                        return false;
                    };
                    eval_hole_field_from_h1(c, h1_d2, hole_prims[h1_idx].loop_id).abs() <= hd + 1e-6
                } else {
                    eval_hole_field(c).abs() <= hd + 1e-6
                }
            };

            let mut loops = extract_iso_contours_2d_field(
                blo,
                bhi,
                0.0,
                h,
                Some(&roi_boxes),
                None,
                may_cross_hole,
                eval_hole_field,
                eval_and_grad,
            );
            for lp in &mut loops {
                if lp.is_hole() {
                    refine_loop_chords_2d(lp, &eval_hole_field, &eval_and_grad, 0.0, 0.003);
                    lp.iso_level = base_level - hole_comp;
                }
            }
            out_loops.extend(loops.into_iter().filter(|lp| lp.is_hole()));
        }
        out_loops
    }
}
