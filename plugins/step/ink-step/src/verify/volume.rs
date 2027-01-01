//! Compare the STEP readback with the full interval from Ink. Both endpoints must
//! fit: containing the STEP or having a small half-width alone is insufficient.

use std::path::Path;

use serde_json::{Value, json};

use super::VerifyOptions;
use crate::ink_cli::{InkCtx, InkMassInfo, ink_mass};
use crate::math::round4;

pub(super) struct Volume {
    step: f64,
    ink: InkMassInfo,
    diff: f64,
    tol: f64,
    bounded: Option<bool>,
}

impl Volume {
    fn compare(step: f64, ink: InkMassInfo, tol: f64) -> Self {
        let difference = |v: f64| 100.0 * ((step - v).abs() / step.abs().max(v.abs()).max(f64::MIN_POSITIVE));
        let diff = difference(ink.volume_mm3);
        let bounded = ink.vol_min_mm3.zip(ink.vol_max_mm3).and_then(|(lo, hi)| {
            if !(lo <= ink.volume_mm3 && ink.volume_mm3 <= hi) {
                return None;
            }
            // Relative error decreases up to the file volume and increases after it.
            if difference(lo).max(difference(hi)) <= tol {
                Some(true)
            } else if difference(step.clamp(lo, hi)) > tol {
                Some(false)
            } else {
                None
            }
        });
        Self { step, ink, diff, tol, bounded }
    }

    pub(super) fn failed(&self) -> bool {
        self.bounded != Some(true)
    }

    pub(super) fn reason(&self) -> String {
        if self.bounded.is_none() {
            return format!("Volume inconclusive: Ink could not verify the {}% tolerance against STEP ({:.6} mm³)", self.tol, self.step);
        }
        format!("Volume mismatch: STEP {:.6} mm³ vs Ink {:.6} mm³ ({:.5}% > {}%)", self.step, self.ink.volume_mm3, self.diff, self.tol)
    }

    pub(super) fn report(&self) -> Value {
        let mut report = json!({
            "step_mm3": round4(self.step),
            "step_readback_mm3": self.step,
            "ink_mm3": round4(self.ink.volume_mm3),
            "ink_estimate_mm3": self.ink.volume_mm3,
            "ink_bounds_mm3": self.ink.vol_min_mm3.zip(self.ink.vol_max_mm3),
            "rel_diff_pct": self.diff,
            "status": match self.bounded { Some(true) => "bounded", Some(false) => "mismatch", None => "inconclusive" },
            "passed": self.bounded,
        });
        if self.ink.field_only {
            report["note"] = json!("The bounds apply only to the field Ink drew. Source geometry is uncertain.");
        }
        report
    }
}

pub(super) fn run_ink_mass_adaptive(ctx: &InkCtx, ink_path: &Path, step: f64, diag: f64, opts: &VerifyOptions, initial: Option<InkMassInfo>) -> Result<Volume, String> {
    let read = |res, volume_only| ink_mass(ctx, ink_path, res, opts.target.as_deref(), &opts.params, volume_only);
    let mut volume = Volume::compare(
        step,
        match initial {
            Some(v) => v,
            None => read(opts.mass_res_mm, false)?,
        },
        opts.vol_tol_pct,
    );
    let mut res = opts.mass_res_mm.unwrap_or_else(|| (diag / 32.0).clamp(0.1, 4.0));
    // A thin belt can already have been sampled much finer than the default.
    // Skip coarser requests, still requiring bounds and trying the last grid.
    let sampled = volume.ink.sampled_res_mm.unwrap_or(f64::INFINITY);
    for round in 1..=9 {
        if volume.bounded.is_some() {
            break;
        }
        let (Some(lo), Some(hi)) = (volume.ink.vol_min_mm3, volume.ink.vol_max_mm3) else { break };
        // Reuse the last whole-body result when first asking for a
        // partition. On a long wire the same grid suffices once split.
        let partition = round >= 8;
        res *= match round {
            8 => 1.0,
            9 => 0.25,
            _ => 0.5,
        };
        if res > sampled && round < 6 {
            continue;
        }
        let finer = Volume::compare(step, read(Some(res), partition)?, opts.vol_tol_pct);
        if finer.bounded.is_some() || finer.ink.vol_min_mm3.zip(finer.ink.vol_max_mm3).is_some_and(|(l, h)| h - l < hi - lo) {
            volume = finer;
        }
    }
    Ok(volume)
}

#[test]
fn a_volume_ink_is_unsure_of_settles_nothing() {
    let unsure = InkMassInfo { volume_mm3: 9785.0, vol_min_mm3: Some(9413.0), vol_max_mm3: Some(10157.0), sampled_res_mm: None, field_only: false };
    let volume = Volume::compare(9804.1, unsure, 0.5);
    assert!(volume.failed());
    assert_eq!(volume.report()["status"], "inconclusive");
    assert!(volume.report()["passed"].is_null());
    let missing = InkMassInfo { volume_mm3: 100., vol_min_mm3: None, vol_max_mm3: None, sampled_res_mm: None, field_only: false };
    assert_eq!(Volume::compare(100., missing, 0.5).bounded, None);
    let check = |lo, hi| Volume::compare(100., InkMassInfo { volume_mm3: lo, vol_min_mm3: Some(lo), vol_max_mm3: Some(hi), sampled_res_mm: None, field_only: false }, 0.5).bounded;
    assert_eq!(check(100., 100.9), None);
    assert_eq!(check(99.5, 100.5), Some(true));
    assert_eq!(check(99., 99.49), Some(false));
    assert_eq!(check(100.51, 102.), Some(false));
}
