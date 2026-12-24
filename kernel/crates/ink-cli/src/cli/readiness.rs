//! Coverage is an index of the evidence in this answer, never a release decision.
//! Each pillar has a state and a short reason. The line groups them in fixed order.
use crate::{Args, Item, J, Session, json};
use std::sync::OnceLock;

pub enum Probe<'a> {
    /// Can these parts be made by this process? Every one of them is asked.
    Making(Making<'a>),
    Fasteners,
    Attachments,
    Sourcing,
}

/// A process as the check that knows it names it, and the limits a caller sets.
#[derive(Default)]
pub struct Making<'a> {
    /// As the caller names it: `cnc-turn` asks more than `cnc`.
    pub process: &'a str,
    pub min_bend_radius: Option<f64>,
    pub max_overhang: Option<f64>,
    pub max_bridge: Option<f64>,
    pub bead_width: Option<f64>,
}

pub enum Evidence {
    Passed(J),
    Failed(J),
    Incomplete(J),
    NotApplicable,
}

type Hook = fn(Probe<'_>, &mut Session, &[Item]) -> Result<Evidence, String>;
pub(super) static PROBE: OnceLock<Hook> = OnceLock::new();

/// Install the distribution's offline checks, and its names for processes, before serving any requests.
pub fn set_readiness_probe(hook: Hook, process: Process) {
    PROBE.set(hook).expect("readiness probe already installed");
    PROCESS.set(process).expect("set with the probe");
}

/// Which of the checked processes a stated `(attr process ...)` is, if any, as the process check names it.
type Process = fn(&str) -> Option<&'static str>;
pub(super) static PROCESS: OnceLock<Process> = OnceLock::new();

/// One thing to ask of a design, the command that answers it, and why it is not named where the file gives it nothing to
/// answer.
pub(crate) struct Question {
    pub ask: &'static str,
    run: &'static str,
    without: &'static str,
}

/// The one list: `ink --help` prints it, and a proof names the rows it leaves open.
pub(crate) const QUESTIONS: [Question; 6] = [
    Question { ask: "Is it sound? Loose parts, overlaps over its motion, and its requirements", run: "ink check FILE --stage proof", without: "" },
    Question { ask: "Will its screws hold, and can a driver reach them? A proof asks this too", run: "ink verify fastener-fit FILE", without: "" },
    Question {
        ask: "Can its parts be made?",
        run: "ink verify dfm FILE --process PROCESS",
        without: "No part says how it is made: (attr process \"3d-print\"), cnc, sheet-metal or molded-plastic",
    },
    Question { ask: "Is it strong and stiff enough?", run: "ink solve FILE", without: "The file has no (study ...): ink spec --section Studies" },
    Question { ask: "Can it be put together, in some order?", run: "ink verify draft-sequence FILE", without: "" },
    Question { ask: "What must be bought and made?", run: "ink bom inspect FILE", without: "" },
];

/// What the process check says of `items`. None in an `ink` without one.
pub(crate) fn making(s: &mut Session, items: &[Item], how: Making<'_>) -> Option<Result<Evidence, String>> {
    PROBE.get().map(|probe| probe(Probe::Making(how), s, items))
}

/// `named` as the process check names it, where this `ink` has one and it knows it.
pub(crate) fn process(named: &str) -> Option<&'static str> {
    PROCESS.get().and_then(|known| known(named))
}

/// The same where the process check is not here to name it: such an `ink` takes only sheet metal and printing.
pub(super) fn named(process: &str) -> &'static str {
    self::process(process).unwrap_or(if process == "sheet-metal" { "sheet-metal" } else { "3d-print" })
}

impl Question {
    /// Its command, or why there is none here.
    pub fn answer(&self) -> Result<&'static str, String> {
        crate::help::lacking(self.run.split(' ').nth(1).expect("a command")).map_or(Ok(self.run), Err)
    }
}

/// The questions a proof left open, each with the command to run or why none is named.
fn not_checked(file: &str, checks: &J) -> J {
    let screws = &checks["fasteners"];
    let joined = checks["bom"]["instances"].as_u64().is_none_or(|n| n > 1);
    let mut open = Vec::new();
    for q in QUESTIONS.iter().skip(1).filter(|q| joined || !q.run.contains("draft-sequence")) {
        if q.run.contains("fastener-fit") {
            if screws["screws"].is_number() {
                continue;
            }
            if screws["reason"] == "no_checks_declared" {
                if joined {
                    open.push(json!({"ask":"How are the parts held together?",
                        "why_not":"Ink found no fastener it could measure. If screws hold these parts, declare their dimensions or use catalog screws."}));
                }
                continue;
            }
        }
        let mut silent = J::Null;
        let mut runs = match q.answer() {
            Ok(run) => vec![run.replace("FILE", file)],
            Err(why) => {
                open.push(json!({"ask":q.ask, "why_not":why}));
                continue;
            }
        };
        if q.run.contains("PROCESS") && checks["bom"]["made_by"].is_null() || q.run.contains("solve") && checks["load"]["studies"].is_null() {
            open.push(json!({"ask":q.ask, "why_not":"The proof stopped before it read this"}));
            continue;
        } else if q.run.contains("PROCESS") {
            let made = checks["bom"]["made_by"].as_array().into_iter().flatten().filter_map(J::as_str);
            runs = made.map(|p| runs[0].replace("PROCESS", p)).collect();
            silent = checks["bom"]["no_process"].clone();
        } else if q.run.contains("solve") && checks["load"]["studies"] == 0 {
            runs.clear();
        }
        if runs.is_empty() {
            open.push(json!({"ask":q.ask, "why_not":q.without}));
            continue;
        }
        open.extend(runs.into_iter().map(|run| json!({"ask":q.ask, "run":run})));
        let silent: Vec<&str> = silent.as_array().into_iter().flatten().filter_map(J::as_str).collect();
        if !silent.is_empty() {
            let more = if silent.len() > 4 { format!(" and {} more", silent.len() - 4) } else { String::new() };
            let named = silent.iter().take(4).copied().collect::<Vec<_>>().join(", ");
            open.push(json!({"ask":q.ask, "why_not":format!("Not asked of {named}{more}: no process given, by (attr process ...)")}));
        }
    }
    J::Array(open)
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
    for check in ["requirements", "fasteners"] {
        if let Some(b) = blocked(check) {
            let state = if b["reason"] == "failed" { "failed" } else { "incomplete" };
            let name = b["subject"][0].as_str().map(|s| format!(" ({s})")).unwrap_or_default();
            groups.push(format!("{state}: {check}{name}"));
        }
    }
    for state in ["passed", "failed", "incomplete", "warning", "not_run", "not_applicable"] {
        let names: Vec<_> = PILLARS.into_iter().filter(|p| coverage[*p]["state"] == state).collect();
        if !names.is_empty() {
            groups.push(format!("{}: {}", state.replace('_', " "), names.join(", ")));
        }
    }
    summary["coverage"] = coverage;
    summary["coverage_line"] = json!(groups.join(" | "));
    if a.get("stage") == Some("proof") {
        summary["not_checked"] = not_checked(a.file.as_deref().unwrap_or("FILE"), checks);
    }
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
