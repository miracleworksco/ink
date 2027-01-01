//! A tool's exact envelope in the tool frame, and how it comes off the fastener.

use super::builder::Builder;
use super::{HexKeyArm, ToolSpec};
use crate::scene::LocalShape;
use ink_core::V3;

impl ToolSpec {
    /// The tool's solid in the tool frame, grown by `grow_mm` on every side (holes shrink by
    /// it), so that a grown tool touching nothing is a tool with `grow_mm` to spare. `flipped`
    /// is the open-end wrench the other way up.
    pub fn envelope(&self, grow_mm: f64, flipped: bool) -> Result<ToolEnvelope, String> {
        self.validate()?;
        if !(grow_mm.is_finite() && grow_mm >= 0.0) {
            return Err(format!("envelope growth must be finite and >= 0, got {grow_mm}"));
        }
        let mut b = Builder::new(grow_mm);
        let mut withdraw_dir = [0.0, 0.0, 1.0];
        let mut reindex_mm = None;
        let mut flip_info = None;
        match self {
            Self::HexLKey(k) => {
                // The hex bar swept about its own axis: its circle across corners.
                let r = k.af_mm / 3.0_f64.sqrt();
                let (engaged, handle) = match k.engaged_arm {
                    HexKeyArm::Short => (k.short_arm_mm, k.long_arm_mm),
                    HexKeyArm::Long => (k.long_arm_mm, k.short_arm_mm),
                };
                // Center the horizontal arm on the catalog hex-bar centerline (`engaged - depth - af/2`)
                // so the circumscribed cylinder of radius `r = af / sqrt(3)` bounds both flat-on-top
                // hex bars and rounded ISO 2936 bends with inside radius up to `af_mm`.
                let bend = engaged - k.engagement_depth_mm - 0.5 * k.af_mm;
                b.cylinder([0.0, 0.0, -k.engagement_depth_mm], [0.0, 0.0, bend], r);
                b.cylinder([-r, 0.0, bend], [handle - r, 0.0, bend], r);
                let r_in = k.af_mm.min(engaged - 0.5 * k.af_mm - r).min(handle - 2.0 * r).max(0.0);
                b.inner_elbow_xz(bend, r, r_in);
                reindex_mm = Some(k.engagement_depth_mm + 1.0);
            }
            Self::Screwdriver(s) => {
                let top = s.shaft_len_mm - s.engagement_depth_mm;
                if (s.shaft_dia_mm - s.handle_dia_mm).abs() <= 1e-9 {
                    b.cylinder([0.0, 0.0, -s.engagement_depth_mm], [0.0, 0.0, top + s.handle_len_mm], 0.5 * s.shaft_dia_mm);
                } else {
                    b.cylinder([0.0, 0.0, -s.engagement_depth_mm], [0.0, 0.0, top], 0.5 * s.shaft_dia_mm);
                    b.cylinder([0.0, 0.0, top], [0.0, 0.0, top + s.handle_len_mm], 0.5 * s.handle_dia_mm);
                }
                if s.cavity_dia_mm > 0.0 && s.cavity_depth_mm > 0.0 {
                    let face = -s.engagement_depth_mm;
                    b.cut_cylinder([0.0, 0.0, face - 1.0 - grow_mm], [0.0, 0.0, face + s.cavity_depth_mm - grow_mm], 0.5 * s.cavity_dia_mm - grow_mm);
                }
            }
            Self::SocketRatchet(s) => {
                let face = -s.engagement_depth_mm;
                let (step, top) = (face + s.socket_nose_len_mm, face + s.socket_len_mm);
                if s.socket_nose_len_mm > 0.0 {
                    b.cylinder([0.0, 0.0, face], [0.0, 0.0, step], 0.5 * s.socket_nose_dia_mm);
                }
                if top > step {
                    b.cylinder([0.0, 0.0, step], [0.0, 0.0, top], 0.5 * s.socket_drive_dia_mm);
                }
                // The hex pocket, as the circle inside the hexagon; open through the face.
                b.cut_cylinder([0.0, 0.0, face - 1.0 - grow_mm], [0.0, 0.0, face + s.cavity_depth_mm - grow_mm], 0.5 * s.socket_af_mm - grow_mm);
                b.cylinder([0.0, 0.0, top], [0.0, 0.0, top + s.head_height_mm], 0.5 * s.head_dia_mm);
                let mid = top + 0.5 * s.head_height_mm;
                b.oriented_box(
                    [0.5 * s.handle_len_mm, 0.0, mid],
                    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    [0.5 * s.handle_len_mm, 0.5 * s.handle_width_mm, 0.5 * s.handle_thickness_mm],
                );
            }
            Self::OpenEndWrench(w) => {
                let offset = if flipped { -w.jaw_offset_deg } else { w.jaw_offset_deg }.to_radians();
                // The jaw's axis, pointing from its open end to its throat: the way the wrench
                // comes off the flats.
                let jaw = [offset.cos(), offset.sin(), 0.0];
                let across = [-offset.sin(), offset.cos(), 0.0];
                let (lo, hi) = (-w.engagement_depth_mm, w.head_thickness_mm - w.engagement_depth_mm);
                let (mid, half_t) = (0.5 * (lo + hi), 0.5 * w.head_thickness_mm);
                let head_r = 0.5 * w.head_width_mm;
                b.cylinder([0.0, 0.0, lo], [0.0, 0.0, hi], head_r);
                // The slot: the flats' width, from past the open end to a throat clear of the
                // hexagon's corner (0.58 s from the axis).
                let throat = super::OpenEndWrench::THROAT * w.af_mm;
                let (open, closed) = (head_r + 1.0 + grow_mm, throat - grow_mm);
                let centre = 0.5 * (closed - open);
                b.cut_box([jaw[0] * centre, jaw[1] * centre, mid], [jaw, across, [0.0, 0.0, 1.0]], [0.5 * (closed + open), 0.5 * w.af_mm - grow_mm, half_t + 1.0 + grow_mm]);
                // The handle starts past the slot, so it does not fill the jaw back in.
                let start = throat * offset.cos() + 0.5 * w.af_mm * offset.sin().abs();
                b.oriented_box(
                    [0.5 * (start + w.handle_len_mm), 0.0, mid],
                    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    [0.5 * (w.handle_len_mm - start), 0.5 * w.handle_width_mm, half_t],
                );
                withdraw_dir = jaw;
                // Far enough for the jaw's tips to pass the hexagon's corners.
                reindex_mm = Some(head_r + 0.58 * w.af_mm + 1.0);
                if w.flip {
                    flip_info = Some(FlipInfo {
                        mid_z: mid,
                        lift_mm: head_r.max(w.handle_width_mm / 2.0).hypot(half_t) - half_t + 0.2,
                        flipped_withdraw_dir: [jaw[0], -jaw[1], 0.0],
                        jaw_shift_deg: if flipped { 2.0 * w.jaw_offset_deg } else { -2.0 * w.jaw_offset_deg },
                    });
                }
            }
            Self::FingerPinch(f) => {
                let x = 0.5 * (f.pinch_width_mm + f.finger_dia_mm);
                let (lo, hi) = (-f.engagement_depth_mm, f.finger_len_mm - f.engagement_depth_mm);
                for side in [-1.0, 1.0] {
                    b.cylinder([side * x, 0.0, lo], [side * x, 0.0, hi], 0.5 * f.finger_dia_mm);
                }
                b.oriented_box(
                    [0.0, 0.0, hi + 0.5 * f.hand_len_mm],
                    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                    [0.5 * f.hand_width_mm, 0.5 * f.hand_thickness_mm, 0.5 * f.hand_len_mm],
                );
            }
        }
        Ok(ToolEnvelope { shape: b.finish(&self.label())?, withdraw_dir, reindex_mm, flip_info })
    }
}

/// Rounds about `Z`, one for each `(depth, radius)`, every one from that far below the origin up to it.
pub(crate) fn stacked_rounds(rounds: &[(f64, f64)], label: &str) -> Result<LocalShape, String> {
    let mut b = Builder::new(0.0);
    for &(depth, radius) in rounds {
        b.cylinder([0.0, 0.0, -depth], [0.0, 0.0, 0.0], radius);
    }
    b.finish(label)
}

/// Geometry metadata for turning an open-end wrench over between 30° strokes.
#[derive(Clone, Copy, Debug)]
pub struct FlipInfo {
    /// Symmetry plane of the wrench along `Z` in the tool frame.
    pub mid_z: f64,
    /// Axial lift along `±Z` so a 180° roll about the handle never drops below the engaged face.
    pub lift_mm: f64,
    /// Jaw withdrawal direction in the tool frame after the 180° roll about `+X`.
    pub flipped_withdraw_dir: V3,
    /// Signed jaw-angle shift (deg) produced by flipping at the same handle clock.
    pub jaw_shift_deg: f64,
}

/// A tool's solid and how it comes off the fastener, in the tool frame.
#[derive(Debug)]
pub struct ToolEnvelope {
    pub shape: LocalShape,
    /// Unit direction the tool leaves along: its shaft, or the jaw's axis for an open-end wrench.
    pub withdraw_dir: V3,
    /// Travel along `withdraw_dir` that frees the tool to turn back for the next stroke;
    /// `None` when it does not have to come off (a ratchet) or does not swing.
    pub reindex_mm: Option<f64>,
    /// Present when the tool flips 180° between strokes (`OpenEndWrench` with `flip = true`).
    pub flip_info: Option<FlipInfo>,
}
