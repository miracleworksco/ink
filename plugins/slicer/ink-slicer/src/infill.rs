mod lattice;
mod rectilinear;
mod region;
mod segments;

use crate::contour::MedialGraph;
use crate::contour::{ContourLoop, SliceField2D, hypot2};
use crate::profile::{DensityZone, DerivedSettings, InfillPattern, bead_solid_spacing_mm};
use crate::sdf::SdfField;
use lattice::{generate_cubic_segments, generate_gyroid_segments};
use rectilinear::generate_rectilinear_region;
use region::{FillClearance, InteriorKind, SkinProbes, SkinQuery, WallGrid};
use segments::{chain_fill_segments, split_polylines};
use std::collections::HashMap;
use std::f64::consts::FRAC_1_SQRT_2;

/// Fraction of a fill bead's width that overlaps the wall it meets (Bambu Studio / OrcaSlicer
/// `infill_wall_overlap`, 15%): both sparse infill and solid skin centrelines stop where the
/// bead's edge reaches this far past the wall bead's, measured on fused stadium beads.
pub const DEFAULT_INFILL_WALL_OVERLAP: f64 = 0.15;

/// An open extruded polyline for skin or infill with per-segment widths (supporting graded density).
#[derive(Clone, Debug)]
pub struct FillPolyline {
    pub pts: Vec<[f64; 2]>,
    pub widths: Vec<f64>,
    /// A top skin on the exposed top surface itself (air one layer up), as opposed to the solid
    /// layers backing it from below. Always `false` for bottom skins and infill.
    pub exposed_top: bool,
}

/// Generated solid skins and 3D field infill for one slice layer.
#[derive(Clone, Debug, Default)]
pub struct LayerFill {
    pub bottom_skins: Vec<FillPolyline>,
    /// Solid skins under a top surface: the exposed top layer (`exposed_top`) and the internal
    /// solid layers backing it, each region filled separately.
    pub top_skins: Vec<FillPolyline>,
    pub infill_paths: Vec<FillPolyline>,
    pub graded_segment_count: usize,
}

#[derive(Clone, Copy)]
struct FillSeg {
    a: [f64; 2],
    b: [f64; 2],
    width: f64,
    graded: bool,
}

/// Generate SDF-classified top/bottom solid skins and pure-math 3D field infill (Gyroid / Cubic)
/// with optional spatially graded density zones.
#[allow(clippy::too_many_arguments)]
pub fn generate_layer_fill(
    sdf: &SdfField,
    field2d: &SliceField2D,
    outer_wall_loops: &[ContourLoop],
    inner_wall_loops: &[ContourLoop],
    layer_idx: usize,
    z_bed: f64,
    settings: &DerivedSettings,
    pattern: InfillPattern,
    density_zones: &[DensityZone],
    hole_centers_xy: &[[f64; 2]],
    elephant_foot_mm: f64,
) -> LayerFill {
    let graph = MedialGraph::build(
        field2d,
        settings.total_wall_depth_mm() + elephant_foot_mm + settings.skin_width_mm,
        0.3 * settings.skin_width_mm,
        0.75,
    );
    fill_interior(
        sdf,
        field2d,
        outer_wall_loops.iter(),
        inner_wall_loops.iter(),
        std::iter::empty(),
        &graph,
        layer_idx,
        z_bed,
        settings,
        pattern,
        density_zones,
        hole_centers_xy,
        elephant_foot_mm,
    )
}

pub(crate) fn fill_interior<'a>(
    sdf: &SdfField,
    field2d: &SliceField2D,
    outer_wall_loops: impl Iterator<Item = &'a ContourLoop>,
    inner_wall_loops: impl Iterator<Item = &'a ContourLoop>,
    variable: impl Iterator<Item = crate::ops::Operation>,
    graph: &MedialGraph,
    layer_idx: usize,
    z_bed: f64,
    settings: &DerivedSettings,
    pattern: InfillPattern,
    density_zones: &[DensityZone],
    hole_centers_xy: &[[f64; 2]],
    elephant_foot_mm: f64,
) -> LayerFill {
    let mut out = LayerFill::default();
    if field2d.is_empty() {
        return out;
    }
    let blo = [field2d.blo[0], field2d.blo[1], z_bed];
    let bhi = [field2d.bhi[0], field2d.bhi[1], z_bed];
    let lh = settings.layer_height_mm;

    // Fill centrelines keep their clearance from every actual wall footprint (compensated
    // outer/hole walls AND extracted inner walls), so fill overlaps the wall it meets by exactly
    // `DEFAULT_INFILL_WALL_OVERLAP` of its width and never squeezes between walls; and from the
    // surface itself (shifted deeper by elephant-foot compensation on layer 0) where walls vanish.
    let efc = elephant_foot_mm.max(0.0);
    let overlap = settings
        .infill_wall_overlap
        .unwrap_or(DEFAULT_INFILL_WALL_OVERLAP);
    let skin_w = settings.skin_width_mm;
    let skin_pitch = bead_solid_spacing_mm(skin_w, lh);
    let skin_angle_pos = layer_idx.is_multiple_of(2);
    let skin_dir = if skin_angle_pos {
        [FRAC_1_SQRT_2, FRAC_1_SQRT_2]
    } else {
        [-FRAC_1_SQRT_2, FRAC_1_SQRT_2]
    };
    let skin_perp = [-skin_dir[1], skin_dir[0]];
    let solid_clear = FillClearance::overlap(settings, skin_w, overlap, efc);
    let infill_clear = FillClearance::overlap(settings, settings.infill_width_mm, overlap, efc);
    let reach = solid_clear.r.max(infill_clear.r).max(skin_w);
    let walls = WallGrid::build(
        settings,
        outer_wall_loops,
        inner_wall_loops,
        variable,
        reach,
    );
    let clear_of_walls = |p: [f64; 2], c: &FillClearance| {
        !field2d.eval_exceeds(p, c.edge) && walls.clearance(p) > c.r
    };

    let probes = SkinProbes::new(sdf, field2d, settings, z_bed);
    let is_bottom = |p: [f64; 2]| -> bool {
        probes.may_match(p, SkinQuery::Bottom)
            && clear_of_walls(p, &solid_clear)
            && probes.kind(p) == InteriorKind::BottomSkin
    };
    let is_top_any = |p: [f64; 2]| -> bool {
        probes.may_match(p, SkinQuery::TopAny)
            && clear_of_walls(p, &solid_clear)
            && matches!(
                probes.kind(p),
                InteriorKind::ExposedTopSkin | InteriorKind::InternalSolid
            )
    };
    let is_sparse = |p: [f64; 2]| -> bool {
        probes.may_match(p, SkinQuery::Sparse)
            && clear_of_walls(p, &infill_clear)
            && probes.kind(p) == InteriorKind::SparseInfill
    };

    // 1. Solid skins (True Monotonic Line: Gamma_0 perimeter + 0.47p-inset unconnected monotonic
    //    scanlines at alternating +45 / -45 deg): bottom, exposed top and internal solid regions,
    //    followed by variable-width medial gap fill where facing walls narrow below 1.20p.
    // Printable variable bead width range (~0.25x..1.75x nozzle; `skin_w` is ~1.05x nozzle).
    let approx_nozzle = (skin_w / 1.05).max(0.10);
    let min_var_w = (0.25 * approx_nozzle).max(0.08);
    let max_var_w = (1.75 * approx_nozzle).max(skin_w);

    let mut bottom = if let Some(roi) = probes.bounds_for(SkinQuery::Bottom) {
        generate_rectilinear_region(
            blo,
            bhi,
            Some(roi),
            skin_dir,
            skin_perp,
            skin_w,
            skin_pitch,
            min_var_w,
            max_var_w,
            is_bottom,
        )
    } else {
        Vec::new()
    };
    // The exposed top and the internal solid under it are one grid of rows, so a row crossing
    // from one to the other runs on unbroken; it is cut where it crosses, into separate
    // polylines marked exposed or not.
    let mut top = if let Some(roi) = probes.bounds_for(SkinQuery::TopAny) {
        generate_rectilinear_region(
            blo,
            bhi,
            Some(roi),
            skin_dir,
            skin_perp,
            skin_w,
            skin_pitch,
            min_var_w,
            max_var_w,
            is_top_any,
        )
    } else {
        Vec::new()
    };
    // Only the shared graph can own a residual narrow slot. Check the
    // allocation of the regular rows before committing the shared strand.
    for (rows, is_bottom_pass, q) in [
        (&mut bottom, true, SkinQuery::Bottom),
        (&mut top, false, SkinQuery::TopAny),
    ] {
        if probes.bounds_for(q).is_none() {
            continue;
        }
        let coverage = std::cell::LazyCell::new(|| SkinCoverage::from_polylines(rows, skin_w));
        let gaps = graph.strands(0.5 * skin_pitch, |p, r| {
            if r < efc + settings.outer_wall_width_mm || !probes.may_match(p, q) {
                return None;
            }
            let gap = 2. * walls.clearance(p);
            if !(0.025..=max_var_w).contains(&gap)
                || coverage.dist_within_cell(p) < 0.5 * skin_pitch
            {
                return None;
            }
            let here = match probes.kind(p) {
                InteriorKind::BottomSkin => is_bottom_pass,
                InteriorKind::ExposedTopSkin | InteriorKind::InternalSolid => !is_bottom_pass,
                _ => false,
            };
            here.then(|| (gap + 2. * overlap * skin_w).clamp(min_var_w, max_var_w))
        });
        rows.extend(gaps.into_iter().map(|g| FillPolyline {
            pts: g.pts,
            widths: g.widths,
            exposed_top: false,
        }));
    }
    out.bottom_skins = bottom;
    out.top_skins = split_polylines(top, 0.5 * skin_pitch, |p| match probes.kind(p) {
        InteriorKind::ExposedTopSkin => Some(true),
        InteriorKind::InternalSolid => Some(false),
        _ => None,
    });

    // 2. Solid rectilinear infill at 100% density, or pure-math 3D field infill in sparse interior.
    if settings.infill_density <= 1e-4 {
        return out;
    }

    let Some(sparse_roi) = probes.bounds_for(SkinQuery::Sparse) else {
        return out;
    };

    if settings.infill_density >= 0.99 {
        out.infill_paths = generate_rectilinear_region(
            blo,
            bhi,
            Some(sparse_roi),
            skin_dir,
            skin_perp,
            settings.infill_width_mm,
            bead_solid_spacing_mm(settings.infill_width_mm, lh),
            min_var_w,
            max_var_w,
            is_sparse,
        );
        return out;
    }

    let local_mult = |p: [f64; 2]| -> f64 {
        evaluate_density_multiplier(p, z_bed, density_zones, hole_centers_xy)
            .min(settings.infill_density.recip())
    };

    let box_may_be_sparse = |lo: [f64; 2], hi: [f64; 2]| probes.box_may_be_sparse(lo, hi);
    let raw_segs = match pattern {
        InfillPattern::Gyroid => generate_gyroid_segments(
            blo,
            bhi,
            z_bed,
            settings,
            &is_sparse,
            &box_may_be_sparse,
            &local_mult,
        ),
        InfillPattern::Cubic => generate_cubic_segments(
            blo,
            bhi,
            z_bed,
            !density_zones.is_empty(),
            settings,
            &is_sparse,
            &local_mult,
        ),
    };

    out.graded_segment_count = raw_segs.iter().filter(|s| s.graded).count();
    out.infill_paths = chain_fill_segments(raw_segs);
    out
}

#[inline]
fn smooth_radial_mult(d: f64, radius: f64, density_multiplier: f64) -> f64 {
    if d < radius {
        let t = 1.0 - d / radius;
        let smooth = t * t * (3.0 - 2.0 * t);
        1.0 + (density_multiplier - 1.0) * smooth
    } else {
        1.0
    }
}

/// Evaluate the smooth spatial density multiplier >= 1.0 at `(x, y, z)` in bed coordinates.
pub fn evaluate_density_multiplier(
    p_xy: [f64; 2],
    z_bed: f64,
    zones: &[DensityZone],
    hole_centers_xy: &[[f64; 2]],
) -> f64 {
    let mut mult = 1.0f64;
    for zone in zones {
        match zone {
            DensityZone::RadialBoost {
                center_mm,
                radius_mm,
                density_multiplier,
            } => {
                let d = ((p_xy[0] - center_mm[0]).powi(2)
                    + (p_xy[1] - center_mm[1]).powi(2)
                    + (z_bed - center_mm[2]).powi(2))
                .sqrt();
                mult = mult.max(smooth_radial_mult(d, *radius_mm, *density_multiplier));
            }
            DensityZone::AroundHoles {
                radius_mm,
                density_multiplier,
            } => {
                for &hc in hole_centers_xy {
                    let d = hypot2(p_xy, hc);
                    mult = mult.max(smooth_radial_mult(d, *radius_mm, *density_multiplier));
                }
            }
        }
    }
    mult
}

/// Lightweight uniform spatial grid for O(1) distance queries from narrow-cavity medial points
/// to already-emitted skin polylines. A segment is kept in the cells it passes through, and in no
/// others of the box around it: rows run at 45 degrees, and a long one's box holds hundreds of
/// times as many.
struct SkinCoverage {
    cell: f64,
    cells: HashMap<(i64, i64), Vec<([f64; 2], [f64; 2])>>,
}

impl SkinCoverage {
    fn from_polylines(polys: &[FillPolyline], cell: f64) -> Self {
        let cell = cell.max(0.25);
        let mut cells: HashMap<(i64, i64), Vec<([f64; 2], [f64; 2])>> = HashMap::new();
        for poly in polys {
            for w in poly.pts.windows(2) {
                let (a, b) = (w[0], w[1]);
                let j0 = (a[1].min(b[1]) / cell).floor() as i64;
                let j1 = (a[1].max(b[1]) / cell).floor() as i64;
                // Where it is along x while it is in a band of cells, a hair over for rounding.
                let x_at = |y: f64| {
                    let s = if a[1] == b[1] {
                        0.0
                    } else {
                        ((y - a[1]) / (b[1] - a[1])).clamp(0.0, 1.0)
                    };
                    a[0] + s * (b[0] - a[0])
                };
                let hair = 1e-6 * cell;
                for j in j0..=j1 {
                    let (from, to) = match a[1] == b[1] {
                        true => (a[0], b[0]),
                        false => (
                            x_at(j as f64 * cell - hair),
                            x_at((j + 1) as f64 * cell + hair),
                        ),
                    };
                    let i0 = ((from.min(to) - hair) / cell).floor() as i64;
                    let i1 = ((from.max(to) + hair) / cell).floor() as i64;
                    for i in i0..=i1 {
                        cells.entry((i, j)).or_default().push((a, b));
                    }
                }
            }
        }
        Self { cell, cells }
    }

    /// The distance to the nearest segment where that is under a cell. Further off, a distance no less than a cell.
    #[inline]
    fn dist_within_cell(&self, p: [f64; 2]) -> f64 {
        if self.cells.is_empty() {
            return f64::INFINITY;
        }
        let ci = (p[0] / self.cell).floor() as i64;
        let cj = (p[1] / self.cell).floor() as i64;
        let mut best = f64::INFINITY;
        for dj in -1..=1 {
            for di in -1..=1 {
                if let Some(list) = self.cells.get(&(ci + di, cj + dj)) {
                    for &(a, b) in list {
                        best = best.min(crate::contour::point_to_segment_distance(p, a, b));
                    }
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    /// Rows across a plate at any angle, long and short: under a cell the grid's nearest is the nearest there is,
    /// and further off it says no less than a cell. What it keeps grows with the rows' length, not its square.
    #[test]
    fn a_grid_of_rows_finds_the_nearest_and_keeps_only_the_cells_they_cross() {
        let mut seed = 7u64;
        let mut next = |lo: f64, hi: f64| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            lo + (hi - lo) * ((seed >> 11) as f64 / (1u64 << 53) as f64)
        };
        let row = |a: [f64; 2], b: [f64; 2]| FillPolyline {
            pts: vec![a, b],
            widths: vec![0.45; 2],
            exposed_top: false,
        };
        let mut rows = Vec::new();
        for k in 0..60 {
            let (a, long) = ([next(-90.0, 90.0), next(-90.0, 90.0)], next(0.01, 60.0));
            let turn = match k % 4 {
                0 => std::f64::consts::FRAC_PI_4,
                1 => std::f64::consts::FRAC_PI_2 * f64::from(k % 8),
                _ => next(0.0, std::f64::consts::TAU),
            };
            rows.push(row(a, [a[0] + long * turn.cos(), a[1] + long * turn.sin()]));
        }
        let grid = SkinCoverage::from_polylines(&rows, 0.45);
        for _ in 0..4000 {
            // Near a row, or right on a cell's edge.
            let on = &rows[next(0.0, 59.999) as usize].pts;
            let s = next(0.0, 1.0);
            let mut p: [f64; 2] =
                std::array::from_fn(|i| on[0][i] + s * (on[1][i] - on[0][i]) + next(-0.6, 0.6));
            if next(0.0, 1.0) < 0.3 {
                p[0] = (p[0] / 0.45).round() * 0.45;
            }
            let nearest = rows
                .iter()
                .map(|r| crate::contour::point_to_segment_distance(p, r.pts[0], r.pts[1]))
                .fold(f64::INFINITY, f64::min);
            let found = grid.dist_within_cell(p);
            assert!(
                if nearest < 0.45 {
                    found == nearest
                } else {
                    found >= 0.45
                },
                "{p:?}: {found}, nearest {nearest}"
            );
        }
        let kept = |long: f64| {
            let rows = [row([0.0, 0.0], [long, long])];
            let grid = SkinCoverage::from_polylines(&rows, 0.45);
            grid.cells.values().map(Vec::len).sum::<usize>()
        };
        assert!(
            kept(200.0) < 11 * kept(20.0) && kept(200.0) < 2000,
            "{} and {}",
            kept(20.0),
            kept(200.0)
        );
    }
}
