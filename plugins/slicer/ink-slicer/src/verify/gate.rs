//! Which gate decided a verification, and what it left as advice.
//!
//! Fixed-width walls are gated on physical path checks and on wall, corner and hole geometry.
//! Variable-width walls move wall centrelines on purpose, so their gate is the physical checks
//! ([`super::arachne_physical_ok`]) and that the part holds its plastic ([`stays_in_the_part`]),
//! and the fixed-width geometry messages are advice: no bead width puts plastic past the
//! surface or leaves an outer wall out.
//! A report's `passed` always agrees with its `failure_reasons`; advice is listed apart.

use super::{VerificationReport, arachne_physical_ok};
use crate::adaptive_z::AdaptiveVerificationReport;
use crate::error::{Result, SlicerError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The start of each reason [`super::build_report`] gives for a predicate the variable-width
/// gate decides. The verifier writes its reasons with these, so the split below cannot drift
/// from them.
pub(super) mod reason {
    pub const NO_MOVES: &str = "parsed zero depositing moves/layers";
    pub const INVALID_ARCS: &str = "invalid G2/G3";
    pub const Z_ORDER: &str = "layer Z was not monotonic";
    pub const Z_HOP: &str = "Z-hop violations";
    pub const SCARF: &str = "scarf ramp violations";
    pub const BED: &str = "exceeded machine bed bounds";
    pub const EXTRUSION: &str = "non-positive extrusion";
    pub const FLOW: &str = "volumetric flow violations";
    pub const VOLUME: &str = "extruded volume mismatch";
    /// Material outside the part or a wall left out: no width of bead excuses these.
    pub const BRIDGE_OUTSIDE: &str = "bridge strand sample(s) protruded";
    pub const DROPPED_OUTER: &str = "missing an adjacent outer wall";
    pub const PROTRUSION: &str = "protruded past the part exterior surface";
    pub const SOURCE: &str = "no model deposition witnessed in source geometry";
    pub const FILL: &str = "local fill";
    pub const PHYSICAL: [&str; 14] = [
        FILL,
        SOURCE,
        NO_MOVES,
        INVALID_ARCS,
        Z_ORDER,
        Z_HOP,
        SCARF,
        BED,
        EXTRUSION,
        FLOW,
        VOLUME,
        BRIDGE_OUTSIDE,
        DROPPED_OUTER,
        PROTRUSION,
    ];
}

/// What the fixed-width gate decides.
pub const FIXED_WIDTH_GATE_SCOPE: &str = "physical path checks (flow, Z order, bed bounds, positive extrusion, Z-hops, scarf ramps, extruded volume, valid arcs, no material outside the part, no missing source regions, local fill against plan, no dropped outer wall) and fixed-width wall, corner and hole geometry";
/// What the variable-width gate decides.
pub const VARIABLE_WIDTH_GATE_SCOPE: &str = "physical path checks only (flow, Z order, bed bounds, positive extrusion, Z-hops, scarf ramps, extruded volume, valid arcs, no material outside the part, no missing source regions, local fill against plan, no dropped outer wall); fixed-width wall, corner and hole geometry is advisory for variable-width walls";
/// What the adaptive gate decides with fixed-width walls.
pub const ADAPTIVE_FIXED_WIDTH_GATE_SCOPE: &str = "adaptive layer schedule and surface quality, with physical path checks and fixed-width wall, corner and hole geometry on every layer";
/// What the adaptive gate decides with variable-width walls.
pub const ADAPTIVE_VARIABLE_WIDTH_GATE_SCOPE: &str = "physical path checks only (flow, Z order, bed bounds, positive extrusion, Z-hops, scarf ramps, valid arcs, no material outside the part, no missing source regions, local fill against plan, no dropped outer wall, extruded volume overall within 1% and per layer within 2%); the adaptive layer schedule, surface quality and fixed-width wall, corner and hole geometry are advisory for variable-width walls";
/// The scope of an advisory the variable-width gate does not decide.
pub const FIXED_WIDTH_GEOMETRY_SCOPE: &str = "outside the variable-width gate: fixed-width wall, corner and hole geometry, wall agreement with the plan, nominal part connectivity and surface checks (material outside the part and dropped outer walls fail in both gates)";

/// Messages a gate did not decide, from one part of the verification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Advisory {
    /// The check that raised them: `part`, `supports part`, `scarf part`, `adaptive`.
    pub origin: String,
    pub scope: String,
    pub reasons: Vec<String>,
}

/// A gate's decision: `passed` exactly when `failures` is empty.
#[derive(Clone, Debug, PartialEq)]
pub struct Gate {
    pub passed: bool,
    pub scope: &'static str,
    /// The reasons the gate failed on.
    pub failures: Vec<String>,
    /// The reasons it does not decide.
    pub advisories: Vec<String>,
}

impl Gate {
    /// The advisories as the report lists them, none when there are none.
    pub fn advisory(&self, origin: &str) -> Vec<Advisory> {
        if self.advisories.is_empty() {
            return Vec::new();
        }
        vec![Advisory {
            origin: origin.into(),
            scope: match self.scope {
                FIXED_WIDTH_GATE_SCOPE | ADAPTIVE_FIXED_WIDTH_GATE_SCOPE => {
                    "wall clearance and nominal part connectivity"
                }
                _ => FIXED_WIDTH_GEOMETRY_SCOPE,
            }
            .into(),
            reasons: self.advisories.clone(),
        }]
    }

    /// The failure a failed gate ends the run with, naming what the gate covers.
    pub fn error(&self, what: &str) -> Option<SlicerError> {
        (!self.passed).then(|| {
            SlicerError::VerificationFailed(format!("{what} failed: {}", self.failures.join("; ")))
        })
    }
}

fn is_physical(reason: &str) -> bool {
    reason::PHYSICAL.iter().any(|p| reason.contains(p))
}

/// No bridge strand or interior bead outside the part and no outer wall left out of a wall
/// loop: what the variable-width gate holds beside [`arachne_physical_ok`].
fn stays_in_the_part(v: &VerificationReport) -> bool {
    v.bridge_clearance_violations == 0
        && v.missing_outer_wall_violations == 0
        && v.interior_protrusion_violations == 0
}

/// Each predicate of the variable-width gate that `v` fails, in words, for a report that fails
/// the gate without a reason of its own.
fn failed_predicates(v: &VerificationReport) -> Vec<String> {
    let mut out: Vec<_> = v
        .missing_regions
        .iter()
        .map(|r| super::source::diagnosis(r))
        .chain(v.fill_mismatches.iter().map(super::FillMismatch::diagnosis))
        .collect();
    if v.flow_violations > 0 {
        out.push(format!(
            "{} {} (max {:.3} > {:.3} mm3/s)",
            v.flow_violations,
            reason::FLOW,
            v.max_observed_flow_mm3_s,
            v.max_allowed_flow_mm3_s
        ));
    }
    if !v.monotonic_z {
        out.push(reason::Z_ORDER.into());
    }
    if !v.inside_bed_bounds {
        out.push(format!("toolpath move {}", reason::BED));
    }
    if !v.positive_extrusion_ok {
        out.push(format!("{} detected on printing move", reason::EXTRUSION));
    }
    if v.z_hop_violations > 0 {
        out.push(format!("{} {}", v.z_hop_violations, reason::Z_HOP));
    }
    if v.scarf_violations > 0 {
        out.push(format!("{} {}", v.scarf_violations, reason::SCARF));
    }
    if v.parsed_volume_mm3 <= 1e-6 {
        out.push(format!("{} from G-code", reason::NO_MOVES));
    }
    for (n, what) in [
        (v.bridge_clearance_violations, reason::BRIDGE_OUTSIDE),
        (v.missing_outer_wall_violations, reason::DROPPED_OUTER),
        (v.interior_protrusion_violations, reason::PROTRUSION),
    ] {
        if n > 0 {
            out.push(format!("{n} sample(s): {what}"));
        }
    }
    if v.volume_rel_error > 0.01 {
        out.push(format!(
            "{}: parsed {:.2} vs planned {:.2} mm3 ({:.2}%)",
            reason::VOLUME,
            v.parsed_volume_mm3,
            v.planned_volume_mm3,
            v.volume_rel_error * 100.0
        ));
    }
    out
}

// A legal clearance clamp can still miss the requested contour. If the constrained
// check itself failed, its diagnostic already goes through the normal gate.
fn part_advice(
    error: f64,
    constrained: f64,
    worst: Option<[f64; 3]>,
    lines: Option<[usize; 2]>,
    undecided: usize,
) -> Vec<String> {
    let mut advice = Vec::new();
    if undecided > 0 {
        advice.push(format!("Source coverage inconclusive in {undecided} search boxes. Inspect the preview for missing detail."));
    }
    if error > 0.02
        && constrained <= 0.02
        && let Some(point) = worst
    {
        advice.push(format!(
            "hole perimeter compensation reduced for clearance: requested contour missed by {error:.5} mm (tolerance 0.02 mm) worst_bed={point:?}"
        ));
    }
    if let Some([a, b]) = lines {
        advice.push(format!(
            "Disconnected nominal extrusion at G-code lines {a} and {b}, excluding removable supports. If this should be one part, check for a missing joint."
        ));
    }
    advice
}

/// The fixed-width gate: every reason of `v` is a failure.
pub fn fixed_width_gate(v: &VerificationReport) -> Gate {
    Gate {
        passed: v.passed,
        scope: FIXED_WIDTH_GATE_SCOPE,
        failures: v.failure_reasons.clone(),
        advisories: part_advice(
            v.hole_max_error_mm,
            v.constrained_hole_max_error_mm,
            v.hole_worst_xy_z,
            v.separate_part_lines,
            v.undecided_source_boxes,
        ),
    }
}

/// The variable-width gate: [`arachne_physical_ok`] and [`stays_in_the_part`] decide, the
/// reasons of their predicates are the failures, and every other reason of `v` is advice.
pub fn variable_width_gate(v: &VerificationReport) -> Gate {
    let passed = arachne_physical_ok(v) && stays_in_the_part(v);
    let (mut failures, mut advisories): (Vec<String>, Vec<String>) = v
        .failure_reasons
        .iter()
        .cloned()
        .partition(|r| is_physical(r));
    advisories.extend(part_advice(
        v.hole_max_error_mm,
        v.constrained_hole_max_error_mm,
        v.hole_worst_xy_z,
        v.separate_part_lines,
        v.undecided_source_boxes,
    ));
    if passed {
        // The gate decided: a reason it did not fail on is advice.
        advisories.append(&mut failures);
    } else if failures.is_empty() {
        failures = failed_predicates(v);
    }
    Gate {
        passed,
        scope: VARIABLE_WIDTH_GATE_SCOPE,
        failures,
        advisories,
    }
}

/// The gate for the part's walls: variable-width when `variable`, else fixed-width.
pub fn part_gate(v: &VerificationReport, variable: bool) -> Gate {
    if variable {
        variable_width_gate(v)
    } else {
        fixed_width_gate(v)
    }
}

/// Split reasons joined by `"; "`, keeping one whose own text holds a `"; "` inside brackets.
fn split_joined(joined: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut open = 0i64;
    for part in joined.split("; ") {
        if open > 0
            && let Some(last) = out.last_mut()
        {
            last.push_str("; ");
            last.push_str(part);
        } else {
            out.push(part.to_string());
        }
        open += part.matches(['(', '[']).count() as i64;
        open -= part.matches([')', ']']).count() as i64;
    }
    out
}

/// The adaptive gate with fixed-width walls: every reason of `v` is a failure.
pub fn adaptive_fixed_width_gate(v: &AdaptiveVerificationReport) -> Gate {
    Gate {
        passed: v.passed,
        scope: ADAPTIVE_FIXED_WIDTH_GATE_SCOPE,
        failures: v.failure_reasons.clone(),
        advisories: part_advice(
            v.hole_max_error_mm,
            v.constrained_hole_max_error_mm,
            v.hole_worst_xy_z,
            v.separate_part_lines,
            v.undecided_source_boxes,
        ),
    }
}

/// The adaptive gate with variable-width walls: the physical checks of the whole program
/// (`physical`) and the adaptive report's flow and volume decide. The layer schedule, surface
/// quality and each layer's fixed-width geometry are advice.
pub fn adaptive_variable_width_gate(
    v: &AdaptiveVerificationReport,
    physical: &VerificationReport,
) -> Gate {
    let whole = variable_width_gate(physical);
    let passed = whole.passed
        && v.fill_mismatches.is_empty()
        && !v.failure_reasons.iter().any(|r| r.contains(reason::SOURCE))
        && v.flow_violations == 0
        && v.parsed_volume_mm3 > 1e-6
        && v.volume_rel_error <= 0.01
        && v.max_layer_volume_rel_error <= 0.02;
    let mut failures = whole.failures;
    let mut advisories = Vec::new();
    for r in &v.failure_reasons {
        // A layer's reasons arrive joined behind its number.
        let (prefix, body) = match r.split_once(": ") {
            Some((layer, body)) if layer.starts_with("layer ") => (format!("{layer}: "), body),
            _ => (String::new(), r.as_str()),
        };
        let (phys, advice): (Vec<String>, Vec<String>) =
            split_joined(body).into_iter().partition(|p| is_physical(p));
        for (list, parts) in [(&mut failures, phys), (&mut advisories, advice)] {
            if !parts.is_empty() {
                list.push(format!("{prefix}{}", parts.join("; ")));
            }
        }
    }
    // Fixed-width messages of the whole program repeat the layers'. Keep those no layer gave.
    for r in whole.advisories {
        if !advisories.iter().any(|a| a.contains(&r)) {
            advisories.push(r);
        }
    }
    if passed {
        advisories.append(&mut failures);
    } else if failures.is_empty() {
        if v.flow_violations > 0 {
            failures.push(format!(
                "{} {} (max {:.3} > {:.3} mm3/s)",
                v.flow_violations,
                reason::FLOW,
                v.max_observed_flow_mm3_s,
                v.max_allowed_flow_mm3_s
            ));
        }
        if v.parsed_volume_mm3 <= 1e-6 {
            failures.push(format!("{} from G-code", reason::NO_MOVES));
        }
        if v.volume_rel_error > 0.01 {
            failures.push(format!(
                "{}: parsed {:.2} vs expected {:.2} mm3 ({:.2}%)",
                reason::VOLUME,
                v.parsed_volume_mm3,
                v.expected_volume_mm3,
                v.volume_rel_error * 100.0
            ));
        }
        if v.max_layer_volume_rel_error > 0.02 {
            failures.push(format!(
                "{} on one layer: {:.2}% (limit 2%)",
                reason::VOLUME,
                v.max_layer_volume_rel_error * 100.0
            ));
        }
    }
    Gate {
        passed,
        scope: ADAPTIVE_VARIABLE_WIDTH_GATE_SCOPE,
        failures,
        advisories,
    }
}

/// `report` as JSON with every key it has, its `passed` and `failure_reasons` those of `gate`,
/// and the gate's `gate_scope` and `advisories` beside them.
pub fn gated_json<T: Serialize>(report: &T, gate: &Gate, origin: &str) -> Result<Value> {
    let mut value = serde_json::to_value(report).map_err(|e| SlicerError::Io(e.to_string()))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("passed".into(), json!(gate.passed));
        obj.insert("failure_reasons".into(), json!(gate.failures));
        obj.insert("gate_scope".into(), json!(gate.scope));
        obj.insert("advisories".into(), json!(gate.advisory(origin)));
    }
    Ok(value)
}

/// `reasons`, each behind the name of the check that gave it.
pub fn labelled(origin: &str, reasons: &[String]) -> Vec<String> {
    reasons.iter().map(|r| format!("{origin}: {r}")).collect()
}

/// A check verified beside the part: supports, scarf seams.
pub struct Beside<'a> {
    /// The key its report has in the verification.
    pub key: &'a str,
    /// The name its failures are listed behind.
    pub origin: &'a str,
    pub passed: bool,
    pub failures: &'a [String],
    pub report: Value,
}

/// The verification of a part printed with another check beside it: the legacy keys, with
/// `failure_reasons` that agree with `passed`, each behind its origin, and the part's
/// advisories.
pub fn paired_json(
    part: &VerificationReport,
    gate: &Gate,
    part_origin: &str,
    beside: Beside<'_>,
) -> Result<Value> {
    let mut failures = labelled("part", &gate.failures);
    failures.extend(labelled(beside.origin, beside.failures));
    let passed = gate.passed && beside.passed;
    if !passed && failures.is_empty() {
        failures.push(format!("{}: verification failed", beside.origin));
    }
    let mut value = json!({
        "passed": passed,
        "part_passed": gate.passed,
        "part": gated_json(part, gate, part_origin)?,
        "failure_reasons": failures,
        "gate_scope": gate.scope,
        "advisories": gate.advisory(part_origin),
    });
    value[beside.key] = beside.report;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joined_reasons_split_outside_brackets_only() {
        let hop = format!(
            "3 {} (lift above the configured hop; max lift 0.4000 mm)",
            reason::Z_HOP
        );
        let joined = format!("hole perimeter max SDF error 0.1 mm; {hop}; tail [1; 2]");
        assert_eq!(
            split_joined(&joined),
            [
                "hole perimeter max SDF error 0.1 mm",
                hop.as_str(),
                "tail [1; 2]"
            ]
        );
    }
}
