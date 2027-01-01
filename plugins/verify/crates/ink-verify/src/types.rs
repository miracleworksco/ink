//! Shared types, precision presets, and JSON-serializable verification results.

use crate::tool_access::{ToolAccessRequest, ToolAccessResult};
use ink_core::V3;
use serde::{Deserialize, Serialize};

/// A failed measurement takes priority over an unanswered question.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckVerdict {
    Passed,
    Failed,
    Incomplete,
    /// Nothing the check asks about is here. That is no fault of the design, and no pass.
    NothingToCheck,
}

impl CheckVerdict {
    /// What a reader is told: true, false, or null where nothing was asked.
    pub fn passed(self) -> Option<bool> {
        (self != Self::NothingToCheck).then_some(self == Self::Passed)
    }

    pub fn word(self) -> &'static str {
        match self {
            Self::Passed => "PASSED",
            Self::Failed => "FAILED",
            Self::Incomplete => "INCOMPLETE",
            Self::NothingToCheck => "NOTHING TO CHECK",
        }
    }
}

impl From<bool> for CheckVerdict {
    fn from(passed: bool) -> Self {
        if passed { Self::Passed } else { Self::Failed }
    }
}

/// Default max opposing-normal opening angle (degrees) for wall thickness filtering.
pub const DEFAULT_WALL_OPENING_MAX_DEG: f64 = 20.0;

/// Axis-aligned bounding box in mm.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Aabb {
    pub lo: V3,
    pub hi: V3,
}

impl Aabb {
    pub const fn new(lo: V3, hi: V3) -> Self {
        Self { lo, hi }
    }

    pub const fn empty() -> Self {
        Self { lo: [f64::INFINITY; 3], hi: [f64::NEG_INFINITY; 3] }
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        self.lo[0] <= self.hi[0] && self.lo[1] <= self.hi[1] && self.lo[2] <= self.hi[2] && self.lo.iter().all(|v| v.is_finite()) && self.hi.iter().all(|v| v.is_finite())
    }

    #[inline]
    pub fn center(&self) -> V3 {
        [0.5 * self.lo[0] + 0.5 * self.hi[0], 0.5 * self.lo[1] + 0.5 * self.hi[1], 0.5 * self.lo[2] + 0.5 * self.hi[2]]
    }

    #[inline]
    pub fn extents(&self) -> V3 {
        [(self.hi[0] - self.lo[0]).max(0.0), (self.hi[1] - self.lo[1]).max(0.0), (self.hi[2] - self.lo[2]).max(0.0)]
    }

    #[inline]
    pub fn diag(&self) -> f64 {
        let e = self.extents();
        (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt()
    }

    #[inline]
    pub fn volume(&self) -> f64 {
        let e = self.extents();
        e[0] * e[1] * e[2]
    }

    #[inline]
    pub fn expand(&self, margin: f64) -> Self {
        Self { lo: [self.lo[0] - margin, self.lo[1] - margin, self.lo[2] - margin], hi: [self.hi[0] + margin, self.hi[1] + margin, self.hi[2] + margin] }
    }

    #[inline]
    pub fn union(&self, other: &Self) -> Self {
        Self {
            lo: [self.lo[0].min(other.lo[0]), self.lo[1].min(other.lo[1]), self.lo[2].min(other.lo[2])],
            hi: [self.hi[0].max(other.hi[0]), self.hi[1].max(other.hi[1]), self.hi[2].max(other.hi[2])],
        }
    }

    #[inline]
    pub fn intersect(&self, other: &Self) -> Option<Self> {
        let lo = [self.lo[0].max(other.lo[0]), self.lo[1].max(other.lo[1]), self.lo[2].max(other.lo[2])];
        let hi = [self.hi[0].min(other.hi[0]), self.hi[1].min(other.hi[1]), self.hi[2].min(other.hi[2])];
        if lo[0] <= hi[0] && lo[1] <= hi[1] && lo[2] <= hi[2] { Some(Self { lo, hi }) } else { None }
    }

    /// Exact squared Euclidean gap between two AABBs (0.0 if touching or overlapping).
    #[inline]
    pub fn gap_sq(&self, other: &Self) -> f64 {
        let dx = (self.lo[0] - other.hi[0]).max(other.lo[0] - self.hi[0]).max(0.0);
        let dy = (self.lo[1] - other.hi[1]).max(other.lo[1] - self.hi[1]).max(0.0);
        let dz = (self.lo[2] - other.hi[2]).max(other.lo[2] - self.hi[2]).max(0.0);
        dx * dx + dy * dy + dz * dz
    }

    /// Exact Euclidean gap between two AABBs (0.0 if touching or overlapping),
    /// overflow- and underflow-safe at any finite coordinate scale.
    #[inline]
    pub fn gap(&self, other: &Self) -> f64 {
        let dx = (self.lo[0] - other.hi[0]).max(other.lo[0] - self.hi[0]).max(0.0);
        let dy = (self.lo[1] - other.hi[1]).max(other.lo[1] - self.hi[1]).max(0.0);
        let dz = (self.lo[2] - other.hi[2]).max(other.lo[2] - self.hi[2]).max(0.0);
        let m = dx.max(dy).max(dz);
        if !(m > 0.0) {
            return 0.0;
        }
        if !m.is_finite() {
            return f64::INFINITY;
        }
        let (a, b, c) = (dx / m, dy / m, dz / m);
        m * (a * a + b * b + c * c).sqrt()
    }

    /// Conservative downward-rounded, overflow/underflow-safe Euclidean gap between two AABBs
    /// (never overestimates the true Euclidean distance).
    #[inline]
    pub fn gap_down(&self, other: &Self) -> f64 {
        use ink_core::interval::{add_dir, mul_dir, mul_up};
        let mut d = [0.0_f64; 3];
        for k in 0..3 {
            let d1 = add_dir(self.lo[k], -other.hi[k], false);
            let d2 = add_dir(other.lo[k], -self.hi[k], false);
            d[k] = d1.max(d2).max(0.0);
        }
        let m = d[0].max(d[1]).max(d[2]);
        if !(m > 0.0) {
            return 0.0;
        }
        if !m.is_finite() {
            return f64::INFINITY;
        }
        let s = scale_pow2(m);
        let mut sum_lo = 0.0_f64;
        for dk in d {
            let sk = dk * s;
            let sq = mul_dir(sk, sk, false);
            sum_lo = add_dir(sum_lo, sq, false);
        }
        let r = sum_lo.sqrt();
        let r_down = if mul_up(r, r) > sum_lo { f64::from_bits(r.to_bits().saturating_sub(1)) } else { r };
        mul_dir(r_down, 1.0 / s, false)
    }

    #[inline]
    pub fn to_intervals(&self) -> [ink_core::interval::I; 3] {
        [ink_core::interval::I::new(self.lo[0], self.hi[0]), ink_core::interval::I::new(self.lo[1], self.hi[1]), ink_core::interval::I::new(self.lo[2], self.hi[2])]
    }
}

/// Exact power-of-2 scale factor bringing positive finite `m` into normal range (zero mantissa rounding).
#[inline]
pub(crate) fn scale_pow2(m: f64) -> f64 {
    let exp = ((m.to_bits() >> 52) & 0x7ff) as i32 - 1023;
    f64::from_bits(((1023 - exp.clamp(-900, 900)) as u64) << 52)
}

/// Precision preset balancing solver tolerance vs runtime (no tessellation error — exact SDF!).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PrecisionPreset {
    Draft,
    #[default]
    Standard,
    Fine,
    PressFit,
    Metrology,
}

impl PrecisionPreset {
    /// Solver distance tolerance (mm) for exact SDF branch-and-bound convergence.
    pub fn tol_mm(self) -> f64 {
        match self {
            Self::Draft => 0.05,
            Self::Standard => 0.01,
            Self::Fine => 0.002,
            Self::PressFit => 0.001,
            Self::Metrology => 0.0002,
        }
    }

    /// Same convergence test for the search, its final result and the all-pairs minimum.
    pub(crate) fn resolves_clearance(self, lower: f64, upper: f64) -> bool {
        upper - lower <= self.tol_mm() * (1.0 + 1e-9)
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "draft" => Ok(Self::Draft),
            "standard" => Ok(Self::Standard),
            "fine" => Ok(Self::Fine),
            "strict" | "press_fit" | "press-fit" => Ok(Self::PressFit),
            "metrology" => Ok(Self::Metrology),
            _ => Err(format!("unknown precision preset '{s}'; expected draft, standard, fine, press_fit, or metrology")),
        }
    }
}

/// What the reported signed clearance establishes about the minimum at the requested precision.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClearanceKind {
    /// The search proved at least this much clearance, possibly stopping at its cutoff.
    LowerBound,
    /// A pair of points (or an interior overlap) bounds the signed clearance from above.
    Witness,
    /// The witness and proof agree to the preset's tolerance.
    Measured,
    /// Zero reported for contact, including an allowed contact zone.
    Contact,
    /// No measurement or usable bound, including older reports without this field.
    #[default]
    Unresolved,
}

/// Exact SDF pairwise clearance & interference result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairQueryResult {
    /// Reported separation (zero when penetrating or flush). May be only a lower bound.
    pub min_distance_mm: f64,
    /// Maximum penetration depth (>= 0; 0 when disjoint or flush).
    pub max_penetration_mm: f64,
    /// Reported separation or negative penetration. See [`Self::clearance_kind`] and the certified bounds.
    pub signed_clearance_mm: f64,
    /// Certified lower bound on signed clearance (mm).
    pub lower_bound_mm: f64,
    /// Certified upper bound on signed clearance (mm).
    pub upper_bound_mm: f64,
    /// Closest / deepest witness point on part A (world mm).
    pub witness_a: Option<V3>,
    /// Closest / deepest witness point on part B (world mm).
    pub witness_b: Option<V3>,
    /// Certified interior overlap found (strict `f_A < 0 && f_B < 0`).
    pub is_penetrating: bool,
    /// Estimated/certified 3D overlap volume (mm^3) when penetrating.
    pub overlap_mm3: Option<f64>,
    /// Certified `[lo, hi]` interval on 3D overlap volume (mm^3).
    pub overlap_bounds_mm3: Option<(f64, f64)>,
    /// How this pair was decided (e.g. `"aabb"`, `"octree_pruned"`, `"sdf_exact"`, `"overlap_witness"`).
    pub decided_by: String,
    /// Number of interval/point SDF evaluations performed.
    pub n_evals: usize,
    /// Wall clock time (ms).
    pub wall_ms: f64,
}

impl PairQueryResult {
    /// A cutoff can return the lower endpoint even when the search also found a witness.
    /// Use the interval after settlement, since the kernel can tighten either endpoint.
    pub fn clearance_kind(&self, precision: PrecisionPreset) -> ClearanceKind {
        let (value, lo, hi) = (self.signed_clearance_mm, self.lower_bound_mm, self.upper_bound_mm);
        if !value.is_finite() || value < lo || value > hi {
            return ClearanceKind::Unresolved;
        }
        if value == 0.0 && lo >= -precision.tol_mm() && hi <= precision.tol_mm() {
            return ClearanceKind::Contact;
        }
        if value == hi && self.witness_a.is_some() && self.witness_b.is_some() {
            if precision.resolves_clearance(lo, hi) { ClearanceKind::Measured } else { ClearanceKind::Witness }
        } else if value == lo {
            ClearanceKind::LowerBound
        } else {
            ClearanceKind::Unresolved
        }
    }
}

/// Path specification for continuous zero-tunneling swept withdrawal / insertion.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SweptPath {
    /// Straight-line translation along `direction` (normalized internally) for `travel_mm`.
    Linear { direction: V3, travel_mm: f64 },
    /// Helical motion (e.g. threaded fastener): translates along `axis` by `travel_mm` while
    /// rotating about `(axis_origin, axis)` with thread lead `pitch_mm` (mm per full 360 deg turn;
    /// positive = right-hand thread).
    Helical { axis_origin: V3, axis: V3, pitch_mm: f64, travel_mm: f64 },
    /// Pure rotational swing arc about `(axis_origin, axis)` by `angle_deg` degrees
    /// (positive = right-hand rule about `axis`). Used for L-key, ratchet, and wrench swing proofs.
    Rotate { axis_origin: V3, axis: V3, angle_deg: f64 },
    /// Piecewise multi-segment path (e.g. L-shaped drop-in T-nut or bayonet twist-lock).
    MultiSegment { segments: Vec<SweptPath> },
}

/// Options for continuous swept disassembly/insertion proof.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SweptOptions {
    pub min_clearance_mm: f64,
    pub precision: PrecisionPreset,
    /// Parts permitted to remain in sliding/flush contact (not treated as blocking unless penetrating).
    pub sliding_parts: Vec<String>,
    /// Evaluation time `t` (seconds).
    pub at_time_s: f64,
}

impl Default for SweptOptions {
    fn default() -> Self {
        Self { min_clearance_mm: 0.0, precision: PrecisionPreset::Standard, sliding_parts: Vec::new(), at_time_s: 0.0 }
    }
}

/// Result of one continuous zero-tunneling swept disassembly/insertion proof.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SweptResult {
    pub passed: bool,
    pub status: String,
    pub reason: String,
    pub moving: Vec<String>,
    pub placed: Vec<String>,
    pub blocked_by: Option<String>,
    pub min_gap_mm: Option<f64>,
    pub failure_t_mm: Option<f64>,
    pub witness_point: Option<V3>,
    pub certified_travel_mm: f64,
    pub total_travel_mm: f64,
    pub n_evals: usize,
    pub wall_ms: f64,
}

/// One step in a multi-step build/disassembly sequence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SequenceStepSpec {
    #[serde(default)]
    pub step_id: Option<String>,
    pub parts: Vec<String>,
    pub path: SweptPath,
    #[serde(default)]
    pub sliding: Vec<String>,
    #[serde(default)]
    pub min_clearance_mm: Option<f64>,
    /// Tool work after this step's parts are seated, before later parts are installed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_checks: Vec<ToolAccessRequest>,
}

/// Result of one step in an assembly sequence.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SequenceStepResult {
    pub step: usize,
    pub step_id: Option<String>,
    pub swept: SweptResult,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_checks: Vec<ToolAccessResult>,
}

impl SequenceStepResult {
    pub fn passed(&self) -> bool {
        self.swept.passed && self.tool_checks.iter().all(|t| t.passed)
    }
}

/// Aggregated result of a multi-step build/disassembly sequence verification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SequenceResult {
    #[serde(default)]
    pub installed_base: Vec<String>,
    /// Limits of the sweep evidence, independent of path clearance.
    #[serde(default)]
    pub scope_notes: Vec<String>,
    pub passed: bool,
    pub status: String,
    pub first_blocked_step: Option<usize>,
    pub blocked_by: Option<String>,
    /// Smallest part insertion gap. Tool approach and turning clearances are reported per tool.
    pub min_gap_mm: Option<f64>,
    pub failure_t_mm: Option<f64>,
    pub witness_point: Option<V3>,
    pub per_step: Vec<SequenceStepResult>,
    pub problems: Vec<String>,
    pub n_evals: usize,
    pub wall_ms: f64,
}

/// Options for midpoint-confirmed inward-normal wall thickness X-ray.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WallOptions {
    /// Required minimum wall thickness (mm). If `None`, measures without pass/fail threshold.
    pub min_wall_mm: Option<f64>,
    /// Target number of surface inward-normal rays to cast.
    pub n_samples: usize,
    /// Maximum opening angle (degrees) between opposing wall normals (default 20 deg).
    pub max_opening_deg: f64,
    /// Precision preset for ray crossing refinement.
    pub precision: PrecisionPreset,
    /// Evaluation time `t` (seconds).
    pub at_time_s: f64,
    /// Optional deterministic seed for quasi-random surface sampling.
    pub seed: u64,
}

impl Default for WallOptions {
    fn default() -> Self {
        Self { min_wall_mm: None, n_samples: 8_192, max_opening_deg: DEFAULT_WALL_OPENING_MAX_DEG, precision: PrecisionPreset::Standard, at_time_s: 0.0, seed: 0x5EED_CAFE }
    }
}

/// Localized thin-wall spot detected by the wall X-ray.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WallSpot {
    pub thickness_mm: f64,
    pub point_a: V3,
    pub point_b: V3,
    pub normal_a: V3,
    pub normal_b: V3,
    /// Width of the flat between converging sides, measured at their ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flat_lip: bool,
}

/// Manufacturing DFM readiness flag emitted by wall-thickness analysis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DfmFlag {
    FdmThinWall,
    SlaThinWall,
    CncThinWall,
    InjectionMoldThinWall,
    HighSlenderness,
    PassedAllDfm,
}

/// What a wall measurement says about its part.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallOutcome {
    /// Measured, and no wall is under the requested minimum.
    Passed,
    /// Measured, and a wall is under the requested minimum.
    Failed,
    /// Measured, but no minimum was asked for: a measurement, not a check.
    MeasuredOnly,
    /// No valid chord was measured, so nothing is known about the walls.
    Incomplete,
}

impl WallThicknessResult {
    pub fn outcome(&self) -> WallOutcome {
        match (self.n_valid_hits, self.passed) {
            (0, _) => WallOutcome::Incomplete,
            (_, None) => WallOutcome::MeasuredOnly,
            (_, Some(true)) => WallOutcome::Passed,
            (_, Some(false)) => WallOutcome::Failed,
        }
    }
}

/// Result of midpoint-confirmed inward-normal wall-thickness measurements on one part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WallThicknessResult {
    pub part: String,
    pub passed: Option<bool>,
    pub thinnest_measured_mm: f64,
    pub p01_mm: f64,
    pub p05_mm: f64,
    pub median_mm: f64,
    pub worst_point_a: Option<V3>,
    pub worst_point_b: Option<V3>,
    pub n_rays: usize,
    pub n_valid_hits: usize,
    pub n_rejected_exterior_midpoint: usize,
    pub n_rejected_opening_angle: usize,
    pub n_violations: usize,
    pub violation_area_frac: f64,
    pub slenderness_ratio: Option<f64>,
    pub min_wall_mm: Option<f64>,
    pub max_opening_deg: f64,
    pub dfm_flags: Vec<DfmFlag>,
    pub thin_spots: Vec<WallSpot>,
    pub wall_ms: f64,
    pub backend: String,
}
