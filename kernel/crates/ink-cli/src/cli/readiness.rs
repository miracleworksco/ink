//! Coverage is an index of the evidence in this answer, never a release decision.
//! Each pillar has a state and a short reason. The line groups them in fixed order.
use crate::{Args, Item, J, Session, json};
use std::sync::OnceLock;

pub enum Probe {
    Attachments,
    Sourcing,
}

pub enum Evidence {
    Passed(J),
    Failed(J),
    Incomplete(J),
    NotApplicable,
}

type Hook = fn(Probe, &mut Session, &[Item]) -> Result<Evidence, String>;
pub(super) static PROBE: OnceLock<Hook> = OnceLock::new();

/// Install the distribution's offline checks before serving any requests.
pub fn set_readiness_probe(hook: Hook) {
    PROBE.set(hook).expect("readiness probe already installed");
}

const PILLARS: [&str; 5] = ["clearance", "contacts", "attachments", "manufacturing", "sourcing"];

pub(super) fn summarize(a: &Args, out: &J, summary: &mut J) {
    let edit = a.get("stage") == Some("edit");
    let checks = &out["checks"];
    let blocked = |name: &str| summary["blockers"].as_array().into_iter().flatten().filter(|b| b["check"] == name).min_by_key(|b| b["reason"] != "failed");
    let mut coverage = json!({});
    for pillar in PILLARS {
        let name = match pillar {
            "contacts" => "clearance",
            "manufacturing" => "dfm",
            _ => pillar,
        };
        let row = &checks[name];
        let reason = row["reason"].as_str();
        let (state, why) = match row["verdict"].as_str() {
            // A part nothing holds is no attachment, whether or not the probe ran.
            _ if pillar == "attachments" && checks["connectivity"]["verdict"] == "failed" => ("failed", "loose_parts"),
            Some("failed") => ("failed", reason.unwrap_or("check_failed")),
            Some("stopped") => ("incomplete", "stopped"),
            Some("unknown") => ("incomplete", reason.unwrap_or("unproved")),
            Some("passed") => {
                if let Some(b) = blocked(name) {
                    ("incomplete", b["reason"].as_str().unwrap_or("unproved"))
                } else if pillar == "contacts" {
                    ("passed", "contact_policy_applied")
                } else if pillar == "clearance" {
                    ("passed", if checks[name]["verification_scope"]["t_span"].is_array() { "motion_sweep" } else { "single_pose" })
                } else {
                    ("passed", reason.unwrap_or("checked"))
                }
            }
            _ if name == "clearance" && checks["bom"]["instances"].as_u64().is_some_and(|n| n < 2) => ("not_applicable", "no_pairs"),
            _ if reason == Some("no_checks_declared") => ("not_applicable", "no_checks_declared"),
            _ if reason.is_some() => ("not_run", reason.unwrap()),
            _ if name == "dfm" && out["press_brake"].is_object() => match blocked("press_brake") {
                Some(b) if b["reason"] == "failed" => ("failed", "press_brake"),
                Some(_) => ("incomplete", "press_brake"),
                None => ("passed", "press_brake"),
            },
            _ if blocked(name).is_some() => ("not_run", "not_reached"),
            _ if edit => ("not_run", "edit_stage"),
            _ => ("not_run", "not_requested"),
        };
        coverage[pillar] = json!({"state":state,"reason":why});
        if pillar == "manufacturing" && state == "not_run" && why == "no_native_sheet" {
            coverage[pillar]["hint"] = json!("Use (sheet-folded ...) or run ink verify dfm <file.ink> --process sheet-metal");
        }
    }
    let mut groups = Vec::new();
    // A design can pass the collision check yet violate its own stated clearance.
    if let Some(b) = blocked("requirements") {
        let state = if b["reason"] == "failed" { "failed" } else { "incomplete" };
        let name = b["subject"][0].as_str().map(|s| format!(" ({s})")).unwrap_or_default();
        groups.push(format!("{state}: requirements{name}"));
    }
    for state in ["passed", "failed", "incomplete", "warning", "not_run", "not_applicable"] {
        let names: Vec<_> = PILLARS.into_iter().filter(|p| coverage[*p]["state"] == state).collect();
        if !names.is_empty() {
            groups.push(format!("{}: {}", state.replace('_', " "), names.join(", ")));
        }
    }
    summary["coverage"] = coverage;
    summary["coverage_line"] = json!(groups.join(" | "));
}

#[test]
fn only_skipped_native_sheet_checks_suggest_dfm() {
    let args = Args::parse(&["check".into()]);
    let manufacturing = |verdict: &str, reason: &str| {
        let mut summary = json!({});
        let out = json!({"checks":{"dfm":{"verdict":verdict,"reason":reason}}});
        summarize(&args, &out, &mut summary);
        summary["coverage"]["manufacturing"].take()
    };
    let row = manufacturing("skipped", "no_native_sheet");
    assert_eq!(row["state"], "not_run");
    assert_eq!(row["reason"], "no_native_sheet");
    assert!(row["hint"].as_str().unwrap().contains("ink verify dfm <file.ink> --process sheet-metal"));
    assert_eq!(manufacturing("skipped", "not_installed"), json!({"state":"not_run","reason":"not_installed"}));
    for verdict in ["passed", "failed"] {
        assert_eq!(manufacturing(verdict, "checked"), json!({"state":verdict,"reason":"checked"}));
    }
}
