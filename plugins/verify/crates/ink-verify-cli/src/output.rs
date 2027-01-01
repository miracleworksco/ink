//! Output: one JSON document or human text, number formatting, and HTML/SVG report files.

use crate::V3;
use crate::args::Args;
use crate::paths::write_outputs_atomically;
use ink_verify::manifest::VerifyReport;
use ink_verify::report::{render_html_report, render_sim_overlay_json, render_svg_overlay};
use ink_verify::{AssemblyScene, CheckVerdict};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Write `text` to stdout. A reader that closes early (e.g. `ink verify ... | head`) stops
/// writing quietly without panicking on `BrokenPipe`, keeping the caller's exit code.
pub fn write_stdout(text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(format!("cannot write to stdout: {e}")),
    }
}

pub struct Out {
    pub spring: Arc<std::sync::OnceLock<String>>,
    pub json: bool,
    pub quiet: bool,
    pub not_laid: Arc<Mutex<Vec<ink_lang::NotLaid>>>,
}

impl Out {
    /// Emit the command's result: one JSON document, or human text (unless quiet).
    pub fn emit(&self, cmd: &str, verdict: impl Into<CheckVerdict>, body: Value, human: impl FnOnce() -> String) -> Result<CheckVerdict, String> {
        let said = verdict.into();
        // (What was asked without a wire is no pass.)
        let verdict = if said != CheckVerdict::Failed && !self.not_laid.lock().unwrap().is_empty() { CheckVerdict::Incomplete } else { said };
        if self.json {
            // `passed` is null where nothing was asked: no reader takes that for a pass, nor for a fault.
            let mut doc = json!({ "command": cmd, "passed": verdict.passed(), "verdict": verdict });
            if let Some(why) = self.spring.get() {
                doc["spring_motion"] = json!(why);
            }
            if let (Value::Object(d), Value::Object(b)) = (&mut doc, body) {
                for (k, v) in b {
                    if k == "verdict" && verdict == CheckVerdict::Passed && v == "passed_on_estimates" {
                        d.insert(k, v);
                    } else {
                        d.entry(k).or_insert(v);
                    }
                }
            }
            self.unlaid_in(&mut doc);
            let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
            write_stdout(&format!("{text}\n"))?;
        } else if !self.quiet {
            if let Some(why) = self.spring.get() {
                write_stdout(&format!("{why}\n"))?;
            }
            write_stdout(&format!(
                "{}{}{}\n",
                self.without().map_or(String::new(), |note| format!("{}{note}\n", if verdict == said { "" } else { "INCOMPLETE: " })),
                human().trim_end(),
                self.unlaid()
            ))?;
        }
        Ok(verdict)
    }

    /// How many wires do not lie, which this answer is then without.
    fn without(&self) -> Option<String> {
        ink_lang::not_laid_note(&self.not_laid.lock().unwrap())
    }

    pub fn unlaid_in(&self, doc: &mut Value) {
        if let Some(note) = self.without() {
            doc["not_laid_note"] = json!(note);
            doc["not_laid"] = json!(self.not_laid.lock().unwrap().iter().map(ToString::to_string).collect::<Vec<_>>());
        }
    }

    /// The wires that do not lie, a line each, and why.
    pub fn unlaid(&self) -> String {
        self.not_laid.lock().unwrap().iter().map(|w| format!("\n  {w}")).collect()
    }

    /// The same of a check, with what it did not ask, each said with what to give for it: under its answer, and as `not_checked`,
    /// which is there and empty where nothing was left out.
    pub fn emit_open(&self, cmd: &str, verdict: impl Into<CheckVerdict>, not_checked: &[String], body: Value, human: impl FnOnce() -> String) -> Result<CheckVerdict, String> {
        let body = with(body, json!({ "not_checked": not_checked }));
        self.emit(cmd, verdict, body, || not_checked.iter().fold(human().trim_end().to_string(), |s, what| s + "\n  not checked: " + what))
    }
}

pub fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

pub fn with(mut v: Value, extra: Value) -> Value {
    if let (Value::Object(m), Value::Object(e)) = (&mut v, extra) {
        m.extend(e);
    }
    v
}

pub fn verdict(passed: impl Into<CheckVerdict>) -> &'static str {
    match passed.into() {
        CheckVerdict::Passed => "PASS",
        CheckVerdict::Failed => "FAIL",
        other => other.word(),
    }
}

pub fn mm(v: f64) -> String {
    if v.is_finite() { format!("{v:+.4} mm") } else { "none in range".into() }
}

pub fn opt_mm(v: Option<f64>) -> String {
    v.map_or_else(|| "—".into(), mm)
}

pub fn v3s(p: Option<V3>) -> String {
    p.map_or_else(|| "—".into(), |p| format!("({:.3}, {:.3}, {:.3})", p[0], p[1], p[2]))
}

fn write_report(path: &str, input_paths: &[&Path], scene: &AssemblyScene, report: &VerifyReport) -> Result<(), String> {
    let p = Path::new(path);
    let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "html" | "htm" | "svg" | "json") {
        return Err(format!("--report path '{path}' must end with .html, .htm, .svg, or .json"));
    }
    let is_svg = ext == "svg";
    if is_svg && report.interfere.is_none() && report.wall_results.is_empty() {
        return Err("--report .svg only draws clashes and walls; use .html or .json for other reports".into());
    }
    let content = if ext == "json" {
        render_sim_overlay_json(scene, report)
    } else if is_svg {
        render_svg_overlay(scene, report.interfere.as_ref(), &report.wall_results)
    } else {
        render_html_report(scene, report)
    };
    write_outputs_atomically(input_paths, &[(p, content.as_str())]).map_err(|e| format!("--report: {e}"))
}

pub fn blank_report(scene: &AssemblyScene, passed: bool, problems: Vec<String>, ms: f64) -> VerifyReport {
    VerifyReport { passed, verdict: passed.into(), assembly: scene.source.clone(), interfere: None, sequence_result: None, wall_results: Vec::new(), problems, total_wall_ms: ms }
}

/// Write `--report` if requested; returns the JSON fields to merge (`{"report": path, "files": {"report": path}}` or `{}`).
pub fn maybe_report(args: &Args, input_paths: &[&Path], scene: &AssemblyScene, report: impl FnOnce() -> VerifyReport) -> Result<Value, String> {
    match args.one("report")? {
        Some(path) => {
            write_report(path, input_paths, scene, &report())?;
            Ok(json!({ "report": path, "files": { "report": path } }))
        }
        None => Ok(json!({})),
    }
}

pub fn report_line(extra: &Value) -> String {
    extra.get("report").and_then(Value::as_str).map(|p| format!("\nReport: {p}")).unwrap_or_default()
}
