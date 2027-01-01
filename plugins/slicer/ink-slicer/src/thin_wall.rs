use crate::contour::{ContourLoop, SliceField2D, point_to_segment_distance};

/// A variable-width centerline extrusion path generated for a thin wall/rib
/// whose inward offset vanished or narrowed below standard double-wall thickness.
#[derive(Clone, Debug)]
pub struct ThinWallPath {
    /// Ordered centerline vertices in bed coordinates.
    pub pts: Vec<[f64; 2]>,
    /// Local bead width (mm) per segment (`widths.len() == pts.len() - 1`).
    pub widths: Vec<f64>,
    /// Minimum physical wall thickness (mm) measured along this feature.
    pub min_thickness_mm: f64,
}

/// Thin-wall detection output for a single slice layer.
#[derive(Clone, Debug, Default)]
pub struct ThinWallLayerResult {
    /// Centerline paths emitted for thin features whose inward offset vanished.
    pub centerline_paths: Vec<ThinWallPath>,
    /// Every medial point thinner than the warning threshold on this layer: its local thickness
    /// and `(x, y)` in bed coordinates.
    pub thin_spots: Vec<(f64, [f64; 2])>,
}

/// Detect thin-wall regions on slice `z_bed` directly from the SDF:
/// 1. Finds solid regions (`f < 0`) not covered by any perimeter bead (typically features
///    thinner than `outer_wall_width_mm` where the `-w/2` iso-contour vanished) and extracts
///    exact medial-ridge centerline beads with variable extrusion width.
/// 2. Also measures local wall thickness across narrow ribs (even if `w <= thickness < warn_threshold`)
///    so `RiskReport` accurately flags all thin features below `1.2 * nozzle_diameter`.
pub fn detect_thin_walls(
    field2d: &SliceField2D,
    wall_loops: &[ContourLoop],
    outer_wall_width_mm: f64,
    nozzle_diameter_mm: f64,
) -> ThinWallLayerResult {
    let graph = crate::contour::MedialGraph::build(
        field2d,
        0.75 * outer_wall_width_mm,
        0.2 * nozzle_diameter_mm,
        0.75,
    );
    fixed_centerlines(&graph, wall_loops, outer_wall_width_mm, nozzle_diameter_mm)
}

pub(crate) fn fixed_centerlines(
    graph: &crate::contour::MedialGraph,
    wall_loops: &[ContourLoop],
    outer: f64,
    nozzle: f64,
) -> ThinWallLayerResult {
    let mut result = warnings(graph, nozzle);
    result.centerline_paths = graph.strands(0.75 * nozzle, |p, r| {
        if r > 0.75 * outer
            || wall_loops.iter().any(|lp| {
                lp.pts.iter().enumerate().any(|(i, &a)| {
                    point_to_segment_distance(p, a, lp.pts[(i + 1) % lp.pts.len()]) <= 0.58 * outer
                })
            })
        {
            return None;
        }
        Some((2. * r).clamp(0.55 * nozzle, 1.45 * outer))
    });
    result
}

pub(crate) fn warnings(graph: &crate::contour::MedialGraph, nozzle: f64) -> ThinWallLayerResult {
    ThinWallLayerResult {
        thin_spots: graph
            .nodes
            .iter()
            .filter(|c| 2. * c.r < 1.2 * nozzle)
            .map(|c| (2. * c.r, c.p))
            .collect(),
        ..Default::default()
    }
}
