//! Unified multi-process DFM check suite: `3d-print`, `cnc` (milled or turned, as the part says), `sheet-metal`, `molded-plastic`.
//!
//! One entry point, [`check_dfm`], runs every check for the chosen process on each selected part
//! of an [`AssemblyScene`] and returns a [`DfmReport`]: structured, JSON-serializable
//! [`DfmDiagnostic`]s, each with the measured value, the rule's limit, the exact world-space
//! location of the worst violation, a plain-English explanation, and a concrete fix an agent can
//! apply to its `.ink` file.
//!
//! All geometry is probed on the exact analytic SDF (no tessellation): Newton-projected surface
//! samples with analytic normals, interval-certified ray marches, and inscribed-ball probes.
//! [`rules::DfmRules`] provides the resin, bending, laser cutting and gauge tables.

mod bore;
mod cnc;
pub(crate) mod geom;
pub(crate) mod heat_set;
mod molded_plastic;
mod powder;
mod print3d;
pub mod rules;
mod section;
mod sheet_metal;
mod thread;
mod turn;

pub use molded_plastic::{PlasticFeatureKind, PlasticFeatureSpec};
pub use sheet_metal::{BendRelief, SheetFlange, SheetHole, SheetMetalDesign, check_sheet_metal_spec};

use crate::scene::{AssemblyScene, PartRole};
use crate::types::{CheckVerdict, WallOutcome};
use ink_core::V3;
use ink_lang::fabrication::Process;
pub use ink_lang::fabrication::ProcessKind;
use rules::DfmRules;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Every check `process` asks of one part.
fn check_part(process: ProcessKind, ctx: &PartCtx, mold: &mut Vec<MoldSettings>) -> Result<Vec<DfmDiagnostic>, String> {
    match process {
        ProcessKind::Print3d => print3d::check(ctx),
        ProcessKind::Cnc => match Machining::of(ctx.opts, &ctx.scene.parts[ctx.idx]) {
            Machining::Mill => cnc::check(ctx),
            Machining::Turn => turn::check(ctx),
        },
        ProcessKind::SheetMetal => sheet_metal::check(ctx),
        ProcessKind::MoldedPlastic => molded_plastic::check(ctx, mold),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DfmSeverity {
    /// The part cannot be made as designed by this process.
    Error,
    /// Makeable, but with a real risk (defects, cost, extra setups) worth fixing.
    Warning,
    /// A measurement worth knowing; nothing to fix.
    Info,
}

impl DfmSeverity {
    fn label(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warning => "WARN",
            Self::Info => "INFO",
        }
    }
}

/// One DFM finding.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DfmDiagnostic {
    pub severity: DfmSeverity,
    /// Stable machine code, e.g. `fdm_thin_wall`, `cnc_sharp_internal_corner`, `mold_undercut`.
    pub code: String,
    pub part: String,
    /// The rule that was applied, with its source (catalog row or default).
    pub rule: String,
    pub measured: f64,
    pub limit: f64,
    /// `mm`, `deg`, `ratio`, `mm^2`, or `count`.
    pub unit: String,
    /// World coordinates (mm) of the worst violation.
    pub location_mm: V3,
    pub message: String,
    pub fix_hint: String,
}

impl DfmDiagnostic {
    /// A departure from drawing advice is a DFM error but does not prove the insert cannot fit.
    pub fn unresolved(&self) -> bool {
        matches!(
            self.code.as_str(),
            cnc::DRILL_OPEN
                | thread::BOTTOM
                | thread::FLAT_TOOL
                | "slot_tool_unknown"
                | "sheet_hole_tool_unknown"
                | powder::OPEN
                | "sheet_bend_data_missing"
                | "sheet_brake_unverified"
                | "sheet_stock_unknown"
                | "fdm_supports_unchecked"
                | print3d::RESIN_UNRESOLVED
                | print3d::NOT_PLASTIC
                | heat_set::UNRESOLVED
                | "heat_set_thin_boss_wall"
                | "heat_set_shallow_pilot_hole"
                | "heat_set_thin_plate"
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoldSettings {
    pub part: String,
    pub pull_dir: V3,
    pub min_draft_deg: f64,
}

/// Why a part that does not say how it is made was not asked.
const NO_PROCESS: &str = "not asked: no process given";

/// Parts that do not say how they are made, in words.
fn silent(parts: &[&str]) -> String {
    let more = if parts.len() > 4 { format!(" and {} more", parts.len() - 4) } else { String::new() };
    let named = parts.iter().take(4).copied().collect::<Vec<_>>().join(", ");
    format!("whether {named}{more} can be made is open: no process given. Say how in each body, as (attr process \"fdm\"), or buy it")
}

/// A part the default selection left out and why. Naming the part explicitly checks it anyway.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DfmExclusion {
    pub part: String,
    pub reason: String,
}

const UNCHECKED: &str = "process unchecked. ";

impl DfmExclusion {
    fn unknown_process(&self) -> bool {
        self.reason.starts_with(UNCHECKED)
    }
}

/// Result of [`check_dfm`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DfmReport {
    /// False if a checked part has an error or an unresolved check.
    pub passed: bool,
    pub process: ProcessKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mold_settings: Vec<MoldSettings>,
    pub n_parts_checked: usize,
    /// Parts the default selection skipped; it checked every other part.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub excluded: Vec<DfmExclusion>,
    pub n_errors: usize,
    pub n_warnings: usize,
    /// Errors first, then warnings, then infos.
    pub diagnostics: Vec<DfmDiagnostic>,
    pub wall_ms: f64,
}

impl DfmReport {
    pub(crate) fn from_diagnostics(process: ProcessKind, n_parts_checked: usize, mut diagnostics: Vec<DfmDiagnostic>, wall_ms: f64) -> Self {
        diagnostics.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.part.cmp(&b.part)));
        let n_errors = diagnostics.iter().filter(|d| d.severity == DfmSeverity::Error).count();
        let n_warnings = diagnostics.iter().filter(|d| d.severity == DfmSeverity::Warning).count();
        let passed = n_errors == 0 && !diagnostics.iter().any(DfmDiagnostic::unresolved);
        Self { mold_settings: vec![], passed, process, n_parts_checked, excluded: vec![], n_errors, n_warnings, diagnostics, wall_ms }
    }

    /// Parts made here that do not say how were not judged, so a design with any is not all proven.
    pub fn verdict(&self) -> CheckVerdict {
        if self.diagnostics.iter().any(|d| d.severity == DfmSeverity::Error && !d.unresolved()) {
            CheckVerdict::Failed
        } else if self.excluded.iter().any(DfmExclusion::unknown_process) {
            CheckVerdict::Incomplete
        } else if self.n_parts_checked == 0 {
            CheckVerdict::NothingToCheck
        } else if !self.passed || self.excluded.iter().any(|e| e.reason == NO_PROCESS) {
            CheckVerdict::Incomplete
        } else {
            CheckVerdict::Passed
        }
    }

    /// Questions left open, including the parts skipped for lack of a process.
    pub fn not_checked(&self) -> Vec<String> {
        let open: Vec<&str> = self.excluded.iter().filter(|e| e.reason == NO_PROCESS).map(|e| e.part.as_str()).collect();
        let mut left = if open.is_empty() { Vec::new() } else { vec![silent(&open)] };
        left.extend(self.excluded.iter().filter(|e| e.unknown_process()).map(|e| format!("{}: {}", e.part, e.reason)));
        left.extend(self.diagnostics.iter().filter(|d| d.unresolved()).map(|d| format!("{}: {}", d.part, d.message)));
        left
    }

    /// Diagnostics with the given code.
    pub fn with_code(&self, code: &str) -> Vec<&DfmDiagnostic> {
        self.diagnostics.iter().filter(|d| d.code == code).collect()
    }

    /// Human/agent-readable summary, one line per finding.
    pub fn plain_text_summary(&self) -> String {
        let mut s = format!(
            "DFM {}: {} — {} error(s), {} warning(s) across {} part(s) in {:.0} ms\n",
            self.process,
            self.verdict().word(),
            self.n_errors,
            self.n_warnings,
            self.n_parts_checked,
            self.wall_ms
        );
        if !self.excluded.is_empty() {
            s.push_str(&format!("skipped by default selection ({}): {}\n", self.excluded.len(), exclusion_summary(&self.excluded)));
            s.extend(self.not_checked().iter().map(|open| format!("not checked: {open}\n")));
        }
        for m in &self.mold_settings {
            s.push_str(&format!("{} pull {:?}, minimum draft {}°\n", m.part, m.pull_dir, m.min_draft_deg));
        }
        for d in &self.diagnostics {
            let l = d.location_mm;
            s.push_str(&format!(
                "{} {} [{}] at ({:.3}, {:.3}, {:.3}) mm: {} (measured {:.3} {}, limit {:.3} {}; {})\n    fix: {}\n",
                d.severity.label(),
                d.code,
                d.part,
                l[0],
                l[1],
                l[2],
                d.message,
                d.measured,
                d.unit,
                d.limit,
                d.unit,
                d.rule,
                d.fix_hint
            ));
        }
        s
    }
}

/// 3D-printing technology (sets the default minimum wall).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrintTech {
    #[default]
    Fdm,
    Sla,
    Sls,
    Mjf,
}

impl PrintTech {
    /// The printing technology a process name states (`sla`, `fdm`, `fff`, `sls`, `mjf`), if any.
    pub fn of_fabrication(name: &str) -> Option<Self> {
        match Process::read(name)? {
            Process::Fdm => Some(Self::Fdm),
            Process::Sla => Some(Self::Sla),
            Process::Sls => Some(Self::Sls),
            Process::Mjf => Some(Self::Mjf),
            _ => None,
        }
    }

    /// The caller's word, else the part's own `(attr process ...)`, else filament.
    fn of(opts: &DfmOptions, part: &crate::scene::PlacedPart) -> Self {
        opts.print.technology.or_else(|| part.process.as_deref().and_then(Self::of_fabrication)).unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrintOptions {
    /// For every part. `None` prints each as it states, and by filament where it does not.
    pub technology: Option<PrintTech>,
    /// Build (layer stacking) direction in world coordinates.
    pub build_dir: V3,
    /// The caller asked for this exact direction, even if it is the default.
    pub build_dir_explicit: bool,
    /// Where a part of an assembly fails printed along `build_dir`, turn it to stand on another of its own six sides, and
    /// say which prints: it stands there as it works, seldom as it prints. A part drawn alone stands as it prints.
    pub any_side_up: bool,
    /// Nozzle diameter (mm); when set, the minimum wall is two extrusion widths.
    pub nozzle_mm: Option<f64>,
    /// Minimum wall (mm), under which a wall fails. By default 0.7 for SLS/MJF, 0.5 for SLA; for FDM, under two lines of the nozzle
    /// (0.4 mm where none is given) warns and under one fails.
    pub min_wall_mm: Option<f64>,
    /// Smallest printable hole diameter (mm). Default: 1.5 SLS/MJF and FDM, 0.6 SLA (or 3.75 x nozzle).
    pub min_hole_mm: Option<f64>,
    /// Largest printable overhang, measured from vertical (degrees).
    pub max_overhang_deg: f64,
    /// Longest unsupported bridge (mm). Past it is a warning: a long bridge prints and sags. The Protolabs Network's guide
    /// to designing for FDM puts the first sagging at 5 mm, and no maker gives a length that will not print.
    pub max_bridge_mm: f64,
    /// Smallest printable pin/post cross-section (mm).
    pub min_pin_mm: f64,
    /// Largest pin length-to-diameter ratio before it wobbles or snaps.
    pub max_pin_slenderness: f64,
    /// Smallest bed contact area (mm^2).
    pub min_bed_contact_mm2: f64,
    /// Smallest bed contact as a fraction of the part's projected footprint.
    pub min_bed_contact_frac: f64,
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            technology: None,
            build_dir: [0.0, 0.0, 1.0],
            any_side_up: false,
            build_dir_explicit: false,
            nozzle_mm: None,
            min_wall_mm: None,
            min_hole_mm: None,
            max_overhang_deg: 45.0,
            max_bridge_mm: 15.0,
            min_pin_mm: 1.5,
            max_pin_slenderness: 10.0,
            min_bed_contact_mm2: 25.0,
            min_bed_contact_frac: 0.05,
        }
    }
}

/// How a machined part is held and cut: a spinning tool on a still part, or a still tool on a
/// spinning one. Each asks its own questions of the same measurements.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Machining {
    Mill,
    Turn,
}

impl Machining {
    /// The one a process name states (`cnc-turn`, `lathe`, `milled`), if it states just one.
    pub fn of_fabrication(name: &str) -> Option<Self> {
        match Process::read(name)? {
            Process::Mill => Some(Self::Mill),
            Process::Turn => Some(Self::Turn),
            _ => None,
        }
    }

    /// The caller's word, else the part's own `(attr process ...)`, else milling.
    fn of(opts: &DfmOptions, part: &crate::scene::PlacedPart) -> Self {
        opts.cnc.machining.or_else(|| part.process.as_deref().and_then(Self::of_fabrication)).unwrap_or(Self::Mill)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CncOptions {
    /// Judge every part as milled or as turned. Default: as each part's own `(attr process ...)`
    /// says, and milled where it does not say.
    pub machining: Option<Machining>,
    /// Tool approach directions, one per setup (world, pointing from the part towards the
    /// spindle). The default leaves them to the shop: the fewest of the part's own six faces,
    /// then angles, with a warning for each past two. Stated ones (`setups_explicit`, or any other
    /// value) are the only ones, and a surface outside them is an error.
    pub setups: Vec<V3>,
    /// True when the caller explicitly chose `setups` in world coordinates (e.g. via `--setups`).
    #[serde(default)]
    pub setups_explicit: bool,
    /// Minimum wall (mm), under which a wall fails. By default, from the part's material: metal under
    /// 1.0 warns and under 0.5 fails, plastic under 1.5 and 1.0. Turned metal, 0.5 all round.
    pub min_wall_mm: Option<f64>,
    /// Largest unsupported wall height-to-thickness ratio before chatter.
    pub max_wall_aspect: f64,
    /// Smallest internal (vertical-edge) corner radius: the largest endmill that fits is 2R.
    pub min_internal_radius_mm: f64,
    /// Largest pocket depth-to-width ratio.
    pub max_pocket_aspect: f64,
    /// Largest internal corner depth to maximum endmill diameter (`depth / (2 * R)`) before
    /// endmill flute reach causes chatter or tool breakage.
    pub max_corner_reach_aspect: f64,
    /// Smallest standard CNC drilled hole diameter (mm) before micro-drill breakage risk.
    pub min_hole_diameter_mm: f64,
    /// Largest drilled hole effective depth-to-diameter ratio before deep-hole peck/gun-drill risk.
    pub max_hole_aspect: f64,
}

impl Default for CncOptions {
    fn default() -> Self {
        Self {
            machining: None,
            setups: vec![[0.0, 0.0, 1.0], [0.0, 0.0, -1.0]],
            setups_explicit: false,
            min_wall_mm: None,
            max_wall_aspect: 10.0,
            min_internal_radius_mm: 1.5,
            max_pocket_aspect: 4.0,
            max_corner_reach_aspect: 5.0,
            min_hole_diameter_mm: 1.0,
            max_hole_aspect: 10.0,
        }
    }
}

/// Parse one or more `--setups` values into ordered, deduplicated unit CNC tool-approach vectors.
///
/// Accepts presets (`top` / `1-setup`, `2-side` / `2-setup` / `flip`, `6-face` / `6-side` /
/// `6-setup` / `all`), axis pairs (`±z` / `+-z`, `±x` / `+-x`, `±y` / `+-y`), single cardinals
/// (`+x`, `-x`, `+y`, `-y`, `+z`, `-z`, `x`, `y`, `z`), arbitrary `x,y,z` vectors, and
/// comma-separated combinations (e.g. `+z,-z,+x` or `±z,±x`).
pub fn parse_cnc_setups(specs: &[String]) -> Result<Vec<V3>, String> {
    let mut raw: Vec<V3> = Vec::new();
    for spec in specs {
        let s = spec.trim();
        if s.is_empty() {
            return Err("empty --setups value".into());
        }
        // Check if the whole value is a single numeric `x,y,z` vector before splitting on commas.
        if let Some(v) = try_parse_vec3_dir(s)? {
            raw.push(v);
            continue;
        }
        for tok in s.split(',') {
            let t = tok.trim();
            if t.is_empty() {
                return Err(format!("empty token in --setups '{spec}'"));
            }
            let lower = t.to_ascii_lowercase();
            match lower.as_str() {
                "top" | "1-setup" | "1-side" => raw.push([0.0, 0.0, 1.0]),
                "2-side" | "2-setup" | "flip" | "±z" | "+-z" | "-+z" | "z-pair" => {
                    raw.push([0.0, 0.0, 1.0]);
                    raw.push([0.0, 0.0, -1.0]);
                }
                "±x" | "+-x" | "-+x" | "x-pair" => {
                    raw.push([1.0, 0.0, 0.0]);
                    raw.push([-1.0, 0.0, 0.0]);
                }
                "±y" | "+-y" | "-+y" | "y-pair" => {
                    raw.push([0.0, 1.0, 0.0]);
                    raw.push([0.0, -1.0, 0.0]);
                }
                "6-face" | "6-side" | "6-setup" | "all" => {
                    raw.extend([[0.0, 0.0, 1.0], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 0.0]]);
                }
                "+x" | "x" => raw.push([1.0, 0.0, 0.0]),
                "-x" => raw.push([-1.0, 0.0, 0.0]),
                "+y" | "y" => raw.push([0.0, 1.0, 0.0]),
                "-y" => raw.push([0.0, -1.0, 0.0]),
                "+z" | "z" => raw.push([0.0, 0.0, 1.0]),
                "-z" => raw.push([0.0, 0.0, -1.0]),
                _ => {
                    return Err(format!("unknown --setups direction '{t}'; expected top, 2-side, 6-face, ±x/±y/±z, +x/-x/+y/-y/+z/-z, or x,y,z"));
                }
            }
        }
    }
    if raw.is_empty() {
        return Err("--setups requires at least one tool approach direction".into());
    }
    let mut out: Vec<V3> = Vec::with_capacity(raw.len());
    for d in raw {
        if out.iter().all(|&prev| geom::dot(prev, d) < 1.0 - 1e-6) {
            out.push(d);
        }
    }
    Ok(out)
}

fn try_parse_vec3_dir(s: &str) -> Result<Option<V3>, String> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return Ok(None);
    }
    let nums: Vec<f64> = match parts.iter().map(|p| p.parse::<f64>()).collect::<Result<Vec<_>, _>>() {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    if !nums.iter().all(|v| v.is_finite()) {
        return Err(format!("--setups vector '{s}' must be finite"));
    }
    let v = [nums[0], nums[1], nums[2]];
    let unit = geom::normalize(v).ok_or_else(|| format!("--setups vector '{s}' must be non-zero"))?;
    Ok(Some(unit))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SheetOptions {
    /// Override the measured sheet thickness (mm).
    pub thickness_mm: Option<f64>,
    /// Override the catalog minimum inside bend radius (mm).
    pub min_bend_radius_mm: Option<f64>,
    /// The press brake whose tooling plans native sheets' forming order and sets their stock.
    pub brake_profile: BrakeProfile,
}

impl SheetOptions {
    /// The least inside radius every bend must keep, and where it comes from: the explicit option,
    /// else the brake profile's tooling radius (the shop forms it, so it is sound there), else none
    /// (the catalog bend tables decide). `profile` is the one that judged the part (`NativeSheet::profile`).
    pub fn min_bend_radius(&self, profile: BrakeProfile) -> Option<(f64, String)> {
        if let Some(r) = self.min_bend_radius_mm {
            return Some((r, "min_bend_radius_mm option".into()));
        }
        let rules = profile.rules();
        rules.inside_radius.map(|r| (r, format!("{} tooling radius", rules.name)))
    }
}

/// A press-brake tooling profile from the kernel's planner (`ink check --brake-profile`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrakeProfile {
    /// The shop whose exact stock, radius and K-factor a sheet states, else generic air bending.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    /// Generic air bending: an 8 T V-die, any stock, radius and K-factor above the minimums.
    #[serde(rename = "standard")]
    Standard,
    /// OSH Cut 5052-H32 0.063 in: its stock, 0.9906 mm tooling radius and K 0.4 are required.
    #[serde(rename = "oshcut-5052")]
    Oshcut5052,
}

impl BrakeProfile {
    pub const ALL: [BrakeProfile; 3] = [BrakeProfile::Auto, BrakeProfile::Standard, BrakeProfile::Oshcut5052];

    pub fn parse(name: &str) -> Result<Self, String> {
        match name {
            "auto" => Ok(Self::Auto),
            "standard" => Ok(Self::Standard),
            "oshcut-5052" => Ok(Self::Oshcut5052),
            other => Err(format!("unknown brake profile '{other}'; expected auto, standard or oshcut-5052")),
        }
    }

    pub fn rules(self) -> ink_lang::brake::Rules {
        match self {
            Self::Auto => ink_lang::brake::Rules::default(),
            Self::Standard => ink_lang::brake::Rules { by_stock: false, ..Default::default() },
            Self::Oshcut5052 => ink_lang::brake::Rules::oshcut_5052_063(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MoldOptions {
    /// Mould opening (pull) axis; both halves are considered (`+pull` and `-pull`).
    pub pull_dir: V3,
    /// Minimum draft (degrees). Default: the resin's catalog `draft-deg`.
    pub min_draft_deg: Option<f64>,
    pub min_wall_mm: f64,
    /// Largest local thickness over nominal wall before sink/warp risk.
    pub max_thickness_ratio: f64,
    /// Largest rib-to-wall thickness ratio. Default: the resin's catalog `rib/wall`.
    pub rib_per_wall: Option<f64>,
}

impl Default for MoldOptions {
    fn default() -> Self {
        Self { pull_dir: [0.0, 0.0, 1.0], min_draft_deg: None, min_wall_mm: crate::wall::INJECTION_MOLD_MIN_WALL_MM, max_thickness_ratio: 1.5, rib_per_wall: None }
    }
}

/// Options for [`check_dfm`]. Every field has a default, so agents can pass sparse JSON.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DfmOptions {
    pub process: ProcessKind,
    /// Part names to check (exact or unambiguous suffix). `None`: custom (non-COTS) parts whose
    /// declared `(attr process ...)` matches `process`, never reference or bought parts; one that
    /// declares none only where nothing else is made, or its plastic says it is printed.
    pub parts: Option<Vec<String>>,
    /// Include imported COTS catalog and declared bought parts when `parts` is `None` (references
    /// and, for printing, cables stay out). Default: `false` (skip bought motors, fasteners, bearings, belts, etc.
    /// during whole-assembly manufacturing DFM).
    #[serde(default)]
    pub include_cots: bool,
    /// Material override (resin or sheet alloy); otherwise each part's `(attr material ...)`.
    pub material: Option<String>,
    /// Surface samples per part.
    pub n_samples: usize,
    pub seed: u64,
    /// Most findings reported per check per part (worst first).
    pub max_findings_per_check: usize,
    pub print: PrintOptions,
    pub cnc: CncOptions,
    pub sheet: SheetOptions,
    pub mold: MoldOptions,
    /// Explicit sheet-metal design (bend table and flat-pattern checks).
    pub sheet_spec: Option<SheetMetalDesign>,
    /// Explicit rib/boss specs for moulded parts.
    pub plastic_features: Vec<PlasticFeatureSpec>,
    /// Rules file to use instead of the embedded catalog copy.
    pub rules_path: Option<PathBuf>,
}

impl Default for DfmOptions {
    fn default() -> Self {
        Self {
            process: ProcessKind::Print3d,
            parts: None,
            include_cots: false,
            material: None,
            n_samples: 6_000,
            seed: 0x0DF0_5EED,
            max_findings_per_check: 5,
            print: PrintOptions::default(),
            cnc: CncOptions::default(),
            sheet: SheetOptions::default(),
            mold: MoldOptions::default(),
            sheet_spec: None,
            plastic_features: Vec::new(),
            rules_path: None,
        }
    }
}

impl DfmOptions {
    pub fn for_process(process: ProcessKind) -> Self {
        Self { process, ..Default::default() }
    }
}

/// Run every check for `opts.process` on the selected parts of `scene`.
pub fn check_dfm(scene: &AssemblyScene, opts: &DfmOptions) -> Result<DfmReport, String> {
    let t0 = std::time::Instant::now();
    if opts.n_samples < 64 {
        return Err(format!("n_samples must be at least 64, got {}", opts.n_samples));
    }
    if opts.max_findings_per_check == 0 {
        return Err("max_findings_per_check must be at least 1".into());
    }
    let loaded;
    let rules = match &opts.rules_path {
        Some(p) => {
            loaded = DfmRules::from_path(p)?;
            &loaded
        }
        None => DfmRules::published(),
    };
    let (indices, excluded): (Vec<usize>, Vec<DfmExclusion>) = match &opts.parts {
        Some(names) => (names.iter().map(|n| scene.find_part(n)).collect::<Result<_, _>>()?, Vec::new()),
        None => select_default_dfm_parts(scene, opts),
    };
    if indices.is_empty() && opts.sheet_spec.is_none() && !excluded.iter().any(DfmExclusion::unknown_process) {
        return Err(if excluded.is_empty() {
            "no parts to check".into()
        } else {
            format!(
                "no parts to check for {}: the default selection skipped all {} ({}). Name the parts to check (--part) if they are made by this process, or say so in each: (attr process ...).",
                opts.process,
                excluded.len(),
                exclusion_summary(&excluded)
            )
        });
    }

    let mut diags = Vec::new();
    let mut mold_settings = Vec::new();
    let wall_opts = crate::types::WallOptions { n_samples: opts.n_samples, seed: opts.seed, at_time_s: scene.ctx.t, ..Default::default() };
    let mut walls = crate::wall::WallMeasurements::new(scene, wall_opts)?;
    if indices.len() <= 1 {
        for &i in &indices {
            let ctx = PartCtx { scene, idx: i, opts, rules, walls: &walls };
            let mut part_diags = check_part(opts.process, &ctx, &mut mold_settings)?;
            diags.append(&mut part_diags);
            walls.release(scene.parts[i].shape_id);
        }
    } else {
        // Pre-warm unique shape wall X-rays once before checking all selected parts in parallel,
        // keeping per-part output in deterministic `indices` order.
        use rayon::prelude::*;
        let mut unique_reps: Vec<usize> = Vec::new();
        let mut seen_shapes = vec![false; scene.shapes.len()];
        for &i in &indices {
            let sid = scene.parts[i].shape_id;
            if !seen_shapes[sid] {
                seen_shapes[sid] = true;
                unique_reps.push(i);
            }
        }
        for &rep in &unique_reps {
            walls.part(rep, None)?;
        }
        // Collect every part's result before reading errors, so two failing parts report the
        // first in `indices` order whichever thread finishes first.
        let per_part: Vec<Result<(Vec<DfmDiagnostic>, Vec<MoldSettings>), String>> = indices
            .par_iter()
            .map(|&i| {
                let ctx = PartCtx { scene, idx: i, opts, rules, walls: &walls };
                let mut local_mold = Vec::new();
                let part_diags = check_part(opts.process, &ctx, &mut local_mold)?;
                Ok((part_diags, local_mold))
            })
            .collect();
        for result in per_part {
            let (mut part_diags, mut local_mold) = result?;
            diags.append(&mut part_diags);
            mold_settings.append(&mut local_mold);
        }
        for (sid, used) in seen_shapes.into_iter().enumerate() {
            if used {
                walls.release(sid);
            }
        }
    }
    if opts.process == ProcessKind::SheetMetal
        && let Some(spec) = &opts.sheet_spec
    {
        diags.extend(sheet_metal::check_spec(spec, rules, opts.sheet.min_bend_radius(opts.sheet.brake_profile))?);
    }
    if opts.process == ProcessKind::MoldedPlastic {
        // Explicit specs use the material override, else the first checked part's material.
        let material = opts.material.as_deref().or_else(|| indices.iter().find_map(|&i| scene.parts[i].material.as_deref()));
        diags.extend(molded_plastic::check_features(&opts.plastic_features, rules, opts, material)?);
    }
    let n_checked = indices.len() + usize::from(opts.process == ProcessKind::SheetMetal && opts.sheet_spec.is_some());
    let mut report = DfmReport::from_diagnostics(opts.process, n_checked, diags, t0.elapsed().as_secs_f64() * 1000.0);
    report.mold_settings = mold_settings;
    report.passed &= !excluded.iter().any(DfmExclusion::unknown_process);
    report.excluded = excluded;
    Ok(report)
}

/// Select parts for a whole-assembly DFM check (`opts.parts == None`), and say why each other
/// part was skipped:
/// - Reference parts (a wall, a desk, a kit stand-in) are never made.
/// - Printing skips flexible cables even with `include_cots`. Without a declared process,
///   purchase metadata and known non-print materials also keep hardware off the plate.
/// - Other processes retain the catalog-only fallback for checking a catalog part file.
/// - Parts whose explicit `(attr process ...)` declares a different process than `opts.process`
///   are skipped (so e.g. a brake-formed sheet-metal stanchion is not checked as CNC billet).
/// - A part that states no process is not taken to be made by this one, unless it is the only part
///   there is to make, or is printed and of a filament's plastic. It is left open, and said so.
fn select_default_dfm_parts(scene: &AssemblyScene, opts: &DfmOptions) -> (Vec<usize>, Vec<DfmExclusion>) {
    let mut out = Vec::new();
    let mut excluded = Vec::new();
    let printing = opts.process == ProcessKind::Print3d;
    let catalog_fallback = !printing && scene.parts.iter().all(|p| p.is_catalog);

    let made = |p: &&crate::scene::PlacedPart| p.role == PartRole::Make && (catalog_fallback || !p.is_catalog);
    let alone = scene.parts.iter().filter(made).count() == 1;
    for (i, p) in scene.parts.iter().enumerate() {
        let declared = p.process.as_deref().map(ProcessKind::parse).transpose();
        let reason = match (p.role, declared) {
            (PartRole::Reference, _) => Some("reference".into()),
            _ if printing && p.flexible_cable => Some("flexible cable".into()),
            _ if opts.include_cots => None,
            (PartRole::Bought, _) => Some("bought".into()),
            _ if !catalog_fallback && p.is_catalog => Some("catalog".into()),
            (_, Err(why)) => Some(format!("{UNCHECKED}{why}")),
            (_, Ok(Some(d))) if d != opts.process => Some(format!("declared {d}")),
            (_, Ok(Some(_))) if opts.cnc.machining.is_some_and(|m| p.process.as_deref().and_then(Machining::of_fabrication).is_some_and(|own| own != m)) => {
                Some(format!("declared {}", p.process.as_deref().unwrap_or_default()))
            }
            (_, Ok(None)) if printing && p.purchase_info => Some("bought".into()),
            (_, Ok(None)) if printing && p.material.as_deref().is_some_and(non_print_material) => Some(format!("material {}", p.material.as_deref().unwrap_or_default())),
            (_, Ok(None)) if printing && p.material.as_deref().and_then(ink::materials::stock_class) == Some("plastic") => None,
            (_, Ok(None)) if !alone => Some(NO_PROCESS.into()),
            _ => None,
        };
        if let Some(reason) = reason {
            excluded.push(DfmExclusion { part: p.name.clone(), reason });
        } else {
            out.push(i);
        }
    }
    if out.is_empty() && catalog_fallback {
        // Only catalog parts: check them, as a catalog part file asks.
        let catalog: Vec<usize> = (0..scene.parts.len()).filter(|&i| scene.parts[i].role == PartRole::Make).collect();
        if !catalog.is_empty() {
            excluded.retain(|e| e.reason != "catalog" && !e.reason.starts_with("declared"));
            return (catalog, excluded);
        }
    }
    (out, excluded)
}

/// Only applies to undeclared processes. A stated print process always wins.
fn non_print_material(material: &str) -> bool {
    let family = material.trim().split(['-', '_', ' ']).next().unwrap_or_default().to_ascii_lowercase();
    // PVC pipe stock is plastic, but does not imply filament.
    match ink::materials::stock_class(material) {
        Some("plastic") => family == "pvc" || material.trim().eq_ignore_ascii_case("rigid-pvc"),
        Some(_) => true,
        None => false,
    }
}

#[test]
fn undeclared_cast_iron_ballast_is_not_a_print_wall() {
    assert!(non_print_material("cast-iron-en-gjl-200"));
    assert!(!non_print_material("tpu"));
    assert!(!non_print_material("pla"));
}

/// `2 reference (root/wall, root/foot), 412 catalog, 2 bought (root/bA, root/bB)`.
fn exclusion_summary(excluded: &[DfmExclusion]) -> String {
    let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
    for e in excluded {
        match groups.iter_mut().find(|g| g.0 == e.reason) {
            Some(g) => g.1.push(&e.part),
            None => groups.push((&e.reason, vec![&e.part])),
        }
    }
    groups
        .iter()
        .map(|(why, parts)| {
            let shown: Vec<&str> = parts.iter().take(4).copied().collect();
            let more = if parts.len() > 4 { format!(", +{} more", parts.len() - 4) } else { String::new() };
            format!("{} {why} ({}{more})", parts.len(), shown.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// What every per-process check receives.
pub(crate) struct PartCtx<'a> {
    pub scene: &'a AssemblyScene,
    pub idx: usize,
    pub opts: &'a DfmOptions,
    pub rules: &'a DfmRules,
    walls: &'a crate::wall::WallMeasurements<'a>,
}

impl PartCtx<'_> {
    /// The profile to plan this part's bends with. The planner reads the body's own material, so where the caller
    /// asks about another one, that shop's stock is no longer what the sheet states.
    pub fn brake_profile(&self) -> BrakeProfile {
        match (self.opts.sheet.brake_profile, self.opts.material.as_deref()) {
            (BrakeProfile::Auto, _) if self.scene.parts[self.idx].manufacturer.as_deref().is_some_and(sheet_metal::sendcutsend) => BrakeProfile::Standard,
            (BrakeProfile::Auto, Some(m)) if !ink_lang::brake::shop_alloy(m) => BrakeProfile::Standard,
            (profile, _) => profile,
        }
    }

    pub fn material(&self) -> Option<&str> {
        self.opts.material.as_deref().or(self.scene.parts[self.idx].material.as_deref())
    }
}

/// Builder-ish constructor used by every check.
pub(crate) fn diag(
    severity: DfmSeverity,
    code: impl Into<String>,
    part: &str,
    rule: impl Into<String>,
    measured: f64,
    limit: f64,
    unit: &str,
    location_mm: V3,
    message: impl Into<String>,
    fix_hint: impl Into<String>,
) -> DfmDiagnostic {
    DfmDiagnostic {
        severity,
        code: code.into(),
        part: part.to_string(),
        rule: rule.into(),
        measured,
        limit,
        unit: unit.to_string(),
        location_mm,
        message: message.into(),
        fix_hint: fix_hint.into(),
    }
}

/// Format a point for messages.
pub(crate) fn fmt_pt(p: V3) -> String {
    format!("({:.2}, {:.2}, {:.2})", p[0], p[1], p[2])
}

/// Thin-wall diagnostics from the wall X-ray: one per spatially distinct spot below `limit`.
pub(crate) fn thin_wall_diags<'a>(
    ctx: &'a PartCtx<'a>,
    code: &str,
    limit: f64,
    warns: Option<(f64, &str)>,
    rule: &str,
    // Metal that is not a wall: between two flanks of one thread.
    skip: impl Fn(&crate::types::WallSpot) -> bool,
    fix: impl Fn(f64) -> String,
    // Where the rule, why it is weak and the fix are other than those above: a print's layers.
    layers: impl Fn(&crate::types::WallSpot) -> Option<[String; 3]>,
) -> Result<(Vec<DfmDiagnostic>, crate::wall::PlacedWall<'a>), String> {
    let placed = ctx.walls.part(ctx.idx, Some(limit))?;
    let judged = |t: f64| match warns {
        Some((from, why)) if !placed.below(t, from) => (DfmSeverity::Warning, limit, format!(" {why}")),
        _ => (DfmSeverity::Error, warns.map_or(limit, |w| w.0), String::new()),
    };
    let part = &ctx.scene.parts[ctx.idx].name;
    let mut spots: Vec<crate::types::WallSpot> = Vec::new();
    for s in placed.measurements().take_while(|s| placed.below(s.thickness_mm, limit)).filter(|s| !skip(s)) {
        if spots.len() >= ctx.opts.max_findings_per_check {
            break;
        }
        // One finding a place: apart by twice the thinnest, or half a millimetre.
        let sep = spots.first().map_or(0.5, |t| (2.0 * t.thickness_mm).max(0.5));
        if spots.iter().all(|t| [t.point_a, t.point_b].iter().all(|&a| geom::dist(a, s.point_a) > sep && geom::dist(a, s.point_b) > sep)) {
            spots.push(s);
        }
    }
    let mut out: Vec<DfmDiagnostic> = spots
        .iter()
        .map(|s| {
            let (severity, limit, mut why) = judged(s.thickness_mm);
            let (mut rule, mut fix) = (rule.to_owned(), fix(s.thickness_mm));
            if let Some([r, w, f]) = layers(s) {
                (rule, fix) = (r, f);
                if !why.is_empty() {
                    why = format!(" {w}");
                }
            }
            let (feature, dimension) = if s.flat_lip { ("Flat lip on a tapered wall", "wide") } else { ("Wall", "thick") };
            diag(
                severity,
                code,
                part,
                rule,
                s.thickness_mm,
                limit,
                "mm",
                s.point_a,
                format!("{feature} is {:.3} mm {dimension} between {} and {}, under the {:.2} mm minimum.{why}", s.thickness_mm, fmt_pt(s.point_a), fmt_pt(s.point_b), limit),
                fix,
            )
        })
        .collect();
    if placed.report.outcome() == WallOutcome::Incomplete {
        out.push(diag(
            DfmSeverity::Error,
            "wall_unmeasured",
            part,
            rule,
            0.0,
            1.0,
            "count",
            ctx.scene.parts[ctx.idx].world_aabb.center(),
            format!("No wall could be measured: all {} probe rays were rejected, so the {:.2} mm minimum is unproven.", placed.report.n_rays, limit),
            "Check that the part is a closed solid with real thickness; raise the sample count if it is very small or thin.",
        ));
    }
    Ok((out, placed))
}

/// Errors first, then the furthest past its limit (relative); keep at most `n`.
pub(crate) fn sort_take(mut v: Vec<DfmDiagnostic>, n: usize) -> Vec<DfmDiagnostic> {
    let excess = |d: &DfmDiagnostic| (d.measured - d.limit).abs() / d.limit.abs().max(1e-9);
    v.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| excess(b).total_cmp(&excess(a))));
    v.truncate(n);
    v
}
