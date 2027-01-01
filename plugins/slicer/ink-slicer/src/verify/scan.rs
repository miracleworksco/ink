mod deposition;
mod measure;
mod motion;

use crate::plan::{PathRole, PrintPlan};
use crate::sdf::SdfField;
use crate::seam::ScarfRampGuard;
use std::collections::HashMap;

/// Running state of the independent G-code parse in [`super::verify_gcode`]: the parsed
/// machine position plus every accumulated physical and geometric check.
pub(super) struct GcodeScan<'a> {
    pub(super) placed: &'a SdfField,
    bed_origin: [f64; 2],
    bed: [f64; 3],
    pub(super) q_max: f64,
    pub(super) fil_area: f64,
    expected_outer_iso: f64,
    expected_hole_iso: f64,
    first_layer_outer_iso: f64,
    first_layer_hole_iso: f64,
    plain_outer_offset: f64,
    first_layer_plain_outer_offset: f64,
    bridge_outer_clear: f64,
    first_layer_bridge_outer_clear: f64,
    lh: f64,
    first_layer_lh: f64,
    /// Layer 0's walls sit this much deeper (elephant-foot compensation), at nozzle Z
    /// `first_layer_z`; every other layer is checked at the plain offsets.
    elephant_foot_mm: f64,
    first_layer_z: f64,
    /// Highest legal travel lift (mm) and the lift state: filament retracted, and the Z a
    /// lift started from while the nozzle is up.
    max_hop: f64,
    max_retract_mm: f64,
    retracted: bool,
    hop_from: Option<f64>,
    /// True after a `; LAYER:` comment until the layer's first Z move or depositing move, so a
    /// retracted layer end followed by `G0 Z{next_z}` is recognized as a layer change, not a hop.
    expect_layer_z: bool,
    /// True only inside an explicit `; WIPE_RETRACT` .. `; WIPE_RETRACT_END` block.
    in_wipe_retract: bool,
    wipe_retract_e_sum: f64,
    current_retract_e_total: f64,
    pub(super) z_hop_moves: usize,
    pub(super) max_z_hop: f64,
    pub(super) z_hop_violations: usize,
    pub(super) bridge_clearance_violations: usize,
    pub(super) missing_outer_wall_violations: usize,
    pub(super) interior_protrusion_violations: usize,
    outer_wall_width: f64,
    inner_wall_max_search: f64,
    interior_min_clear: f64,
    interior_eval_tol: f64,

    cur_x: f64,
    cur_y: f64,
    cur_z: f64,
    cur_feed: f64, // mm/min
    cur_role: Option<PathRole>,
    prev_print_z: Option<f64>,
    pub(super) parsed_layer_zs: Vec<f64>,
    pub(super) parsed_layer_count: usize,

    pub(super) gcode_line_count: usize,
    pub(super) parsed_arc_count: usize,
    pub(super) invalid_arc_count: usize,
    pub(super) max_arc_radius_mismatch: f64,
    pub(super) parsed_line_count: usize,
    pub(super) parsed_travel_count: usize,
    pub(super) monotonic_z: bool,
    pub(super) inside_bed_bounds: bool,
    pub(super) positive_extrusion_ok: bool,
    pub(super) flow_violations: usize,
    pub(super) max_observed_flow: f64,
    pub(super) net_extruded_mm: f64,

    pub(super) outer_samples: usize,
    pub(super) verified_outer_wall_segs: usize,
    pub(super) outer_err_sum: f64,
    pub(super) outer_err_max: f64,
    pub(super) outer_worst_pt: Option<[f64; 3]>,

    pub(super) hole_samples: usize,
    pub(super) verified_hole_wall_segs: usize,
    pub(super) hole_arc_count: usize,
    pub(super) hole_err_sum: f64,
    pub(super) constrained_hole_max: f64,
    pub(super) constrained_hole_worst: Option<[f64; 3]>,
    pub(super) hole_err_max: f64,
    pub(super) hole_worst_pt: Option<[f64; 3]>,

    pub(super) sharp_corner_count: usize,
    pub(super) sharp_corner_max_err: f64,
    pub(super) sharp_corner_worst_pt: Option<[f64; 3]>,

    // Track consecutive OuterWall line segments to evaluate sharp 90-degree corners.
    prev_outer_seg: Option<([f64; 2], [f64; 2], f64)>,

    // The SDF checks, in parse order, measured together by `measure` once every line is read.
    outer_checks: Vec<WallSample>,
    hole_checks: Vec<WallSample>,
    /// `hole_checks[start..]` sharing one layer's topology cache: a new run starts where the
    /// sample plane moves (by 1e-9 mm or more) off the run's first.
    hole_runs: Vec<usize>,
    corner_checks: Vec<CornerRay>,
    bridge_checks: Vec<BridgeCheck>,
    layer_outer_segs: HashMap<u64, Vec<([f64; 2], [f64; 2])>>,
    inner_wall_checks: Vec<InnerWallCheck>,
    /// Distance to the next adjacency sample in the current continuous wall.
    inner_next_mm: f64,
    interior_checks: Vec<InteriorCheck>,

    /// Scarf ramps (`; SCARF_UP` .. `; SCARF_BODY`) are booked at their layer's Z, so ramps pass
    /// while monotonic Z and the layer count stay strict everywhere else.
    pub(super) scarf: ScarfRampGuard,
}

/// One wall centerline sample: point, outward unit normal, SDF sample plane and bead offset.
struct WallSample {
    p: [f64; 2],
    n_out: [f64; 2],
    z_s: f64,
    bead_offset: f64,
    outer_wall_offset: f64,
}

/// One convex corner's miter ray: from vertex `pb` along `dir`, expected to reach air at
/// `miter_len` (or, where air comes sooner, the vertex `bead_offset` from its nearest air).
struct CornerRay {
    pb: [f64; 2],
    dir: [f64; 2],
    z_s: f64,
    miter_len: f64,
    bead_offset: f64,
}

/// One bridge strand sample checked for strict containment and outer-wall clearance.
struct BridgeCheck {
    p: [f64; 2],
    z_s: f64,
    outer_clear: f64,
}

/// One `InnerWall` sample checked for a printed outer wall between it and the exterior surface.
struct InnerWallCheck {
    p: [f64; 2],
    n_out: [f64; 2],
    z_s: f64,
    outer_offset: f64,
}

/// One interior solid/skin/infill sample checked against protruding past the part exterior.
struct InteriorCheck {
    p: [f64; 2],
    z_s: f64,
}

/// One parsed G0/G1/G2/G3 motion command.
#[derive(Clone, Copy)]
struct Move<'c> {
    cmd: &'c str,
    nx: f64,
    ny: f64,
    nz: f64,
    has_x: bool,
    has_y: bool,
    has_z: bool,
    i_off: f64,
    j_off: f64,
    delta_e: f64,
}

impl<'a> GcodeScan<'a> {
    pub(super) fn new(placed: &'a SdfField, plan: &PrintPlan) -> Self {
        let w0 = plan.settings.layer0_outer_wall_width_mm();
        let xy_c = plan.settings.xy_contour_compensation_mm.unwrap_or(0.0);
        Self {
            placed,
            bed_origin: plan.machine.bed_origin_mm,
            bed: plan.machine.bed_size_mm,
            q_max: plan.machine.max_volumetric_flow_mm3_s,
            fil_area: plan.material.filament_area_mm2(),
            expected_outer_iso: -0.5 * plan.settings.outer_wall_width_mm + xy_c,
            expected_hole_iso: -(0.5 * plan.settings.outer_wall_width_mm
                + plan.material.hole_xy_compensation_mm),
            first_layer_outer_iso: -0.5 * w0 + xy_c,
            first_layer_hole_iso: -(0.5 * w0 + plan.material.hole_xy_compensation_mm),
            plain_outer_offset: 0.5 * plan.settings.outer_wall_width_mm,
            first_layer_plain_outer_offset: 0.5 * w0,
            bridge_outer_clear: if plan.settings.wall_count >= 2 {
                (plan.settings.outer_wall_width_mm - 0.02).max(0.0)
            } else {
                (0.5 * plan.settings.outer_wall_width_mm - xy_c - 0.02).max(0.0)
            },
            first_layer_bridge_outer_clear: {
                let efc = plan.motion_quality.elephant_foot_compensation_mm.max(0.0);
                if plan.settings.wall_count >= 2 {
                    (efc + w0 - 0.02).max(0.0)
                } else {
                    (efc + 0.5 * w0 - xy_c - 0.02).max(0.0)
                }
            },
            lh: plan.settings.layer_height_mm,
            first_layer_lh: plan.settings.layer0_height_mm(),
            elephant_foot_mm: plan.motion_quality.elephant_foot_compensation_mm,
            first_layer_z: plan.layers.first().map_or(f64::NAN, |l| l.z_gcode_mm),
            max_hop: plan.motion_quality.z_hop_mm,
            max_retract_mm: plan.machine.retraction_mm,
            retracted: false,
            hop_from: None,
            expect_layer_z: false,
            in_wipe_retract: false,
            wipe_retract_e_sum: 0.0,
            current_retract_e_total: 0.0,
            z_hop_moves: 0,
            max_z_hop: 0.0,
            z_hop_violations: 0,
            bridge_clearance_violations: 0,
            missing_outer_wall_violations: 0,
            interior_protrusion_violations: 0,
            outer_wall_width: plan.settings.outer_wall_width_mm,
            inner_wall_max_search: (plan.settings.wall_count.max(1) as f64)
                * plan.settings.inner_wall_width_mm
                + plan.settings.outer_wall_width_mm
                + 0.5,
            interior_min_clear: {
                let min_w = plan
                    .settings
                    .skin_width_mm
                    .min(plan.settings.outer_wall_width_mm)
                    .min(plan.settings.infill_width_mm);
                let neg_hole = (-plan.material.hole_xy_compensation_mm).max(0.0);
                (0.5 * min_w - xy_c.max(0.0) - neg_hole - 0.08).max(0.0)
            },
            interior_eval_tol: 0.02
                + xy_c.max(0.0)
                + (-plan.material.hole_xy_compensation_mm).max(0.0),

            cur_x: 0.0f64,
            cur_y: 0.0f64,
            cur_z: 0.0f64,
            cur_feed: 1200.0f64,
            cur_role: None,
            prev_print_z: None,
            parsed_layer_zs: Vec::new(),
            parsed_layer_count: 0usize,

            gcode_line_count: 0usize,
            parsed_arc_count: 0usize,
            invalid_arc_count: 0usize,
            max_arc_radius_mismatch: 0.0f64,
            parsed_line_count: 0usize,
            parsed_travel_count: 0usize,
            monotonic_z: true,
            inside_bed_bounds: true,
            positive_extrusion_ok: true,
            flow_violations: 0usize,
            max_observed_flow: 0.0f64,
            net_extruded_mm: 0.0f64,

            outer_samples: 0usize,
            verified_outer_wall_segs: 0usize,
            outer_err_sum: 0.0f64,
            outer_err_max: 0.0f64,
            outer_worst_pt: None,

            hole_samples: 0usize,
            verified_hole_wall_segs: 0usize,
            hole_arc_count: 0usize,
            hole_err_sum: 0.0f64,
            constrained_hole_max: 0.0,
            constrained_hole_worst: None,
            hole_err_max: 0.0f64,
            hole_worst_pt: None,

            sharp_corner_count: 0usize,
            sharp_corner_max_err: 0.0f64,
            sharp_corner_worst_pt: None,

            prev_outer_seg: None,
            outer_checks: Vec::new(),
            hole_checks: Vec::new(),
            hole_runs: Vec::new(),
            corner_checks: Vec::new(),
            bridge_checks: Vec::new(),
            layer_outer_segs: HashMap::new(),
            inner_wall_checks: Vec::new(),
            inner_next_mm: 0.0,
            interior_checks: Vec::new(),
            scarf: ScarfRampGuard::default(),
        }
    }
}

/// Geometry of a parsed arc, computed once for flow and subsequent sampling.
#[derive(Clone, Copy)]
struct ArcPath {
    cx: f64,
    cy: f64,
    r: f64,
    ccw: bool,
    a0: f64,
    sweep: f64,
}

impl ArcPath {
    fn angle_at(self, frac: f64) -> f64 {
        if self.ccw {
            self.a0 + frac * self.sweep
        } else {
            self.a0 - frac * self.sweep
        }
    }

    fn point(self, cos: f64, sin: f64) -> [f64; 2] {
        [self.cx + self.r * cos, self.cy + self.r * sin]
    }

    fn outward_normal(self, cos: f64, sin: f64) -> [f64; 2] {
        if self.ccw { [cos, sin] } else { [-cos, -sin] }
    }
}
