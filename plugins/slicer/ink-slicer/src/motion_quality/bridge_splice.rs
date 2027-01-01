//! Splicing detected bridge strands into a layer in place of the skin and infill under them.
//!
//! [`crate::bridge::detect_bridges`] lays strands from anchor to anchor across every printable
//! bridge. Each strand is seeded inside the layer's interior fill region (`f <= -fill_depth`,
//! inside the innermost wall), so open-sided bridges (windows, doorways) print as span-aligned
//! bridge strands across their interior without running parallel over perimeter walls. Where a
//! strand exits the fill region onto solid supporting material of the layer below (`z_below`),
//! its endpoint extends across the supporting inner-wall overlap band up to the strand's anchor
//! endpoint while staying strictly inside the outer-wall clearance boundary (`f <= -wall_anchor_depth`),
//! so real bridges anchor solidly onto supporting walls without ever protruding past the outer
//! surface or violating outer-wall clearance. Non-supporting clipped ends keep a conservative
//! half-strand-width tie-in into the innermost wall. Pieces shorter than two strand widths are
//! dropped, and skin/infill centrelines inside the covered strips are cut out so no fill area is
//! printed twice.

use crate::bridge::{BridgeConfig, BridgePath, detect_bridges};
use crate::contour::{SliceField2D, hypot2};
use crate::error::Result;
use crate::infill::FillPolyline;
use crate::plan::{LayerPlan, PathRole, PathSegment, PrintPlan, ToolPath};
use crate::profile::{DerivedSettings, SliceConfig};
use crate::sdf::SdfField;

/// Fill pieces shorter than this after cutting are dropped (mm).
const MIN_PIECE_MM: f64 = 0.05;
/// Spacing of the fill-area test along a strand (mm).
const STRAND_SAMPLE_MM: f64 = 0.05;

/// Bridge strands for one layer.
#[derive(Clone, Debug, Default)]
pub(crate) struct LayerBridges<'a> {
    pub paths: Vec<&'a BridgePath>,
    /// Width of the strip each strand covers (mm).
    pub pitch_mm: f64,
}

/// Detect bridges on the layers `slots` places (each `(z_sample_mm, z_gcode_mm, height_mm)`,
/// uniform or adaptive) and group the printable bridge paths by layer index.
pub(crate) fn bridge_paths_by_layer(
    sdf: &SdfField,
    config: &SliceConfig,
    settings: &DerivedSettings,
    slots: &[(f64, f64, f64)],
    cfg: &BridgeConfig,
) -> Result<Vec<Vec<BridgePath>>> {
    let placed = sdf.placed_on_bed(&config.machine)?;
    let layer_count = slots.len();
    let skeleton = PrintPlan {
        part_name: placed.name.clone(),
        bed_bounds_mm: placed.bed_bounds(),
        bed_offset_mm: placed.bed_offset(),
        machine: config.machine.clone(),
        material: config.material.clone(),
        intent: config.intent,
        infill_pattern: config.infill_pattern,
        settings: settings.clone(),
        motion_quality: Default::default(),
        layers: slots
            .iter()
            .enumerate()
            .map(
                |(i, &(z_sample_mm, z_gcode_mm, layer_height_mm))| LayerPlan {
                    index: i,
                    z_gcode_mm,
                    z_sample_mm,
                    layer_height_mm,
                    paths: Vec::new(),
                    estimated_time_s: 0.0,
                    speed_scale: 1.0,
                    preview_feeds: Vec::new(),
                    fan_percent: 0.0,
                    overhangs: Vec::new(),
                    nonplanar_trimmed: false,
                    trimmed_wall_samples: Vec::new(),
                    wall_tapers: Vec::new(),
                },
            )
            .collect(),
    };
    let analysis = detect_bridges(sdf, &skeleton, cfg)?;
    let mut by_layer = vec![Vec::new(); layer_count];
    for path in analysis.paths {
        if let Some(slot) = by_layer.get_mut(path.layer_index) {
            slot.push(path);
        }
    }
    Ok(by_layer)
}

/// A strand's covered strip: origin, unit direction, length, half width, bounding box.
struct Strip {
    a: [f64; 2],
    u: [f64; 2],
    len: f64,
    half: f64,
    lo: [f64; 2],
    hi: [f64; 2],
}

impl Strip {
    fn new(a: [f64; 2], b: [f64; 2], half: f64) -> Self {
        let len = hypot2(a, b).max(1e-12);
        Self {
            a,
            u: [(b[0] - a[0]) / len, (b[1] - a[1]) / len],
            len,
            half,
            lo: [a[0].min(b[0]) - half, a[1].min(b[1]) - half],
            hi: [a[0].max(b[0]) + half, a[1].max(b[1]) + half],
        }
    }

    /// Parameter interval `[t0, t1]` of the segment `p -> q` (t in [0, 1]) inside the strip.
    fn clip(&self, p: [f64; 2], q: [f64; 2]) -> Option<(f64, f64)> {
        if p[0].max(q[0]) < self.lo[0]
            || p[0].min(q[0]) > self.hi[0]
            || p[1].max(q[1]) < self.lo[1]
            || p[1].min(q[1]) > self.hi[1]
        {
            return None;
        }
        let v = [-self.u[1], self.u[0]];
        let rel = [p[0] - self.a[0], p[1] - self.a[1]];
        let d = [q[0] - p[0], q[1] - p[1]];
        let (x0, dx) = (
            rel[0] * self.u[0] + rel[1] * self.u[1],
            d[0] * self.u[0] + d[1] * self.u[1],
        );
        let (y0, dy) = (rel[0] * v[0] + rel[1] * v[1], d[0] * v[0] + d[1] * v[1]);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for (start, delta, lo, hi) in [(x0, dx, 0.0, self.len), (y0, dy, -self.half, self.half)] {
            if delta.abs() < 1e-15 {
                if start < lo || start > hi {
                    return None;
                }
                continue;
            }
            let (ta, tb) = ((lo - start) / delta, (hi - start) / delta);
            t0 = t0.max(ta.min(tb));
            t1 = t1.min(ta.max(tb));
            if t0 >= t1 {
                return None;
            }
        }
        Some((t0, t1))
    }
}

/// Splice `bridges` into one layer: returns the bridge toolpaths and cuts the covered strips
/// out of every fill polyline. `fill_depth_mm` is how far inside the slice the fill area
/// starts (the inner edge of the innermost wall), while `outer_wall_depth_mm` is the inner
/// boundary of the outer perimeter wall (`efc + outer_wall_width_mm`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn splice_layer_bridges(
    bridges: &LayerBridges<'_>,
    sdf: &SdfField,
    z_below: f64,
    field2d: &SliceField2D,
    outer_wall_depth_mm: f64,
    outer_wall_width_mm: f64,
    fill_depth_mm: f64,
    requested_speed: f64,
    fills: &mut [&mut Vec<FillPolyline>],
) -> Vec<ToolPath> {
    let mut strips = Vec::new();
    let mut out = Vec::new();
    for path in &bridges.paths {
        let width = path.line_width_mm;
        // Supporting-wall anchor depth: for 2+ wall parts, allow bridge endpoints resting on solid
        // material of the layer below to extend across the supporting inner-wall band right up to
        // `outer_wall_depth_mm + 0.5 * strand_w` so the bead's outer semicircular edge kisses the
        // inner face of the outer wall without intruding into or bulging the outer perimeter wall.
        // For single-wall parts, allow a conservative quarter-wall overlap that keeps the strand
        // centerline strictly inside the outer-wall centerline and clear of the exterior surface.
        let wall_anchor_depth_mm = if fill_depth_mm > outer_wall_depth_mm + 1e-6 {
            (outer_wall_depth_mm + 0.5 * path.line_width_mm).min(fill_depth_mm)
        } else {
            (outer_wall_depth_mm - 0.25 * outer_wall_width_mm)
                .max(outer_wall_depth_mm - 0.5 * outer_wall_width_mm + 0.25 * path.line_width_mm)
                .min(fill_depth_mm)
        };
        let non_support_anchor_depth_mm = (fill_depth_mm - 0.5 * path.line_width_mm)
            .max(wall_anchor_depth_mm)
            .min(fill_depth_mm);
        let clip = StrandClip {
            field2d,
            support_below: Some((sdf, z_below)),
            fill_depth_mm,
            wall_anchor_depth_mm,
            non_support_anchor_depth_mm,
            min_len_mm: (2.0 * path.line_width_mm).max(MIN_PIECE_MM),
        };
        let max_join_mm = (2.5 * bridges.pitch_mm).max(1.2 * path.line_width_mm);
        let mut cur_segs: Vec<PathSegment> = Vec::new();
        let flush = |segs: &mut Vec<PathSegment>, out: &mut Vec<ToolPath>| {
            if !segs.is_empty() {
                out.push(ToolPath {
                    role: PathRole::Bridge,
                    closed: false,
                    target_iso_level_mm: None,
                    segments: std::mem::take(segs),
                });
            }
        };
        for strand in &path.strands {
            for (pa, pb) in clip.pieces(strand.start, strand.end) {
                strips.push(Strip::new(pa, pb, 0.5 * bridges.pitch_mm));
                // Alternate strand direction (boustrophedon) to minimize end-to-start jump.
                let (s, e) = match cur_segs.last().map(PathSegment::end) {
                    Some(prev) if hypot2(prev, pb) < hypot2(prev, pa) => (pb, pa),
                    _ => (pa, pb),
                };
                if let Some(prev) = cur_segs.last().map(PathSegment::end) {
                    let gap = hypot2(prev, s);
                    // Join short adjacent strand ends inside the anchor/fill zone instead of
                    // emitting an air-crossing travel + retract between every strand. Turnarounds
                    // inside the supporting-wall anchor band must stay strictly clear of the outer
                    // wall AND rest on solid material of the layer below.
                    let in_fill = field2d.eval(prev) <= -fill_depth_mm + 1e-4
                        && field2d.eval(s) <= -fill_depth_mm + 1e-4;
                    let on_support = sdf.eval([prev[0], prev[1], z_below]) <= 0.0
                        && sdf.eval([s[0], s[1], z_below]) <= 0.0;
                    let (depth_limit, need_support) = if in_fill {
                        (fill_depth_mm, false)
                    } else if on_support {
                        (clip.wall_anchor_depth_mm, true)
                    } else {
                        (clip.non_support_anchor_depth_mm, false)
                    };
                    let can_join = gap <= max_join_mm
                        && (1..=3).all(|k| {
                            let t = k as f64 / 4.0;
                            let p = [
                                prev[0] + t * (s[0] - prev[0]),
                                prev[1] + t * (s[1] - prev[1]),
                            ];
                            field2d.eval(p) <= -depth_limit + 1e-4
                                && (!need_support || sdf.eval([p[0], p[1], z_below]) <= 0.0)
                        });
                    if can_join {
                        if gap > 1e-5 {
                            strips.push(Strip::new(prev, s, 0.5 * bridges.pitch_mm));
                            cur_segs.push(PathSegment::Line {
                                start: prev,
                                end: s,
                                width_mm: width,
                                feed_mm_s: requested_speed,
                            });
                        }
                    } else {
                        flush(&mut cur_segs, &mut out);
                    }
                }
                cur_segs.push(PathSegment::Line {
                    start: s,
                    end: e,
                    width_mm: width,
                    feed_mm_s: requested_speed,
                });
            }
        }
        flush(&mut cur_segs, &mut out);
    }
    if !strips.is_empty() {
        for polys in fills.iter_mut() {
            **polys = cut_polylines(polys, &strips);
        }
    }
    out
}

/// Clips bridge strands to the interior fill region (`field2d.eval(p) <= -fill_depth_mm`) and
/// extends each clipped end onto solid supporting walls (up to `-wall_anchor_depth_mm`), or by a
/// conservative inner-wall tie-in (`-non_support_anchor_depth_mm`) where the layer below is air.
struct StrandClip<'a> {
    field2d: &'a SliceField2D,
    /// Optional `(placed_sdf, z_below)` for testing whether a wall-band extension rests on solid
    /// supporting material of the layer below.
    support_below: Option<(&'a SdfField, f64)>,
    fill_depth_mm: f64,
    wall_anchor_depth_mm: f64,
    non_support_anchor_depth_mm: f64,
    min_len_mm: f64,
}

impl StrandClip<'_> {
    /// Every contiguous inside piece of the strand `a -> b`, each clipped end anchored into its
    /// supporting wall band (while staying strictly inside `-wall_anchor_depth_mm`), at least
    /// `min_len_mm` long. A strand wholly inside the fill region comes back unchanged.
    fn pieces(&self, a: [f64; 2], b: [f64; 2]) -> Vec<([f64; 2], [f64; 2])> {
        let len = hypot2(a, b);
        if len < self.min_len_mm {
            return Vec::new();
        }
        let n = ((len / STRAND_SAMPLE_MM).ceil() as usize).max(1);
        let at = |t: f64| [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])];
        let f = |t: f64| self.field2d.eval(at(t));
        let fill = |t: f64| f(t) <= -self.fill_depth_mm;
        let on_support = |t: f64| -> bool {
            match self.support_below {
                Some((sdf, zb)) => {
                    let p = at(t);
                    sdf.eval([p[0], p[1], zb]) <= 0.0
                }
                None => false,
            }
        };
        let flags: Vec<bool> = (0..=n).map(|i| fill(i as f64 / n as f64)).collect();
        if flags.iter().all(|&v| v) {
            return vec![(a, b)];
        }
        let dt = 1.0 / n as f64;
        // Last `t` that is still inside `inside`, bisected between `t_in` and `t_out`.
        let edge = |mut t_in: f64, mut t_out: f64, inside: &dyn Fn(f64) -> bool| -> f64 {
            for _ in 0..12 {
                let m = 0.5 * (t_in + t_out);
                if inside(m) {
                    t_in = m;
                } else {
                    t_out = m;
                }
            }
            t_in
        };
        let walk_zone = |t_start: f64, dir: f64, depth: f64| -> f64 {
            let zone = |t: f64| f(t) <= -depth;
            let mut t_in = t_start;
            loop {
                let next = t_in + dir * dt;
                if !(0.0..=1.0).contains(&next) {
                    let cl = next.clamp(0.0, 1.0);
                    return if zone(cl) { cl } else { edge(t_in, cl, &zone) };
                }
                if !zone(next) {
                    return edge(t_in, next, &zone);
                }
                t_in = next;
            }
        };
        // From the fill edge `t`, run on in direction `dir` (+1 / -1) across the supporting wall
        // overlap band up to `-wall_anchor_depth_mm` when the extension rests on solid material of
        // the layer below; otherwise fall back to `-non_support_anchor_depth_mm`.
        let anchor = |t: f64, dir: f64| -> f64 {
            if self.support_below.is_some()
                && self.wall_anchor_depth_mm < self.non_support_anchor_depth_mm - 1e-6
            {
                let zone = |u: f64| f(u) <= -self.wall_anchor_depth_mm;
                let mut t_in = t;
                let mut seen_support = on_support(t);
                let t_wall = loop {
                    let next = t_in + dir * dt;
                    let clamped = next.clamp(0.0, 1.0);
                    let at_end = !(0.0..=1.0).contains(&next);
                    if !zone(clamped) {
                        let boundary = edge(t_in, clamped, &zone);
                        seen_support |= on_support(boundary);
                        break boundary;
                    }
                    let sup_next = on_support(clamped);
                    if seen_support && !sup_next {
                        // Do not run past the far side of a narrow supporting wall into air.
                        break edge(t_in, clamped, &|u| zone(u) && on_support(u));
                    }
                    seen_support |= sup_next;
                    t_in = clamped;
                    if at_end {
                        break t_in;
                    }
                };
                if seen_support {
                    return t_wall;
                }
            }
            walk_zone(t, dir, self.non_support_anchor_depth_mm)
        };
        // Parameter ranges of the anchored pieces; two whose anchors meet become one.
        let mut ranges: Vec<(f64, f64)> = Vec::new();
        let mut i = 0;
        while i <= n {
            if !flags[i] {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < n && flags[j + 1] {
                j += 1;
            }
            let t0 = if i == 0 {
                0.0
            } else {
                anchor(edge(i as f64 * dt, (i - 1) as f64 * dt, &fill), -1.0)
            };
            let t1 = if j == n {
                1.0
            } else {
                anchor(edge(j as f64 * dt, (j + 1) as f64 * dt, &fill), 1.0)
            };
            match ranges.last_mut() {
                Some(last) if last.1 >= t0 => last.1 = t1,
                _ => ranges.push((t0, t1)),
            }
            i = j + 1;
        }
        ranges
            .into_iter()
            .filter(|&(t0, t1)| (t1 - t0) * len >= self.min_len_mm)
            .map(|(t0, t1)| (at(t0), if t1 >= 1.0 { b } else { at(t1) }))
            .collect()
    }
}

/// Remove every part of `polys` inside any strip, splitting polylines where they are cut.
fn cut_polylines(polys: &[FillPolyline], strips: &[Strip]) -> Vec<FillPolyline> {
    let mut out = Vec::with_capacity(polys.len());
    for poly in polys {
        let mut cur: Option<FillPolyline> = None;
        for (i, &w) in poly.widths.iter().enumerate() {
            let (p, q) = (poly.pts[i], poly.pts[i + 1]);
            let mut cuts: Vec<(f64, f64)> = strips.iter().filter_map(|s| s.clip(p, q)).collect();
            cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut keep = Vec::new();
            let mut t = 0.0f64;
            for (a, b) in cuts {
                if a > t {
                    keep.push((t, a));
                }
                t = t.max(b);
            }
            if t < 1.0 {
                keep.push((t, 1.0));
            }
            let seg_len = hypot2(p, q);
            let at = |t: f64| [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])];
            for (a, b) in keep {
                if (b - a) * seg_len < MIN_PIECE_MM {
                    if let Some(done) = cur.take() {
                        out.push(done);
                    }
                    continue;
                }
                let (pa, pb) = (at(a), at(b));
                match &mut cur {
                    Some(c)
                        if a <= 1e-12 && c.pts.last().is_some_and(|l| hypot2(*l, pa) < 1e-9) =>
                    {
                        c.pts.push(pb);
                        c.widths.push(w);
                    }
                    _ => {
                        if let Some(done) = cur.take() {
                            out.push(done);
                        }
                        cur = Some(FillPolyline {
                            pts: vec![pa, pb],
                            widths: vec![w],
                            exposed_top: poly.exposed_top,
                        });
                    }
                }
                if b < 1.0 - 1e-12
                    && let Some(done) = cur.take()
                {
                    out.push(done);
                }
            }
        }
        if let Some(done) = cur.take() {
            out.push(done);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::bead_cross_section_area_mm2;

    #[test]
    fn stadium_width_inverts_the_bead_area() {
        for (area, h) in [(0.1257, 0.2), (0.05, 0.3), (0.2, 0.12)] {
            let w = crate::profile::bead_width_from_area(h, area);
            assert!((bead_cross_section_area_mm2(w, h) - area).abs() < 1e-12);
        }
    }

    /// A 10 x 10 mm block's slice at mid height, centred on the bed: its centre and field.
    fn block_slice() -> ([f64; 2], SliceField2D) {
        let sdf = SdfField::from_ink_str(
            "(import \"std\")\n(body b (shape (move (box 10 10 4) 0 0 2)))\n",
            "b.ink",
            std::path::Path::new("."),
            None,
        )
        .unwrap()
        .placed_on_bed(&crate::profile::MachineSpec::bambu_x2d())
        .unwrap();
        let (lo, hi) = sdf.bed_bounds();
        let z = 0.5 * (lo[2] + hi[2]);
        let field = SliceField2D::from_slice(&sdf, sdf.focus_slice(z, 3.0), z, 0.05);
        ([0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])], field)
    }

    #[test]
    fn clipped_ends_anchor_into_the_wall_and_slivers_are_pruned() {
        let (c, field) = block_slice();
        let clip = StrandClip {
            field2d: &field,
            support_below: None,
            fill_depth_mm: 0.87,
            wall_anchor_depth_mm: 0.42,
            non_support_anchor_depth_mm: 0.67,
            min_len_mm: 0.8,
        };
        let at = |dx: f64, dy: f64| [c[0] + dx, c[1] + dy];
        // Across the block: both clipped ends run on to the anchor depth, half a strand
        // width past the fill edge (5 - 0.87).
        let p = clip.pieces(at(-8.0, 1.0), at(8.0, 1.0));
        assert_eq!(p.len(), 1);
        for (end, x) in [(p[0].0, -(5.0 - 0.67)), (p[0].1, 5.0 - 0.67)] {
            assert!((end[0] - c[0] - x).abs() < 2e-3, "{end:?}");
            assert!((end[1] - c[1] - 1.0).abs() < 1e-9);
        }
        // A strand wholly inside the fill region comes back exactly.
        let inside = (at(-2.0, 0.0), at(2.0, 0.5));
        assert_eq!(clip.pieces(inside.0, inside.1), vec![inside]);
        // Alongside a wall, inside the anchor zone but outside the fill region: nothing (only
        // ends anchor, a strand never moves sideways into a wall).
        assert!(
            clip.pieces(at(-8.0, 5.0 - 0.75), at(8.0, 5.0 - 0.75))
                .is_empty()
        );
        // Cutting a fill-region corner on a 0.14 mm chord: anchored (~0.7 mm) it is still
        // shorter than two strand widths, so it is dropped, as is a short strand wholly inside.
        let k = 5.0 - 0.87 - 0.05;
        assert!(
            clip.pieces(at(k - 3.0, k + 3.0), at(k + 3.0, k - 3.0))
                .is_empty()
        );
        assert!(clip.pieces(at(0.0, 0.0), at(0.7, 0.0)).is_empty());
    }

    #[test]
    fn cutting_removes_exactly_the_strip() {
        let strips = [Strip::new([0.0, 0.0], [10.0, 0.0], 0.2)];
        let polys = [FillPolyline {
            pts: vec![[5.0, -5.0], [5.0, 5.0], [6.0, 5.0]],
            widths: vec![0.4, 0.4],
            exposed_top: false,
        }];
        let cut = cut_polylines(&polys, &strips);
        let close = |a: &[[f64; 2]], b: &[[f64; 2]]| {
            a.len() == b.len() && a.iter().zip(b).all(|(p, q)| hypot2(*p, *q) < 1e-12)
        };
        assert_eq!(cut.len(), 2);
        assert!(close(&cut[0].pts, &[[5.0, -5.0], [5.0, -0.2]]), "{cut:?}");
        assert!(
            close(&cut[1].pts, &[[5.0, 0.2], [5.0, 5.0], [6.0, 5.0]]),
            "{cut:?}"
        );
        // Outside the strip's ends nothing is cut.
        let far = [FillPolyline {
            pts: vec![[11.0, -5.0], [11.0, 5.0]],
            widths: vec![0.4],
            exposed_top: false,
        }];
        assert_eq!(cut_polylines(&far, &strips)[0].pts, far[0].pts);
    }

    #[test]
    fn supporting_wall_ends_extend_to_outer_wall_boundary_without_protruding() {
        // Doorway arch: 10.4 x 12 x 6 mm block with an 8 mm wide x 4 mm tall doorway opening,
        // leaving 1.2 mm thick supporting pillars at X in [-5.2, -4.0] and [+4.0, +5.2].
        let sdf = SdfField::from_ink_str(
            r#"(import "std")
(def outer (move (box 10.4 12.0 6.0) 0 0 3.0))
(def door  (move (box 8.0 14.0 4.0) 0 0 2.0))
(body arch (shape (subtract outer door)))
"#,
            "arch.ink",
            std::path::Path::new("."),
            None,
        )
        .unwrap()
        .placed_on_bed(&crate::profile::MachineSpec::bambu_x2d())
        .unwrap();
        let (lo, hi) = sdf.bed_bounds();
        let cx = 0.5 * (lo[0] + hi[0]);
        let cy = 0.5 * (lo[1] + hi[1]);
        let z_cur = 4.1;
        let z_below = 3.9;
        let field = SliceField2D::from_slice(&sdf, sdf.focus_slice(z_cur, 3.0), z_cur, 0.05);
        // 3 walls => fill_depth = 1.32 mm > pillar thickness (1.2 mm), so fill_depth alone stops
        // in mid-air at X = +/-3.88! Supporting wall anchoring must extend across the inner walls
        // to wall_anchor_depth = 0.62 mm (outer_wall_depth 0.42 + 0.5 * strand_w 0.20), placing
        // centerlines at X = +/-4.58 (~0.58 mm centerline / 0.78 mm bead overlap onto each pillar)
        // so the bead's outer edge stops cleanly at +/-4.78 (0.42 mm inside the outer face) without
        // touching the outer perimeter wall.
        let clip = StrandClip {
            field2d: &field,
            support_below: Some((&sdf, z_below)),
            fill_depth_mm: 1.32,
            wall_anchor_depth_mm: 0.62,
            non_support_anchor_depth_mm: 1.12,
            min_len_mm: 0.8,
        };
        let pieces = clip.pieces([cx - 4.8, cy], [cx + 4.8, cy]);
        assert_eq!(pieces.len(), 1);
        let (p0, p1) = pieces[0];
        let x0 = p0[0] - cx;
        let x1 = p1[0] - cx;
        assert!(
            (-4.60..=-4.55).contains(&x0),
            "left end must anchor onto supporting pillar up to inner face of outer wall (-4.58), got {x0:.4}"
        );
        assert!(
            (4.55..=4.60).contains(&x1),
            "right end must anchor onto supporting pillar up to inner face of outer wall (+4.58), got {x1:.4}"
        );
        assert!(
            sdf.eval([p0[0], p0[1], z_below]) <= 0.0,
            "left end must rest on support"
        );
        assert!(
            sdf.eval([p1[0], p1[1], z_below]) <= 0.0,
            "right end must rest on support"
        );
    }
}
