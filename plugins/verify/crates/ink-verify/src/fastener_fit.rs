//! Exact-SDF fastener thread-engagement, blind-hole bottoming, head/counterbore seating,
//! and bearing-seat fit verification.
//!
//! Complements static interference checks by catching mechanical assembly failure modes that
//! slip past generic collision checks (especially when `(contact ...)` zones mask threads or
//! when a fastener is too short or floating in air):
//! - `fastener_short_engagement`: thread engagement depth below material minimum
//!   (under a turn, or weaker than its screw where more would go in: [`strength`]; or an under-engaged nut)
//! - `fastener_bottomed_out`: screw tip penetrating solid floor of a blind tapped hole or
//!   undrilled host before the head can clamp the joint
//! - `fastener_unseated_head`: planar or countersunk head floating in air (missing washer /
//!   wrong stackup length) or head sinking into an undersized counterbore or countersink
//! - `fastener_tight_counterbore`: recessed counterbore radial clearance around a socket/cap head
//!   below manufacturing clearance minimum
//! - `fastener_insufficient_bearing`: too little support on the bearing face or cone
//!   (oversized clearance hole or head overhanging a flange edge)
//! - `fastener_tip_clearance`: less left under the tip than the screw's own length tolerance
//! - `fastener_tool_blocked`: the driver's way to a head, or the screw's own way in along its length,
//!   is blocked by a solid that cannot go on after it ([`order`])
//! - `fastener_wire_unsettled`: driving the screw first would require a lift or a feed
//!   of the wire that could not be established or ruled out
//! - `nut_overhang` / `nut_unseated`: a nut overhangs its seat or bears on nothing
//! - `washer_support_unsettled` / `nut_support_unsettled`: too little support confirmed to judge the seat
//! - `washer_unseated` / `washer_overhang`: catalog washer floating in air, overhanging a flange
//!   edge / oversized hole, or clipping a counterbore wall
//! - `bearing_seat_interference` / `bearing_unseated` / `bearing_loose_seat`: catalog bearing
//!   inner-race shaft fit and outer-race housing pocket fit

mod order;
mod strength;

use crate::dfm::DfmSeverity;
use crate::fastener::FastenerKind;
use crate::joints::probe::{DIRS8, RelPart};
use crate::joints::screw::{Bite, CONE_RINGS, HOLE_MM, Hole, Screw, Stated, core_intrusion_at, hole_at, needs_stated_hole, plain_bore_at, size, thread_jams_at};
use crate::rigid::RigidTransform;
use crate::scene::{AssemblyScene, BearingSpec, FastenerDrive, PartRole, PlacedPart, ThreadedReceiverKind};
use crate::tool_access::tools::ToolSpec;
use crate::types::Aabb;
use ink_core::V3;
use ink_core::eval::Ctx;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const N_HEAD_DIRS: usize = 12;
// Resolve the fraction of a countersink cut away at a flange edge to about 3% per ring.
const N_CONE_DIRS: usize = 32;
/// Directions sampled around a bearing race: every 5.6 degrees, so the arcs of a rounded-hex shaft
/// or the lands of a splined one are each sampled.
const N_BRG_DIRS: usize = 64;

/// What kind of thing a screw's thread is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadMaterialClass {
    /// Steel, stainless steel, brass, bronze, titanium, iron.
    Steel,
    /// Aluminum alloys, magnesium, zinc.
    Aluminum,
    /// Polymers, 3D-printed plastics, FR4/G10 composites.
    Plastic,
    /// Dedicated threaded hardware (ISO hex nut, locknut, PEM clinch nut, T-nut), which has its own rule.
    HardwareNut,
}

impl ThreadMaterialClass {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Steel => "steel/brass",
            Self::Aluminum => "aluminum",
            Self::Plastic => "plastic",
            Self::HardwareNut => "nut/insert",
        }
    }
}

/// Options for [`check_fastener_fit`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FastenerFitOptions {
    /// Part names to check (`None` checks all catalog screws and bearings).
    pub parts: Option<Vec<String>>,
    /// Maximum allowable axial air gap (mm) under a headed screw bearing face before reporting
    /// `fastener_unseated_head`.
    pub max_head_air_gap_mm: f64,
    /// Minimum solid radial intrusion (mm) into a screw head side wall (undersized counterbore)
    /// before reporting `fastener_unseated_head`.
    pub counterbore_clash_tol_mm: f64,
    /// Minimum solid core intrusion (mm) into a blind tapped hole floor before reporting
    /// `fastener_bottomed_out`.
    pub bottom_out_tol_mm: f64,
    /// Check axial hex-key / driver engagement clearance along each screw's head approach axis.
    pub check_tool_access: bool,
    /// Minimum axial driver engagement clearance above a screw head as a multiple of nominal
    /// thread diameter `d` (clamped to `[3.0, 12.0]` mm).
    pub min_driver_clearance_ratio: f64,
    /// Minimum radial clearance (mm) between a recessed socket/cap head OD and a surrounding
    /// counterbore wall before reporting `fastener_tight_counterbore`.
    pub min_counterbore_radial_clearance_mm: f64,
    /// Minimum fraction of a headed screw's bearing annulus samples (`0..=1`) that must sit on
    /// solid material within `max_head_air_gap_mm` before reporting `fastener_insufficient_bearing`.
    pub min_head_bearing_frac: f64,
    /// Check catalog washers for seating, overhang, and counterbore clipping.
    pub check_washers: bool,
    /// Minimum confirmed fraction of a washer or nut face when it bears on just one side of the bolt.
    /// Opposed supports are screened separately on the least supported half of the face.
    pub min_washer_support_frac: f64,
    /// Check catalog bearings (`bearing_seat_*`).
    pub check_bearings: bool,
    /// Maximum radial play (mm) a bearing race may have on a machined seat (a turned shaft, a bored
    /// pocket, or a part of unknown process) before reporting `bearing_loose_seat`. 0.05 mm radial is
    /// 0.1 mm on the diameter, past even a loose G7/g6 location fit.
    pub max_bearing_radial_gap_mm: f64,
    /// Maximum radial play (mm) a bearing race may have on a printed, molded or cut-sheet seat, whose
    /// holes hold a coarser tolerance.
    pub max_bearing_radial_gap_coarse_mm: f64,
    /// Maximum radial interference (mm) of a shaft or housing into a bearing race before reporting
    /// `bearing_seat_interference`. 0.015 mm radial covers a press fit up to p6 on small bearings.
    pub max_bearing_interference_mm: f64,
}

impl Default for FastenerFitOptions {
    fn default() -> Self {
        Self {
            parts: None,
            max_head_air_gap_mm: 0.25,
            counterbore_clash_tol_mm: 0.05,
            bottom_out_tol_mm: 0.05,
            check_tool_access: true,
            min_driver_clearance_ratio: 1.5,
            min_counterbore_radial_clearance_mm: 0.10,
            min_head_bearing_frac: 0.35,
            check_washers: true,
            min_washer_support_frac: 0.40,
            check_bearings: true,
            max_bearing_radial_gap_mm: 0.05,
            max_bearing_radial_gap_coarse_mm: 0.15,
            max_bearing_interference_mm: 0.015,
        }
    }
}

/// One structured fastener-fit or bearing-seat diagnostic.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FastenerFitDiagnostic {
    pub severity: DfmSeverity,
    pub code: String,
    pub part: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mate: Option<String>,
    pub rule: String,
    pub measured: f64,
    pub limit: f64,
    pub unit: String,
    pub location_mm: V3,
    pub message: String,
    pub fix_hint: String,
}

/// Exact SDF measurement summary for one checked screw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FastenerMeasurement {
    pub part: String,
    pub diameter_mm: f64,
    pub pitch_mm: f64,
    pub length_mm: f64,
    pub is_headed: bool,
    pub is_countersunk: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_material: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_class: Option<ThreadMaterialClass>,
    pub engaged_mm: f64,
    /// The thread it needs: a nut's share of its own, what the model states, or what holds all a class 8.8 screw is rated for, or this one
    /// where that is less (in plastic two diameters, if that is shorter). `None` where nothing it is in, or no strength of it, is known, and
    /// for a set screw unless the nut or the model sets a geometric minimum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_mm: Option<f64>,
    /// Reference or typical stock, not the measured strength of this receiver.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assumed_stock: Option<String>,
    /// What the thread holds before it strips, and what the screw is rated for, N: reckoned from strengths, not measured. A set screw is
    /// rated for no tension, and the first is then of the thread it is in alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_holds_n: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screw_rated_n: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_available_mm: Option<f64>,
    /// The part of a full thread's height the screw cuts into the receiver, when under half.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shallow_thread_frac: Option<f64>,
    /// What is left between the tip and the first material under it, when within 1 mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip_clearance_mm: Option<f64>,
    /// The pitch of the receiver's modelled thread when it is not the screw's (nothing engages).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_pitch_mm: Option<f64>,
    pub bottomed_out_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_seat_part: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_air_gap_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_bearing_area_frac: Option<f64>,
    pub counterbore_intrusion_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterbore_radial_clearance_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_clearance_mm: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_blocked_by: Option<String>,
    /// The driver is blocked at the loaded pose but reaches the screw at this moment of the
    /// model's own motion (the sampled clear moment nearest the loaded one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_access_at_time_s: Option<f64>,
    pub passed: bool,
}

/// Exact SDF measurement summary for one checked catalog washer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WasherMeasurement {
    pub part: String,
    pub inner_diameter_mm: f64,
    pub outer_diameter_mm: f64,
    pub thickness_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat_part: Option<String>,
    pub support_area_frac: f64,
    /// Half-width of the area interval on the measured annulus.
    #[serde(default)]
    pub support_area_error: f64,
    /// Least confirmed fraction of any half of the annulus, relative to that half.
    #[serde(default)]
    pub weakest_half: f64,
    pub supported_sectors: usize,
    pub radial_intrusion_mm: f64,
    /// Geometric seat only. Whether tightening pulls the washer through is not checked.
    pub passed: bool,
}

/// Exact SDF measurement summary for one checked catalog bearing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BearingMeasurement {
    pub part: String,
    pub bore_mm: f64,
    pub od_mm: f64,
    pub width_mm: f64,
    pub is_linear: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shaft_part: Option<String>,
    /// How far the inner race can shift radially on its shaft (`None`: no shaft holds it all round).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shaft_radial_gap_mm: Option<f64>,
    /// Deepest radial interference of any part into the inner race.
    pub shaft_interference_mm: f64,
    /// The part holding the outer race in the most directions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub housing_part: Option<String>,
    /// Every part holding the outer race (both halves of a split housing), by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub housing_parts: Vec<String>,
    /// How far the outer race can shift radially in its housing (`None`: no housing holds it all round).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub housing_radial_gap_mm: Option<f64>,
    pub housing_coverage_frac: f64,
    pub housing_interference_mm: f64,
    /// Held along its axis both ways: a stop within [`AXIAL_PLAY_MM`] past each face, or a seat
    /// with no measured clearance all round, or a declared bond on a full seat (a linear bearing slides on its rod by design: `true`).
    pub axially_located: bool,
    pub passed: bool,
}

/// Complete report returned by [`check_fastener_fit`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FastenerFitReport {
    pub verdict: crate::CheckVerdict,
    pub passed: bool,
    pub n_fasteners_checked: usize,
    #[serde(default)]
    pub n_washers_checked: usize,
    pub n_bearings_checked: usize,
    #[serde(default)]
    pub n_inserts_checked: usize,
    pub n_errors: usize,
    pub n_warnings: usize,
    /// Warnings that something could not be measured ([`FastenerFitDiagnostic::not_known`]).
    #[serde(default)]
    pub n_not_known: usize,
    /// What is here that it does not ask about, or could not.
    #[serde(default)]
    pub not_checked: Vec<String>,
    pub diagnostics: Vec<FastenerFitDiagnostic>,
    pub fasteners: Vec<FastenerMeasurement>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub washers: Vec<WasherMeasurement>,
    pub bearings: Vec<BearingMeasurement>,
    pub wall_ms: f64,
}

/// A thread in plastic as long as is of use, or as there can be: reckoned from a typical strength, and mostly weaker than its screw, so
/// whether it holds rests on the load, which nothing here asks. No fault, and no proof. `measured` is its share of what is asked of it.
const IN_PLASTIC: &str = "fastener_thread_in_plastic";
const STOCK_ESTIMATE: &str = "fastener_stock_estimate";
/// A set screw's thread in stock of a known strength. What its tip must press with is asked by nothing here, so this too is no proof.
const SET_SCREW: &str = "fastener_set_screw";

impl FastenerFitDiagnostic {
    /// Whether a pass depends on a reference grade or plastic strength, or on a load nothing asks.
    pub fn is_estimate(&self) -> bool {
        matches!(self.code.as_str(), IN_PLASTIC | STOCK_ESTIMATE | SET_SCREW)
    }

    /// Does it say that something here could not be measured, so that the design is neither sound nor at fault there? The one
    /// list of codes that mean it.
    pub fn not_known(&self) -> bool {
        self.severity == DfmSeverity::Warning
            && matches!(
                self.code.as_str(),
                "heat_set_unmeasured"
                    | "fastener_not_measured"
                    | "fastener_stated_thread"
                    | "fastener_engagement_unsettled"
                    | "fit_spring_travel"
                    | "fastener_wire_unsettled"
                    | "fastener_tool_access_unsettled"
                    | "bearing_bond_unsettled"
                    | "fastener_clamp_intent"
                    | "washer_support_unsettled"
                    | "nut_support_unsettled"
            )
    }
}

impl FastenerFitReport {
    pub fn with_code(&self, code: &str) -> Vec<&FastenerFitDiagnostic> {
        self.diagnostics.iter().filter(|d| d.code == code).collect()
    }

    /// A short thread warning already gives the strip estimate. Proof keeps it
    /// open, and the standalone command must not call it an unqualified pass.
    pub fn passed_on_estimates(&self) -> bool {
        self.passed && self.diagnostics.iter().any(|d| d.is_estimate() || d.code == "fastener_short_engagement")
    }

    pub fn plain_text_summary(&self) -> String {
        let word = if self.passed_on_estimates() { "PASSED ON ESTIMATES" } else { self.verdict.word() };
        let ms = self.wall_ms;
        let counts = [(self.n_fasteners_checked, "screw"), (self.n_washers_checked, "washer"), (self.n_inserts_checked, "insert"), (self.n_bearings_checked, "bearing")];
        let measured: Vec<String> = counts.iter().filter(|c| c.0 > 0).map(|(n, what)| format!("{n} {what}(s)")).collect();
        let mut s = match self.verdict {
            crate::CheckVerdict::NothingToCheck => format!("Fastener & bearing fit: {word}: no screw, washer, insert or bearing it can measure is here ({ms:.0} ms)\n"),
            _ if measured.is_empty() => format!("Fastener & bearing fit: {word} — {} warning(s), and no screw, washer, insert or bearing measured ({ms:.0} ms)\n", self.n_warnings),
            _ => format!("Fastener & bearing fit: {word} — {} error(s), {} warning(s) across {} in {ms:.0} ms\n", self.n_errors, self.n_warnings, measured.join(", ")),
        };
        let confirmed = |w: &WasherMeasurement| w.support_area_frac - w.support_area_error;
        if let Some(w) = self.washers.iter().min_by(|a, b| confirmed(a).total_cmp(&confirmed(b))) {
            s.push_str(&format!(
                "Least confirmed washer support is {:.2}% on '{}', with {:.2}% in its least supported half. This checks seating only. Tightening may still pull a washer through.\n",
                percent_down(confirmed(w)),
                w.part,
                percent_down(w.weakest_half)
            ));
        }
        for d in &self.diagnostics {
            let sev = match d.severity {
                DfmSeverity::Error => "ERROR",
                DfmSeverity::Warning => "WARN",
                DfmSeverity::Info => "INFO",
            };
            let mate = d.mate.as_deref().map_or_else(String::new, |m| format!(" ↔ {m}"));
            let l = d.location_mm;
            let numbers = if d.unit.is_empty() { String::new() } else { format!("measured {:.3} {}, limit {:.3} {}; ", d.measured, d.unit, d.limit, d.unit) };
            s.push_str(&format!(
                "{sev} {} [{}{mate}] at ({:.3}, {:.3}, {:.3}) mm: {} ({numbers}{})\n    fix: {}\n",
                d.code, d.part, l[0], l[1], l[2], d.message, d.rule, d.fix_hint
            ));
        }
        s
    }
}

/// Precomputed local geometry profile of a unique washer shape (computed once per `shape_id`).
struct WasherProfile {
    z_lo: f64,
    z_hi: f64,
    r_inner: f64,
    r_outer: f64,
}

fn prepare_shapes<'a>(scene: &AssemblyScene, indices: impl Iterator<Item = &'a usize>, opts: &FastenerFitOptions) {
    // Pre-build local octrees in parallel for every shape touched by our screws (including
    // driver approach corridors), washers, bearings, and their AABB neighbors.
    let mut needed_shapes: Vec<usize> = Vec::new();
    for &idx in indices {
        needed_shapes.push(scene.parts[idx].shape_id);
        let mut box_exp = scene.parts[idx].world_aabb.expand(2.5);
        if opts.check_tool_access
            && let Some(spec) = &scene.parts[idx].fastener
            && spec.kind == FastenerKind::Screw
            && let Some(d) = spec.thread_diameter_mm
        {
            let own = scene.shapes[scene.parts[idx].shape_id].local_aabb;
            let up = (opts.min_driver_clearance_ratio * d).clamp(3.0, 12.0).max(-own.lo[2]) + 0.5;
            let tool_world = scene.parts[idx].pose.apply_aabb(&Aabb::new([own.lo[0], own.lo[1], own.hi[2]], [own.hi[0], own.hi[1], own.hi[2] + up]));
            box_exp = box_exp.union(&tool_world);
        }
        for other in &scene.parts {
            if other.id != idx && other.world_aabb.intersect(&box_exp).is_some() {
                needed_shapes.push(other.shape_id);
            }
        }
    }
    scene.prebuild_octrees(needed_shapes);
}

/// Run exact-SDF fastener thread-engagement, blind-hole bottoming, head/counterbore seating,
/// driver tool-access, washer seating/overhang, and bearing-seat fit verification on `scene`.
pub fn check_fastener_fit(scene: &AssemblyScene, opts: &FastenerFitOptions) -> Result<FastenerFitReport, String> {
    let t0 = std::time::Instant::now();
    if !(opts.max_head_air_gap_mm >= 0.0 && opts.counterbore_clash_tol_mm > 0.0 && opts.bottom_out_tol_mm > 0.0) {
        return Err("tolerances must be finite and positive".into());
    }
    if !(opts.min_driver_clearance_ratio >= 0.0
        && opts.min_counterbore_radial_clearance_mm >= 0.0
        && (0.0..=1.0).contains(&opts.min_head_bearing_frac)
        && (0.0..=1.0).contains(&opts.min_washer_support_frac))
    {
        return Err("tool-access, counterbore, bearing-area, and washer-support limits must be valid".into());
    }

    let selected: Option<Vec<usize>> = match &opts.parts {
        Some(names) => Some(names.iter().map(|n| scene.find_parts(n)).collect::<Result<Vec<_>, _>>()?.concat()),
        None => None,
    };
    let want = |idx: usize| match &selected {
        Some(list) => list.contains(&idx),
        None => scene.parts[idx].role != PartRole::Reference,
    };

    let all_screws: Vec<usize> = (0..scene.parts.len()).filter(|&i| size(scene, i).is_some()).collect();

    let screw_indices: Vec<usize> = all_screws.iter().copied().filter(|&i| want(i)).collect();

    let washer_indices: Vec<usize> = if opts.check_washers {
        (0..scene.parts.len()).filter(|&i| want(i) && scene.parts[i].fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Washer)).collect()
    } else {
        Vec::new()
    };

    let bearing_indices: Vec<usize> = if opts.check_bearings { (0..scene.parts.len()).filter(|&i| want(i) && scene.parts[i].bearing.is_some()).collect() } else { Vec::new() };

    prepare_shapes(scene, screw_indices.iter().chain(&washer_indices).chain(&bearing_indices), opts);

    let washer_thickness: FxHashMap<usize, f64> = washer_indices.iter().map(|&w| (scene.parts[w].shape_id, scene.parts[w].fastener.as_ref().expect("washer").length_mm)).collect();
    let washer_profiles: FxHashMap<usize, WasherProfile> = washer_thickness.into_par_iter().map(|(sid, h)| (sid, ring_profile(scene, sid, h))).collect();

    // Evaluate all screws, washers, and bearings in parallel.
    let mut screw_results: Vec<(FastenerMeasurement, Vec<FastenerFitDiagnostic>)> =
        screw_indices.par_iter().map(|&s| check_one_screw(scene, s, &scene.screw(s).expect("screw"), opts)).collect();

    // A stated thread that no screw was measured against says nothing of the model.
    let mut stated: BTreeMap<usize, ((usize, usize), bool)> = BTreeMap::new();
    for (&(s, k), &(.., n)) in &scene.stated_threads {
        let met = screw_results.iter().any(|(m, _)| m.part == scene.parts[s].name && m.receiver.as_ref() == Some(&scene.parts[k].name));
        let entry = stated.entry(n).or_insert(((s, k), false));
        *entry = ((s, k).min(entry.0), entry.1 || met);
    }
    let unmeasured = stated
        .into_values()
        .filter(|(_, met)| !met && selected.is_none())
        .map(|((s, k), _)| {
            let (screw, part) = (&scene.parts[s], &scene.parts[k]);
            FastenerFitDiagnostic {
                severity: DfmSeverity::Warning,
                code: "fastener_stated_thread".into(),
                part: screw.name.clone(),
                mate: Some(part.name.clone()),
                rule: "a stated thread is measured".into(),
                measured: 0.0,
                limit: 0.0,
                unit: "".into(),
                location_mm: screw.pose.t,
                message: format!(
                    "'{}' is stated to cut its own thread in '{}', and was not measured there: it is no screw with a thread size in its record, or its thread is not in that part.",
                    screw.name, part.name
                ),
                fix_hint: "State the pair that meets, and give the screw a record: (attr spec (data family \"button-head\" dimensions (data d D p PITCH)))".into(),
            }
        })
        .collect::<Vec<_>>();

    if opts.check_tool_access
        && !screw_indices.is_empty()
        && let Some(order) = order::Order::new(scene, &all_screws, want, opts)
    {
        screw_results.par_iter_mut().zip(&screw_indices).for_each(|((m, diags), &s)| {
            if !order.over(s).is_empty() {
                check_driver_access(scene, &Corridor::of(scene, s, opts), &order, m, diags);
            }
        });
    }

    let washer_results: Vec<(WasherMeasurement, Vec<FastenerFitDiagnostic>)> =
        washer_indices.par_iter().map(|&w| check_one_washer(scene, w, &washer_profiles[&scene.parts[w].shape_id], opts)).collect();

    let bearing_results: Vec<(BearingMeasurement, Vec<FastenerFitDiagnostic>)> = bearing_indices
        .par_iter()
        .map(|&b| {
            let spec = scene.parts[b].bearing.expect("bearing");
            check_one_bearing(scene, b, spec, opts)
        })
        .collect();

    let mut fasteners = Vec::with_capacity(screw_results.len());
    let mut washers = Vec::with_capacity(washer_results.len());
    let mut bearings = Vec::with_capacity(bearing_results.len());
    let mut diagnostics = unmeasured;
    diagnostics.extend(read_from_shape(scene, &screw_indices));
    diagnostics.extend(scene.unread_fasteners.iter().filter(|&&k| want(k)).map(|&k| not_measured(scene, k)));
    let inserts: Vec<_> = scene.inserts().iter().filter(|i| want(i.part)).collect();

    for (m, diags) in screw_results {
        fasteners.push(m);
        diagnostics.extend(diags);
    }
    for (m, diags) in washer_results {
        washers.push(m);
        diagnostics.extend(diags);
    }
    for (m, diags) in bearing_results {
        bearings.push(m);
        diagnostics.extend(diags);
    }

    // A receiver with no material is one thing to put right, however many screws are in it.
    let mut unnamed = rustc_hash::FxHashSet::default();
    diagnostics.retain(|d| d.code != "fastener_receiver_material_unknown" || unnamed.insert(d.mate.clone()));
    // So is an insert nobody could measure, however many there are of it.
    let mut unread: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in &inserts {
        match i.gripped() {
            Some(gripped) => {
                if !gripped {
                    diagnostics.push(loose_insert(&scene.parts[i.part]));
                }
                insert_fit(scene, i, &mut diagnostics);
                diagnostics.extend(spring_fit(scene, i.part, i.contacts()));
            }
            None => unread.entry(scene.parts[i.part].shape_id).or_default().push(i.part),
        }
    }
    diagnostics.extend(unread.values().map(|like| unmeasured_insert(&scene.parts[like[0]], like.len() - 1)));
    diagnostics.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.part.cmp(&b.part)).then_with(|| a.code.cmp(&b.code)));
    let n_errors = diagnostics.iter().filter(|d| d.severity == DfmSeverity::Error).count();
    let n_warnings = diagnostics.iter().filter(|d| d.severity == DfmSeverity::Warning).count();

    let n_not_known = diagnostics.iter().filter(|d| d.not_known()).count();
    let (mut not_checked, unasked) = left_out(scene, &want, selected.as_deref(), &screw_indices);
    // Proof summaries omit informational diagnostics. Keep the condition on access visible there too.
    let mut conditional = diagnostics.iter().filter(|d| d.code == "fastener_tool_access_build_order");
    if let Some(first) = conditional.next() {
        not_checked.push(format!("Assembly order for {} screw(s) with obstructed access. {}", 1 + conditional.count(), first.fix_hint));
    }
    let set: Vec<&str> = screw_indices.iter().map(|&s| &scene.parts[s]).filter(|p| p.fastener.as_ref().is_some_and(|f| f.is_set_screw)).map(|p| p.name.as_str()).collect();
    if let Some((first, rest)) = set.split_first() {
        let more = if rest.is_empty() { String::new() } else { format!(" and {} more", rest.len()) };
        not_checked.push(format!(
            "{first}{more}: {} set screw(s). ISO 898-5 gives no tensile rating. Check that each tip bears on the part it locks and confirm the maker's tightening torque and holding power",
            set.len()
        ));
    }
    let verdict = if n_errors > 0 {
        crate::CheckVerdict::Failed
    } else if n_not_known > 0 || unasked {
        crate::CheckVerdict::Incomplete
    } else if fasteners.len() + washers.len() + bearings.len() + inserts.len() > 0 {
        crate::CheckVerdict::Passed
    } else {
        crate::CheckVerdict::NothingToCheck
    };
    Ok(FastenerFitReport {
        verdict,
        passed: verdict == crate::CheckVerdict::Passed,
        n_fasteners_checked: fasteners.len(),
        n_washers_checked: washers.len(),
        n_bearings_checked: bearings.len(),
        n_inserts_checked: inserts.len(),
        n_errors,
        n_warnings,
        n_not_known,
        not_checked,
        diagnostics,
        fasteners,
        washers,
        bearings,
        wall_ms: t0.elapsed().as_secs_f64() * 1000.0,
    })
}

/// The measurements are at the commanded pose. Only the relative motion of the
/// two mating parts matters, even when the entire joint rides on a spring.
fn spring_fit(scene: &AssemblyScene, id: usize, mates: impl IntoIterator<Item = usize>) -> Option<FastenerFitDiagnostic> {
    let spring = scene.spring_motion.as_ref()?;
    let part = &scene.parts[id].name;
    let mate = mates.into_iter().map(|k| &scene.parts[k].name).find(|m| spring.between(part, m))?;
    Some(FastenerFitDiagnostic {
        severity: DfmSeverity::Warning,
        code: "fit_spring_travel".into(),
        part: part.into(),
        mate: Some(mate.clone()),
        rule: "fit under spring deflection".into(),
        measured: 0.0,
        limit: 0.0,
        unit: String::new(),
        location_mm: scene.parts[id].pose.t,
        message: format!("Spring deflection can change the fit between '{part}' and '{mate}'. These measurements use the commanded position."),
        fix_hint: "Check the fit at the extremes of relative displacement under load.".into(),
    })
}

/// What of the design's hardware none of this looked at, and whether any of it is a fastener whose thread is there to be asked about.
fn left_out(scene: &AssemblyScene, want: &dyn Fn(usize) -> bool, selected: Option<&[usize]>, screws: &[usize]) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let named = |of: &[usize]| {
        let shown: Vec<&str> = of.iter().take(4).map(|&k| scene.parts[k].name.as_str()).collect();
        let more = if of.len() > 4 { format!(" and {} more", of.len() - 4) } else { String::new() };
        format!("{}{more}", shown.join(", "))
    };
    let mut met = rustc_hash::FxHashSet::default();
    for &s in screws {
        met.extend(scene.screw(s).and_then(|j| j.thread.map(|t| t.part)));
        met.extend(scene.round(s).into_iter().flatten().map(|r| r.0));
    }
    let of = |is: &dyn Fn(usize) -> bool| -> Vec<usize> { (0..scene.parts.len()).filter(|&k| want(k) && is(k)).collect() };
    let nuts = of(&|k| scene.parts[k].fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Nut) && !met.contains(&k));
    let unsized_ = of(&|k| scene.parts[k].unsized_fastener);
    if !nuts.is_empty() {
        out.push(format!("{}: {} nut(s) on no screw measured here. Place the screw each is on, with its thread size in its record", named(&nuts), nuts.len()));
    }
    if !unsized_.is_empty() {
        out.push(format!("{}: {} screw(s) whose record gives no thread size. Give it: dimensions (data d D p PITCH)", named(&unsized_), unsized_.len()));
    }
    let asked = !(nuts.is_empty() && unsized_.is_empty());
    // As many shafts and pins are shaped so, it does not leave the rest undecided.
    let shaped: Vec<usize> = scene.shaped_as_bolts.iter().copied().filter(|&k| want(k)).collect();
    if !shaped.is_empty() {
        out.push(format!("{}: {} part(s) shaped as bolts, that nothing calls one and no thread holds. If one is a bolt, name it so", named(&shaped), shaped.len()));
    }
    // A plain bushing is called one too, so it leaves the rest decided. A load-bearing block is none.
    let called = |name: &str| {
        let name = name.rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
        let mut words = name.split(|c: char| !c.is_ascii_alphabetic()).rev().filter(|w| w.len() > 1);
        words.next().is_some_and(|w| w == "bearing" || w == "bearings") && !words.next().is_some_and(|w| w == "load" || w == "weight")
    };
    let bearings = of(&|k| {
        let p = &scene.parts[k];
        !p.is_catalog && p.bearing.is_none() && p.role != PartRole::Reference && (called(&p.name) || p.catalog_name.as_deref().is_some_and(called))
    });
    if !bearings.is_empty() {
        out.push(format!(
            "{}: {} part(s) called bearings, with no record of their sizes, so how they fit was not measured. Use catalog bearings",
            named(&bearings),
            bearings.len()
        ));
    }
    if selected.is_none() {
        let context: Vec<usize> = (0..scene.parts.len()).filter(|&k| !want(k) && (scene.parts[k].is_fastener() || scene.parts[k].bearing.is_some())).collect();
        if !context.is_empty() {
            out.push(format!("{}: {} fastener(s) and bearing(s) of reference parts. To ask of one, name it: --part NAME", named(&context), context.len()));
        }
    }
    (out, asked)
}

/// Fasteners drawn in the design that were read from their shapes, once for each body.
fn read_from_shape(scene: &AssemblyScene, screws: &[usize]) -> Vec<FastenerFitDiagnostic> {
    let mut bodies: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for &s in screws {
        if let Some(from) = scene.parts[s].drawn_from.as_deref() {
            bodies.entry(from).or_default().push(s);
        }
    }
    let one = |(from, of): (&str, Vec<usize>)| {
        let screw = &scene.parts[of[0]];
        let profile = scene.screw(of[0]).expect("a screw").profile;
        let thread = if profile.plain { "It is drawn without a thread, so all of its shank is taken for one, of its size's coarse pitch" } else { "Its thread is the one drawn" };
        FastenerFitDiagnostic {
            severity: DfmSeverity::Info,
            code: "fastener_drawn".into(),
            part: from.into(),
            mate: None,
            rule: "a fastener with no record is read from its shape".into(),
            measured: profile.d,
            limit: profile.d,
            unit: "mm".into(),
            location_mm: screw.pose.t,
            message: format!("'{from}' is {} screw(s) drawn here, M{}x{} (the first): no record says so. {thread}.", of.len(), profile.d, profile.p),
            fix_hint: "Use catalog fasteners to have their heads, threads and strength checked as they are made.".into(),
        }
    };
    bodies.into_iter().map(one).collect()
}

/// A part called a fastener that is drawn, whole or in part, as none that can be read.
fn not_measured(scene: &AssemblyScene, k: usize) -> FastenerFitDiagnostic {
    let part = &scene.parts[k];
    FastenerFitDiagnostic {
        severity: DfmSeverity::Warning,
        code: "fastener_not_measured".into(),
        part: part.name.clone(),
        mate: None,
        rule: "a fastener is measured".into(),
        measured: 0.0,
        limit: 0.0,
        unit: "".into(),
        location_mm: part.world_aabb.center(),
        message: format!(
            "'{}' is called a fastener and was not measured: it has no record, and it, or some of it, is not drawn as a bolt with a head on a round shank of a standard size, a hexagon nut or a flat ring.",
            part.name
        ),
        fix_hint:
            "Use a catalog fastener, or give it a record: (attr spec (data family \"button-head\" dimensions (data d D p PITCH))). If it is no fastener, name it for what it is."
                .into(),
    }
}

fn insert_finding(part: &PlacedPart, severity: DfmSeverity, code: &str, [rule, message, fix_hint]: [String; 3]) -> FastenerFitDiagnostic {
    let h = part.heat_set.as_deref();
    FastenerFitDiagnostic {
        severity,
        code: code.into(),
        part: part.name.clone(),
        mate: None,
        rule,
        measured: 0.,
        limit: 0.,
        unit: String::new(),
        location_mm: part.pose.apply_point([0.0, 0.0, h.map_or(0.0, |h| 0.5 * h.installed_length_mm)]),
        message,
        fix_hint,
    }
}

/// A bore can clear the entire knurl. With two possible hosts, leave it open.
fn seat(scene: &AssemblyScene, i: &crate::joints::Insert) -> Option<(usize, ink::lang::heat_set::Seat)> {
    let insert = &scene.parts[i.part];
    let mount = insert.heat_set.as_ref()?;
    let center = insert.pose.apply_point([0., 0., mount.installed_length_mm / 2.]);
    let mut seats = scene.parts.iter().filter_map(|part| {
        if part.id == i.part
            || part.is_fastener()
            || (i.gripped() == Some(true) && !i.hosts().any(|k| k == part.id))
            || !(0..3).all(|d| part.world_aabb.lo[d] <= center[d] && center[d] <= part.world_aabb.hi[d])
        {
            return None;
        }
        let field = crate::dfm::geom::PartField::new(scene, part.id);
        let here = |p| field.f(insert.pose.apply_point(p));
        Some((part.id, mount.measure(&here, center)?))
    });
    let one = seats.next()?;
    seats.next().is_none().then_some(one)
}

fn insert_fit(scene: &AssemblyScene, i: &crate::joints::Insert, out: &mut Vec<FastenerFitDiagnostic>) {
    let insert = &scene.parts[i.part];
    let h = insert.heat_set.as_ref().expect("measured insert");
    let Some((host, seat)) = seat(scene, i) else {
        if i.gripped() == Some(true) {
            out.push(insert_finding(
                insert,
                DfmSeverity::Warning,
                "heat_set_unmeasured",
                [
                    "a pilot hole in a thermoplastic".into(),
                    format!("The pilot hole and host of heat-set insert '{}' could not be measured.", insert.name),
                    "Check the material and pilot hole against the insert's installation limits.".into(),
                ],
            ));
        }
        return;
    };
    let mut checks = Vec::new();
    crate::dfm::heat_set::check_seat(&scene.parts[host], insert, h, &seat, &mut checks);
    for d in checks {
        let (severity, code) = match d.code.as_str() {
            "heat_set_oversized_pilot_hole" if d.limit == h.outer_dia_mm && i.gripped() == Some(false) => continue,
            "heat_set_oversized_pilot_hole" | "heat_set_undersized_pilot_hole" => (DfmSeverity::Error, "heat_set_hole"),
            _ if d.unresolved() => (DfmSeverity::Warning, "heat_set_unmeasured"),
            code => (d.severity, code),
        };
        out.push(FastenerFitDiagnostic {
            severity,
            code: code.into(),
            part: insert.name.clone(),
            mate: Some(d.part),
            rule: d.rule,
            measured: d.measured,
            limit: d.limit,
            unit: d.unit,
            location_mm: d.location_mm,
            message: d.message,
            fix_hint: d.fix_hint,
        });
    }
}

/// A heat-set insert nothing grips (a hole split between two parts is gripped by both).
fn loose_insert(part: &PlacedPart) -> FastenerFitDiagnostic {
    let h = part.heat_set.as_deref().expect("it was measured");
    let knurl = h.outer_dia_mm;
    let texts = [
        format!("a hole narrower than the insert's knurl, Ø{knurl:.2} mm"),
        format!("Heat-set insert '{}' (Ø{knurl:.2} mm) is loose. Halfway up, its knurl bites no material on two opposite sides.", part.name),
        "Cut a pilot hole to the insert maker's limits.".into(),
    ];
    insert_finding(part, DfmSeverity::Error, "heat_set_loose", texts)
}

/// A heat-set insert nobody can tell the grip of, and `more` like it.
fn unmeasured_insert(part: &PlacedPart, more: usize) -> FastenerFitDiagnostic {
    let others = if more > 0 { format!(" (and {more} more like it)") } else { String::new() };
    let texts = [
        "an insert's grip is measured at its knurl".into(),
        format!("Heat-set insert '{}'{others} was not measured: no record gives its knurl, so whether anything grips it is not known.", part.name),
        "Use a catalog insert, or give its heat-set record the outer diameter, installed length and pilot hole limits.".into(),
    ];
    insert_finding(part, DfmSeverity::Warning, "heat_set_unmeasured", texts)
}

fn face_bound(shape: &crate::scene::LocalShape) -> f64 {
    (0.5 * (shape.local_aabb.hi[0] - shape.local_aabb.lo[0])).max(0.5 * (shape.local_aabb.hi[1] - shape.local_aabb.lo[1])).max(0.5)
}

fn ring_radii(scene: &AssemblyScene, shape_id: usize, z_mid: f64) -> Option<[f64; 2]> {
    let shape = &scene.shapes[shape_id];
    let ctx = &scene.ctx;
    let r_box = face_bound(shape);

    // Read across the face along +X.
    let solid = |r: f64| shape.is_solid_local([r, 0.0, z_mid], ctx);
    // Scan outward from 0 to find a solid sample inside the ring.
    let mut r_solid = None;
    for step in 1..=32 {
        let r = r_box * step as f64 / 32.0;
        if solid(r) {
            r_solid = Some(r);
            break;
        }
    }
    let rs = r_solid?;
    let (mut lo, mut hi) = (0.0, rs);
    for _ in 0..10 {
        let mid = 0.5 * (lo + hi);
        if solid(mid) { hi = mid } else { lo = mid }
    }
    let r_inner = hi;
    let (mut lo, mut hi) = (rs, r_box + 0.1);
    for _ in 0..10 {
        let mid = 0.5 * (lo + hi);
        if solid(mid) { lo = mid } else { hi = mid }
    }
    Some([r_inner, lo])
}

/// Measure a washer or nut up from its seat at z = 0. The catalog height can be a limit.
fn ring_profile(scene: &AssemblyScene, shape_id: usize, thickness: f64) -> WasherProfile {
    let shape = &scene.shapes[shape_id];
    let ctx = &scene.ctx;
    let z_lo = shape.local_aabb.lo[2];
    let z_hi = shape.local_aabb.hi[2];
    // Not its box's middle: the box is padded, and a shim is thinner than the padding.
    let z_mid = 0.5 * thickness;
    let r_box = face_bound(shape);
    let [r_inner, r_outer] = ring_radii(scene, shape_id, z_mid).unwrap_or([0.25 * r_box, r_box]);
    // Refine exact axial bottom/top faces of the washer ring (removes any AABB padding).
    let r_mid = 0.5 * (r_inner + r_outer);
    let mut z_lo_exact = z_lo;
    let mut z_hi_exact = z_hi;
    if shape.is_solid_local([r_mid, 0.0, z_mid], ctx) {
        let (mut a, mut b) = (z_lo, z_mid);
        for _ in 0..10 {
            let mid = 0.5 * (a + b);
            if shape.is_solid_local([r_mid, 0.0, mid], ctx) { b = mid } else { a = mid }
        }
        z_lo_exact = b;
        let (mut a, mut b) = (z_mid, z_hi);
        for _ in 0..10 {
            let mid = 0.5 * (a + b);
            if shape.is_solid_local([r_mid, 0.0, mid], ctx) { a = mid } else { b = mid }
        }
        z_hi_exact = a;
    }
    WasherProfile { z_lo: z_lo_exact, z_hi: z_hi_exact, r_inner, r_outer }
}

fn is_a_nut(part: &PlacedPart) -> bool {
    matches!(part.receiver_kind, Some(ThreadedReceiverKind::Nut | ThreadedReceiverKind::TNut | ThreadedReceiverKind::ClinchNut))
}

/// Plastic beyond two diameters adds little. Count the same thread in the fit and load checks.
fn counted_thread(class: Option<ThreadMaterialClass>, d: f64, length: f64) -> f64 {
    if class == Some(ThreadMaterialClass::Plastic) { length.min(strength::IN_PLASTIC * d) } else { length }
}

/// Only a whole steel designation is evidence for a nut's thread. A plated
/// finish changes no base metal. EN 10027-2 assigns material group 1 to steel.
fn hardware_steel(material: &str) -> bool {
    let lower = material.to_ascii_lowercase();
    let stock = lower.strip_suffix(" / trivalent chromate").unwrap_or(&lower);
    if let Some(number) = stock.strip_prefix("en 1.") {
        let digits = number.strip_suffix(" equivalent").unwrap_or(number);
        return digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit());
    }
    ink::materials::strength(stock).is_some_and(|s| s.name.starts_with("steel-") || s.name.starts_with("stainless-"))
}

/// A receiver's description and the engagement class established by its hardware,
/// stock or process. With no class, depth must be checked under each rule.
fn classify_material(part: &PlacedPart) -> (Option<String>, Option<ThreadMaterialClass>) {
    let mat_str = [part.material.as_deref(), part.record_material.as_deref()].into_iter().flatten().map(str::trim).find(|m| !m.is_empty()).map(str::to_string);
    // Only a bought nut with its original record can rely on its standard.
    // A shape, a local spec or an overridden material supplies no such evidence.
    if is_a_nut(part) && part.sourced_hardware && part.material.is_none() && mat_str.as_deref().is_none_or(hardware_steel) {
        return (mat_str, Some(ThreadMaterialClass::HardwareNut));
    }
    let printed = || {
        part.process.as_deref().is_some_and(|pr| {
            let l = pr.to_ascii_lowercase();
            l.contains("fdm") || l.contains("sla") || l.contains("print") || l.contains("mold")
        })
    };
    if mat_str.as_deref().is_some_and(names_metal_and_plastic) {
        return (mat_str, printed().then_some(ThreadMaterialClass::Plastic));
    }
    if let Some(cls) = material_thread_class(mat_str.as_deref().unwrap_or("")) {
        return (mat_str, Some(cls));
    }
    if printed() {
        return (mat_str, Some(ThreadMaterialClass::Plastic));
    }
    (mat_str, None)
}

/// Whether a description names both, as a whole product's does ("Metal gearbox, steel output shaft ... and plastic rear end cap"): which of
/// them a thread is in, it does not say.
fn names_metal_and_plastic(material: &str) -> bool {
    let named = ink::materials::stocks(material);
    // (Bare "metal" is no stock.)
    let metal = named.iter().any(|s| s.class == "metal") || material.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.eq_ignore_ascii_case("metal"));
    metal && named.iter().any(|s| matches!(s.class, "plastic" | "elastomer" | "composite"))
}

/// The engagement class a material description names, read word by word (a substring match reads the
/// "pla" in "zinc-plated" or "aluminum plates" as PLA). A plating names a finish, not the base metal, so
/// "zinc-plated steel" is steel. Mixed materials take the weakest class named. `None` when no word names one.
fn material_thread_class(material: &str) -> Option<ThreadMaterialClass> {
    use ThreadMaterialClass::*;
    let mut result = None;
    for stock in ink::materials::stocks(material) {
        match stock.class {
            "plastic" | "elastomer" | "composite" => return Some(Plastic),
            "metal" => match stock.name.split('-').next()? {
                "aluminum" | "magnesium" | "zinc" | "zamak" => result = Some(Aluminum),
                "steel" | "stainless" | "brass" | "copper" | "bronze" | "cast" | "iron" | "titanium" | "chromoly" => {
                    result.get_or_insert(Steel);
                }
                _ => {}
            },
            _ => {}
        }
    }
    result
}

/// What must be open above screw `s` along its axis (screw frame) for it to go in: the driver's way
/// to its head, and the screw's own, as wide as it is and as long as it must travel to come out.
struct Corridor {
    s: usize,
    z_top: f64,
    /// The tool its drive takes from above, its radius, and how far up it must reach; none for a hex
    /// head, turned from the side, or an unknown drive.
    tool: Option<(&'static str, f64, f64)>,
    /// The screw's own radius and travel.
    room: (f64, f64),
}

/// A part in a corridor: which, how far above the head top it starts, where (world), how far that
/// must be, whether it is the tool's way it stands in, not only the screw's, and whether a tool passes it
/// all the same.
#[derive(Clone, Copy, PartialEq)]
struct Block {
    part: usize,
    clear: f64,
    at: V3,
    need: f64,
    tool: bool,
    keyed: bool,
}

/// Moments of the model's motion a driver's way in is tried at.
const POSES: usize = 17;

impl Corridor {
    fn of(scene: &AssemblyScene, s: usize, opts: &FastenerFitOptions) -> Self {
        let prof = scene.screw(s).expect("screw").profile;
        let tool = match scene.parts[s].drive {
            Some(FastenerDrive::HexSocket { mm, .. }) => Some(("hex key", 0.5 * mm)),
            Some(FastenerDrive::Phillips { size, .. }) => Some(("Phillips driver", 0.45 * ToolSpec::phillips_blade_dia_mm(size))),
            Some(FastenerDrive::Pozidriv { size, .. }) => Some(("Pozidriv driver", 0.45 * ToolSpec::pozidriv_blade_dia_mm(size))),
            Some(FastenerDrive::Torx { size, .. }) => Some(("Torx driver", 0.45 * ToolSpec::torx_blade_dia_mm(size))),
            Some(FastenerDrive::ExternalHex { .. } | FastenerDrive::Unsupported) => None,
            None => Some(("driver", 0.38 * prof.d)),
        };
        let reach = (opts.min_driver_clearance_ratio * prof.d).clamp(3.0, 12.0);
        Self { s, z_top: prof.z_head_top.max(0.0), tool: tool.map(|(name, r)| (name, r.max(0.5), reach)), room: (prof.r_way, -prof.z_tip) }
    }

    /// Every part in the way with every part at `poses` (world boxes `aabbs`), nearest the head first.
    fn blocks(&self, scene: &AssemblyScene, poses: &[RigidTransform], aabbs: &[Aabb], ctx: &Ctx) -> Vec<Block> {
        let ways = self.tool.map(|(_, r, up)| (r, up, true)).into_iter().chain([(self.room.0, self.room.1, false)]);
        let mut found: Vec<Block> = Vec::new();
        for (r, need, tool) in ways {
            let (z_start, z_end) = (self.z_top + 0.15, self.z_top + need);
            let box_ = poses[self.s].apply_aabb(&Aabb::new([-r - 0.1, -r - 0.1, z_start], [r + 0.1, r + 0.1, z_end.max(z_start)]));
            let n_steps = (((z_end - z_start) / 0.25).ceil() as usize).clamp(1, 800);
            // The axis, and eight ways round at the edge and halfway to it.
            let pts: Vec<[f64; 2]> = std::iter::once([0.0; 2]).chain([1.0, 0.5].iter().flat_map(|f| DIRS8.map(|d| [f * r * d[0], f * r * d[1]]))).collect();
            // (A tie is never there: it goes on after the screw, and is cut off before that is turned again.)
            for k in (0..scene.parts.len()).filter(|&k| k != self.s && !scene.parts[k].tie && aabbs[k].intersect(&box_).is_some()) {
                if found.iter().any(|b| b.part == k) {
                    continue;
                }
                let rp = RelPart::at(scene, &poses[self.s], k, &poses[k]);
                let hit_at = |z: f64| pts.iter().map(|&[x, y]| [x, y, z]).find(|&pt| rp.eval_if_not_outside(pt, ctx).is_some_and(|f| f.is_finite() && f < -0.05));
                let first = (0..=n_steps)
                    .map(|step| z_start + (z_end - z_start) * step as f64 / n_steps as f64)
                    .find(|&z| rp.aabb_hits_sphere([0.0, 0.0, z], r + 0.1) && hit_at(z).is_some());
                let Some(mut hi) = first else { continue };
                // The first obstruction plane, by bisection down to where the way starts.
                let mut lo = z_start;
                for _ in 0..7 {
                    let mid = if hit_at(lo).is_some() { lo } else { 0.5 * (lo + hi) };
                    if hit_at(mid).is_some() { hi = mid } else { lo = mid }
                }
                let at = poses[self.s].apply_point(hit_at(hi).unwrap_or([0.0, 0.0, hi]));
                found.push(Block { part: k, clear: (hi - self.z_top).max(0.0), at, need, tool, keyed: !tool && self.tool.is_some() });
            }
        }
        found.sort_by(|a, b| a.clear.total_cmp(&b.clear));
        found
    }
}

/// A workpiece between two nuts can take the clamp load on the back of
/// the upper nut. Return that nut and the workpiece it bears on.
fn opposed_nuts(scene: &AssemblyScene, s: usize) -> Option<(usize, usize)> {
    let screw = scene.screw(s)?;
    let prof = screw.profile;
    let thread = screw.thread?;
    let layers = scene.layers(s)?;
    let part = |i: usize| &scene.parts[i];
    let nut = |i: usize| part(i).fastener.as_ref().filter(|f| f.kind == FastenerKind::Nut);
    // The layer boundaries were bisected to one probe each.
    let probe = crate::joints::screw::SEAT_PROBE_MM;
    if let [above, work, below, ..] = layers
        && prof.is_headed
        && screw.holds() == Some(true)
        && let (Some(a), Some(b)) = (nut(above.part), nut(below.part))
        && above.part != below.part
        && [above.part, below.part].contains(&thread.part)
        && [a, b].iter().all(|n| n.thread_diameter_mm == Some(prof.d) && n.thread_pitch_mm == Some(prof.p))
        && above.top - above.bottom >= prof.p
        && below.top - below.bottom >= prof.p
        && (above.bottom - work.top).abs() <= 2. * probe
        && (work.bottom - below.top).abs() <= 2. * probe
    {
        return Some((above.part, work.part));
    }
    None
}

/// Whether another part's box meets the screw's axis between its head and this nut.
fn carries_above(scene: &AssemblyScene, s: usize, nut: usize) -> bool {
    let probe = crate::joints::screw::SEAT_PROBE_MM;
    let Some(top) = scene.layers(s).and_then(|l| l.iter().find(|l| l.part == nut)).map(|l| l.top) else { return true };
    if top >= -2. * probe {
        return false;
    }
    let shank = scene.parts[s].pose.apply_aabb(&Aabb::new([0.0, 0.0, top + probe], [0.0, 0.0, -probe]));
    scene.parts.iter().any(|p| p.id != s && p.id != nut && p.world_aabb.intersect(&shank).is_some())
}

/// What keeps a screw tight when its head is not the stop. Never infer this
/// from the name of a part or from a shoulder or nut alone.
fn other_stop(scene: &AssemblyScene, s: usize, washer: Option<usize>) -> Option<String> {
    let screw = scene.screw(s)?;
    let prof = screw.profile;
    if !prof.is_headed || screw.holds() != Some(true) {
        return None;
    }
    let thread = screw.thread?;
    let layers = scene.layers(s)?;
    let first = layers.first()?;
    if washer.is_some_and(|w| w != first.part || first.top != 0.0) {
        return None;
    }
    let part = |i: usize| &scene.parts[i];
    let probe = crate::joints::screw::SEAT_PROBE_MM;
    if washer.is_none()
        && let Some((_, work)) = opposed_nuts(scene, s)
    {
        return Some(format!("Nuts on both sides of '{}' meet it. Is the screw locked at this setting, or should its head clamp the part?", part(work).name));
    }
    if prof.r_shank <= prof.r_maj {
        return None;
    }
    let arm = layers.get(usize::from(washer.is_some()))?;
    let base = layers.iter().find(|l| l.part == thread.part)?;
    if arm.part == base.part || arm.top <= base.top || arm.bottom < base.top - probe {
        return None;
    }
    // Probe the annulus between the thread and the shoulder on both sides
    // of the receiver face. Lifting the shoulder off the base must still fail.
    let at = |i| RelPart::new(scene, &part(s).pose, i);
    let (bolt, seat) = (at(s), at(base.part));
    let r = 0.5 * (prof.r_shank + prof.r_maj);
    if !DIRS8.iter().all(|[x, y]| {
        let p = |z| [r * x, r * y, z];
        let above = p(base.top + 2. * probe);
        let below = p(base.top - 2. * probe);
        bolt.is_solid(above, &scene.ctx) && !bolt.is_solid(below, &scene.ctx) && seat.is_solid(below, &scene.ctx) && !seat.is_solid(above, &scene.ctx)
    }) {
        return None;
    }
    let name = &part(arm.part).name;
    let moving = |k| part(k).is_moving || part(k).ranged_pose || part(k).adjustable_angle;
    let motion = if moving(arm.part) && !moving(s) { " has a movable pose relative to the screw" } else { " can have end play" };
    Some(format!("The shoulder seats on '{}'. '{name}'{motion}. Is that play intended, or should the joint clamp it?", part(base.part).name))
}

fn check_one_screw(scene: &AssemblyScene, s: usize, joint: &Screw<'_>, opts: &FastenerFitOptions) -> (FastenerMeasurement, Vec<FastenerFitDiagnostic>) {
    let screw_part = &scene.parts[s];
    let (spec, prof) = (screw_part.fastener.as_ref().expect("screw"), joint.profile);
    let screw_shape = &scene.shapes[screw_part.shape_id];
    let world = |p: V3| screw_part.pose.apply_point(p);
    let mut diags = Vec::new();

    // Neighbor parts whose world AABBs overlap the screw's expanded box, pre-wrapped with relative transforms.
    let expanded = screw_part.world_aabb.expand(1.0);
    let near: Vec<RelPart<'_>> =
        (0..scene.parts.len()).filter(|&k| k != s && scene.parts[k].world_aabb.intersect(&expanded).is_some()).map(|k| RelPart::new(scene, &screw_part.pose, k)).collect();
    let ctx = &scene.ctx;
    let suffix = if prof.left { "-LH" } else { "" };

    // 1. What its thread is in.
    let thread = joint.thread.as_ref();
    let (receiver_idx, engaged_mm, receiver_avail_mm) = (thread.map(|t| t.part), thread.map_or(0.0, |t| t.engaged_mm), thread.map(|t| t.available_mm));
    let engage_mid_z = thread.map_or(0.5 * prof.z_tip, |t| 0.5 * (t.engaged_z.0 + t.engaged_z.1));
    let (hole, stated) = (thread.and_then(|t| t.hole), thread.and_then(|t| t.stated));
    let foreign = thread.filter(|t| t.jams());
    if let Some(t) = foreign {
        let rname = &scene.parts[t.part].name;
        let loc = world([0.0, 0.0, engage_mid_z]);
        let (own, right) = if prof.left { ("left-hand", " right-hand") } else { ("right-hand", "") };
        let (q, into, fix_hint) = match t.bite {
            Bite::Apart { from } => {
                let other = &scene.parts[from].name;
                let into = format!("goes through the thread in '{rname}' and the one in '{other}', and no one turn of it is right for both");
                (prof.p, into, format!("Give the screw clearance through one of '{rname}' and '{other}', or tap both in one go."))
            }
            Bite::Other { pitch, left } => {
                let hand = if left { " left-hand" } else { right };
                (
                    pitch,
                    format!("is driven into a{hand} {pitch:.3} mm pitch thread in '{rname}'"),
                    format!("Tap '{rname}' M{}x{}{suffix} to match the screw, or use a{hand} screw of {pitch:.2} mm pitch.", prof.d, prof.p),
                )
            }
            _ => unreachable!("it jams"),
        };
        diags.push(FastenerFitDiagnostic {
            severity: DfmSeverity::Error,
            code: "fastener_thread_pitch_mismatch".into(),
            part: screw_part.name.clone(),
            mate: Some(rname.clone()),
            rule: format!(
                "one turn of the screw puts it in every thread it meets, all along: {own}, pitch {} mm, within the {:.3} mm the two clear each other by",
                prof.p,
                crate::fastener::thread_play_mm(prof.p)
            ),
            measured: q,
            limit: prof.p,
            unit: "mm".into(),
            location_mm: loc,
            message: format!(
                "Screw '{}' (M{}x{}) {into} at ({:.2}, {:.2}, {:.2}) mm: the flanks cross, so it cannot thread in (it jams or strips the thread).",
                screw_part.name, prof.d, prof.p, loc[0], loc[1], loc[2]
            ),
            fix_hint,
        });
    }

    // 2. Check for blind-hole bottoming out (solid material inside screw's own core near the tip).
    // For headless set screws, ignore minimal tip contact against a clamped shaft (< 0.25 mm).
    let is_headless = !prof.is_headed && !prof.is_countersunk;
    let core_tol = if is_headless { 0.25 } else { 0.02 };
    let mut worst_bottom: Option<(usize, f64, V3, bool)> = None; // (host_idx, intrusion_mm, world_pt, past_thread_end)

    let tip_scan_dz = 0.15;
    let tip_lo = prof.z_tip + 0.03;
    let tip_hi = prof.thread_zs.last().copied().unwrap_or(0.0).min(-0.05);
    if tip_hi > tip_lo {
        let core_bound = (0.35 * prof.r_min).max(0.10) + core_tol + 1e-3;
        for rp in &near {
            let k = rp.idx;
            if scene.parts[k].fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Screw) {
                continue;
            }
            // Check near the tip first; if no core hit anywhere along the threaded stem, skip.
            let mut hit_z: Option<f64> = None;
            let n_steps = (((tip_hi - tip_lo) / tip_scan_dz).ceil() as usize).clamp(1, 200);
            for step in 0..=n_steps {
                let z = (tip_lo + step as f64 * tip_scan_dz).min(tip_hi);
                if !rp.aabb_hits_sphere([0.0, 0.0, z], core_bound) {
                    if hit_z.is_some() {
                        break;
                    }
                    continue;
                }
                // Only count where the screw itself is solid on the core axis.
                if !screw_shape.is_solid_local([0.0, 0.0, z], ctx) {
                    continue;
                }
                if core_intrusion_at(rp, ctx, prof, z, core_tol) {
                    hit_z = Some(z);
                } else if hit_z.is_some() {
                    // Found the open bore above the blind floor! Stop scanning upward.
                    break;
                }
            }
            if let Some(hz) = hit_z {
                // Refine the blind-floor height z_floor (highest z where core is intruded).
                let mut lo = hz;
                let mut hi = (hz + tip_scan_dz).min(tip_hi);
                if core_intrusion_at(rp, ctx, prof, hi, core_tol) {
                    lo = hi;
                } else {
                    for _ in 0..8 {
                        let mid = 0.5 * (lo + hi);
                        if core_intrusion_at(rp, ctx, prof, mid, core_tol) {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                }
                let intrusion = (lo - prof.z_tip).max(0.0);
                if intrusion >= opts.bottom_out_tol_mm && worst_bottom.is_none_or(|(_, bi, _, _)| intrusion > bi) {
                    worst_bottom = Some((k, intrusion, world([0.0, 0.0, lo]), false));
                }
            }
        }
    }
    // A screw run past the end of a modelled thread jams its own thread into the plain pilot below
    // it, and stops there as surely as on a floor: measure how far past the thread it is jammed, from
    // the first jam in plain material (or the tip, when that is in the tip's chamfer) up to the last
    // jam below the thread. A screw out the far side of a nut meets air, never plain material.
    // A lock nut's nylon insert past its thread is plain by design: the screw is meant to cut into it.
    let nylon_lock = |k: usize| scene.parts[k].fastener.as_ref().is_some_and(|f| f.has_nylon_insert);
    if let Some((k, z_end)) = thread.and_then(|t| Some((t.part, t.end_z?)))
        && z_end - prof.z_tip >= opts.bottom_out_tol_mm
        && !nylon_lock(k)
        && let Some(rp) = near.iter().find(|rp| rp.idx == k)
    {
        let step = 0.5 * prof.dz;
        let n = (((z_end - prof.z_tip) / step).ceil() as usize).min(800);
        let mut jams = (0..=n).map(|i| (prof.z_tip + i as f64 * step).min(z_end)).filter(|&z| thread_jams_at(screw_shape, rp, ctx, prof, z));
        if let Some(lo) = jams.find(|&z| plain_bore_at(rp, ctx, prof, z)) {
            let hi = jams.last().unwrap_or(lo);
            let from = if lo - prof.z_tip <= 1.5 * prof.p { prof.z_tip } else { lo };
            let (intrusion, z) = (hi - from, hi);
            if intrusion >= opts.bottom_out_tol_mm && worst_bottom.is_none_or(|(_, bi, _, _)| intrusion > bi) {
                worst_bottom = Some((rp.idx, intrusion, world([0.0, 0.0, z]), true));
            }
        }
    }

    let bottomed_out_mm = worst_bottom.map_or(0.0, |(_, intr, _, _)| intr);
    if let Some((host_idx, intrusion, loc, past_thread)) = worst_bottom {
        let host_name = &scene.parts[host_idx].name;
        let has_bore = receiver_idx == Some(host_idx) || engaged_mm > 0.25;
        let (msg, hint) = if past_thread {
            (
                format!(
                    "Screw '{}' (M{}x{}, L={:.1} mm) runs {:.2} mm past the end of the tapped thread in '{}' into its unthreaded pilot at ({:.2}, {:.2}, {:.2}) mm: it jams there before the head can clamp the joint.",
                    screw_part.name, prof.d, prof.p, spec.length_mm, intrusion, host_name, loc[0], loc[1], loc[2]
                ),
                format!(
                    "Tap the thread in '{}' at least {:.2} mm deeper (to 1 mm past the screw tip), or use a screw at least {:.2} mm shorter (<= {:.1} mm).",
                    host_name,
                    intrusion + 1.0,
                    intrusion + 0.5,
                    (spec.length_mm - intrusion - 0.5).max(1.0)
                ),
            )
        } else if has_bore {
            (
                format!(
                    "Screw '{}' (M{}x{}, L={:.1} mm) bottoms out {:.2} mm into the solid floor of blind hole in '{}' at ({:.2}, {:.2}, {:.2}) mm before clamping the joint.",
                    screw_part.name, prof.d, prof.p, spec.length_mm, intrusion, host_name, loc[0], loc[1], loc[2]
                ),
                format!(
                    "Use a screw at least {:.2} mm shorter (<= {:.1} mm) or deepen the blind hole in '{}' by at least {:.2} mm (plus 1.0–1.5 mm chip/tip clearance).",
                    intrusion + 0.5,
                    (spec.length_mm - intrusion - 0.5).max(1.0),
                    host_name,
                    intrusion + 1.0
                ),
            )
        } else {
            (
                format!(
                    "Screw '{}' (M{}x{}, L={:.1} mm) penetrates {:.2} mm into solid undrilled material in '{}' at ({:.2}, {:.2}, {:.2}) mm (no pilot/tapped bore).",
                    screw_part.name, prof.d, prof.p, spec.length_mm, intrusion, host_name, loc[0], loc[1], loc[2]
                ),
                format!(
                    "Cut a coaxial tapped/pilot bore (R = {:.2} mm) at least {:.2} mm deep in '{}', or shorten the screw.",
                    0.5 * (prof.d - prof.p),
                    intrusion + 1.0,
                    host_name
                ),
            )
        };
        diags.push(FastenerFitDiagnostic {
            severity: DfmSeverity::Error,
            code: "fastener_bottomed_out".into(),
            part: screw_part.name.clone(),
            mate: Some(host_name.clone()),
            rule: if past_thread {
                format!("screw thread within the tapped thread (tol {:.2} mm)", opts.bottom_out_tol_mm)
            } else {
                format!("blind hole tip clearance >= 0 mm (tol {:.2} mm)", opts.bottom_out_tol_mm)
            },
            measured: intrusion,
            limit: 0.0,
            unit: "mm".into(),
            location_mm: loc,
            message: msg,
            fix_hint: hint,
        });
    }

    // What is left under the tip: a screw is made no closer to its length than ISO 4762's js15, so with
    // less than that left some of a batch stand on the floor before their heads clamp.
    let floor = |z: f64| near.iter().find(|rp| scene.parts[rp.idx].fastener.is_none() && core_intrusion_at(rp, ctx, prof, z, 0.0));
    let tip_clearance_mm = (!is_headless && worst_bottom.is_none()).then(|| {
        let below = |k: usize| prof.z_tip - 0.05 * k as f64;
        let k = (0..=20).find(|&k| floor(below(k)).is_some())?;
        let (mut air, mut mat) = (below(k.max(1) - 1), below(k));
        for _ in 0..8 {
            let mid = 0.5 * (air + mat);
            if floor(mid).is_some() { mat = mid } else { air = mid }
        }
        floor(mat).map(|rp| (rp.idx, (prof.z_tip - mat).max(0.0)))
    });
    let tip_clearance_mm = tip_clearance_mm.flatten();
    let tol_of =
        |length: f64| [(3.0, 0.2), (6.0, 0.24), (10.0, 0.29), (18.0, 0.35), (30.0, 0.42), (50.0, 0.5), (80.0, 0.6)].iter().find(|&&(l, _)| length <= l).map_or(0.7, |&(_, t)| t);
    let length_tol = tol_of(spec.length_mm);
    if let Some((k, left)) = tip_clearance_mm.filter(|&(_, left)| left < length_tol) {
        let (floor, loc) = (&scene.parts[k].name, world([0.0, 0.0, prof.z_tip - left]));
        diags.push(FastenerFitDiagnostic {
            severity: if left <= opts.bottom_out_tol_mm { DfmSeverity::Warning } else { DfmSeverity::Info },
            code: "fastener_tip_clearance".into(),
            part: screw_part.name.clone(),
            mate: Some(floor.clone()),
            rule: format!("room under the tip >= the length tolerance of a {:.0} mm screw, {length_tol} mm", spec.length_mm),
            measured: left,
            limit: length_tol,
            unit: "mm".into(),
            location_mm: loc,
            message: format!(
                "Screw '{}' (M{}x{}, L={:.1} mm) ends {left:.2} mm above '{floor}' at ({:.2}, {:.2}, {:.2}) mm: one made to the long side of its tolerance stands on it before the head clamps.",
                screw_part.name, prof.d, prof.p, spec.length_mm, loc[0], loc[1], loc[2]
            ),
            fix_hint: "Use the next shorter screw if enough thread is left, add a washer, or deepen the hole.".into(),
        });
    }
    diags.extend(spring_fit(scene, s, tip_clearance_mm.map(|(k, _)| k).filter(|k| Some(*k) != receiver_idx)));
    let tip_clearance_mm = tip_clearance_mm.map(|(_, left)| left);

    // 3. How much thread it needs there.
    let into = receiver_idx.map(|k| {
        let (material, class) = classify_material(&scene.parts[k]);
        (&scene.parts[k], material, class)
    });
    let mat_class = into.as_ref().and_then(|i| i.2);
    let is_nut = mat_class == Some(ThreadMaterialClass::HardwareNut);
    let fit_class = if into.as_ref().is_some_and(|i| i.0.fit_family == Some("nylon")) { Some(ThreadMaterialClass::Plastic) } else { mat_class };
    let is_plastic = fit_class == Some(ThreadMaterialClass::Plastic);
    // Of two kinds, neither's strength is the thread's.
    let either = mat_class.is_none() && into.as_ref().and_then(|i| i.1.as_deref()).is_some_and(names_metal_and_plastic);
    let check_strength = !is_nut && stated.is_none();
    let hold = into.as_ref().filter(|_| check_strength).and_then(|i| strength::Hold::for_fit(screw_part, (prof.d, prof.p), i.1.as_deref().filter(|_| !either), i.0.fit_family));
    // A thin nut is in use whole at 85% of its thread (an unsourced estimate).
    let nut_mm = receiver_avail_mm.filter(|_| into.as_ref().is_some_and(|i| is_a_nut(i.0))).map(|avail| prof.d.min((0.85 * avail).max(0.40 * prof.d)));
    let required_mm = match (stated, &hold) {
        (Some(stated), _) => Some(stated.length),
        (None, Some(hold)) => hold.enough_mm().map(|all| counted_thread(fit_class, prof.d, all)),
        (None, None) => nut_mm,
    };
    let set_screw = spec.is_set_screw;
    // A nut has so much of its thread in use whatever it is made of: what its material holds is asked besides, and does not replace it.
    let least_mm = if hold.is_some() { nut_mm } else { required_mm };
    let receiver_name = into.as_ref().map(|i| i.0.name.clone());
    // Only emit short-engagement when we aren't already completely inside an undrilled solid
    // (avoid double-firing when a screw is in an undrilled block with 0 engagement).
    let undrilled_only = receiver_idx.is_none() && worst_bottom.is_some();
    // A stated thread answers for how shallow it is, in the hole it states.
    let unread = thread.filter(|t| (t.bite == Bite::Unread || t.beside) && t.hole.is_none() && !t.jams());
    let counted_mm = counted_thread(fit_class, prof.d, engaged_mm);
    let stock = hold.as_ref().and_then(|h| h.receiver_strength());
    let assumed_stock = stock.filter(|s| s.assumed || !s.minimum).map(|s| s.name.to_string());
    let fit_only = stock.is_some_and(|s| s.assumed) && into.as_ref().is_some_and(|i| i.0.is_catalog);
    // The comparison can say whether a longer screw would help even when the
    // reference stock supplies no rating for the actual thread.
    let comparison_n = hold.as_ref().filter(|_| foreign.is_none() && unread.is_none() && hole.is_none()).and_then(|h| h.newtons(counted_mm));
    let thread_holds_n = comparison_n.filter(|_| !fit_only);
    let wrong_hole = hole.filter(|_| !thread.is_some_and(|t| t.as_stated()));
    if let (Some(Hole { dia: bore, cut: frac }), Some(rname), None) = (wrong_hole, &receiver_name, foreign) {
        let loc = world([0.0, 0.0, engage_mid_z]);
        let (beside, off) = thread.map_or((false, 0.0), |t| (t.beside, t.off[0].hypot(t.off[1])));
        let over = thread.map_or(0.0, |t| t.engaged_z.1 - t.engaged_z.0);
        let cut = match stated {
            _ if beside => format!("stands {off:.2} mm off its hole's axis in '{rname}': its thread bites one side"),
            Some(Stated { hole: d, .. }) if (bore - d).abs() > HOLE_MM => {
                format!("cuts {:.0}% of a thread into '{rname}': the hole is Ø{bore:.2} mm, and the model states Ø{d:.2}", 100.0 * frac)
            }
            _ => format!("cuts only {:.0}% of a thread into '{rname}': the hole is Ø{bore:.2} mm, between a pilot and a clearance hole", 100.0 * frac),
        };
        diags.push(FastenerFitDiagnostic {
            severity: DfmSeverity::Error,
            code: "fastener_short_engagement".into(),
            part: screw_part.name.clone(),
            mate: Some(rname.clone()),
            rule: "thread at least half its full height deep in what holds it".into(),
            measured: frac,
            limit: 0.5,
            unit: "of a thread".into(),
            location_mm: loc,
            message: format!(
                "Screw '{}' (M{}x{}, L={:.1} mm) {cut}, over {over:.2} mm at ({:.2}, {:.2}, {:.2}) mm.",
                screw_part.name, prof.d, prof.p, spec.length_mm, loc[0], loc[1], loc[2]
            ),
            fix_hint: if beside {
                format!("Move '{}' {off:.2} mm onto the hole's axis.", screw_part.name)
            } else {
                format!(
                    "Make the hole in '{rname}' Ø{:.2} mm for the screw to thread into, or Ø{:.2} mm or more to clear it and give it a nut or insert; one meant to cut its own thread there is (relate SCREW PART (self-tapped D HOLE-D)).",
                    prof.d - prof.p,
                    prof.d + 0.2
                )
            },
        });
    } else if let (Some(t), Some(rname)) = (unread, &receiver_name) {
        let loc = world([0.0, 0.0, engage_mid_z]);
        let (why, fix_hint) = if t.beside {
            let off = t.off[0].hypot(t.off[1]);
            let most = crate::fastener::thread_off_mm(prof.d);
            (
                format!("{off:.2} mm beside the axis of its thread there, and one through the tightest clearance hole is {most:.2} mm off at most"),
                format!("Move '{}' {off:.2} mm onto the axis of its thread in '{rname}'.", screw_part.name),
            )
        } else if t.engaged_mm == 0.0 && scene.parts[t.part].is_drawn_nut() {
            (
                "in a nut whose hole is drawn plain and about as wide as the screw, so whether the nut is threaded is not said".to_string(),
                format!(
                    "Draw the nut's hole Ø{:.2} mm, or name its thread: a frame FRAME at the mouth of a hole as wide as the screw, and (attr threads \"FRAME=M{}x{}{suffix}\"). To buy the nut, import it from the catalog.",
                    prof.d - prof.p,
                    prof.d,
                    prof.p
                ),
            )
        } else if prof.plain {
            (
                "in a hole as wide as itself. The screw is drawn without its thread, so whether the hole is tapped or clears it is not said".to_string(),
                format!("Draw the hole in '{rname}' Ø{:.2} mm for the screw to thread into, or Ø{:.2} mm to clear it, or use a catalog screw.", prof.d - prof.p, prof.d + 0.5),
            )
        } else if needs_stated_hole(screw_part) && t.engaged_mm > 0.0 {
            (
                "in a plain hole. Ink cannot assume a tapped hole for this thread. If the screw forms its own thread, specify the pilot hole".to_string(),
                format!("Look up the maker's pilot diameter for the material in '{rname}'. Specify that hole with (relate SCREW PART (self-tapped {} HOLE-D)).", prof.d),
            )
        } else {
            (
                "in no hole that a thread is cut in: its wall narrows, is in the way of the screw's core, or is only on two sides".to_string(),
                format!("Draw the hole the screw threads into in '{rname}', Ø{:.2} mm, or say how it is held.", prof.d - prof.p),
            )
        };
        diags.push(FastenerFitDiagnostic {
            severity: DfmSeverity::Warning,
            code: "fastener_engagement_unsettled".into(),
            part: screw_part.name.clone(),
            mate: Some(rname.clone()),
            rule: "a thread, or a straight hole that stands for one, round the screw's".into(),
            measured: engaged_mm,
            limit: required_mm.unwrap_or(prof.p),
            unit: "mm".into(),
            location_mm: loc,
            message: format!(
                "'{}' (M{}x{}) stands in '{rname}' at ({:.2}, {:.2}, {:.2}) mm {why}. Whether that holds it is not known.",
                screw_part.name, prof.d, prof.p, loc[0], loc[1], loc[2]
            ),
            fix_hint,
        });
    } else if !undrilled_only && foreign.is_none() {
        let loc = world([0.0, 0.0, engage_mid_z]);
        let at = format!("at ({:.2}, {:.2}, {:.2}) mm", loc[0], loc[1], loc[2]);
        let named = format!("Screw '{}' (M{}x{}, L={:.1} mm)", screw_part.name, prof.d, prof.p, spec.length_mm);
        let say = |severity, code: &str, limit: f64, rule: String, message: String, fix_hint: String| FastenerFitDiagnostic {
            severity,
            code: code.into(),
            part: screw_part.name.clone(),
            mate: receiver_name.clone(),
            rule,
            measured: engaged_mm,
            limit,
            unit: "mm".into(),
            location_mm: loc,
            message,
            fix_hint,
        };
        const SHORT: &str = "fastener_short_engagement";
        let reaches = |length: f64| engaged_mm + 0.05 >= length;
        let estimated_stock = assumed_stock.is_some();
        let estimate = if estimated_stock { STOCK_ESTIMATE } else { SET_SCREW };
        let of_what = if set_screw { "of the thread an ordinary screw needs there" } else { "of what its screw is asked for" };
        let confirm = |rec: &str| {
            if estimated_stock {
                format!("Confirm the minimum strength of the stock used for '{rec}'.")
            } else {
                "Check its maker's tightening torque and holding power.".to_string()
            }
        };
        match (&into, &hold, required_mm) {
            (None, ..) => diags.push(say(
                DfmSeverity::Error,
                SHORT,
                prof.d,
                "screw thread must engage a tapped hole, nut, or insert".into(),
                format!("{named} has 0.00 mm of thread engagement along its shank {at}: no tapped hole, nut, or insert catches its thread."),
                format!(
                    "Add a mating M{}x{} nut, heat-set insert, or tap-drill bore (R = {:.2} mm) for the screw's thread, or use a longer screw.",
                    prof.d,
                    prof.p,
                    0.5 * (prof.d - prof.p)
                ),
            )),
            // A nut's thread, or one the model states.
            (Some((rec, ..)), ..) if let Some(required) = least_mm.filter(|&l| !reaches(l)) => diags.push(say(
                DfmSeverity::Error,
                SHORT,
                required,
                format!("min thread engagement >= {required:.2} mm"),
                format!("{named} only engages {engaged_mm:.2} mm in '{}' {at}, below the {required:.2} mm minimum: threads risk stripping.", rec.name),
                format!(
                    "Increase screw length by at least {:.1} mm (to >= {:.1} mm) or reduce clamped stack thickness so at least {required:.2} mm of thread engages '{}'.",
                    (required - engaged_mm).max(0.5),
                    spec.length_mm + (required - engaged_mm).max(0.5),
                    rec.name
                ),
            )),
            (Some((rec, ..)), _, _) if check_strength && joint.holds() == Some(false) => diags.push(say(
                DfmSeverity::Error,
                SHORT,
                required_mm.unwrap_or(prof.d),
                format!("a full turn of thread, {} mm, at the least", prof.p),
                format!("{named} has {engaged_mm:.2} mm of thread in '{}' {at}, less than one turn: it holds nothing.", rec.name),
                "Use a longer screw, or cut the thread deeper.".into(),
            )),
            (Some(_), None, _) if check_strength => diags.push(say(
                DfmSeverity::Warning,
                "fastener_engagement_unsettled",
                prof.p,
                "screw strength known".into(),
                format!("{named} has no known strength. Ink cannot rate the screw or its thread."),
                "Check the screw maker's strength rating and specify its property class or material grade.".into(),
            )),
            (Some((rec, material, class)), Some(hold), None) => {
                let made_of = material.as_deref().map_or_else(
                    || "which has no material".to_owned(),
                    |m| {
                        if either {
                            format!("whose material names both metal and plastic, and not which the thread is in: '{m}'")
                        } else {
                            format!("and Ink's table has no strength for '{m}'")
                        }
                    },
                );
                let fix = match material {
                    None => format!("Give '{}' its actual material.", rec.name),
                    Some(_) if either => format!("Look up what the threaded holes of '{}' are cut in, and give the body they are in that material.", rec.name),
                    Some(_) => "Compare that with its maker's figure, or name a grade that std/materials.ink has a strength for.".into(),
                };
                // At any depth: how long a thread is says nothing of what it is cut in.
                let unsettled = say(
                    DfmSeverity::Warning,
                    "fastener_engagement_unsettled",
                    strength::IN_PLASTIC * prof.d,
                    "thread that holds what an ordinary screw is rated for".into(),
                    format!(
                        "'{}' engages {engaged_mm:.2} mm in '{}', {made_of}. The thread could hold {} only in a material of {:.0} MPa tensile strength or more. Whether it does is not known. {fix}",
                        screw_part.name,
                        rec.name,
                        hold.asked(),
                        hold.takes_mpa(counted_mm).ceil()
                    ),
                    fix,
                );
                if class.is_none() {
                    diags.push(FastenerFitDiagnostic {
                        code: "fastener_receiver_material_unknown".into(),
                        rule: "receiver material known".into(),
                        measured: 0.0,
                        limit: 0.0,
                        unit: "".into(),
                        message: if either {
                            format!("'{}' is of metal and of plastic, and nothing says which this thread is in. It determines the thread the screw needs.", rec.name)
                        } else {
                            format!("'{}' has no material that is known. It determines the thread the screw needs.", rec.name)
                        },
                        ..unsettled.clone()
                    });
                }
                diags.push(unsettled);
            }
            (Some((rec, material, _)), Some(hold), Some(required)) if hold.enough_mm().is_some_and(|all| is_plastic || !reaches(all)) => {
                let (has, more) = (receiver_avail_mm.unwrap_or(engaged_mm), required - engaged_mm);
                let bought = rec.is_catalog || rec.receiver_kind.is_some();
                let pulled = scene.inserts().iter().find(|i| i.part == rec.id).and_then(|i| i.pulls_out_at(scene)).filter(|p| comparison_n.is_some_and(|n| n > p.0));
                let reach = |by: f64| prof.z_tip - by - tol_of(spec.length_mm + by);
                let down_to = |low: f64| (0..).map(|i| prof.z_tip - 0.1 * i as f64).take_while(move |&z| z > low).chain([low]);
                // Another part seen in the way of a screw of `length`. None seen is no promise of room: only its axis is asked, and only near the tip.
                let in_the_way = |length: f64| {
                    let first = down_to(reach(length - spec.length_mm)).find_map(floor)?;
                    (Some(first.idx) != receiver_idx).then(|| &scene.parts[first.idx].name)
                };
                // Does nothing stop a screw `by` longer: a floor, or plain hole past the thread's end?
                let goes = |by: f64| {
                    let low = reach(by);
                    let ends = thread.and_then(|t| t.end_z).filter(|&end| low < end - 0.05);
                    let jams = ends.is_some_and(|end| near.iter().any(|rp| Some(rp.idx) == receiver_idx && plain_bore_at(rp, ctx, prof, end - prof.p)));
                    !jams && down_to(low).all(|z| floor(z).is_none())
                };
                // The shortest longer one that has enough, or the longest that goes in.
                let sold = || std::iter::successors(Some(strength::longer(spec.length_mm, 0.1)), |&l| Some(strength::longer(l, 0.1))).take_while(|l| goes(l - spec.length_mm));
                let longer = if bought {
                    let enough = |l: &f64| l - spec.length_mm >= more.min(has - engaged_mm);
                    sold().take(16).find(enough).or_else(|| sold().take(16).last())
                } else {
                    Some(strength::longer(spec.length_mm, more))
                };
                let own = prof.thread_span_mm - 2.0 * prof.p;
                let is_shoulder = prof.is_headed && spec.length_mm > prof.thread_span_mm + 2.0 && prof.thread_span_mm >= 0.85 * prof.d;
                let why = if let Some((n, host)) = pulled {
                    let condition = if estimated_stock { "Under that assumption, a longer screw would not help. " } else { "" };
                    Some(format!("{condition}What is round the insert gives way before that: '{}', at {n:.0} N at the most.", scene.parts[host].name))
                } else if is_plastic && reaches(strength::IN_PLASTIC * prof.d) {
                    Some("In plastic a thread two diameters long is as long as is of use (EJOT).".to_string())
                } else if is_plastic && reaches(required) {
                    Some(
                        if set_screw {
                            "That is as much as an ordinary screw of its size needs, if the plastic is as strong as is typical."
                        } else {
                            "That is all its screw is asked for, if the plastic is as strong as is typical."
                        }
                        .into(),
                    )
                } else if (is_headless || is_shoulder) && engaged_mm >= own {
                    Some("All of the screw's own thread is in.".into())
                } else if bought && reaches(has) {
                    Some(format!("That is all the thread '{}' has.", rec.name))
                } else if longer.is_none() {
                    let next = strength::longer(spec.length_mm, 0.1);
                    Some(match in_the_way(next) {
                        Some(other) => format!("'{other}' is in the way of the next length sold, {next} mm."),
                        None => format!("The next length sold, {next} mm, would stand on the bottom of its hole."),
                    })
                } else {
                    None
                };
                let holds = hold.says(counted_mm, material.as_deref().unwrap_or("")).expect("its strength is known");
                let message = format!("{named} has {engaged_mm:.2} mm of thread in '{}' {at}, {holds}.", rec.name);
                let as_much = if set_screw { "as much thread as an ordinary screw of its size needs there" } else { "thread that holds what an ordinary screw is rated for" };
                let rule = format!("{as_much}, or is as long as is of use, {required:.2} mm");
                diags.push(match (why, longer) {
                    (None, Some(l)) => {
                        let mut fix = if set_screw {
                            format!("An ordinary screw would need {required:.1} mm of thread in '{}'. Check the set screw's holding power separately.", rec.name)
                        } else {
                            format!("The target is {required:.1} mm of thread in '{}'.", rec.name)
                        };
                        if !set_screw && has + 0.05 < required {
                            fix.push_str(" The available thread appears too short even with a longer screw.");
                        }
                        // A longer set screw can stick out further without gaining any thread.
                        if !is_headless && !set_screw {
                            if let Some(other) = in_the_way(l) {
                                fix.push_str(&format!(" A screw of {l} mm could hit '{other}'."));
                            } else if !reaches(has) {
                                fix.push_str(&format!(" Check the hole depth and tip clearance before trying a screw of {l} mm."));
                            }
                        }
                        say(DfmSeverity::Warning, SHORT, required, rule, message, fix)
                    }
                    (why, _) => {
                        let (message, fix) = (format!("{message} {}", why.unwrap_or_default()), "Nothing to fix, unless it is to carry more than that.".into());
                        if is_plastic || estimated_stock || set_screw {
                            let code = if is_plastic && !fit_only { IN_PLASTIC } else { estimate };
                            let fix = if is_plastic && !fit_only { fix } else { confirm(&rec.name) };
                            FastenerFitDiagnostic {
                                measured: counted_mm / hold.enough_mm().expect("its strength is known"),
                                limit: 1.0,
                                unit: of_what.into(),
                                ..say(DfmSeverity::Info, code, required, rule, message + " Nothing here asks what load it carries.", fix)
                            }
                        } else {
                            say(DfmSeverity::Info, "fastener_thread_strength", required, rule, message, fix)
                        }
                    }
                });
            }
            (Some((rec, Some(material), _)), Some(hold), Some(required)) if estimated_stock || set_screw => {
                let holds = hold.says(counted_mm, material).expect("known reference stock");
                let unasked = if set_screw { " Nothing here asks what load it carries." } else { "" };
                diags.push(FastenerFitDiagnostic {
                    measured: counted_mm / required,
                    limit: 1.0,
                    unit: of_what.into(),
                    ..say(
                        DfmSeverity::Info,
                        estimate,
                        required,
                        if estimated_stock { "specified minimum strength for this grade and condition" } else { "the load on its tip known" }.into(),
                        format!("{named} has {engaged_mm:.2} mm of thread in '{}', {holds}.{unasked}", rec.name),
                        confirm(&rec.name),
                    )
                });
            }
            // A bought nut's standard is for a bolt in tension, and says no more of a set screw than a class 8.8 does.
            (Some((rec, ..)), None, _) if is_nut && set_screw => diags.push(say(
                DfmSeverity::Info,
                SET_SCREW,
                least_mm.unwrap_or(prof.d),
                "the load on its tip known".into(),
                format!("{named} has {engaged_mm:.2} mm of thread in '{}'. This does not establish the set screw's holding power.", rec.name),
                confirm(&rec.name),
            )),
            _ => {}
        }
    }

    // A self-tapping declaration specifies geometry, never an ISO 6H fit or a pull-out rating.
    if let (Some(Stated { hole, length: engaged }), Some(Hole { dia: bore, cut: frac, .. }), Some(rname)) = (stated, hole, &receiver_name)
        && !diags.iter().any(|d| d.code == "fastener_short_engagement")
    {
        diags.push(FastenerFitDiagnostic {
            severity: DfmSeverity::Warning,
            code: "fastener_stated_thread".into(),
            part: screw_part.name.clone(),
            mate: Some(rname.clone()),
            rule: format!("thread cut by the screw itself, Ø{hole:.2} mm hole, {engaged:.2} mm or more"),
            measured: engaged_mm,
            limit: engaged,
            unit: "mm".into(),
            location_mm: world([0.0, 0.0, engage_mid_z]),
            message: format!(
                "Screw '{}' cuts {:.0}% of a thread into '{rname}' over {engaged_mm:.2} mm, in a Ø{bore:.2} mm hole, as the model states. Its pull-out strength is unknown.",
                screw_part.name,
                100.0 * frac
            ),
            fix_hint: "Check the screw maker's pull-out rating for this material and pilot diameter.".into(),
        });
    }

    // 4. Head seating air-gap, real bearing area, and counterbore/countersink clearance checks
    //    (planar-headed and countersunk screws; headless set screws have no head seat).
    let mut head_seat_part: Option<String> = None;
    let mut head_air_gap_mm: Option<f64> = None;
    let mut jack = None;
    let mut head_bearing_area_frac: Option<f64> = None;
    let mut counterbore_intrusion_mm = 0.0f64;
    let mut counterbore_radial_clearance_mm: Option<f64> = None;

    let cone_measured = prof.is_countersunk && prof.head_stations.len() >= CONE_RINGS + 2;
    if prof.is_countersunk && !cone_measured {
        diags.push(FastenerFitDiagnostic {
            severity: DfmSeverity::Warning,
            code: "fastener_not_measured".into(),
            part: screw_part.name.clone(),
            mate: None,
            rule: "a countersunk head's conical seat is sampled".into(),
            measured: 0.0,
            limit: 0.0,
            unit: "".into(),
            location_mm: world([0.0, 0.0, 0.0]),
            message: format!("Countersunk head on '{}' could not be sampled along its cone, so its seating is not known.", screw_part.name),
            fix_hint: "Check the countersunk head geometry or use a catalog countersunk fastener.".into(),
        });
    } else if prof.is_headed || prof.is_countersunk {
        // 4a. Head wall / countersink intrusion and (for planar heads) radial counterbore clearance check.
        let mut worst_cb: Option<(usize, f64, f64, f64, V3)> = None; // (part_idx, intrusion_mm, measured_cb_d, head_d, world_pt)
        let mut tight_cb_hits: FxHashMap<usize, (usize, f64, f64, V3)> = FxHashMap::default(); // part_idx -> (sectors_tight, min_clear, head_d, loc)
        let mut min_radial_clear = f64::INFINITY;
        let head_dirs: [[f64; 2]; N_HEAD_DIRS] = std::array::from_fn(|k| {
            let ang = k as f64 * std::f64::consts::TAU / N_HEAD_DIRS as f64;
            [ang.cos(), ang.sin()]
        });

        // Countersunk cones seat flush on their mating cone at 0 clearance, so only planar heads check radial counterbore play.
        let cb_req = if prof.is_headed { opts.min_counterbore_radial_clearance_mm } else { 0.0 };
        for &(zh, r_max) in &prof.head_stations {
            // An SDF measures distance normal to the cone. Test the allowed radial inset
            // directly at the same height, where we know the actual head radius.
            let r_probe = if prof.is_countersunk { r_max - opts.counterbore_clash_tol_mm } else { (r_max - 0.03).max(prof.r_maj + 0.05) };
            if r_probe <= prof.r_maj {
                continue;
            }
            for &dir in &head_dirs {
                // Find the screw head's own outer radius in this direction (handles hex & round heads).
                if !screw_shape.is_solid_local([r_probe * dir[0], r_probe * dir[1], zh], ctx) {
                    continue;
                }
                let pt = [r_probe * dir[0], r_probe * dir[1], zh];
                for rp in &near {
                    let k = rp.idx;
                    if !rp.aabb_hits_sphere(pt, cb_req + 0.25) {
                        continue;
                    }
                    let f = rp.eval(pt, ctx);
                    if f.is_finite() && f < (if prof.is_countersunk { 0.0 } else { -opts.counterbore_clash_tol_mm }) {
                        // Measure radial intrusion by finding where part k's bore wall meets this ray.
                        let mut r_in = prof.r_maj;
                        let mut r_out = r_probe;
                        let cb_r = if rp.is_solid([r_in * dir[0], r_in * dir[1], zh], ctx) {
                            r_in
                        } else {
                            for _ in 0..9 {
                                let mid = 0.5 * (r_in + r_out);
                                if rp.is_solid([mid * dir[0], mid * dir[1], zh], ctx) {
                                    r_out = mid;
                                } else {
                                    r_in = mid;
                                }
                            }
                            0.5 * (r_in + r_out)
                        };
                        let intrusion = (r_max - cb_r).max(-f);
                        if worst_cb.is_none_or(|(_, bi, _, _, _)| intrusion > bi) {
                            worst_cb = Some((k, intrusion, 2.0 * cb_r, 2.0 * r_max, world(pt)));
                        }
                    } else if cb_req > 0.0 && f.is_finite() && f < cb_req + 0.15 {
                        // Probe outward from head OD up to cb_req to catch line-to-line / tight counterbores.
                        let r_chk = r_max + cb_req;
                        if rp.is_solid([r_chk * dir[0], r_chk * dir[1], zh], ctx) {
                            let (mut lo, mut hi) = (r_max, r_chk);
                            for _ in 0..8 {
                                let mid = 0.5 * (lo + hi);
                                if rp.is_solid([mid * dir[0], mid * dir[1], zh], ctx) {
                                    hi = mid;
                                } else {
                                    lo = mid;
                                }
                            }
                            let radial_clear = (hi - r_max).max(0.0);
                            min_radial_clear = min_radial_clear.min(radial_clear);
                            if radial_clear < cb_req - 1e-3 {
                                let entry = tight_cb_hits.entry(k).or_insert((0, f64::INFINITY, 2.0 * r_max, world([r_max * dir[0], r_max * dir[1], zh])));
                                entry.0 += 1;
                                if radial_clear < entry.1 {
                                    entry.1 = radial_clear;
                                    entry.2 = 2.0 * r_max;
                                    entry.3 = world([hi * dir[0], hi * dir[1], zh]);
                                }
                            }
                        }
                    }
                }
            }
        }

        if min_radial_clear.is_finite() {
            counterbore_radial_clearance_mm = Some(min_radial_clear);
        }

        if let Some((cb_idx, intrusion, cb_d, head_d, loc)) = worst_cb {
            counterbore_intrusion_mm = intrusion;
            let cb_name = &scene.parts[cb_idx].name;
            let (rule, message, fix_hint) = if prof.is_headed {
                let rec_cb_d = head_d + 0.6;
                (
                    format!("counterbore diameter >= {:.2} mm (head OD {:.2} mm)", head_d, head_d),
                    format!(
                        "Screw '{}' head (OD {:.2} mm) sinks {:.2} mm radially into an undersized counterbore/wall in '{}' (measured Ø{:.2} mm) at ({:.2}, {:.2}, {:.2}) mm.",
                        screw_part.name, head_d, intrusion, cb_name, cb_d, loc[0], loc[1], loc[2]
                    ),
                    format!(
                        "Enlarge the counterbore in '{}' to at least Ø{:.2} mm (head OD {:.2} mm + clearance), or seat the screw head flush on the outer surface.",
                        cb_name, rec_cb_d, head_d
                    ),
                )
            } else {
                (
                    format!("countersink diameter >= {head_d:.2} mm at this height"),
                    format!(
                        "Screw '{}' countersunk head (Ø{head_d:.2} mm at this height) sinks {intrusion:.2} mm radially into '{}' (measured Ø{cb_d:.2} mm) at ({:.2}, {:.2}, {:.2}) mm.",
                        screw_part.name, cb_name, loc[0], loc[1], loc[2]
                    ),
                    format!("Cut or enlarge a matching countersink in '{cb_name}', or raise '{}' to match the countersink.", screw_part.name),
                )
            };
            diags.push(FastenerFitDiagnostic {
                severity: DfmSeverity::Error,
                code: "fastener_unseated_head".into(),
                part: screw_part.name.clone(),
                mate: Some(cb_name.clone()),
                rule,
                measured: cb_d,
                limit: head_d,
                unit: "mm".into(),
                location_mm: loc,
                message,
                fix_hint,
            });
        } else if cb_req > 0.0
            && let Some((cb_idx, (_hits, radial_clear, head_d, loc))) = tight_cb_hits.into_iter().filter(|(_, (hits, ..))| *hits >= 6).min_by(|a, b| a.1.1.total_cmp(&b.1.1))
        {
            let cb_name = &scene.parts[cb_idx].name;
            let rec_cb_d = head_d + 2.0 * cb_req.max(0.25);
            diags.push(FastenerFitDiagnostic {
                severity: DfmSeverity::Error,
                code: "fastener_tight_counterbore".into(),
                part: screw_part.name.clone(),
                mate: Some(cb_name.clone()),
                rule: format!("counterbore radial clearance >= {:.2} mm around head OD {:.2} mm", cb_req, head_d),
                measured: radial_clear,
                limit: cb_req,
                unit: "mm".into(),
                location_mm: loc,
                message: format!(
                    "Screw '{}' head (OD {:.2} mm) has only {:.3} mm radial clearance inside counterbore in '{}' at ({:.2}, {:.2}, {:.2}) mm (min {:.2} mm): head will bind or cannot seat cleanly.",
                    screw_part.name, head_d, radial_clear, cb_name, loc[0], loc[1], loc[2], cb_req
                ),
                fix_hint: format!("Enlarge the counterbore in '{}' to at least Ø{:.2} mm ({:.2} mm radial clearance around the head).", cb_name, rec_cb_d, cb_req.max(0.25)),
            });
        }
    }

    // Overlap gives a misleading zero axial gap. Only measure support on a cone that fits.
    if prof.is_headed || (cone_measured && counterbore_intrusion_mm == 0.0) {
        // 4b. Head bearing face air-gap and real polar-area-weighted bearing support check
        // (catches floating heads, oversized clearance holes, divergent cone angles, and edge overhang).
        let r_bear_in = (prof.r_shank + 0.15).min(spec.bearing_radius_mm - 0.10).max(prof.r_shank + 0.05);
        let r_bear_out = (spec.bearing_radius_mm - 0.05).max(r_bear_in + 0.05);
        let planar_stations = [0.15, 0.40, 0.65, 0.88].map(|f| (0.0, r_bear_in + f * (r_bear_out - r_bear_in)));
        let seat_stations: &[(f64, f64)] = if prof.is_headed { &planar_stations } else { &prof.head_stations[..CONE_RINGS] };
        let cone_dirs;
        let dirs: &[[f64; 2]] = if prof.is_countersunk {
            cone_dirs = std::array::from_fn::<_, N_CONE_DIRS, _>(|k| {
                let ang = k as f64 * std::f64::consts::TAU / N_CONE_DIRS as f64;
                [ang.cos(), ang.sin()]
            });
            &cone_dirs
        } else {
            &DIRS8
        };
        let n_dirs = dirs.len();
        let max_search = (-prof.z_tip).clamp(1.0, 20.0);
        // On a matching cone, every station shares the same axial gap; divergent flanks (rim-only
        // contact, e.g. 90° head in 82° seat) open away from the nearest contact along the flank.
        let cone_coplanarity_tol = 0.5 * opts.counterbore_clash_tol_mm;

        let mut support = [[0.0; 2]; N_CONE_DIRS];
        let mut seated_dirs = 0;
        let mut inner_ring_sectors = 0usize;
        // How many of the stations bear, each way.
        let mut borne = [0usize; 8];
        let mut supported_samples = 0usize;
        let mut supported_area_weight = 0.0f64;
        let total_samples = n_dirs * seat_stations.len();
        let total_area_weight = n_dirs as f64 * seat_stations.iter().map(|&(_, r)| r).sum::<f64>();
        let mut dir_min_gaps: Vec<f64> = Vec::with_capacity(n_dirs);
        // A small arc on a nearer part can stop the cone before it reaches a recess below.
        let mut first_hit = (f64::INFINITY, None, world([r_bear_out, 0.0, 0.0]));
        let mut seat_votes: FxHashMap<usize, usize> = FxHashMap::default();
        let mut moving_seat = None;

        let probes = if prof.is_countersunk { &prof.head_stations[..] } else { seat_stations };
        let mut dir_station_gaps = [[f64::INFINITY; CONE_RINGS]; N_CONE_DIRS];
        let mut dir_best_parts: [Option<usize>; N_CONE_DIRS] = [None; N_CONE_DIRS];
        for (di, &dir) in dirs.iter().enumerate() {
            let mut best_dir_gap = f64::INFINITY;
            let mut best_dir_part: Option<usize> = None;
            for (ri, &(z0, r)) in probes.iter().enumerate() {
                let point = [dir[0] * r, dir[1] * r, z0];
                if prof.is_countersunk && !screw_shape.is_solid_local(point, ctx) {
                    continue;
                }
                let (gap, hit_k) = probe_seat_gap_dir(&near, ctx, r, dir, z0, -1.0, max_search, opts.max_head_air_gap_mm);
                if prof.is_countersunk && gap < first_hit.0 {
                    first_hit = (gap, hit_k, world(point));
                }
                // Endpoints and cylindrical wall probes limit axial travel without adding bearing area.
                if ri >= CONE_RINGS {
                    continue;
                }
                dir_station_gaps[di][ri] = gap;
                if moving_seat.is_none() && gap <= opts.max_head_air_gap_mm {
                    moving_seat = spring_fit(scene, s, hit_k);
                }
                if gap < best_dir_gap {
                    best_dir_gap = gap;
                    best_dir_part = hit_k;
                }
            }
            dir_best_parts[di] = best_dir_part;
            dir_min_gaps.push(best_dir_gap);
        }
        for (di, &dir) in dirs.iter().enumerate() {
            let mut dir_bears = false;
            for (ri, &(_, r)) in seat_stations.iter().enumerate() {
                let gap = dir_station_gaps[di][ri];
                let bears = gap <= opts.max_head_air_gap_mm && (prof.is_headed || gap - first_hit.0 <= cone_coplanarity_tol);
                if bears {
                    dir_bears = true;
                    supported_samples += 1;
                    if prof.is_headed {
                        borne[di] += 1;
                    }
                    supported_area_weight += r;
                    if ri == 0 {
                        inner_ring_sectors += 1;
                    }
                }
            }
            if dir_bears {
                support[seated_dirs] = dir;
                seated_dirs += 1;
                if let Some(k) = dir_best_parts[di] {
                    *seat_votes.entry(k).or_insert(0) += 1;
                }
            }
        }

        dir_min_gaps.sort_by(|a, b| a.total_cmp(b));
        // The lower median tolerates slots under planar heads. A cone stops at first contact.
        let rep_gap = if prof.is_countersunk { first_hit.0 } else { dir_min_gaps[n_dirs / 2 - 1] };
        // A cone supported on only one side is a wedge, even if the cut stops exactly at the axis.
        let one_sided = prof.is_countersunk && widest_gap(&support[..seated_dirs]) >= std::f64::consts::PI - 1e-9;
        // A planar head across a slot bears on both its lips, each at least half its width: how a slotted
        // extrusion is bolted. A countersunk cone requires a round seat, not opposing slot lips.
        let across_slot = prof.is_headed && [(0, 1), (2, 3), (4, 7), (5, 6)].iter().any(|&(a, b)| borne[a].min(borne[b]) * 2 >= seat_stations.len());
        let bear_frac = if total_area_weight > 0.0 { (supported_area_weight / total_area_weight).clamp(0.0, 1.0) } else { 0.0 };
        diags.extend(moving_seat);
        head_seat_part = seat_votes.into_iter().max_by_key(|&(_, c)| c).map(|(k, _)| scene.parts[k].name.clone());
        head_air_gap_mm = rep_gap.is_finite().then_some(rep_gap);
        head_bearing_area_frac = Some(bear_frac);
        let seat_loc = first_hit.2;
        let nearest = first_hit.1.map(|k| scene.parts[k].name.clone());

        if rep_gap > opts.max_head_air_gap_mm {
            let measured = if rep_gap.is_finite() { rep_gap } else { max_search };
            let gap_desc = if let Some(part) = &nearest {
                format!("has no seat. The first sampled surface is '{part}', {rep_gap:.2} mm below the cone")
            } else if rep_gap.is_finite() {
                format!("floats {:.2} mm above the nearest bearing surface", rep_gap)
            } else {
                "floats completely in air with no bearing surface below its head".to_string()
            };
            let (kind, fix_hint) = if prof.is_headed {
                (
                    "head bearing face",
                    if rep_gap.is_finite() {
                        format!("Seat '{}' {:.2} mm lower onto the bearing face, or add a {:.2} mm washer/spacer to close the stackup gap.", screw_part.name, rep_gap, rep_gap)
                    } else {
                        format!("Seat '{}' against a clamped flange/washer or add a washer whose OD exceeds the clearance hole.", screw_part.name)
                    },
                )
            } else {
                (
                    "countersunk head",
                    "If this screw clamps a part, check that the cone seats in a matching countersink. If it is a travel stop, check its setting and retention separately.".into(),
                )
            };
            if let Some(question) = other_stop(scene, s, None) {
                // A stop screw carries nothing between its head and the upper nut.
                // A panel there, however wide its hole, may be what that nut should clamp.
                let stands = tip_clearance_mm.is_some_and(|gap| gap <= opts.bottom_out_tol_mm);
                jack = opposed_nuts(scene, s).filter(|&(upper, _)| stands || !carries_above(scene, s, upper));
                diags.push(FastenerFitDiagnostic {
                    severity: DfmSeverity::Warning,
                    code: "fastener_clamp_intent".into(),
                    part: screw_part.name.clone(),
                    mate: nearest,
                    rule: "Check the intended stop before requiring head seating.".into(),
                    measured,
                    limit: opts.max_head_air_gap_mm,
                    unit: "mm".into(),
                    location_mm: seat_loc,
                    message: format!("The head of screw '{}' stands {measured:.2} mm clear. {question}", screw_part.name),
                    fix_hint: "Check the intended end play or adjustment and what locks it. For a clamp, seat the head.".into(),
                });
            } else {
                diags.push(FastenerFitDiagnostic {
                    severity: DfmSeverity::Error,
                    code: "fastener_unseated_head".into(),
                    part: screw_part.name.clone(),
                    mate: nearest,
                    rule: format!("{kind} air gap <= {:.2} mm", opts.max_head_air_gap_mm),
                    measured,
                    limit: opts.max_head_air_gap_mm,
                    unit: "mm".into(),
                    location_mm: seat_loc,
                    message: format!(
                        "Screw '{}' {kind} {gap_desc} at ({:.2}, {:.2}, {:.2}) mm (only {seated_dirs}/{n_dirs} sectors supported within {:.2} mm).",
                        screw_part.name, seat_loc[0], seat_loc[1], seat_loc[2], opts.max_head_air_gap_mm
                    ),
                    fix_hint,
                });
            }
        } else if (bear_frac + 1e-6 < opts.min_head_bearing_frac && (!prof.is_headed || inner_ring_sectors < n_dirs) && !across_slot) || one_sided || seated_dirs < n_dirs / 2 {
            let head_od = 2.0 * if prof.is_countersunk { prof.head_stations[CONE_RINGS].1 } else { spec.bearing_radius_mm };
            let (rule, what, fix_hint) = if prof.is_headed {
                (
                    format!("head bearing annulus support >= {:.0}%", opts.min_head_bearing_frac * 100.0),
                    "head",
                    format!(
                        "Add a flat/fender washer under '{}' to bridge the hole/slot, shrink the clearance hole to nominal (Ø{:.1} mm), or move the hole inward from the flange edge.",
                        screw_part.name,
                        prof.d + 0.4
                    ),
                )
            } else {
                (
                    format!("countersunk head support must straddle the axis and cover >= {:.0}%", opts.min_head_bearing_frac * 100.0),
                    "countersunk head",
                    "Check whether the head intentionally holds an edge. Otherwise provide a matching countersink with support around the screw.".into(),
                )
            };
            diags.push(FastenerFitDiagnostic {
                severity: DfmSeverity::Error,
                code: "fastener_insufficient_bearing".into(),
                part: screw_part.name.clone(),
                mate: nearest.or_else(|| head_seat_part.clone()),
                rule,
                measured: bear_frac,
                limit: opts.min_head_bearing_frac,
                unit: "ratio".into(),
                location_mm: seat_loc,
                message: if one_sided {
                    format!("Screw '{}' is supported on only one side of its axis. Its countersunk head has {:.0}% support, but the seat cannot center it.", screw_part.name, bear_frac * 100.0)
                } else if seated_dirs < n_dirs / 2 {
                    format!("Screw '{}' has support in only {seated_dirs} of {n_dirs} directions around its cone.", screw_part.name)
                } else {
                    format!(
                        "Screw '{}' {what} (OD {head_od:.2} mm) has only {:.0}% bearing support ({supported_samples}/{total_samples} probes) at ({:.2}, {:.2}, {:.2}) mm. Check the hole size, head profile and distance to the edge.",
                        screw_part.name, bear_frac * 100.0, seat_loc[0], seat_loc[1], seat_loc[2]
                    )
                },
                fix_hint,
            });
        }
    }

    let moving_thread = thread.and_then(|t| t.moving);
    let thread_holds_n = thread_holds_n.filter(|_| moving_thread.is_none());
    diags.extend(spring_fit(scene, s, moving_thread));
    let nut_issue = check_nut_seat(scene, s, joint, jack, opts);
    let passed = nut_issue.is_none() && (!prof.is_countersunk || cone_measured) && !diags.iter().any(|d| d.severity == DfmSeverity::Error || d.not_known());
    diags.extend(nut_issue);
    let measurement = FastenerMeasurement {
        part: screw_part.name.clone(),
        diameter_mm: prof.d,
        pitch_mm: prof.p,
        length_mm: spec.length_mm,
        is_headed: prof.is_headed,
        is_countersunk: prof.is_countersunk,
        receiver: receiver_name,
        receiver_material: into.and_then(|i| i.1),
        material_class: mat_class,
        engaged_mm,
        required_mm: if set_screw { least_mm } else { required_mm },
        thread_holds_n,
        assumed_stock,
        screw_rated_n: hold.as_ref().and_then(|h| h.screw_rated),
        receiver_available_mm: receiver_avail_mm,
        shallow_thread_frac: thread.filter(|t| t.bite == Bite::Grazed).and_then(|t| Some(t.hole?.cut)),
        tip_clearance_mm,
        receiver_pitch_mm: foreign.and_then(|t| if let Bite::Other { pitch, .. } = t.bite { Some(pitch) } else { None }),
        bottomed_out_mm,
        head_seat_part,
        head_air_gap_mm,
        head_bearing_area_frac,
        counterbore_intrusion_mm,
        counterbore_radial_clearance_mm,
        driver_clearance_mm: None,
        driver_blocked_by: None,
        driver_access_at_time_s: None,
        passed,
    };
    (measurement, diags)
}

/// Can a hex key or driver reach screw `corridor.s`'s head, and the screw itself get in? Fills in the driver fields of `m`.
fn check_driver_access(scene: &AssemblyScene, corridor: &Corridor, order: &order::Order<'_>, m: &mut FastenerMeasurement, diags: &mut Vec<FastenerFitDiagnostic>) {
    let s = corridor.s;
    let (parts, ctx, name) = (&scene.parts, &scene.ctx, scene.parts[s].name.as_str());
    let (tool, r_tool, _) = corridor.tool.unwrap_or(("screw", 0.0, 0.0));
    let what = |b: &Block| if b.tool { tool } else { "screw itself" };
    let mut report = |severity, code: &str, b: Block, rule: String, message: String, fix_hint: String| {
        diags.push(FastenerFitDiagnostic {
            severity,
            code: code.into(),
            part: name.into(),
            mate: Some(parts[b.part].name.clone()),
            rule: format!("{} approach clearance >= {:.2} mm along head axis{rule}", what(&b), b.need),
            measured: b.clear,
            limit: b.need,
            unit: "mm".into(),
            location_mm: b.at,
            message,
            fix_hint,
        });
    };
    // A still screw under a still part is under it at every pose. The other cases
    // need every part at the same time. A deforming shape's bounds and a solved
    // placement are only valid at load time, so never freeze either during a scan.
    let still = |k: usize| !parts[k].is_moving && !parts[k].deforms && !parts[k].depends_on_time_solve;
    let scan = scene.t_span.filter(|&(t0, t1)| t0 < t1 && !(still(s) && order.over(s).iter().any(|b| still(b.part))));
    let span = scan.filter(|_| !parts.iter().any(|p| p.deforms || p.depends_on_time_solve));
    let over: Vec<(f64, Vec<Block>)> = match span {
        Some((t0, t1)) => (0..POSES)
            .map(|n| {
                let t = t0 + (t1 - t0) * n as f64 / (POSES - 1) as f64;
                let (ctx_t, poses, aabbs) = scene.poses_at(t);
                (t, order.blocks(corridor, &poses, &aabbs, &ctx_t))
            })
            .collect(),
        None => vec![(ctx.t, order.over(s).to_vec())],
    };
    let poses = match span {
        Some((t0, t1)) => format!(" at every one of {POSES} poses over t in [{t0}, {t1}] s"),
        None if scan.is_some() => format!(" at the loaded pose (t = {} s). Other poses require reloading the deforming or time-solved parts", ctx.t),
        None => String::new(),
    };
    // A cover that could go on later is still an obstruction at this pose. Only offer
    // an access time when the whole approach is clear with every part in place.
    let clear_at = over.iter().filter(|(_, bs)| bs.is_empty()).map(|&(t, _)| t).min_by(|a, b| (a - ctx.t).abs().total_cmp(&(b - ctx.t).abs()));
    if let Some(t) = clear_at {
        let block = order.over(s)[0];
        (m.driver_blocked_by, m.driver_clearance_mm, m.driver_access_at_time_s) = (Some(parts[block.part].name.clone()), Some(block.clear), Some(t));
        report(
            DfmSeverity::Info,
            "fastener_tool_access_at_pose",
            block,
            " at some pose of the motion".into(),
            format!(
                "The sampled approach to screw '{name}' clears '{}' at t = {t} s with {:.2} mm for the {} (only {:.2} mm at the loaded pose).",
                parts[block.part].name,
                block.need,
                what(&block),
                block.clear
            ),
            format!("Check the tool's full approach and swing with ink verify tool-access FILE --part {name} --at-time {t}."),
        );
        return;
    }
    // Over the head at every pose, a part that cannot go on after the screw traps it. The pose
    // leaving the most room is reported. A harness can put many wires over one head.
    // Test them in parallel, keeping the first blocker in approach order.
    let farthest = |found: Vec<Option<Block>>| found.into_iter().collect::<Option<Vec<_>>>().and_then(|f| f.into_iter().max_by(|a, b| a.clear.total_cmp(&b.clear)));
    if let Some(block) = farthest(over.iter().map(|(_, bs)| bs.par_iter().find_first(|b| order.later(s, b).is_err()).copied()).collect()) {
        let Block { part, clear, at, need, .. } = block;
        let (blk, why) = (&parts[part].name, order.later(s, &block).err().unwrap_or_default());
        (m.driver_blocked_by, m.driver_clearance_mm, m.passed) = (Some(blk.clone()), Some(clear), false);
        if scan.is_some() && span.is_none() {
            report(
                DfmSeverity::Warning,
                "fastener_tool_access_unsettled",
                block,
                String::new(),
                format!("'{blk}' obstructs screw '{name}'{poses}."),
                format!("Check a candidate time with ink verify tool-access FILE --part {name} --at-time SECONDS."),
            );
            return;
        }
        report(
            DfmSeverity::Error,
            "fastener_tool_blocked",
            block,
            String::new(),
            if block.tool {
                format!(
                    "Screw '{name}' ({tool} Ø{:.2} mm) head approach axis is blocked by '{blk}' only {clear:.2} mm above head top at ({:.2}, {:.2}, {:.2}) mm (need >= {need:.2} mm to engage driver){poses}, and '{blk}' cannot be taken to go on after it: {why}.",
                    2.0 * r_tool,
                    at[0],
                    at[1],
                    at[2]
                )
            } else {
                format!(
                    "Screw '{name}' cannot be got in or out: '{blk}' stands {clear:.2} mm above its head top at ({:.2}, {:.2}, {:.2}) mm, and it must travel its own {need:.2} mm{poses}; '{blk}' cannot be taken to go on after it: {why}.",
                    at[0], at[1], at[2]
                )
            },
            format!(
                "Add a Ø{:.1} mm {} through '{blk}', flip '{name}' to fasten from the open side, or relocate the overhanging wall to clear the head by >= {need:.1} mm.",
                2.0 * if block.tool { r_tool } else { corridor.room.0 } + 1.0,
                if block.tool { "driver access hole" } else { "hole for the screw" }
            ),
        );
        return;
    }
    // Do not call a wire trapped merely because a ball round the plug would not fit.
    // Prefer a pose with a usable order to a pose where feeding the wire is undecided.
    use order::After;
    let possible = |bs: &[Block]| bs.iter().all(|b| matches!(order.later(s, b), Ok(After::Possible(_))));
    if !over.iter().any(|(_, bs)| possible(bs))
        && let Some((block, guide)) = over.iter().flat_map(|(_, bs)| bs).find_map(|b| match order.later(s, b) {
            Ok(After::Unsettled(guide)) => Some((*b, guide)),
            _ => None,
        })
    {
        let wire = &parts[block.part].name;
        m.passed = false;
        report(
            DfmSeverity::Warning,
            "fastener_wire_unsettled",
            block,
            String::new(),
            match guide {
                Some(guide) => format!("'{wire}' covers screw '{name}'. No free end fits through {guide}. It is unknown whether the guide can go on with the wire."),
                None => format!("The way to screw '{name}' is covered. It is not known whether '{wire}' can be threaded after driving it."),
            },
            "Check the ends against openings along the route, fit the guide and wire together, or leave the driver's path clear.".into(),
        );
        return;
    }
    // What is left over it may go on after it, an order nothing here proves: all of it, at the pose
    // leaving the most room, is named with what the model leaves open.
    if let Some((t, later)) = over.iter().filter(|(_, bs)| possible(bs)).max_by(|(_, a), (_, b)| a[0].clear.total_cmp(&b[0].clear)) {
        let block = later[0];
        let pose = scan.map_or_else(String::new, |_| format!(" at t = {t} s"));
        let told: Vec<String> = later
            .iter()
            .map(|b| {
                let Ok(After::Possible(how)) = order.later(s, b) else { unreachable!("only a possible order is described") };
                if how.is_empty() { format!("'{}'", parts[b.part].name) } else { format!("'{}' ({how})", parts[b.part].name) }
            })
            .collect();
        let (told, all) = (told.join(" and "), later.iter().map(|b| format!("'{}'", parts[b.part].name)).collect::<Vec<_>>().join(" and "));
        let once = if block.tool { "is driven" } else { "is in" };
        report(
            DfmSeverity::Info,
            "fastener_tool_access_build_order",
            block,
            format!(", {all} fitted after the screw {once}"),
            format!(
                "Screw '{name}' is obstructed{poses}. Try access{pose} only with {told} put on after it {once}. Only {:.2} mm is left above its head at ({:.2}, {:.2}, {:.2}) mm (the {} needs {:.2} mm). Nothing here proves that order.",
                block.clear,
                block.at[0],
                block.at[1],
                block.at[2],
                what(&block),
                block.need
            ),
            format!("Check fitting {all} after '{name}'{pose} with `ink verify sequence` and a tool check, or leave the approach clear."),
        );
    }
}

/// Probe along `z_sign * Z` from `z0` at `(r * dir[0], r * dir[1])` to find the nearest solid
/// bearing part `k`. Fast early-out if seated within `fast_tol`.
/// Accepts boundary contact (`f <= 1e-3`) so screws seated flush along a flange edge count tangent sectors.
fn probe_seat_gap_dir(near: &[RelPart<'_>], ctx: &Ctx, r: f64, dir: [f64; 2], z0: f64, z_sign: f64, max_search: f64, fast_tol: f64) -> (f64, Option<usize>) {
    let x = r * dir[0];
    let y = r * dir[1];
    let touches = |rp: &RelPart<'_>, z: f64| {
        if !rp.aabb_hits_sphere([x, y, z], 0.01) {
            return false;
        }
        let f = rp.eval([x, y, z], ctx);
        f.is_finite() && f <= 1e-3
    };
    // Fast check right past z0 (absorbs exact flush and 0.02–0.05 mm nominal CAD gaps).
    for &z_off in &[0.002, 0.03, 0.08, fast_tol] {
        let z = z0 + z_sign * z_off;
        for rp in near {
            if touches(rp, z) {
                if z_off <= 0.002 {
                    return (0.0, Some(rp.idx));
                }
                let mut lo = 0.0;
                let mut hi = z_off;
                for _ in 0..8 {
                    let mid = 0.5 * (lo + hi);
                    if touches(rp, z0 + z_sign * mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                return (hi, Some(rp.idx));
            }
        }
    }
    // Not seated within fast_tol: march outward to measure the actual air gap for diagnostics.
    let step = 0.15;
    let mut z_off = fast_tol + step;
    while z_off <= max_search {
        for rp in near {
            if touches(rp, z0 + z_sign * z_off) {
                let mut lo = (z_off - step).max(0.0);
                let mut hi = z_off;
                for _ in 0..8 {
                    let mid = 0.5 * (lo + hi);
                    if touches(rp, z0 + z_sign * mid) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
                return (hi, Some(rp.idx));
            }
        }
        z_off += step;
    }
    (f64::INFINITY, None)
}

#[derive(Default)]
struct Seat {
    lower: f64,
    uncertain: f64,
    sectors: usize,
    /// Fraction covered in the least supported half of the face, out of that half.
    weakest: f64,
    possible_weakest: f64,
    part: Option<usize>,
    supports: Vec<usize>,
}

/// Equal steps in angle and squared radius divide a ring into equal areas. Count a cell only
/// where one of the seating planes in probe_seat_gap_dir is solid throughout. Quarter boundary
/// cells down to 1/128 of the radial area and 1/1024 turn, retaining their whole area as error.
fn ring_seat(seats: &[RelPart<'_>], ctx: &Ctx, radii: [f64; 2], z: f64, gap: f64, shift: f64) -> Seat {
    use ink_core::graph::UnOp::{Cos, Sin, Sqrt};
    use ink_core::interval::{I, mul_o, un};
    use std::f64::consts::TAU;

    const SEAT_LIMIT: f64 = 1e-3;
    let planes = [0.002, 0.03, 0.08, gap.abs()].map(|d| I::point(z + d.min(gap.abs()).copysign(gap)));
    // A long wire can pass the assembly box test yet miss the entire washer.
    // Decide those neighbours once, and keep only the branches that can matter
    // on this face for the thousands of smaller cells along a seat edge.
    let squared = I::new(radii[0].powi(2), radii[1].powi(2));
    let xy = mul_o(un(Sqrt, squared), I::new(-1.0, 1.0));
    let ring = [xy, xy, planes.into_iter().reduce(ink_core::interval::hull).unwrap()];
    let mut slots = Vec::new();
    let fields: Vec<_> = seats
        .iter()
        .map(|p| {
            let pose = p.rel_pose.inverse();
            let domain = pose.inv_apply_box(&ring);
            let tape = &p.shape.tape;
            let mut choices = vec![ink_core::tape::BOTH; tape.len()];
            // Recording choices must not enable affine bounds that the cell probes never used.
            let range = ink_core::eval::eval_interval_plain_in(tape, ctx, domain, Some(&mut choices), &mut slots);
            let field = if range.lo > SEAT_LIMIT || range.hi <= SEAT_LIMIT { None } else { Some(tape.narrowed(&choices)) };
            (pose, domain, range, field)
        })
        .collect();
    let mut votes = vec![0.0; seats.len()];
    let mut result = Seat::default();
    let count: usize = 1024;
    let mut solid = vec![0.0; count];
    let mut possible = vec![0.0; count];
    let mut pending = Vec::new();
    let halves = |i: I| [I::new(i.lo, i.mid()), I::new(i.mid(), i.hi)];
    for octant in 0..8 {
        let before = result.lower;
        pending.push((octant * (count / 8), count / 8, squared, 0.125));
        'cell: while let Some((start, width, squared, area)) = pending.pop() {
            let angle = I::new(TAU * (start as f64 + shift) / count as f64, TAU * ((start + width) as f64 + shift) / count as f64);
            let r = un(Sqrt, squared);
            let (x, y) = (mul_o(r, un(Cos, angle)), mul_o(r, un(Sin, angle)));
            let mut boundary = false;
            for (i, (pose, domain, range, field)) in fields.iter().enumerate() {
                for h in planes {
                    let b = pose.inv_apply_box(&[x, y, h]);
                    // Outward rounding must never take a reduced field outside its domain.
                    let f = if (0..3).all(|k| domain[k].lo <= b[k].lo && b[k].hi <= domain[k].hi) {
                        field.as_ref().map_or(*range, |t| ink_core::eval::eval_interval_in(t, ctx, b, None, &mut slots))
                    } else {
                        seats[i].shape.eval_world_interval(&[x, y, h], pose, ctx, &mut slots)
                    };
                    if f.hi <= SEAT_LIMIT {
                        result.lower += area;
                        votes[i] += area;
                        for k in start..start + width {
                            solid[k] += area / width as f64;
                            possible[k] += area / width as f64;
                        }
                        continue 'cell;
                    }
                    boundary |= f.lo <= SEAT_LIMIT;
                }
            }
            if boundary {
                if width == 1 {
                    result.uncertain += area;
                    possible[start] += area;
                } else {
                    for a in [start, start + width / 2] {
                        for s in halves(squared) {
                            pending.push((a, width / 2, s, area * 0.25));
                        }
                    }
                }
            }
        }
        result.sectors += usize::from(result.lower > before);
    }
    // Coverage is constant within each angular slice, so the sliding half-turn
    // sum is linear between slice boundaries. Its minimum occurs at a boundary.
    let weakest = |slices: &[f64]| {
        let mut sum: f64 = slices[..count / 2].iter().sum();
        let mut least = sum;
        for i in 0..count {
            sum += slices[(i + count / 2) % count] - slices[i];
            least = least.min(sum);
        }
        2.0 * least
    };
    result.weakest = weakest(&solid);
    result.possible_weakest = weakest(&possible);
    result.supports = seats.iter().zip(&votes).filter_map(|(p, &v)| (v > 0.0).then_some(p.idx)).collect();
    result.part = seats.iter().zip(votes).filter(|(_, v)| *v > 0.0).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(p, _)| p.idx);
    result
}

fn percent_down(fraction: f64) -> f64 {
    (fraction * 10_000.0).floor() / 100.0
}

// Screening line, not a load rating. The weakest half of a standard M4 washer on HFS6 slot 8
// had 4.24% confirmed, while an M5 bridging 9.6 mm had under 0.6%. A lip on just one side
// must not hide a sliver on the other. A broad seat needs no bridge.
const BRIDGE_SCREEN: f64 = 0.04;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Support {
    Empty,
    Edge,
    Unsettled,
    Seated,
}

impl Seat {
    fn support(&self, minimum: f64) -> Support {
        if self.lower + self.uncertain == 0.0 {
            Support::Empty
        } else if self.lower > 0.0 && (self.lower >= minimum || self.weakest >= BRIDGE_SCREEN) {
            Support::Seated
        } else if self.lower > 0.0 && self.possible_weakest == 0.0 && self.lower + self.uncertain < minimum {
            Support::Edge
        } else {
            Support::Unsettled
        }
    }
}

fn seat_on_face(seats: &[RelPart<'_>], ctx: &Ctx, radii: [f64; 2], z: f64, side: f64, opts: &FastenerFitOptions) -> Seat {
    let minimum = opts.min_washer_support_frac;
    let measure = |shift| ring_seat(seats, ctx, radii, z, side * opts.max_head_air_gap_mm, shift);
    let s = measure(0.0);
    // Shift the cuts half a slice where the unresolved region could hide a broad seat.
    if s.support(minimum) == Support::Unsettled && s.lower + s.uncertain >= minimum {
        let shifted = measure(0.5);
        if shifted.support(minimum) != Support::Unsettled || shifted.uncertain < s.uncertain {
            return shifted;
        }
    }
    s
}

fn better_seat(a: Seat, b: Seat, opts: &FastenerFitOptions) -> Seat {
    let rank = |s: &Seat| (s.support(opts.min_washer_support_frac), s.lower);
    if rank(&a) >= rank(&b) { a } else { b }
}

fn seat_problem(scene: &AssemblyScene, part: &PlacedPart, seat: &Seat, opts: &FastenerFitOptions, kind: &str) -> Option<FastenerFitDiagnostic> {
    let name = &part.name;
    let min = opts.min_washer_support_frac;
    let gap = opts.max_head_air_gap_mm;
    let wider = "Use a wider washer or check the bearing area and load under tightening.";
    let (code, severity, measured, limit, message, fix_hint) = match seat.support(min) {
        Support::Seated => return spring_fit(scene, part.id, seat.supports.iter().copied()),
        Support::Empty => (
            "unseated",
            DfmSeverity::Error,
            0.0,
            min,
            format!("{kind} '{name}' is unseated. No bearing surface supports it within {gap:.2} mm."),
            "Seat it flush against the flange or use a wider washer spanning the hole.",
        ),
        Support::Edge => (
            "overhang",
            DfmSeverity::Error,
            seat.lower + seat.uncertain,
            min,
            format!(
                "{kind} '{name}' bears on one side of the bolt only. Confirmed support covers {:.2}% of its face. Even counting all unresolved area it falls short of {:.0}%.",
                percent_down(seat.lower),
                100.0 * min
            ),
            "Move the hole inward or widen the flange.",
        ),
        Support::Unsettled => (
            "support_unsettled",
            DfmSeverity::Warning,
            seat.weakest,
            BRIDGE_SCREEN,
            if seat.lower == 0.0 {
                format!("{kind} '{name}' has no confirmed support, but contact cannot be ruled out.")
            } else if seat.lower + seat.uncertain >= min {
                format!("{kind} '{name}' has {:.2}% confirmed support. Too much of the face is unresolved to judge the seat.", percent_down(seat.lower))
            } else {
                format!(
                    "{kind} '{name}' has {:.2}% confirmed support overall and {:.2}% in its least supported half. It is unclear whether it can bridge the opening.",
                    percent_down(seat.lower),
                    percent_down(seat.weakest)
                )
            },
            wider,
        ),
    };
    Some(FastenerFitDiagnostic {
        severity,
        code: format!("{}_{code}", kind.to_lowercase()),
        part: name.clone(),
        mate: seat.part.map(|k| scene.parts[k].name.clone()),
        rule: format!("at least {:.0}% of the face or {:.0}% of every half must bear within {gap:.2} mm", 100.0 * min, 100.0 * BRIDGE_SCREEN),
        measured,
        limit,
        unit: "ratio".into(),
        location_mm: part.pose.t,
        message,
        fix_hint: fix_hint.into(),
    })
}

/// In a normal clamp tightening pulls a nut toward the head, whichever way round it is fitted.
/// Measure the annulus just inside that face, clear of the bore mouth and the outer chamfer.
/// T-nuts and clinch nuts bear on shoulders elsewhere in the part.
fn check_nut_seat(scene: &AssemblyScene, screw: usize, joint: &Screw<'_>, jack: Option<(usize, usize)>, opts: &FastenerFitOptions) -> Option<FastenerFitDiagnostic> {
    let thread = joint.thread?;
    if !scene.parts[thread.part].fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Nut) {
        return None;
    }
    // A locknut can sit on a nut that itself hangs clear of the panel.
    // Follow the stack to its first seat, even if a different nut grips more thread.
    let others = scene
        .round(screw)
        .unwrap_or_default()
        .iter()
        .map(|&(k, _)| k)
        .filter(|&k| k != thread.part && scene.parts[k].fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Nut));
    // An uncertain seat on one nut must not hide a known failure farther down.
    std::iter::once(thread.part)
        .chain(others)
        .filter_map(|nut| {
            let opposed = jack.filter(|&(upper, _)| upper == nut).map(|(_, work)| work);
            check_one_nut(scene, screw, joint, nut, opposed, opts)
        })
        .min_by_key(|d| d.severity != DfmSeverity::Error)
}

fn check_one_nut(scene: &AssemblyScene, screw: usize, joint: &Screw<'_>, nut: usize, opposed: Option<usize>, opts: &FastenerFitOptions) -> Option<FastenerFitDiagnostic> {
    let thread = joint.thread?;
    let grip = |k| crate::joints::screw::grip(scene, screw, joint, k);
    let p = &scene.parts[nut];
    let spec = p.fastener.as_ref()?;
    if !spec.has_planar_seat || matches!(p.receiver_kind, Some(ThreadedReceiverKind::TNut | ThreadedReceiverKind::ClinchNut)) {
        return None;
    }

    let bolt = &scene.parts[screw];
    let toward_head = p.pose.inverse().apply_vec(bolt.pose.apply_vec([0.0, 0.0, 1.0]))[2];
    let unknown = |why: &str| FastenerFitDiagnostic {
        severity: DfmSeverity::Warning,
        code: "nut_support_unsettled".into(),
        part: p.name.clone(),
        mate: Some(bolt.name.clone()),
        rule: "a nut needs support on its clamping face".into(),
        measured: 0.0,
        limit: opts.min_washer_support_frac,
        unit: "ratio".into(),
        location_mm: p.pose.t,
        message: format!("Nut '{}' on '{}' has no confirmed seat. {why}", p.name, bolt.name),
        fix_hint: "Check which face the nut tightens against and what supports it.".into(),
    };
    if !(joint.profile.is_headed || joint.profile.is_countersunk) || toward_head == 0.0 {
        return Some(unknown("It is unclear which way the nut clamps."));
    }
    let engagement = if nut == thread.part { Some(thread.engaged_z) } else { grip(nut) };
    let Some((bottom, _)) = engagement else { return Some(unknown("Its grip on the screw could not be confirmed.")) };
    let reach = p.world_aabb.expand(opts.max_head_air_gap_mm);
    let seats: Vec<_> = scene
        .parts
        .iter()
        .filter(|part| part.id != nut && part.id != screw && reach.intersect(&part.world_aabb).is_some())
        .map(|part| RelPart::new(scene, &p.pose, part.id))
        .collect();
    let bore = spec.thread_diameter_mm? / 2.0;
    let face = |side: f64, parts: &[RelPart<'_>]| {
        let z = if side < 0.0 { 0.0 } else { ring_profile(scene, p.shape_id, spec.length_mm).z_hi };
        let [inner, outer] = ring_radii(scene, p.shape_id, z - side * 0.002)?;
        let radii = [inner.max(bore), outer];
        (radii[0] < outer).then(|| seat_on_face(parts, &scene.ctx, radii, z, side, opts))
    };
    // With nuts on both sides of a workpiece the upper nut clamps away
    // from the head. Only that workpiece counts on its reverse face.
    let side = toward_head.signum();
    let bearing = match opposed {
        Some(work) => face(-side, &[RelPart::new(scene, &p.pose, work)]),
        None => face(side, &seats),
    };
    let Some(mut seat) = bearing else { return Some(unknown("The bearing face could not be measured.")) };
    if opposed.is_none() && seat.support(opts.min_washer_support_frac) != Support::Seated {
        // A pocket floor behind the nut cannot take the clamp load. A part
        // threaded onto the same screw can, but only its own face counts.
        let tapped: Vec<_> = seats.into_iter().filter(|rp| scene.parts[rp.idx].fastener.is_none() && grip(rp.idx).is_some_and(|(_, hi)| hi <= bottom)).collect();
        if !tapped.is_empty()
            && let Some(other) = face(-side, &tapped)
        {
            seat = better_seat(seat, other, opts);
        }
    }
    seat_problem(scene, p, &seat, opts, "Nut")
}

fn check_one_washer(scene: &AssemblyScene, w: usize, prof: &WasherProfile, opts: &FastenerFitOptions) -> (WasherMeasurement, Vec<FastenerFitDiagnostic>) {
    let part = &scene.parts[w];
    let world = |p: V3| part.pose.apply_point(p);
    let ctx = &scene.ctx;
    let mut diags = Vec::new();

    let expanded = part.world_aabb.expand(1.0);
    let near: Vec<RelPart<'_>> =
        (0..scene.parts.len()).filter(|&k| k != w && scene.parts[k].world_aabb.intersect(&expanded).is_some()).map(|k| RelPart::new(scene, &part.pose, k)).collect();
    // A screw head or nut on a face is the clamp, not a seat: only the clamped structure or another
    // washer in the stack seats a washer (else a washer floating above the plate under a seated head
    // reads as fully supported by that head).
    let (seats, clamps): (Vec<_>, Vec<_>) =
        near.into_iter().partition(|rp| !scene.parts[rp.idx].fastener.as_ref().is_some_and(|f| matches!(f.kind, FastenerKind::Screw | FastenerKind::Nut)));

    let r_in = prof.r_inner;
    let face = |z, side| seat_on_face(&seats, ctx, [r_in, prof.r_outer], z, side, opts);
    let seat = better_seat(face(prof.z_lo, -1.0), face(prof.z_hi, 1.0), opts);
    let supported_sectors = seat.sectors;
    let support_area_error = seat.uncertain / 2.0;
    let support_area_frac = seat.lower + support_area_error;
    let seat_part = seat.part.map(|k| scene.parts[k].name.clone());

    // Radial counterbore clipping check around washer OD at mid-thickness.
    let z_mid = 0.5 * (prof.z_lo + prof.z_hi);
    let mut worst_intrusion: Option<(usize, f64, V3)> = None;
    for &dir in &DIRS8 {
        let pt = [(prof.r_outer - 0.03).max(r_in) * dir[0], (prof.r_outer - 0.03).max(r_in) * dir[1], z_mid];
        for rp in seats.iter().chain(&clamps) {
            if !rp.aabb_hits_sphere(pt, 0.2) {
                continue;
            }
            if let Some(f) = rp.eval_if_not_outside(pt, ctx)
                && f.is_finite()
                && f < -opts.counterbore_clash_tol_mm
            {
                let intr = -f;
                if worst_intrusion.is_none_or(|(_, bi, _)| intr > bi) {
                    worst_intrusion = Some((rp.idx, intr, world(pt)));
                }
            }
        }
    }
    let radial_intrusion_mm = worst_intrusion.map_or(0.0, |(_, i, _)| i);
    if let Some((cb_idx, intr, loc)) = worst_intrusion {
        let cb_name = &scene.parts[cb_idx].name;
        diags.push(FastenerFitDiagnostic {
            severity: DfmSeverity::Error,
            code: "washer_unseated".into(),
            part: part.name.clone(),
            mate: Some(cb_name.clone()),
            rule: format!("washer OD {:.2} mm must clear counterbore/wall", 2.0 * prof.r_outer),
            measured: intr,
            limit: opts.counterbore_clash_tol_mm,
            unit: "mm".into(),
            location_mm: loc,
            message: format!(
                "Washer '{}' (OD {:.2} mm) clips {:.2} mm radially into '{}' at ({:.2}, {:.2}, {:.2}) mm.",
                part.name,
                2.0 * prof.r_outer,
                intr,
                cb_name,
                loc[0],
                loc[1],
                loc[2]
            ),
            fix_hint: format!("Enlarge the counterbore/recess in '{}' to clear Ø{:.2} mm or use a smaller-OD washer.", cb_name, 2.0 * prof.r_outer + 0.5),
        });
    }

    if seat.support(opts.min_washer_support_frac) == Support::Empty
        && let Some(question) = clamps.iter().find_map(|rp| other_stop(scene, rp.idx, Some(w)))
    {
        let loc = world([prof.r_outer, 0.0, prof.z_lo]);
        diags.push(FastenerFitDiagnostic {
            severity: DfmSeverity::Warning,
            code: "fastener_clamp_intent".into(),
            part: part.name.clone(),
            mate: seat_part.clone(),
            rule: "A washer can retain a pivot without clamping it.".into(),
            measured: seat.lower,
            limit: opts.min_washer_support_frac,
            unit: "ratio".into(),
            location_mm: loc,
            message: format!("Washer '{}' sits under the head but does not press on the part below it. {question}", part.name),
            fix_hint: "Check the washer cannot escape and the play allows motion. For a clamp, seat it on the work.".into(),
        });
    } else {
        diags.extend(seat_problem(scene, part, &seat, opts, "Washer"));
    }
    let passed = !diags.iter().any(|d| d.severity == DfmSeverity::Error || d.not_known());
    let m = WasherMeasurement {
        part: part.name.clone(),
        inner_diameter_mm: 2.0 * prof.r_inner,
        outer_diameter_mm: 2.0 * prof.r_outer,
        thickness_mm: (prof.z_hi - prof.z_lo).max(0.0),
        seat_part,
        support_area_frac,
        support_area_error,
        weakest_half: seat.weakest,
        supported_sectors,
        radial_intrusion_mm,
        passed,
    };
    (m, diags)
}

/// Largest arc without a seated probe, in radians. Opposite lips can support a washer,
/// while a countersink needs contact strictly around the axis.
fn widest_gap(dirs: &[[f64; 2]]) -> f64 {
    let mut ang: Vec<f64> = dirs.iter().map(|d| d[1].atan2(d[0])).collect();
    if ang.len() < 2 {
        return std::f64::consts::TAU;
    }
    ang.sort_by(f64::total_cmp);
    let wrap = ang[0] + std::f64::consts::TAU - ang[ang.len() - 1];
    ang.windows(2).map(|w| w[1] - w[0]).fold(wrap, f64::max)
}

/// Signed radial gap (mm) from a race surface at radius `r_race` to part `rp` along `dir` at height
/// `z`: positive is clearance, negative interference (how far `rp` reaches into the race). `out` is
/// the side the seat lies on, `+1` for a housing outside the race and `-1` for a shaft inside it.
/// `None` when `rp` has no surface within `max_gap` of the race.
fn race_gap(rp: &RelPart<'_>, ctx: &Ctx, dir: [f64; 2], z: f64, r_race: f64, out: f64, max_gap: f64, max_intr: f64) -> Option<f64> {
    let solid = |t: f64| {
        let r = (r_race + out * t).max(0.0);
        rp.is_solid([r * dir[0], r * dir[1], z], ctx)
    };
    // The surface between an offset in air and one in `rp`'s material, to ~0.1 µm.
    let surface = |mut air: f64, mut mat: f64| {
        for _ in 0..14 {
            let mid = 0.5 * (air + mat);
            if solid(mid) { mat = mid } else { air = mid }
        }
        // The boundary itself may read as air at a nominal fit. Only a positive
        // offset in air establishes clearance, not the final bisection step.
        if air == 0.0 { 0.0 } else { mat }
    };
    if solid(0.0) {
        return Some(if solid(-max_intr) { -max_intr } else { surface(-max_intr, 0.0) });
    }
    let mut prev = 0.0;
    for t in [0.005, 0.03, 0.08, 0.15, 0.30, 0.50, 0.80, 1.20, 1.60, 2.00] {
        let t = f64::min(t, max_gap);
        if solid(t) {
            return Some(surface(prev, t));
        }
        if t >= max_gap {
            break;
        }
        prev = t;
    }
    None
}

/// How far a race can shift on its seat, along each sampled direction: the least move that closes a
/// measured gap, each gap stopping motion toward its own side (`toward` is `+1` for a housing, `-1`
/// for a shaft), with the part whose gap stops it. A split housing is measured as one seat, both
/// halves at once. `None` when some direction meets no gap: nothing holds the race all round.
fn seat_play(dirs: &[[f64; 2]], samples: &[Option<(usize, f64)>], toward: f64) -> Option<Vec<(f64, usize)>> {
    dirs.iter()
        .map(|e| {
            dirs.iter()
                .zip(samples)
                .filter_map(|(d, s)| {
                    let (k, g) = (*s)?;
                    let c = toward * (d[0] * e[0] + d[1] * e[1]);
                    (c > 0.1).then(|| (g.max(0.0) / c, k))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
        })
        .collect()
}

/// The radial play a bearing seat in `part` may have: a printed, molded or cut-sheet hole holds a
/// coarser tolerance than a machined bore or turned shaft (and an unknown process is held to the latter).
fn seat_play_limit(part: &PlacedPart, opts: &FastenerFitOptions) -> (f64, &'static str) {
    let coarse = match part.process.as_deref() {
        Some(pr) => {
            let l = pr.to_ascii_lowercase();
            ["fdm", "sla", "sls", "mjf", "print", "mold", "sheet", "laser", "waterjet", "plasma"].iter().any(|w| l.contains(w))
        }
        None => material_thread_class(part.material.as_deref().or(part.record_material.as_deref()).unwrap_or("")) == Some(ThreadMaterialClass::Plastic),
    };
    if coarse { (opts.max_bearing_radial_gap_coarse_mm, "printed, molded or cut-sheet") } else { (opts.max_bearing_radial_gap_mm, "machined") }
}

/// Axial play (mm) a bearing may have before nothing locates it: as far as `retention`
/// lifts a part.
pub const AXIAL_PLAY_MM: f64 = crate::spatial::retention::DEFAULT_LIFT_MM;

/// How far from a race what is round it can be and still be a housing for it, drawn wrong, mm. The outside diameters bearings are made in
/// step by 1 to 3 mm (ISO 15): past this it is room for another bearing.
const HOUSING_REACH_MM: f64 = 1.0;

/// The other components of one catalog bearing are neither seats nor axial stops.
/// Copies of the same bearing under one parent are separate bearings.
fn bearing_member(brg: &PlacedPart, p: &PlacedPart) -> bool {
    p.bearing.is_none() && brg.is_catalog && brg.same_unit(p)
}

/// The parts that can seat bearing `b` or stop it along its axis: physical parts outside its own
/// unit whose boxes come within `reach` mm. A `role reference` part is context, not in the
/// assembly, so it holds nothing radially or axially.
fn bearing_neighbors<'a>(scene: &'a AssemblyScene, b: usize, reach: f64) -> Vec<RelPart<'a>> {
    let brg = &scene.parts[b];
    let reach = brg.world_aabb.expand(reach);
    (0..scene.parts.len())
        .filter(|&k| k != b && !bearing_member(brg, &scene.parts[k]) && scene.parts[k].role != PartRole::Reference && scene.parts[k].world_aabb.intersect(&reach).is_some())
        .map(|k| RelPart::new(scene, &brg.pose, k))
        .collect()
}

/// Which ways along its axis (`+1`, `-1` in its frame) something stops bearing `b` within
/// [`AXIAL_PLAY_MM`]: lines across its faces, from just outside its bore out to its flange, are
/// followed from its last material on each, and stop where any other part (its own unit's bodies
/// and `role reference` parts aside) has material within the play past it, on two lines at least. A shoulder, a cover, a
/// circlip, a spacer, a nut or the face a flange sits on stops it; a plain shaft or bore does not.
fn axial_stops(scene: &AssemblyScene, b: usize, spec: BearingSpec, diags: &mut Vec<FastenerFitDiagnostic>) -> [bool; 2] {
    let brg = &scene.parts[b];
    let (shape, ctx) = (&scene.shapes[brg.shape_id], &scene.ctx);
    let local = shape.local_aabb;
    let rings: Vec<_> = scene.parts.iter().filter(|p| bearing_member(brg, p)).collect();
    let near = bearing_neighbors(scene, b, AXIAL_PLAY_MM + 0.5);
    let (r_bore, r_od) = (0.5 * spec.bore_diameter_mm, 0.5 * spec.outer_diameter_mm);
    let r_out = [local.lo[0], local.hi[0], local.lo[1], local.hi[1]].iter().fold(0.0f64, |a, v| a.max(v.abs()));
    let ring = r_od - r_bore;
    let mut radii = vec![r_bore + 0.15 * ring, r_bore + 0.5 * ring, r_od - 0.15 * ring];
    if r_out > r_od + 0.3 {
        radii.push(0.5 * (r_od + r_out));
    }
    let solid = |r: f64, dir: [f64; 2], z: f64| {
        let at = [r * dir[0], r * dir[1], z];
        shape.is_solid_local(at, ctx) || rings.iter().any(|p| scene.shapes[p.shape_id].is_solid_world(brg.pose.apply_point(at), &p.pose, ctx))
    };
    [1.0, -1.0].map(|side: f64| {
        let edge = if side > 0.0 { local.hi[2] } else { local.lo[2] };
        let mut hits = 0;
        let mut moving = None;
        for &r in &radii {
            for k in 0..16 {
                let (sn, cs) = (std::f64::consts::TAU * k as f64 / 16.0).sin_cos();
                let dir = [cs, sn];
                // The bearing's last material on this line toward `side`.
                let Some(n) = (0..=((edge.abs() / 0.05).ceil() as usize)).find(|&n| solid(r, dir, edge - side * n as f64 * 0.05)) else { continue };
                let (mut air, mut mat) = (edge - side * (n as f64 - 1.0).max(0.0) * 0.05, edge - side * n as f64 * 0.05);
                for _ in 0..6 {
                    let mid = 0.5 * (air + mat);
                    if solid(r, dir, mid) { mat = mid } else { air = mid }
                }
                let stop = [0.02, 0.1, 0.25, 0.5, 0.75, 1.0].iter().any(|&g| {
                    let at = [r * dir[0], r * dir[1], mat + side * g * AXIAL_PLAY_MM];
                    let Some(stop) = near.iter().find(|rp| rp.aabb_hits_sphere(at, 0.01) && rp.is_solid(at, ctx)) else { return false };
                    if moving.is_none() {
                        moving = spring_fit(scene, b, [stop.idx]);
                    }
                    true
                });
                hits += usize::from(stop);
            }
        }
        if hits >= 2 {
            diags.extend(moving);
        }
        hits >= 2
    })
}

/// A declared bond belongs to one particular pair. Air measured on a dry
/// assembly is the space for the adhesive there. It says nothing about cure.
fn bonded_seat(
    scene: &AssemblyScene,
    b: usize,
    samples: &[Option<(usize, f64)>],
    race: &str,
    r: f64,
    out: f64,
    dirs: &[[f64; 2]],
    stations: &[f64],
    diags: &mut Vec<FastenerFitDiagnostic>,
) -> bool {
    // Restrict this to a complete seat on one part. A split housing, for
    // example, cannot be secured just by naming glue on one of the halves.
    let Some((k, _)) = samples[0] else { return false };
    if !samples.iter().all(|s| s.is_some_and(|(part, _)| part == k)) {
        return false;
    }
    let holds = scene
        .holds
        .iter()
        .filter(|(a, z, how)| ((*a, *z) == (b, k) || (*a, *z) == (k, b)) && matches!(how.kind.as_str(), "glue" | "glued" | "adhesive" | "epoxy" | "bond" | "bonded"));
    let mut products = holds.map(|(_, _, how)| how.adhesive.as_deref());
    let Some(product) = products.next() else { return false };
    let product = product.filter(|&p| products.all(|n| n == Some(p)));
    let brg = &scene.parts[b];
    let mate = &scene.parts[k];
    let rp = RelPart::new(scene, &brg.pose, k);
    // Measure diametrical clearance across opposite sides at the same
    // station. Doubling the worst radial gap penalises an off-centre shaft.
    let pair = dirs.len() / 2;
    let mut widest = None::<(f64, V3)>;
    for &z in stations {
        let gap = |d| race_gap(&rp, &scene.ctx, d, z, r, out, r.min(2.), r);
        for j in 0..pair {
            let d = dirs[j];
            if let (Some(a), Some(c)) = (gap(d), gap(dirs[j + pair])) {
                let width = a + c;
                if widest.is_none_or(|(w, _)| width > w) {
                    widest = Some((width, [r * d[0], r * d[1], z]));
                }
            }
        }
    }
    // Henkel MRO General Catalogue, p. 2 §3, "Diametrical Clearance", read 2026-12-25.
    // https://dm.henkel-dam.com/is/content/henkel/Catalogue_MRO-General-Catalogue_UAE_IMR#page=2
    let named = product.is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "loctite 638" | "loctite-638"));
    const LIMIT: f64 = 0.25;
    let join = format!("Bearing '{}' {race} bonded to '{}'", brg.name, mate.name);
    let (width, at) = widest.unwrap_or((0., [0.; 3]));
    let measured = if widest.is_some() { format!("Measured {width:.3} mm diametrical clearance.") } else { "Could not measure opposite sides at the same height.".into() };
    // Each contact is the material end of a 14-step bisection across
    // at most 0.4 mm of air. Only refuse if the lower bound exceeds the limit.
    let over = named && width - 2. * 0.4 / (1 << 14) as f64 > LIMIT;
    let (rule, fix) = if named {
        (
            "Henkel LOCTITE 638 allows up to 0.25 mm diametrical clearance.",
            if over {
                "Reduce the diameter difference or choose a retaining compound rated for this clearance."
            } else {
                "Check the actual bond area, cure and rated shear strength against the load."
            },
        )
    } else {
        (
            "Which retaining compound and diametrical clearance does this bond allow?",
            "Give the adhesive on this relation and check its gap limit, bonded area and strength under load.",
        )
    };
    diags.push(FastenerFitDiagnostic {
        severity: if over { DfmSeverity::Error } else { DfmSeverity::Warning },
        code: if over { "bearing_bond_gap" } else { "bearing_bond_unsettled" }.into(),
        part: brg.name.clone(),
        mate: Some(mate.name.clone()),
        rule: rule.into(),
        measured: width,
        limit: if named { LIMIT } else { 0. },
        unit: "mm".into(),
        location_mm: brg.pose.apply_point(at),
        message: format!("{join}. {measured} {rule} Bond strength remains unchecked."),
        fix_hint: fix.into(),
    });
    true
}

fn check_one_bearing(scene: &AssemblyScene, b: usize, spec: BearingSpec, opts: &FastenerFitOptions) -> (BearingMeasurement, Vec<FastenerFitDiagnostic>) {
    let brg = &scene.parts[b];
    let world = |p: V3| brg.pose.apply_point(p);
    let mut diags = Vec::new();

    let near = bearing_neighbors(scene, b, 2.5);
    let ctx = &scene.ctx;

    let r_bore = 0.5 * spec.bore_diameter_mm;
    let r_od = 0.5 * spec.outer_diameter_mm;
    let max_intr = 0.35 * (r_od - r_bore).max(0.5);
    let stations = [-0.28 * spec.width_mm, 0.0, 0.28 * spec.width_mm];
    // A screw used as an axle carries the race on its thread crests, a helix: sample it every eighth of
    // a pitch across the race so every direction finds its crest.
    let threaded_stations = |k: usize| {
        let p = scene.parts[k].fastener.as_ref().filter(|f| f.kind == FastenerKind::Screw).and_then(|f| f.thread_pitch_mm).filter(|p| p.is_finite() && *p > 0.0)?;
        let n = ((0.8 * spec.width_mm / (p / 8.0)).ceil() as usize).clamp(3, 160);
        Some((0..=n).map(|i| -0.4 * spec.width_mm + 0.8 * spec.width_mm * i as f64 / n as f64).collect::<Vec<f64>>())
    };
    let dirs: [[f64; 2]; N_BRG_DIRS] = std::array::from_fn(|k| {
        let ang = k as f64 * std::f64::consts::TAU / N_BRG_DIRS as f64;
        [ang.cos(), ang.sin()]
    });

    // Per race and direction: the tightest part across the stations and its signed gap; per part,
    // its deepest interference into the race and where.
    let measure = |r_race: f64, out: f64, max_gap: f64| {
        let mut samples: [Option<(usize, f64)>; N_BRG_DIRS] = [None; N_BRG_DIRS];
        let mut intr: FxHashMap<usize, (f64, V3)> = FxHashMap::default();
        let zs: Vec<Vec<f64>> = near.iter().map(|rp| threaded_stations(rp.idx).unwrap_or_else(|| stations.to_vec())).collect();
        for (rp, zs) in near.iter().zip(&zs) {
            let mut own = [None::<f64>; N_BRG_DIRS];
            for (sample, &dir) in own.iter_mut().zip(&dirs) {
                for &z in zs {
                    let at = [r_race * dir[0], r_race * dir[1], z];
                    if !rp.aabb_hits_sphere(at, max_gap.max(max_intr) + 0.05) {
                        continue;
                    }
                    let Some(g) = race_gap(rp, ctx, dir, z, r_race, out, max_gap, max_intr) else { continue };
                    *sample = Some(sample.map_or(g, |best| best.min(g)));
                    if g < 0.0 && intr.get(&rp.idx).is_none_or(|&(d, _)| -g > d) {
                        intr.insert(rp.idx, (-g, world(at)));
                    }
                }
            }
            // A seat faces the race over a sixteenth of it at least: a belt's link against a roller is none.
            if own.iter().flatten().count() < N_BRG_DIRS / 16 {
                continue;
            }
            for (sample, g) in samples.iter_mut().zip(own) {
                if let Some(g) = g.filter(|&g| sample.is_none_or(|(_, best)| g < best)) {
                    *sample = Some((rp.idx, g));
                }
            }
        }
        (samples, intr)
    };
    let (shaft_samples, shaft_intr) = measure(r_bore, -1.0, r_bore.min(2.0));
    let (housing_samples, housing_intr) = measure(r_od, 1.0, 2.0);

    let name = |k: usize| scene.parts[k].name.clone();
    // The part holding the race in the most directions (ties to the first name), and every part
    // holding it across at least a sixteenth of its circumference.
    let holders = |samples: &[Option<(usize, f64)>]| {
        let mut votes: FxHashMap<usize, usize> = FxHashMap::default();
        for &(k, _) in samples.iter().flatten() {
            *votes.entry(k).or_insert(0) += 1;
        }
        let mut ranked: Vec<(usize, String)> = votes.into_iter().map(|(k, n)| (n, name(k))).collect();
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let main = ranked.first().map(|(_, n)| n.clone());
        let mut all: Vec<String> = ranked.into_iter().filter(|(n, _)| *n >= N_BRG_DIRS / 16).map(|(_, s)| s).collect();
        all.sort();
        (main, all)
    };
    diags.extend(spring_fit(scene, b, shaft_samples.iter().chain(&housing_samples).flatten().map(|&(k, _)| k)));
    let (shaft_part, _) = holders(&shaft_samples);
    let (housing_part, housing_parts) = holders(&housing_samples);
    let deepest = |m: &FxHashMap<usize, (f64, V3)>| m.values().map(|&(d, _)| d).fold(0.0, f64::max);
    let shaft_interference_mm = deepest(&shaft_intr);
    let housing_interference_mm = deepest(&housing_intr);

    for (map, inner) in [(&shaft_intr, true), (&housing_intr, false)] {
        let mut over: Vec<(String, f64, V3)> = map.iter().filter(|(_, (d, _))| *d > opts.max_bearing_interference_mm).map(|(&k, &(d, loc))| (name(k), d, loc)).collect();
        over.sort_by(|a, b| a.0.cmp(&b.0));
        for (mate, intr, loc) in over {
            let (race, dia, fix) = if inner {
                (
                    "inner race (bore",
                    spec.bore_diameter_mm,
                    format!("Reduce the shaft/journal diameter on '{mate}' to match bearing '{}' bore Ø{:.3} mm (a slip or transition fit).", brg.name, spec.bore_diameter_mm),
                )
            } else {
                (
                    "outer race (OD",
                    spec.outer_diameter_mm,
                    format!("Enlarge the bearing bore in '{mate}' to match bearing '{}' OD Ø{:.3} mm (+0.00..0.03 mm).", brg.name, spec.outer_diameter_mm),
                )
            };
            diags.push(FastenerFitDiagnostic {
                severity: DfmSeverity::Error,
                code: "bearing_seat_interference".into(),
                part: brg.name.clone(),
                mate: Some(mate.clone()),
                rule: format!("bearing {} interference <= {:.3} mm (Ø{dia:.3} mm)", if inner { "bore" } else { "OD" }, opts.max_bearing_interference_mm),
                measured: intr,
                limit: opts.max_bearing_interference_mm,
                unit: "mm".into(),
                location_mm: loc,
                message: format!(
                    "Part '{mate}' interferes {intr:.3} mm radially into bearing '{}' {race} Ø{dia:.3} mm) at ({:.2}, {:.2}, {:.2}) mm.",
                    brg.name, loc[0], loc[1], loc[2]
                ),
                fix_hint: fix,
            });
        }
    }

    let shaft_bond = bonded_seat(scene, b, &shaft_samples, "inner race", r_bore, -1., &dirs, &stations, &mut diags);
    let housing_bond = bonded_seat(scene, b, &housing_samples, "outer race", r_od, 1., &dirs, &stations, &mut diags);
    // Seats: how far each race can shift. A race on no shaft and in no housing is unseated; a shaft
    // or housing letting its race shift more than its fit allows is loose (judged by the part whose
    // gap stops the worst shift, so either half of a split housing can fail).
    let shaft_play = seat_play(&dirs, &shaft_samples, -1.0);
    let housing_play = seat_play(&dirs, &housing_samples, 1.0);
    let worst = |play: &Option<Vec<(f64, usize)>>| play.as_ref().and_then(|p| p.iter().copied().enumerate().max_by(|a, b| a.1.0.total_cmp(&b.1.0)));
    let shaft_radial_gap_mm = worst(&shaft_play).map(|(_, (t, _))| t);
    let housing_radial_gap_mm = worst(&housing_play).map(|(_, (t, _))| t);
    let housing_coverage_frac = housing_samples.iter().flatten().count() as f64 / N_BRG_DIRS as f64;
    // The direction a race is loosest in, relative to its part's limit: (dir index, play, part, limit, kind).
    let loosest = |play: &Option<Vec<(f64, usize)>>, judged: &dyn Fn(usize) -> bool, intr: &FxHashMap<usize, (f64, V3)>| {
        play.as_ref()?
            .iter()
            .enumerate()
            .filter(|(j, _)| judged(*j))
            .filter(|(_, (_, k))| !intr.get(k).is_some_and(|&(d, _)| d > opts.max_bearing_interference_mm))
            .map(|(j, &(t, k))| {
                let (limit, kind) = seat_play_limit(&scene.parts[k], opts);
                (j, t, k, limit, kind)
            })
            .filter(|&(_, t, _, limit, _)| t > limit)
            .max_by(|a, b| (a.1 - a.3).total_cmp(&(b.1 - b.3)))
    };

    // Restraint is what holds a race all round, however tightly one side presses: a press within
    // the allowance on one side only (an eccentric pin) holds nothing. Only an interference error
    // already reported stands in for a missing seat.
    let over = |m: &FxHashMap<usize, (f64, V3)>| m.values().any(|&(d, _)| d > opts.max_bearing_interference_mm);
    let (shaft_pressed, housing_pressed) = (over(&shaft_intr), over(&housing_intr));
    if shaft_play.is_none() && housing_play.is_none() && !shaft_pressed && !housing_pressed {
        let loc = world([0.0, 0.0, 0.0]);
        diags.push(FastenerFitDiagnostic {
            severity: DfmSeverity::Error,
            code: "bearing_unseated".into(),
            part: brg.name.clone(),
            mate: None,
            rule: "bearing held all round by a shaft through its bore or a housing around its OD".into(),
            measured: 2.0,
            limit: opts.max_bearing_radial_gap_mm,
            unit: "mm".into(),
            location_mm: loc,
            message: format!(
                "Bearing '{}' (Ø{:.1} x Ø{:.1} x {:.1} mm) is floating/unseated at ({:.2}, {:.2}, {:.2}) mm: nothing holds it all round, no shaft fills its bore and no housing surrounds its OD within 2 mm.",
                brg.name, spec.bore_diameter_mm, spec.outer_diameter_mm, spec.width_mm, loc[0], loc[1], loc[2]
            ),
            fix_hint: format!("Seat bearing '{}' on a Ø{:.2} mm shaft/axle and/or inside a Ø{:.2} mm housing bore.", brg.name, spec.bore_diameter_mm, spec.outer_diameter_mm),
        });
    } else {
        if shaft_play.is_none() && !shaft_pressed {
            let loc = world([r_bore, 0.0, 0.0]);
            diags.push(FastenerFitDiagnostic {
                severity: DfmSeverity::Error,
                code: "bearing_loose_seat".into(),
                part: brg.name.clone(),
                mate: shaft_part.clone(),
                rule: format!("bearing bore held all round by a shaft (bore Ø{:.3} mm)", spec.bore_diameter_mm),
                measured: r_bore,
                limit: opts.max_bearing_radial_gap_mm,
                unit: "mm".into(),
                location_mm: loc,
                message: format!(
                    "Bearing '{}' inner bore (Ø{:.2} mm) has no shaft holding it all round within 2 mm at ({:.2}, {:.2}, {:.2}) mm.",
                    brg.name, spec.bore_diameter_mm, loc[0], loc[1], loc[2]
                ),
                fix_hint: format!("Fit a Ø{:.2} mm shaft, journal sleeve, or shoulder bolt into bearing '{}' bore.", spec.bore_diameter_mm, brg.name),
            });
        }
        if let Some((j, play, k, limit, kind)) = loosest(&shaft_play, &|_| !shaft_bond, &shaft_intr) {
            let mate = name(k);
            // The race moving along `dirs[j]` closes the gap on the opposite side of the bore.
            let loc = world([-r_bore * dirs[j][0], -r_bore * dirs[j][1], 0.0]);
            diags.push(FastenerFitDiagnostic {
                severity: DfmSeverity::Error,
                code: "bearing_loose_seat".into(),
                part: brg.name.clone(),
                mate: Some(mate.clone()),
                rule: format!("bearing bore radial play on its shaft <= {limit:.3} mm ({kind} seat, bore Ø{:.3} mm)", spec.bore_diameter_mm),
                measured: play,
                limit,
                unit: "mm".into(),
                location_mm: loc,
                message: format!(
                    "Bearing '{}' inner race (bore Ø{:.3} mm) can shift {play:.3} mm radially on '{mate}' at ({:.2}, {:.2}, {:.2}) mm (max {limit:.3} mm for a {kind} seat).",
                    brg.name, spec.bore_diameter_mm, loc[0], loc[1], loc[2]
                ),
                fix_hint: format!(
                    "Size the shaft/journal on '{mate}' to Ø{:.3} mm or larger (at most {limit:.3} mm radial clearance), or fit a sleeve or shoulder bolt.",
                    spec.bore_diameter_mm - 2.0 * limit
                ),
            });
        }
        // A housing goes round most of its race, near its own size. Where nothing does, a roller with a belt round half of it or in a slot, it
        // is loose only toward what it lies against, if at all: the wall of a pocket too big for it, not what is past the belt.
        let gap = |j: usize| housing_samples[j].map_or(f64::INFINITY, |s| s.1);
        let housed = 4 * (0..N_BRG_DIRS).filter(|&j| gap(j) <= HOUSING_REACH_MM).count() >= 3 * N_BRG_DIRS;
        let nearest = (0..N_BRG_DIRS).map(gap).fold(f64::INFINITY, f64::min).max(0.0);
        let faced = |j: usize| !housing_bond && (housed || housing_samples[j].is_some_and(|(k, g)| g <= nearest + seat_play_limit(&scene.parts[k], opts).0));
        if let Some((j, play, k, limit, kind)) = loosest(&housing_play, &faced, &housing_intr) {
            let mate = name(k);
            let loc = world([r_od * dirs[j][0], r_od * dirs[j][1], 0.0]);
            diags.push(FastenerFitDiagnostic {
                severity: DfmSeverity::Error,
                code: "bearing_loose_seat".into(),
                part: brg.name.clone(),
                mate: Some(mate.clone()),
                rule: format!("bearing housing radial play <= {limit:.3} mm ({kind} seat, OD Ø{:.3} mm)", spec.outer_diameter_mm),
                measured: play,
                limit,
                unit: "mm".into(),
                location_mm: loc,
                message: format!(
                    "Bearing '{}' outer race (OD Ø{:.3} mm) can shift {play:.3} mm radially toward '{mate}' at ({:.2}, {:.2}, {:.2}) mm (max {limit:.3} mm for a {kind} seat).",
                    brg.name, spec.outer_diameter_mm, loc[0], loc[1], loc[2]
                ),
                fix_hint: format!("Size the bearing pocket in '{mate}' to Ø{:.3} mm or tighter (at most {limit:.3} mm radial clearance).", spec.outer_diameter_mm + 2.0 * limit),
            });
        }
    }

    // Axial location: a bearing slip-fitted at both seats, with nothing past its faces one way
    // along its axis, walks out that way in service. A seat drawn at nominal size may be the
    // press or locating fit that holds it, and is not failed (as `retention` reads a
    // pin in a blind bore). A linear bearing slides on its rod by design.
    let seated = shaft_play.is_some() || housing_play.is_some() || shaft_pressed || housing_pressed;
    let gripped = |samples: &[Option<(usize, f64)>]| samples.iter().all(|s| s.is_some_and(|(_, g)| g <= 0.0));
    let mut axially_located = true;
    if seated && !spec.is_linear && !shaft_bond && !housing_bond && !gripped(&shaft_samples) && !gripped(&housing_samples) {
        let stops = axial_stops(scene, b, spec, &mut diags);
        let free: Vec<f64> = [1.0, -1.0].into_iter().zip(stops).filter(|&(_, stop)| !stop).map(|(side, _)| side).collect();
        if let Some(&side) = free.first() {
            axially_located = false;
            let loc = world([0.0, 0.0, side * 0.5 * spec.width_mm]);
            let ways = free.iter().map(|&s| {
                let v = brg.pose.apply_vec([0.0, 0.0, s]);
                format!("({:.3}, {:.3}, {:.3})", v[0], v[1], v[2])
            });
            let gap = |g: Option<f64>| g.map_or_else(|| "none".to_string(), |g| format!("{g:.3} mm"));
            diags.push(FastenerFitDiagnostic {
                severity: DfmSeverity::Error,
                code: "bearing_axially_free".into(),
                part: brg.name.clone(),
                mate: housing_part.clone().or_else(|| shaft_part.clone()),
                rule: format!("bearing located along its axis both ways: a stop within {AXIAL_PLAY_MM} mm of each face, or a seat with no measured clearance all round"),
                measured: AXIAL_PLAY_MM,
                limit: 0.0,
                unit: "mm".into(),
                location_mm: loc,
                message: format!(
                    "Bearing '{}' (Ø{:.1} x Ø{:.1} x {:.1} mm) may slide along its axis toward {}: shaft play {}, housing play {}. No axial stop detected within {AXIAL_PLAY_MM} mm past that face. Check for a narrow shoulder or retainer.",
                    brg.name,
                    spec.bore_diameter_mm,
                    spec.outer_diameter_mm,
                    spec.width_mm,
                    ways.collect::<Vec<_>>().join(" and "),
                    gap(shaft_radial_gap_mm),
                    gap(housing_radial_gap_mm)
                ),
                fix_hint: format!("Locate '{}' axially: a shoulder or circlip on its shaft or in its housing on each side, a cover over it, or a press fit on one seat.", brg.name),
            });
        }
    }

    let passed = !diags.iter().any(|d| d.severity == DfmSeverity::Error || d.not_known());
    let measurement = BearingMeasurement {
        part: brg.name.clone(),
        bore_mm: spec.bore_diameter_mm,
        od_mm: spec.outer_diameter_mm,
        width_mm: spec.width_mm,
        is_linear: spec.is_linear,
        shaft_part,
        shaft_radial_gap_mm,
        shaft_interference_mm,
        housing_part,
        housing_parts,
        housing_radial_gap_mm,
        housing_coverage_frac,
        housing_interference_mm,
        axially_located,
        passed,
    };
    (measurement, diags)
}

/// Catalog axial proof load (in N) and its source string from a nut's `spec` attribute, if rated.
fn nut_catalog_proof_n(items: &[ink_lang::Item], name: &str) -> Option<(f64, String)> {
    let item = items.iter().find(|it| it.label == name)?;
    let (_, ink_lang::Value::Data(spec)) = item.attrs.iter().find(|(k, _)| k == "spec")? else { return None };
    let v = spec.value();
    let lim = v.get("mechanical-limits")?;
    let n = lim
        .get("max-axial-load-N")
        .and_then(|x| x.as_f64())
        .or_else(|| lim.get("proof-load-lbf").and_then(|x| x.as_f64()).map(|lbf| ink_lang::units::from(lbf, ink_lang::units::unit("lbf").expect("lbf unit"))))?;
    let from =
        v.get("ratings").and_then(|r| r.get("proof")).and_then(|p| p.get("from")).and_then(|s| s.as_str()).map(str::to_string).unwrap_or_else(|| format!("{name} proof load"));
    Some((n, from))
}

/// Exact material name recognized by Ink's material library (`canonical-name`), rejecting
/// garbled or unmodeled names (such as `"6061-bogus"` or `"pla-cf"`) that only share a substring.
fn exact_material_name(raw: Option<&str>) -> Option<String> {
    let val = ink::materials::lookup(raw?)?;
    val.get("canonical-name").and_then(|v| v.as_str()).map(str::to_string)
}

/// Whether `part` is fabricated by an additive / 3D-printing process (where Z-layer adhesion and
/// infill can hold far less than bulk filament tensile strength).
fn printed_process(part: &PlacedPart, items: &[ink_lang::Item]) -> Option<String> {
    let check = |s: &str| {
        let l = s.to_ascii_lowercase();
        (l.contains("fdm")
            || l.contains("sla")
            || l.contains("sls")
            || l.contains("fff")
            || l.contains("dlp")
            || l.contains("mjf")
            || l.contains("print")
            || l.contains("additive"))
        .then(|| s.to_string())
    };
    if let Some(p) = part.process.as_deref().and_then(check) {
        return Some(p);
    }
    let item = items.iter().find(|it| it.label == part.name)?;
    item.attrs.iter().find(|(k, _)| k == "process" || k == "fabrication").and_then(|(_, v)| match v {
        ink_lang::Value::Str(s) => check(s),
        ink_lang::Value::Data(d) => match d.value() {
            serde_json::Value::Object(m) => m.keys().find_map(|k| check(k)),
            serde_json::Value::Array(a) => a.first().and_then(|v| v.as_str()).and_then(check),
            serde_json::Value::String(s) => check(s),
            _ => None,
        },
        _ => None,
    })
}

/// Axial pull limits from what each named screw threads into (host thread strip, nut proof load, or
/// heat-set insert pull-out), reusing [`strength::Hold`] and [`AssemblyScene::inserts`] directly.
pub fn screw_pull_limits(scene: &AssemblyScene, items: &[ink_lang::Item], screws: &[&str], is_subassembly: bool) -> Vec<ink_cli::ScrewPullLimit> {
    use ink_cli::{ScrewPullLimit, ScrewPullOpen};
    let mut out = Vec::new();
    let has_unattached_nut = {
        let mut met = rustc_hash::FxHashSet::default();
        for (i, p) in scene.parts.iter().enumerate() {
            if p.fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Screw) {
                met.extend(scene.screw(i).and_then(|j| j.thread.map(|t| t.part)));
            }
        }
        scene.parts.iter().enumerate().any(|(k, p)| p.fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Nut) && !met.contains(&k))
    };
    for &screw_path in screws {
        let Some(s) = scene.parts.iter().position(|p| p.name == screw_path) else { continue };
        let screw_part = &scene.parts[s];
        if !screw_part.fastener.as_ref().is_some_and(|f| f.kind == FastenerKind::Screw) {
            continue;
        }
        let open = |rule: &'static str, limit_name: &'static str, from: String, kind: ScrewPullOpen, note: String| ScrewPullLimit {
            screw: screw_path.to_string(),
            rule,
            limit_name,
            from,
            limit_n: None,
            open: Some(kind),
            notes: vec![note],
        };
        let estimated = |rule: &'static str, limit_name: &'static str, from: String, n: f64, notes: Vec<String>| ScrewPullLimit {
            screw: screw_path.to_string(),
            rule,
            limit_name,
            from,
            limit_n: Some((n, Some(strength::band_for(n)), true)),
            open: None,
            notes,
        };
        let upper_bound = |rule: &'static str, limit_name: &'static str, from: String, n: f64, notes: Vec<String>| ScrewPullLimit {
            screw: screw_path.to_string(),
            rule,
            limit_name,
            from,
            limit_n: Some((n, Some((0.0, strength::band_for(n).1)), true)),
            open: None,
            notes,
        };
        let Some(joint) = scene.screw(s) else {
            out.push(open(
                "thread-strip",
                "thread-strip-limit",
                format!("thread of '{}'", screw_part.name),
                ScrewPullOpen::Undecided,
                format!("thread dimensions of '{}' could not be read, so host thread strength is not known", screw_part.name),
            ));
            continue;
        };
        let Some(t) = joint.thread else {
            let from = format!("thread of '{}'", screw_part.name);
            if joint.holds().is_none() {
                let note = if joint.profile.thread_zs.is_empty() {
                    format!("thread flanks of '{}' could not be read from its shape, so host engagement is not known", screw_part.name)
                } else {
                    format!("'{}' is marked self-tapped but its thread engagement could not be read", screw_part.name)
                };
                out.push(open("thread-strip", "thread-strip-limit", from, ScrewPullOpen::Undecided, note));
                continue;
            }
            if is_subassembly {
                out.push(open(
                    "thread-strip",
                    "thread-strip-limit",
                    from,
                    ScrewPullOpen::Lacks,
                    format!("'{}' has no threaded receiver in this subassembly alone; check on the enclosing assembly", screw_part.name),
                ));
                continue;
            }
            if has_unattached_nut {
                out.push(open(
                    "thread-strip",
                    "thread-strip-limit",
                    from,
                    ScrewPullOpen::Undecided,
                    format!("'{}' has no engaged thread while unattached nut(s) are present in the assembly, so thread engagement is not settled", screw_part.name),
                ));
                continue;
            }
            let around = scene.round(s).unwrap_or(&[]);
            let mut unread_note = None;
            let prof = joint.profile;
            for &(k, _) in around {
                let p = &scene.parts[k];
                if scene.shapes[p.shape_id].depends_on_t || p.depends_on_time_solve {
                    unread_note = Some(format!("'{}' passes through moving or deforming part '{}', so thread engagement could not be settled", screw_part.name, p.name));
                    break;
                }
                let rp = crate::joints::probe::RelPart::new(scene, &screw_part.pose, k);
                if prof.thread_zs.iter().any(|&z| core_intrusion_at(&rp, &scene.ctx, prof, z, 0.0)) {
                    unread_note = Some(format!("'{}' enters solid material in '{}' with no pilot hole, so thread engagement could not be read", screw_part.name, p.name));
                    break;
                }
                if prof.thread_zs.iter().any(|&z| hole_at(&rp, &scene.ctx, z, (0.99 * prof.r_maj, 1.07 * prof.r_maj))) {
                    unread_note =
                        Some(format!("'{}' sits in a nominal-diameter bore in '{}' whose thread is not modeled, so thread engagement could not be read", screw_part.name, p.name));
                    break;
                }
            }
            if let Some(note) = unread_note {
                out.push(open("thread-strip", "thread-strip-limit", from, ScrewPullOpen::Undecided, note));
                continue;
            }
            let note = if !around.is_empty() {
                format!("'{}' has no threaded engagement in the surrounding parts (clearance or oversized hole), so nothing holds its axial pull", screw_part.name)
            } else {
                format!("'{}' has no threaded receiver in this assembly, so nothing holds its axial pull", screw_part.name)
            };
            out.push(ScrewPullLimit {
                screw: screw_path.to_string(),
                rule: "thread-strip",
                limit_name: "thread-strip-limit",
                from,
                limit_n: Some((0.0, None, true)),
                open: None,
                notes: vec![note],
            });
            continue;
        };
        let prof = joint.profile;
        let rec = &scene.parts[t.part];
        // Keep the commanded-pose rating too: an overload there must still fail.
        if let Some(k) = t.moving
            && let Some(d) = spring_fit(scene, s, [k])
        {
            out.push(open(
                "engagement-under-load",
                "engagement-limit",
                format!("thread in '{}'", scene.parts[k].name),
                ScrewPullOpen::Undecided,
                format!("{} {}", d.message, d.fix_hint),
            ));
        }
        let (material, mat_class) = classify_material(rec);
        let unknown_material = |part_name: &str, mat: Option<&str>, rule: &'static str, limit_name: &'static str| match mat {
            None => open(
                rule,
                limit_name,
                format!("thread in '{part_name}'"),
                ScrewPullOpen::Lacks,
                format!("'{part_name}' has no material, so Ink cannot estimate what it holds; add (attr material ...) to '{part_name}'"),
            ),
            Some(m) => open(
                rule,
                limit_name,
                format!("thread in '{part_name}'"),
                ScrewPullOpen::Outside,
                format!("Ink's material table has no tensile strength entry for '{m}' on '{part_name}', so what it holds is not known"),
            ),
        };
        // What no hole was read for is asked, not refused.
        if t.jams() || t.bite != Bite::Unread && t.engaged_mm + 0.05 < prof.p {
            let note = if t.jams() {
                format!("'{}' does not thread into '{}' (pitch mismatch or cross-threaded)", screw_part.name, rec.name)
            } else {
                format!("'{}' has only {:.2} mm of thread in '{}' (under one turn, {:.2} mm)", screw_part.name, t.engaged_mm, rec.name, prof.p)
            };
            out.push(ScrewPullLimit {
                screw: screw_path.to_string(),
                rule: "thread-strip",
                limit_name: "thread-strip-limit",
                from: format!("thread in '{}'", rec.name),
                limit_n: Some((0.0, None, true)),
                open: None,
                notes: vec![note],
            });
            continue;
        }
        if t.beside || t.bite == Bite::Unread || t.hole.is_some() {
            let note = if t.beside {
                format!("'{}' stands off the axis of its hole in '{}', so thread engagement could not be read", screw_part.name, rec.name)
            } else if t.as_stated() {
                format!("'{}' cuts its own thread in '{}', so an ISO tapped-thread strength does not apply", screw_part.name, rec.name)
            } else if let Some(Hole { dia, cut }) = t.hole {
                format!("'{}' cuts only {:.0}% of a thread into '{}' (hole Ø{dia:.2} mm), so full-thread strip strength does not apply", screw_part.name, 100.0 * cut, rec.name)
            } else {
                format!("thread engagement of '{}' in '{}' could not be read", screw_part.name, rec.name)
            };
            out.push(open("thread-strip", "thread-strip-limit", format!("thread in '{}'", rec.name), ScrewPullOpen::Undecided, note));
            continue;
        }
        let (hold, known) = strength::Hold::at_most(screw_part, (prof.d, prof.p), material.as_deref());
        let unknown_screw = || {
            format!(
                "Ink has no strength for '{}', so this counts the thread in '{}' alone, and the screw's own may give way sooner: check its maker's rating",
                screw_part.name, rec.name
            )
        };
        let printed = printed_process(rec, items);
        let nut_rated = (is_a_nut(rec) && rec.material.is_none() && printed.is_none()).then(|| nut_catalog_proof_n(items, &rec.name)).flatten();
        let required_mm = prof.d.min((0.85 * t.available_mm).max(0.40 * prof.d));
        if let Some((nut_n, nut_from)) = nut_rated.as_ref()
            && t.engaged_mm + 0.05 >= required_mm
        {
            out.push(ScrewPullLimit {
                screw: screw_path.to_string(),
                rule: "nut-proof",
                limit_name: "nut-limit",
                from: nut_from.clone(),
                limit_n: Some((*nut_n, None, false)),
                open: None,
                notes: vec![format!("mating nut '{}' ({:.2} mm engaged)", rec.name, t.engaged_mm)],
            });
            continue;
        }
        // A nut without a full proof load and an insert have the same thread limits as a tapped hole.
        let counted = counted_thread(mat_class, prof.d, t.engaged_mm);
        if rec.is_catalog && hold.receiver_strength().is_some_and(|s| s.assumed || rec.fit_family.is_some()) {
            out.push(open(
                "thread-strip",
                "thread-strip-limit",
                format!("thread in '{}'", rec.name),
                ScrewPullOpen::Lacks,
                format!("The stock used to compare screw lengths for '{}' is an assumption. Check the maker's pull-out rating or the material at the thread.", rec.name),
            ));
        } else if let Some(mut holds_n) = hold.newtons(counted) {
            let of = hold.receiver_strength().expect("known strength");
            let from = format!("thread in '{}' ({counted:.1} mm, {} at {:.0} MPa, IS 15660)", rec.name, of.name, of.mpa);
            let mut notes: Vec<String> = if known { hold.says(counted, material.as_deref().unwrap_or("")).into_iter().collect() } else { vec![unknown_screw()] };
            if let Some((nut_n, _)) = &nut_rated {
                notes.push(format!("nut '{}' has only {:.2} mm engaged (needs {required_mm:.2} mm for full proof load), capped at {nut_n:.0} N", rec.name, t.engaged_mm));
                holds_n = holds_n.min(*nut_n);
            }
            let shallow_plastic = mat_class == Some(ThreadMaterialClass::Plastic) && t.engaged_mm + 0.05 < strength::IN_PLASTIC * prof.d;
            let shallow_turns = t.engaged_mm + 0.05 < 1.5 * prof.p;
            let mut limit = if let Some(proc_name) = printed {
                notes.push(format!(
                    "printed host '{}' (process '{proc_name}'): bulk tensile strength is an upper bound only (layer adhesion and infill can hold far less)",
                    rec.name
                ));
                upper_bound("thread-strip", "thread-strip-limit", from, holds_n, notes)
            } else if shallow_plastic || shallow_turns {
                let why = if shallow_plastic {
                    format!(
                        "only {:.2} mm engaged in plastic '{}' (under {:.1} mm = 2d); IS 15660 gives an upper bound only",
                        t.engaged_mm,
                        rec.name,
                        strength::IN_PLASTIC * prof.d
                    )
                } else {
                    format!("only {:.2} mm engaged in '{}' (under 1.5 turns); IS 15660 gives an upper bound only", t.engaged_mm, rec.name)
                };
                notes.push(why);
                upper_bound("thread-strip", "thread-strip-limit", from, holds_n, notes)
            } else if !known {
                upper_bound("thread-strip", "thread-strip-limit", from, holds_n, notes)
            } else {
                estimated("thread-strip", "thread-strip-limit", from, holds_n, notes)
            };
            // The nut proof load bounds the uncertainty band too.
            if let (Some((most, _)), Some((_, Some((_, high)), _))) = (nut_rated, &mut limit.limit_n) {
                *high = high.min(most);
            }
            out.push(limit);
        } else {
            out.push(unknown_material(&rec.name, material.as_deref(), "thread-strip", "thread-strip-limit"));
        }
        if rec.receiver_kind == Some(ThreadedReceiverKind::HeatSetInsert) {
            let Some(ins) = scene.inserts().iter().find(|i| i.part == rec.id) else {
                out.push(open(
                    "insert-pullout",
                    "insert-pullout-limit",
                    format!("insert '{}'", rec.name),
                    ScrewPullOpen::Undecided,
                    format!("insert '{}' could not be inspected", rec.name),
                ));
                continue;
            };
            match ins.gripped() {
                Some(false) => {
                    out.push(ScrewPullLimit {
                        screw: screw_path.to_string(),
                        rule: "insert-pullout",
                        limit_name: "insert-pullout-limit",
                        from: format!("insert '{}'", rec.name),
                        limit_n: Some((0.0, None, true)),
                        open: None,
                        notes: vec![format!("heat-set insert '{}' is not gripped by a host", rec.name)],
                    });
                }
                None => {
                    out.push(open(
                        "insert-pullout",
                        "insert-pullout-limit",
                        format!("insert '{}'", rec.name),
                        ScrewPullOpen::Undecided,
                        format!("insert '{}' record gives no knurl dimensions", rec.name),
                    ));
                }
                Some(true) => match ins.pulls_out_at(scene) {
                    None => {
                        let host = ins.hosts().next().map(|k| &scene.parts[k]);
                        let (hname, hmat) = host.map_or((rec.name.as_str(), None), |h| (h.name.as_str(), h.material.as_deref().or(h.record_material.as_deref())));
                        out.push(unknown_material(hname, hmat, "insert-pullout", "insert-pullout-limit"));
                    }
                    Some((pull_n, host_idx)) => {
                        let host = &scene.parts[host_idx];
                        let host_raw = host.material.as_deref().or(host.record_material.as_deref());
                        if exact_material_name(host_raw).is_none() {
                            out.push(unknown_material(&host.name, host_raw, "insert-pullout", "insert-pullout-limit"));
                        } else {
                            let from = format!("heat-set insert '{}' pull-out in '{}'", rec.name, host.name);
                            let note = format!(
                                "upper bound only for insert '{}' pulling out of '{}' (full cylinder shear; a real knurl holds less, so loads below it stay open)",
                                rec.name, host.name
                            );
                            out.push(upper_bound("insert-pullout", "insert-pullout-limit", from, pull_n, vec![note]));
                        }
                    }
                },
            }
        }
    }
    out
}
