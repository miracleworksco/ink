//! Overhang measurement on walls, thin walls, and bottom skin, straight from the 3D SDF.
//!
//! A wall bead of width `w` is centred `w / 2` inside the part. Where the layer below is
//! inset (a slope or a ceiling), part of the bead has nothing under it. Marching from the bead
//! centre along its outward normal on the layer below's mid-plane finds exactly where the
//! material below ends, so the unsupported width (and the overhang fraction, `unsupported / w`)
//! is exact for any field, Lipschitz or not. A vertical wall costs one SDF evaluation per
//! sample: the layer below reaches the bead's outer edge.
//!
//! Inner walls are measured the same way, and also slow to the band of the bead just outside
//! them when that bead's centre is over air: an inner wall right behind a steep overhang is the
//! anchor the overhanging outer bead is laid against.
//!
//! Thin walls (medial-axis ribs/webs) and bottom skins have no fixed outward side, so they are
//! measured bilaterally across `±0.5 * w` perpendicular to the bead on `z_below`: partial-width
//! overhangs (Bands 1–2, 25–75% unsupported) along curved arch edges and overhanging thin ribs
//! get the exact overhang band speed cap and fan boost, while Band 3 bottom skins (>75%
//! unsupported, fully over air) run at `bridge_speed_mm_s` with full overhang fan.

use super::{MotionQualityConfig, OverhangSpan};
use crate::plan::{PathRole, PathSegment, ToolPath};
use crate::sdf::SdfField;

/// Longest stretch of wall measured by one sample (mm).
const SAMPLE_MM: f64 = 0.5;
/// An inner wall with more than this share of its own bead over air also gets the overhang fan.
const INNER_WALL_FAN_FRACTION: f64 = 0.5;

/// How a feature's overhang is measured and treated.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Probe {
    /// Outer and hole walls: own overhang band; always recorded for fan control.
    OuterWall,
    /// Inner walls: own band or the band of the overhanging bead just outside.
    InnerWall,
    /// Thin walls (medial-axis ribs/webs): bilateral width-aware overhang slowdown and fan.
    ThinWall,
    /// Bottom skin: bilateral width-aware overhang slowdown (banded + bridge cap) and fan.
    BottomSkin,
}

/// Measure every wall, thin-wall, and bottom-skin segment of `paths` against the layer below (its
/// mid-plane at `z_below`), split segments where the overhang band changes (arcs into sub-arcs,
/// so `G2`/`G3` survive), cap overhanging stretches at their band's speed (and Band 3 bottom-skin
/// overhangs over air at `bridge_speed_mm_s`) when enabled, and return the overhanging stretches
/// that get fan.
pub(crate) fn mark_overhangs(
    placed: &SdfField,
    paths: &mut [ToolPath],
    z_below: f64,
    lh: f64,
    q: &MotionQualityConfig,
) -> Vec<OverhangSpan> {
    let mut spans = Vec::new();
    let extra = q.enable_overhang_speed || q.overhang_fan_pct > 0.0;
    for (path_index, path) in paths.iter_mut().enumerate() {
        let probe = match path.role {
            PathRole::OuterWall | PathRole::HoleOuterWall => Probe::OuterWall,
            PathRole::InnerWall | PathRole::HoleInnerWall if extra => Probe::InnerWall,
            PathRole::ThinWall if extra => Probe::ThinWall,
            PathRole::BottomSkin if extra => Probe::BottomSkin,
            _ => continue,
        };
        let mut out = Vec::with_capacity(path.segments.len());
        let cx = Ctx {
            placed,
            role: path.role,
            path_index,
            probe,
            z_below,
            lh,
            q,
        };
        for seg in &path.segments {
            cx.split_segment(seg, &mut out, &mut spans);
        }
        path.segments = out;
    }
    spans
}

struct Ctx<'a> {
    placed: &'a SdfField,
    role: PathRole,
    path_index: usize,
    probe: Probe,
    z_below: f64,
    lh: f64,
    q: &'a MotionQualityConfig,
}

impl Ctx<'_> {
    /// `(fraction that sets the band, the bead's own unsupported fraction)` at arc length `t`.
    fn measure(&self, seg: &PathSegment, t: f64, width: f64) -> (f64, f64) {
        let (p, n) = point_and_normal(seg, t);
        let z = self.z_below;
        match self.probe {
            Probe::OuterWall => {
                let f = unsupported_width(self.placed, p, n, width, z) / width;
                (f, f)
            }
            Probe::InnerWall => {
                let own = unsupported_width(self.placed, p, n, width, z) / width;
                let o = [p[0] + width * n[0], p[1] + width * n[1]];
                let behind = if self.placed.eval([o[0], o[1], z]) > 0.0 {
                    unsupported_width(self.placed, o, n, width, z) / width
                } else {
                    0.0
                };
                (own.max(behind), own)
            }
            Probe::ThinWall | Probe::BottomSkin => {
                let f = bilateral_unsupported_width(self.placed, p, n, width, z) / width;
                (f, f)
            }
        }
    }

    fn split_segment(
        &self,
        seg: &PathSegment,
        out: &mut Vec<PathSegment>,
        spans: &mut Vec<OverhangSpan>,
    ) {
        let (width, feed) = match *seg {
            PathSegment::Line {
                width_mm,
                feed_mm_s,
                ..
            }
            | PathSegment::Arc {
                width_mm,
                feed_mm_s,
                ..
            } => (width_mm, feed_mm_s),
            PathSegment::Travel { .. } => {
                out.push(seg.clone());
                return;
            }
        };
        let len = seg.length_mm();
        if len <= 1e-9 || width <= 1e-9 {
            out.push(seg.clone());
            return;
        }
        let n = ((len / SAMPLE_MM).ceil() as usize).max(1);
        let samples: Vec<(f64, f64)> = (0..n)
            .map(|k| self.measure(seg, (k as f64 + 0.5) / n as f64 * len, width))
            .collect();
        let raw: Vec<Option<u8>> = samples
            .iter()
            .map(|&(f, _)| MotionQualityConfig::overhang_band(f))
            .collect();
        if raw.iter().all(Option::is_none) {
            out.push(seg.clone());
            return;
        }
        // Widen each overhang by one sample either side: the band reaches the stretch's ends.
        let bands: Vec<Option<u8>> = (0..n)
            .map(|k| {
                raw[k.saturating_sub(1)..(k + 2).min(n)]
                    .iter()
                    .copied()
                    .max()
                    .flatten()
            })
            .collect();

        let mut k0 = 0;
        while k0 < n {
            let mut k1 = k0 + 1;
            while k1 < n && bands[k1] == bands[k0] {
                k1 += 1;
            }
            let (t0, t1) = (k0 as f64 / n as f64 * len, k1 as f64 / n as f64 * len);
            let piece = if k0 == 0 && k1 == n {
                seg.clone()
            } else {
                sub_segment(seg, t0, t1)
            };
            let piece = match bands[k0] {
                Some(band) => self.overhang_piece(
                    piece,
                    band,
                    feed,
                    width,
                    &samples[k0..k1],
                    spans,
                    out.len(),
                ),
                None => piece,
            };
            out.push(piece);
            k0 = k1;
        }
    }

    /// Slow one overhanging stretch to its cap and record it for fan control.
    fn overhang_piece(
        &self,
        piece: PathSegment,
        band: u8,
        feed: f64,
        width: f64,
        samples: &[(f64, f64)],
        spans: &mut Vec<OverhangSpan>,
        segment_index: usize,
    ) -> PathSegment {
        let q = self.q;
        let frac = samples.iter().map(|s| s.0).fold(0.0, f64::max);
        let own = samples.iter().map(|s| s.1).fold(0.0, f64::max);
        let bilateral_deg = |f: f64| {
            if f >= 1.0 - 1e-6 {
                90.0
            } else {
                (f * width / self.lh).atan().to_degrees()
            }
        };
        let (cap, fan, span_deg) = match self.probe {
            Probe::OuterWall => (
                q.overhang_speeds_mm_s[band as usize],
                true,
                (frac * width / self.lh).atan().to_degrees(),
            ),
            Probe::InnerWall => (
                q.overhang_speeds_mm_s[band as usize],
                q.overhang_fan_pct > 0.0 && own > INNER_WALL_FAN_FRACTION,
                (own * width / self.lh).atan().to_degrees(),
            ),
            Probe::ThinWall => {
                let deg = bilateral_deg(own);
                (
                    q.overhang_speeds_mm_s[band as usize],
                    q.overhang_fan_pct > 0.0 && deg >= q.overhang_fan_threshold_deg,
                    deg,
                )
            }
            Probe::BottomSkin => {
                // Band 3 (>75% unsupported, over air) uses `bridge_speed_mm_s` + full overhang fan
                // (matching OrcaSlicer and preventing molten sag); Bands 1-2 (partial edge overhangs)
                // use the configured overhang band speeds and angle threshold.
                let (cap, deg, fan) = if band == 3 {
                    (q.bridge_speed_mm_s, 90.0, q.overhang_fan_pct > 0.0)
                } else {
                    let deg = bilateral_deg(own);
                    (
                        q.overhang_speeds_mm_s[band as usize],
                        deg,
                        q.overhang_fan_pct > 0.0 && deg >= q.overhang_fan_threshold_deg,
                    )
                };
                (cap, fan, deg)
            }
        };
        if fan {
            let fraction = match self.probe {
                Probe::OuterWall => frac,
                Probe::InnerWall | Probe::ThinWall | Probe::BottomSkin => own,
            };
            spans.push(OverhangSpan {
                role: self.role,
                path_index: self.path_index,
                segment_index,
                start: piece.start(),
                end: piece.end(),
                overhang_fraction: fraction,
                overhang_deg: span_deg,
                band,
            });
        }
        if q.enable_overhang_speed && cap > 0.0 && cap < feed {
            with_feed(piece, cap)
        } else {
            piece
        }
    }
}

/// Point at arc length `t` and the outward (right-hand, material to air) unit normal there.
fn point_and_normal(seg: &PathSegment, t: f64) -> ([f64; 2], [f64; 2]) {
    let p = seg.point_along(t);
    let n = match *seg {
        PathSegment::Arc { center, ccw, .. } => {
            let (dx, dy) = (p[0] - center[0], p[1] - center[1]);
            let r = dx.hypot(dy).max(1e-12);
            if ccw {
                [dx / r, dy / r]
            } else {
                [-dx / r, -dy / r]
            }
        }
        _ => {
            let (a, b) = (seg.start(), seg.end());
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l = dx.hypot(dy).max(1e-12);
            [dy / l, -dx / l]
        }
    };
    (p, n)
}

/// Width (mm, 0..=`w`) of a bead centred at `p` with outward normal `n` that has no material
/// of the layer below (mid-plane `z_below`) under it.
fn unsupported_width(placed: &SdfField, p: [f64; 2], n: [f64; 2], w: f64, z_below: f64) -> f64 {
    let half = 0.5 * w;
    let solid = |t: f64| placed.eval([p[0] + t * n[0], p[1] + t * n[1], z_below]) <= 0.0;
    if solid(half) {
        return 0.0;
    }
    if !solid(-half) {
        return w;
    }
    let (mut lo, mut hi) = (-half, half);
    for _ in 0..24 {
        let mid = 0.5 * (lo + hi);
        if solid(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (half - 0.5 * (lo + hi)).clamp(0.0, w)
}

/// Orientation-independent unsupported width (mm, 0..=`w`) across `[-w/2, +w/2]` along normal `n`
/// for beads without a fixed outward side (`BottomSkin` and `ThinWall`). Evaluates the center and
/// both edges on `z_below` (3 SDF evals on the common all-solid or all-air cases) and bisects any
/// half-interval that crosses the material boundary.
fn bilateral_unsupported_width(
    placed: &SdfField,
    p: [f64; 2],
    n: [f64; 2],
    w: f64,
    z_below: f64,
) -> f64 {
    let half = 0.5 * w;
    let solid = |t: f64| placed.eval([p[0] + t * n[0], p[1] + t * n[1], z_below]) <= 0.0;
    let s_neg = solid(-half);
    let s_mid = solid(0.0);
    let s_pos = solid(half);
    if s_neg && s_mid && s_pos {
        return 0.0;
    }
    if !s_neg && !s_mid && !s_pos {
        return w;
    }
    let bisect = |mut a: f64, mut b: f64, a_solid: bool| -> f64 {
        for _ in 0..20 {
            let mid = 0.5 * (a + b);
            if solid(mid) == a_solid {
                a = mid;
            } else {
                b = mid;
            }
        }
        0.5 * (a + b)
    };
    let (left_unsup, right_unsup) = if s_mid {
        let l = if s_neg {
            0.0
        } else {
            bisect(-half, 0.0, false) + half
        };
        let r = if s_pos {
            0.0
        } else {
            half - bisect(0.0, half, true)
        };
        (l, r)
    } else {
        let l = if !s_neg {
            half
        } else {
            -bisect(-half, 0.0, true)
        };
        let r = if !s_pos {
            half
        } else {
            bisect(0.0, half, false)
        };
        (l, r)
    };
    (left_unsup + right_unsup).clamp(0.0, w)
}

/// The part of `seg` between arc lengths `t0` and `t1` (an arc stays an arc).
fn sub_segment(seg: &PathSegment, t0: f64, t1: f64) -> PathSegment {
    let (start, end) = (seg.point_along(t0), seg.point_along(t1));
    match *seg {
        PathSegment::Line {
            width_mm,
            feed_mm_s,
            ..
        } => PathSegment::Line {
            start,
            end,
            width_mm,
            feed_mm_s,
        },
        PathSegment::Arc {
            center,
            radius_mm,
            ccw,
            width_mm,
            feed_mm_s,
            ..
        } => PathSegment::Arc {
            start,
            end,
            center,
            radius_mm,
            ccw,
            width_mm,
            feed_mm_s,
        },
        PathSegment::Travel { .. } => seg.clone(),
    }
}

fn with_feed(mut seg: PathSegment, v: f64) -> PathSegment {
    if let PathSegment::Line { feed_mm_s, .. } | PathSegment::Arc { feed_mm_s, .. } = &mut seg {
        *feed_mm_s = v;
    }
    seg
}
