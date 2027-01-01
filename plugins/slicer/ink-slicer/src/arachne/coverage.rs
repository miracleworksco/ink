//! Independent raster coverage measurement of a layer's extrusions.

use super::allocate::resample_path;
use crate::contour::{SliceField2D, hypot2};
use crate::plan::{PathRole, PathSegment, ToolPath};
use crate::profile::bead_solid_spacing_mm;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Independent raster coverage of one layer's extrusions against the exact slice region.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CoverageReport {
    pub resolution_mm: f64,
    /// Raster points inside the solid within the region of interest.
    pub solid_points: usize,
    /// Fraction of solid points covered by at least one bead footprint.
    pub covered_fraction: f64,
    /// Overlap of the volume-equivalent strips, excluding nested stadium flanks.
    pub overlap_fraction: f64,
    /// Raw projected overlap, including intentional fusion.
    pub projected_overlap_fraction: f64,
    /// Projected width times length divided by solid area.
    pub projected_area_ratio: f64,
    /// Deposited volume divided by solid area times height.
    pub volume_ratio: f64,
    /// Bead footprint landing outside the solid, as a fraction of the solid points.
    pub spill_fraction: f64,
    /// Largest distance from an uncovered solid point to the nearest bead edge, with bead ends
    /// taken as round (mm): how far a void reaches from any deposited material.
    pub max_gap_mm: f64,
    /// Deposited volume relative to the solid with its two exposed half-flanks
    /// rounded. The target comes from the field, independent of the paths.
    pub area_ratio: f64,
    pub min_width_mm: f64,
    pub max_width_mm: f64,
}

/// One extruded segment's footprint for the coverage raster.
struct FootSeg {
    a: [f64; 2],
    b: [f64; 2],
    dir: [f64; 2],
    w: f64,
    pid: usize,
    /// Arc length of the segment middle along its path.
    s_mid: f64,
    /// Perimeter for closed paths, 0 for open ones.
    perim: f64,
    /// Flat end planes `(point, outward direction)` clipping this segment near a path end.
    cut0: Option<([f64; 2], [f64; 2])>,
    cut1: Option<([f64; 2], [f64; 2])>,
}

impl FootSeg {
    /// Distance from `p` to the segment, or infinity beyond a flat path end.
    fn distance(&self, p: [f64; 2]) -> f64 {
        for (q, d) in [self.cut0, self.cut1].into_iter().flatten() {
            if (p[0] - q[0]) * d[0] + (p[1] - q[1]) * d[1] > 0.0 {
                return f64::INFINITY;
            }
        }
        crate::contour::point_to_segment_distance(p, self.a, self.b)
    }
}

/// Rasterise every extruding segment's footprint (its width; round joints, flat path ends) over `roi` and compare
/// to the exact solid region of `field`. Points closer than `edge_margin` to the boundary are
/// skipped (round bead ends cannot fill sharp corners by construction).
pub fn measure_coverage(
    field: &SliceField2D,
    paths: &[ToolPath],
    roi: ([f64; 2], [f64; 2]),
    resolution_mm: f64,
    edge_margin_mm: f64,
) -> CoverageReport {
    let h = crate::SliceConfig::default()
        .derive()
        .unwrap()
        .layer_height_mm;
    measure_layer_coverage(field, paths, roi, resolution_mm, edge_margin_mm, h)
}

/// Measure at the actual layer height. The compatibility entry uses the
/// default profile's layer height.
pub fn measure_layer_coverage(
    field: &SliceField2D,
    paths: &[ToolPath],
    roi: ([f64; 2], [f64; 2]),
    resolution_mm: f64,
    edge_margin_mm: f64,
    height: f64,
) -> CoverageReport {
    let flank = 0.5 * (height - bead_solid_spacing_mm(height, height));
    let (lo, hi) = roi;
    let res = resolution_mm.max(1e-3);
    let nx = (((hi[0] - lo[0]) / res).ceil() as usize).max(1);
    let ny = (((hi[1] - lo[1]) / res).ceil() as usize).max(1);
    let mut segs: Vec<FootSeg> = Vec::new();
    let (mut wmin, mut wmax) = (f64::INFINITY, 0.0f64);
    for (pid, path) in paths.iter().enumerate() {
        let mut pieces: Vec<([f64; 2], [f64; 2], f64)> = Vec::new();
        for seg in &path.segments {
            match *seg {
                PathSegment::Line {
                    start,
                    end,
                    width_mm,
                    ..
                } => pieces.push((start, end, width_mm)),
                PathSegment::Arc { width_mm, .. } => {
                    let tmp = ToolPath {
                        role: PathRole::OuterWall,
                        closed: false,
                        target_iso_level_mm: None,
                        segments: vec![seg.clone()],
                    };
                    let pts = resample_path(&tmp, 0.05);
                    for w in pts.windows(2) {
                        pieces.push((w[0], w[1], width_mm));
                    }
                }
                PathSegment::Travel { .. } => {}
            }
        }
        let perim: f64 = pieces.iter().map(|p| hypot2(p.0, p.1)).sum();
        // A path of length L deposits L * w of footprint, so the free ends of an open path are
        // flat planes; joints inside the path are rounded. Segments within one bead width of
        // an end are clipped by that end's plane.
        let ends = match (pieces.first(), pieces.last()) {
            (Some(f), Some(l)) if !path.closed => {
                let unit = |a: [f64; 2], b: [f64; 2]| {
                    let l = hypot2(a, b).max(1e-12);
                    [(b[0] - a[0]) / l, (b[1] - a[1]) / l]
                };
                let d0 = unit(f.1, f.0);
                let d1 = unit(l.0, l.1);
                Some(((f.0, d0), (l.1, d1)))
            }
            _ => None,
        };
        let mut s_acc = 0.0;
        for (a, b, w) in pieces {
            let l = hypot2(a, b);
            let (mut cut0, mut cut1) = (None, None);
            if let Some((e0, e1)) = ends {
                if s_acc <= 2.0 * w {
                    cut0 = Some(e0);
                }
                if perim - (s_acc + l) <= 2.0 * w {
                    cut1 = Some(e1);
                }
            }
            let inv_l = if l > 1e-12 { 1.0 / l } else { 0.0 };
            segs.push(FootSeg {
                a,
                b,
                dir: [(b[0] - a[0]) * inv_l, (b[1] - a[1]) * inv_l],
                w,
                pid,
                s_mid: s_acc + 0.5 * l,
                perim: if path.closed { perim } else { 0.0 },
                cut0,
                cut1,
            });
            s_acc += l;
            wmin = wmin.min(w);
            wmax = wmax.max(w);
        }
    }
    // Only segments touching the ROI matter.
    let reach = wmax * 0.5 + res;
    segs.retain(|FootSeg { a, b, .. }| {
        a[0].max(b[0]) >= lo[0] - reach
            && a[0].min(b[0]) <= hi[0] + reach
            && a[1].max(b[1]) >= lo[1] - reach
            && a[1].min(b[1]) <= hi[1] + reach
    });
    // Hits on one path closer than this along the path are the same pass (a bead joint), not
    // a second layer of material.
    let same_pass = 2.0 * wmax;
    let rows: Vec<_> = (0..ny)
        .into_par_iter()
        .map(|iy| {
            let y = lo[1] + (iy as f64 + 0.5) * res;
            let (mut solid, mut covered, mut overlap, mut spill) = (0, 0, 0, 0);
            let (mut all_solid, mut projected, mut target) = (0usize, 0usize, 0usize);
            let mut gap = 0.0f64;
            let row_segs: Vec<&FootSeg> = segs
                .iter()
                .filter(|f| {
                    f.a[1].min(f.b[1]) - 0.5 * f.w <= y + 1e-9
                        && f.a[1].max(f.b[1]) + 0.5 * f.w >= y - 1e-9
                })
                .collect();
            let mut hits = Vec::new();
            let mut core = Vec::new();
            for ix in 0..nx {
                let x = lo[0] + (ix as f64 + 0.5) * res;
                let p = [x, y];
                let d = field.eval(p);
                hits.clear();
                core.clear();
                let mut nearest_edge = f64::INFINITY;
                for f in &row_segs {
                    let dist = f.distance(p);
                    if dist <= 0.5 * f.w {
                        let hit = (f.pid, f.s_mid, f.perim, f.dir);
                        hits.push(hit);
                        if dist <= 0.5 * bead_solid_spacing_mm(f.w, height) {
                            core.push(hit)
                        }
                    }
                    let raw = crate::contour::point_to_segment_distance(p, f.a, f.b);
                    nearest_edge = nearest_edge.min(raw - 0.5 * f.w);
                }
                let passes = |hits: &mut [(usize, f64, f64, [f64; 2])]| {
                    hits.sort_by(|u, v| u.0.cmp(&v.0).then(u.1.total_cmp(&v.1)));
                    let mut count = 0usize;
                    let mut k = 0;
                    while k < hits.len() {
                        let pid = hits[k].0;
                        let first_s = hits[k].1;
                        let perim = hits[k].2;
                        let first_dir = hits[k].3;
                        let mut pass_dir = first_dir;
                        let mut prev = first_s;
                        let mut passes = 1usize;
                        let mut last_s = first_s;
                        let mut last_dir = first_dir;
                        k += 1;
                        while k < hits.len() && hits[k].0 == pid {
                            let cur_dir = hits[k].3;
                            let dot = pass_dir[0] * cur_dir[0] + pass_dir[1] * cur_dir[1];
                            if hits[k].1 - prev > same_pass || dot < -0.25 {
                                passes += 1;
                                pass_dir = cur_dir;
                            }
                            prev = hits[k].1;
                            last_s = prev;
                            last_dir = cur_dir;
                            k += 1;
                        }
                        // A closed loop's start and end meet: hits at both ends are one pass unless
                        // the path reversed direction across the seam.
                        let wrap_dot = first_dir[0] * last_dir[0] + first_dir[1] * last_dir[1];
                        if passes > 1
                            && perim > 0.0
                            && first_s + perim - last_s <= same_pass
                            && wrap_dot >= -0.25
                        {
                            passes -= 1;
                        }
                        count += passes;
                    }
                    count
                };
                let count = passes(&mut hits);
                if d < -flank {
                    target += 1;
                }
                if d < 0.0 {
                    all_solid += 1;
                }
                if d < -edge_margin_mm {
                    solid += 1;
                    if count >= 1 {
                        covered += 1;
                    } else {
                        gap = gap.max(nearest_edge);
                    }
                    if count >= 2 {
                        projected += 1;
                        overlap += usize::from(passes(&mut core) >= 2);
                    }
                } else if d > edge_margin_mm && count >= 1 {
                    spill += 1;
                }
            }
            (
                solid, covered, overlap, spill, gap, all_solid, projected, target,
            )
        })
        .collect();
    let mut r = CoverageReport {
        resolution_mm: res,
        min_width_mm: if wmin.is_finite() { wmin } else { 0.0 },
        max_width_mm: wmax,
        ..Default::default()
    };
    let (mut covered, mut overlap, mut spill, mut all_solid) = (0usize, 0usize, 0usize, 0usize);
    let (mut projected, mut target) = (0usize, 0usize);
    for (s, c, o, sp, g, a, pr, t) in rows {
        projected += pr;
        target += t;
        all_solid += a;
        r.solid_points += s;
        covered += c;
        overlap += o;
        spill += sp;
        r.max_gap_mm = r.max_gap_mm.max(g);
    }
    if r.solid_points > 0 {
        let n = r.solid_points as f64;
        r.covered_fraction = covered as f64 / n;
        r.overlap_fraction = overlap as f64 / n;
        r.projected_overlap_fraction = projected as f64 / n;
        r.spill_fraction = spill as f64 / n;
    }
    // Bead area clipped to the ROI by sub-sampling each segment.
    let mut bead_area = 0.0;
    let mut fused_area = 0.;
    for &FootSeg { a, b, w, .. } in &segs {
        let len = hypot2(a, b);
        let k = ((len / (0.25 * res)).ceil() as usize).max(1);
        for i in 0..k {
            let u = (i as f64 + 0.5) / k as f64;
            let p = [a[0] + u * (b[0] - a[0]), a[1] + u * (b[1] - a[1])];
            if p[0] >= lo[0] && p[0] <= hi[0] && p[1] >= lo[1] && p[1] <= hi[1] {
                bead_area += w * len / k as f64;
                fused_area += bead_solid_spacing_mm(w, height) * len / k as f64;
            }
        }
    }
    let region_area = all_solid as f64 * res * res;
    if region_area > 0.0 {
        r.projected_area_ratio = bead_area / region_area;
        r.volume_ratio = fused_area / region_area;
        if target > 0 {
            r.area_ratio = fused_area / (target as f64 * res * res);
        }
    }
    r
}
