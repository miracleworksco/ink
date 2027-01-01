//! Geometry samples collected from depositing moves.

use super::{
    ArcPath, BridgeCheck, CornerRay, GcodeScan, InnerWallCheck, InteriorCheck, Move, WallSample,
};
use crate::contour::{hypot2, signed_turn_rad, turn_angle_rad};
use crate::plan::PathRole;
use crate::verify::bed::in_bed;

impl GcodeScan<'_> {
    pub(super) fn queue_deposition_checks(
        &mut self,
        mv: Move<'_>,
        arc: Option<ArcPath>,
        path_len: f64,
        booked_z: f64,
    ) {
        let Move { nx, ny, .. } = mv;
        let (cur_x, cur_y) = (self.cur_x, self.cur_y);
        // Derive the SDF sample plane directly from the parsed motion Z and layer height
        // (never trusting Z_SAMPLE comments).
        let is_first_layer = (booked_z - self.first_layer_z).abs() < 1e-4;
        let layer_lh = if is_first_layer {
            self.first_layer_lh
        } else {
            self.lh
        };
        let z_s = if is_first_layer && (booked_z - layer_lh).abs() < 1e-4 {
            // Adaptive verification processes individual layers as one-layer
            // plans. Only the layer on the bed gets first-section ownership.
            booked_z - layer_lh + crate::profile::bed_section_mm(layer_lh)
        } else {
            booked_z - 0.5 * layer_lh
        };
        let Some(role) = self.cur_role else {
            return;
        };
        let efc = if self.elephant_foot_mm > 0.0 && is_first_layer {
            self.elephant_foot_mm
        } else {
            0.0
        };
        if matches!(role, PathRole::OuterWall | PathRole::HoleOuterWall) {
            self.wall_move(role, mv, arc, path_len, z_s, efc, is_first_layer);
            let entry = self.layer_outer_segs.entry(z_s.to_bits()).or_default();
            if let Some(arc) = arc {
                let steps = ((path_len / 0.5).ceil() as usize).clamp(2, 32);
                let mut prev = [cur_x, cur_y];
                for s in 1..=steps {
                    let pt = if s == steps {
                        [nx, ny]
                    } else {
                        let frac = s as f64 / steps as f64;
                        let th = arc.angle_at(frac);
                        [arc.cx + arc.r * th.cos(), arc.cy + arc.r * th.sin()]
                    };
                    entry.push((prev, pt));
                    prev = pt;
                }
            } else if path_len > 1e-5 {
                entry.push(([cur_x, cur_y], [nx, ny]));
            }
        } else if matches!(role, PathRole::InnerWall | PathRole::HoleInnerWall) && path_len > 0.0 {
            let outer_offset = efc
                + if role == PathRole::InnerWall {
                    if is_first_layer {
                        -self.first_layer_outer_iso
                    } else {
                        -self.expected_outer_iso
                    }
                } else if is_first_layer {
                    -self.first_layer_hole_iso
                } else {
                    -self.expected_hole_iso
                };
            // Sample the run by arc length. Carry the remainder over G1/G2/G3
            // boundaries, including the many sub-nozzle chords of a curved wall.
            let dx = nx - cur_x;
            let dy = ny - cur_y;
            let mut d = self.inner_next_mm;
            // Bound work on malformed moves far outside the build volume.
            if !path_len.is_finite()
                || !(self.outer_wall_width > 0.)
                || path_len > std::f64::consts::TAU * self.bed[0].hypot(self.bed[1])
            {
                self.inside_bed_bounds = false;
                return;
            }
            while d < path_len {
                let frac = d / path_len;
                let (p, n_out) = if let Some(arc) = arc {
                    let (s, c) = arc.angle_at(frac).sin_cos();
                    (arc.point(c, s), arc.outward_normal(c, s))
                } else {
                    (
                        [cur_x + frac * dx, cur_y + frac * dy],
                        [dy / path_len, -dx / path_len],
                    )
                };
                self.inner_wall_checks.push(InnerWallCheck {
                    p,
                    n_out,
                    z_s,
                    outer_offset,
                });
                d += self.outer_wall_width;
            }
            self.inner_next_mm = d - path_len;
        } else if matches!(
            role,
            PathRole::InternalSolid | PathRole::TopSkin | PathRole::BottomSkin | PathRole::Infill
        ) && arc.is_none()
            && path_len > 1e-4
        {
            let dx = nx - cur_x;
            let dy = ny - cur_y;
            let steps = ((path_len / 1.5).ceil() as usize).clamp(1, 32);
            for s in 0..=steps {
                let frac = s as f64 / steps as f64;
                self.interior_checks.push(InteriorCheck {
                    p: [cur_x + frac * dx, cur_y + frac * dy],
                    z_s,
                });
            }
        } else if role == PathRole::Bridge {
            // On 2+ wall parts, bridge centerlines stay strictly inside the outer wall's inner
            // face (`outer_wall_depth`); on single-wall parts, strictly inside the outer wall
            // centerline (`outer_offset`).
            let outer_clear = if is_first_layer {
                self.first_layer_bridge_outer_clear
            } else {
                self.bridge_outer_clear
            };
            let dx = nx - cur_x;
            let dy = ny - cur_y;
            let steps = ((path_len / 0.5).ceil() as usize).clamp(2, 64);
            for s in 0..=steps {
                let frac = s as f64 / steps as f64;
                self.bridge_checks.push(BridgeCheck {
                    p: [cur_x + frac * dx, cur_y + frac * dy],
                    z_s,
                    outer_clear,
                });
            }
        }
    }

    /// Verify an outer-wall or hole-wall move against the exact SDF offset, `efc` deeper on
    /// layer 0 under elephant-foot compensation.
    #[allow(clippy::too_many_arguments)]
    fn wall_move(
        &mut self,
        role: PathRole,
        mv: Move<'_>,
        arc: Option<ArcPath>,
        path_len: f64,
        z_s: f64,
        efc: f64,
        is_first_layer: bool,
    ) {
        let outer_offset = if is_first_layer {
            -self.first_layer_outer_iso
        } else {
            -self.expected_outer_iso
        };
        let hole_outer_wall_offset = if is_first_layer {
            self.first_layer_plain_outer_offset
        } else {
            self.plain_outer_offset
        };
        let hole_offset = if is_first_layer {
            -self.first_layer_hole_iso
        } else {
            -self.expected_hole_iso
        };
        let bead_offset = efc
            + if role == PathRole::OuterWall {
                self.verified_outer_wall_segs += 1;
                outer_offset
            } else {
                self.verified_hole_wall_segs += 1;
                if arc.is_some() {
                    self.hole_arc_count += 1;
                }
                hole_offset
            };

        let samples_with_normal = self.wall_samples(mv, arc, path_len);
        self.score_wall_samples(
            role,
            samples_with_normal,
            z_s,
            bead_offset,
            hole_outer_wall_offset,
        );
        self.track_outer_corner(role, mv, arc.is_some(), z_s, bead_offset);
    }

    /// Collect `(centerline_pt, outward_unit_normal)` along the parsed G1 or G2/G3 move.
    fn wall_samples(
        &mut self,
        mv: Move<'_>,
        arc: Option<ArcPath>,
        path_len: f64,
    ) -> Vec<([f64; 2], [f64; 2])> {
        let Move { nx, ny, nz, .. } = mv;
        let bed_origin = self.bed_origin;
        let bed = self.bed;
        let (cur_x, cur_y) = (self.cur_x, self.cur_y);
        if let Some(arc) = arc {
            let steps = ((path_len / 0.4).ceil() as usize).clamp(4, 64);
            let mut pts = Vec::with_capacity(steps + 1);
            for s in 0..=steps {
                let frac = s as f64 / steps as f64;
                let th = arc.angle_at(frac);
                let c_th = th.cos();
                let s_th = th.sin();
                let [px, py] = arc.point(c_th, s_th);
                if !in_bed([px, py, nz], bed_origin, bed) {
                    self.inside_bed_bounds = false;
                }
                // For CCW arc (G3), right-hand normal points radially outward (+cos, +sin).
                // For CW arc (G2), right-hand normal points radially inward (-cos, -sin).
                let n_out = arc.outward_normal(c_th, s_th);
                pts.push(([px, py], n_out));
            }
            pts
        } else {
            let dx = nx - cur_x;
            let dy = ny - cur_y;
            let len = dx.hypot(dy);
            let n_out = if len > 1e-12 {
                [dy / len, -dx / len]
            } else {
                [1.0, 0.0]
            };
            let steps = ((path_len / 0.5).ceil() as usize).clamp(2, 64);
            let mut pts = Vec::with_capacity(steps + 1);
            for s in 0..=steps {
                let frac = s as f64 / steps as f64;
                pts.push(([cur_x + frac * dx, cur_y + frac * dy], n_out));
            }
            pts
        }
    }

    /// Queue each wall sample's exact SDF offset check for [`Self::measure`].
    fn score_wall_samples(
        &mut self,
        role: PathRole,
        samples_with_normal: Vec<([f64; 2], [f64; 2])>,
        z_s: f64,
        bead_offset: f64,
        outer_wall_offset: f64,
    ) {
        for (p, n_out) in samples_with_normal {
            let sample = WallSample {
                p,
                n_out,
                z_s,
                bead_offset,
                outer_wall_offset,
            };
            if role == PathRole::OuterWall {
                self.outer_checks.push(sample);
            } else {
                let run_z = self.hole_runs.last().map(|&i| self.hole_checks[i].z_s);
                if run_z.is_none_or(|rz| (rz - z_s).abs() >= 1e-9) {
                    self.hole_runs.push(self.hole_checks.len());
                }
                self.hole_checks.push(sample);
            }
        }
    }

    /// Sharp convex 90-degree mechanical corner check between consecutive OuterWall lines:
    /// Cast an exact 2D ray from corner vertex `pb` along the exact corner miter direction
    /// to the true solid/air surface (`f_3d > 0`) and compare against exact miter length
    /// `hypot(vx, vy)` (catches any grid-rounded/chamfered corner, immune to Z-clamping!).
    fn track_outer_corner(
        &mut self,
        role: PathRole,
        mv: Move<'_>,
        is_arc: bool,
        z_s: f64,
        bead_offset: f64,
    ) {
        let Move { nx, ny, .. } = mv;
        let (cur_x, cur_y) = (self.cur_x, self.cur_y);
        if role == PathRole::OuterWall && !is_arc {
            let seg = ([cur_x, cur_y], [nx, ny], z_s);
            if let Some((pa, pb, pz)) = self.prev_outer_seg
                && (pz - z_s).abs() < 1e-6
                && hypot2(pb, seg.0) < 0.01
            {
                let ang_deg = turn_angle_rad(pa, pb, seg.1).to_degrees();
                let is_convex = signed_turn_rad(pa, pb, seg.1) > 0.0;
                if is_convex && (55.0..=125.0).contains(&ang_deg) {
                    let l1 = hypot2(pa, pb);
                    let l2 = hypot2(seg.0, seg.1);
                    if l1 > 0.5 && l2 > 0.5 {
                        let n1 = [(pb[1] - pa[1]) / l1, -(pb[0] - pa[0]) / l1];
                        let n2 = [(seg.1[1] - seg.0[1]) / l2, -(seg.1[0] - seg.0[0]) / l2];
                        // Solve exact miter offset: v . n1 = bead_offset and v . n2 = bead_offset.
                        let det = n1[0] * n2[1] - n1[1] * n2[0];
                        if det.abs() > 0.1 {
                            let vx = bead_offset * (n2[1] - n1[1]) / det;
                            let vy = bead_offset * (n1[0] - n2[0]) / det;
                            let miter_len = vx.hypot(vy);
                            if miter_len > 1e-6 {
                                self.corner_checks.push(CornerRay {
                                    pb,
                                    dir: [vx / miter_len, vy / miter_len],
                                    z_s,
                                    miter_len,
                                    bead_offset,
                                });
                            }
                        }
                    }
                }
            }
            self.prev_outer_seg = Some(seg);
        } else {
            self.prev_outer_seg = None;
        }
    }
}
