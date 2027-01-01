//! One pose's proof: the approach and swing sweeps folded into a single verdict.

use super::ToolAccessStage;
use crate::types::SweptResult;
use ink_core::V3;

/// One pose's proof.
pub(super) struct Attempt {
    pub(super) passed: bool,
    pub(super) stage_failed: Option<ToolAccessStage>,
    pub(super) clock_deg: f64,
    pub(super) tilt_deg: f64,
    pub(super) flipped: bool,
    pub(super) certified_approach_mm: f64,
    pub(super) certified_swing_deg: f64,
    pub(super) min_gap_mm: Option<f64>,
    pub(super) blocked_by: Option<String>,
    pub(super) witness_point: Option<V3>,
    /// The arc(s) folded in, for the report.
    pub(super) arcs: String,
    pub(super) detail: String,
}

impl Attempt {
    pub(super) fn clear(clock_deg: f64, tilt_deg: f64, flipped: bool) -> Self {
        Self {
            passed: true,
            stage_failed: None,
            clock_deg,
            tilt_deg,
            flipped,
            certified_approach_mm: f64::INFINITY,
            certified_swing_deg: 0.0,
            min_gap_mm: None,
            blocked_by: None,
            witness_point: None,
            arcs: String::new(),
            detail: String::new(),
        }
    }

    /// Fold a sweep in.
    fn fold(&mut self, swept: &SweptResult, stage: ToolAccessStage) {
        if swept.passed {
            self.min_gap_mm = match (self.min_gap_mm, swept.min_gap_mm) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
        } else {
            self.passed = false;
            self.stage_failed = Some(stage);
            if swept.status == "blocked" {
                self.min_gap_mm = swept.min_gap_mm;
                self.blocked_by.clone_from(&swept.blocked_by);
                self.witness_point = swept.witness_point;
            } else {
                self.min_gap_mm = None;
                self.blocked_by = None;
                self.witness_point = None;
            }
            self.detail = match (&swept.blocked_by, swept.status.as_str()) {
                (Some(by), "blocked") => format!("is blocked by '{by}'"),
                (Some(by), _) => format!("could not be proven clear of '{by}' ({})", swept.reason),
                (None, _) => format!("could not be proven: {}", swept.reason),
            };
        }
    }

    /// The tool, `travel` along its approach, was found overlapping `by` at point `at`.
    pub(super) fn overlaps(&mut self, by: &str, at: V3, travel: f64, total: f64, clearance: f64) {
        self.passed = false;
        self.stage_failed = Some(ToolAccessStage::Approach);
        self.certified_approach_mm = 0.0;
        self.min_gap_mm = Some(clearance);
        self.blocked_by = Some(by.to_string());
        self.witness_point = Some(at);
        self.detail = if travel == 0.0 {
            format!("is blocked by '{by}' where the tool stands")
        } else {
            format!("is blocked by '{by}' within {travel:.1} of {total:.1} mm (found by sampling: the way up to it is not proven)")
        };
    }

    pub(super) fn approach(&mut self, swept: &SweptResult) {
        self.certified_approach_mm = self.certified_approach_mm.min(swept.certified_travel_mm);
        self.fold(swept, ToolAccessStage::Approach);
        if !swept.passed {
            self.detail += &format!(" after {:.2} of {:.2} mm", swept.certified_travel_mm, swept.total_travel_mm);
        }
    }

    pub(super) fn swing(&mut self, swept: &SweptResult, sign: f64, swing_deg: f64) {
        // The stroke's travel counts the swing first, in degrees.
        self.certified_swing_deg = swept.certified_travel_mm.min(swing_deg);
        self.fold(swept, ToolAccessStage::Swing);
        let arc = if sign > 0.0 { "counter-clockwise" } else { "clockwise" };
        if swept.passed {
            self.arcs = if self.arcs.is_empty() || self.arcs == arc { arc.to_string() } else { "both ways".to_string() };
        } else {
            self.detail += &if swept.certified_travel_mm < swing_deg {
                format!(" after {:.2} of {swing_deg} deg {arc}", swept.certified_travel_mm)
            } else {
                " when it comes off to take the next bite".to_string()
            };
        }
    }

    /// Whether this failure got further than `other` (a pass beats everything).
    pub(super) fn beats(&self, other: &Self) -> bool {
        let rank = |a: &Self| match (a.passed, a.stage_failed) {
            (true, _) => (2, 0.0),
            (_, Some(ToolAccessStage::Swing)) => (1, a.certified_swing_deg),
            _ => (0, a.certified_approach_mm),
        };
        let (mine, theirs) = (rank(self), rank(other));
        mine.0 > theirs.0 || (mine.0 == theirs.0 && mine.1 > theirs.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unresolved_sweep_omits_blocker_and_witness_fields() {
        let mut attempt = Attempt::clear(0.0, 0.0, false);
        let unresolved = SweptResult {
            passed: false,
            status: "unresolved".into(),
            reason: "evaluation budget ran out".into(),
            moving: vec!["tool".into()],
            placed: vec!["housing".into()],
            blocked_by: Some("housing".into()),
            min_gap_mm: None,
            failure_t_mm: None,
            witness_point: None,
            certified_travel_mm: 2.0,
            total_travel_mm: 10.0,
            n_evals: 100,
            wall_ms: 1.0,
        };
        attempt.approach(&unresolved);
        assert!(!attempt.passed);
        assert_eq!(attempt.blocked_by, None);
        assert_eq!(attempt.witness_point, None);
        assert_eq!(attempt.min_gap_mm, None);
        assert!(attempt.detail.contains("housing"), "{}", attempt.detail);
        assert!(attempt.detail.contains("could not be proven"), "{}", attempt.detail);
    }
}
