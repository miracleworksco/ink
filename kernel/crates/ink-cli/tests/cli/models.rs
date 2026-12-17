//! Every model in examples/, demos/, benchmarks/ and tests/fixtures checks with no undeclared warning and
//! every claim holding. Declared in comment lines: `; expect-status: NAME STATUS` (holds, fails, unknown,
//! `estimate` after holds/fails) and `; expect-warning: TEXT`. `SLOW` models run via benchmarks/run.sh (INK_MODELS).

use crate::common::*;
use serde_json::Value;
use std::path::Path;

const SLOW: &[&str] = &[
    "benchmarks/01-",
    "benchmarks/02-",
    "benchmarks/06-",
    "benchmarks/07-",
    "benchmarks/10-",
    "benchmarks/11-",
    "benchmarks/18-",
    "benchmarks/19-",
    "benchmarks/20-",
    "benchmarks/22-",
    "benchmarks/26-",
    "benchmarks/32-",
    "benchmarks/33-",
    "demos/drill.ink",
    "demos/fan-120",
    "demos/isogrid-barrel.ink",
    "demos/lattice-bracket-morph.ink",
    "demos/lattice-bracket-plain.ink",
    "demos/lattice-bracket.ink",
    "demos/midsole.ink",
    "demos/speaker-grille-morph.ink",
    "examples/curves.ink",
    "examples/desk-lamp.ink",
    "examples/gyroid-heat-exchanger.ink",
    "examples/machining-access.ink",
    "examples/mould-undercut.ink",
    "examples/name-ornament.ink",
    "examples/nameplate.ink",
    "examples/print-checks.ink",
    "examples/sls-hollow.ink",
    "examples/spring-press.ink",
    "tests/fixtures/clearance-past-stuck.ink",
];
const NOT_MODELS: &[&str] = &["tests/fixtures/import-summary.ink"];

fn all_models() -> Vec<String> {
    let mut out = vec![];
    for dir in ["examples", "demos", "benchmarks", "tests/fixtures"] {
        let Ok(entries) = std::fs::read_dir(root(dir)) else { continue };
        for e in entries {
            let name = e.unwrap().file_name().to_string_lossy().into_owned();
            if name.ends_with(".ink") {
                out.push(format!("{dir}/{name}"));
            }
        }
    }
    out
}

#[test]
fn every_slow_model_named_is_there() {
    let all = all_models();
    let gone: Vec<&&str> = SLOW.iter().chain(NOT_MODELS).filter(|s| !all.iter().any(|m| m.starts_with(**s))).collect();
    assert!(gone.is_empty(), "SLOW or NOT_MODELS in models.rs names no model here: {gone:?}");
}

fn models() -> Vec<String> {
    if std::env::var("INK_MODELS").as_deref() == Ok("slow") {
        let mut out: Vec<String> = all_models().into_iter().filter(|rel| SLOW.iter().any(|s| rel.starts_with(s))).map(|rel| root(&rel)).collect();
        out.sort();
        return out;
    }
    if let Ok(list) = std::env::var("INK_MODELS") {
        return list.split_whitespace().map(|f| if Path::new(f).is_absolute() { f.to_string() } else { root(f) }).collect();
    }
    let mut out: Vec<String> = all_models().into_iter().filter(|rel| !SLOW.iter().chain(NOT_MODELS).any(|s| rel.starts_with(s))).map(|rel| root(&rel)).collect();
    out.sort();
    out
}

#[test]
fn every_model_gives_only_the_warnings_it_declares() {
    if std::env::var_os("INK_MODELS").is_some() {
        return;
    }
    let files: Vec<String> = all_models().into_iter().filter(|rel| SLOW.iter().any(|s| rel.starts_with(s))).map(|rel| root(&rel)).collect();
    if files.iter().any(|f| f.ends_with("benchmarks/33-large-stl.ink")) {
        crate::benchmarks::knob_stl();
    }
    check_models(files, 4, false, "a package this build lacks", |f| model_problems(f, ModelRule::Kernel, false));
}

#[test]
fn every_model_passes_the_model_rule() {
    let files = models();
    if files.iter().any(|f| f.ends_with("benchmarks/33-large-stl.ink")) {
        crate::benchmarks::knob_stl();
    }
    assert!(files.len() > 35 || std::env::var_os("INK_MODELS").is_some(), "found only {} models", files.len());
    check_models(files, 4, true, "a package this build lacks", |f| model_problems(f, ModelRule::Kernel, true));
}

#[test]
fn model_rule_cases() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("model_cases.json")).unwrap();
    for case in cases {
        let mut check = serde_json::json!({"ok": true, "requirements": [{"name": "fit", "own": true}]});
        if let Some(w) = case["warning"].as_str() {
            check["warnings"] = serde_json::json!([w.replace("$ROOT", ROOT)]);
        }
        let text = case["text"].as_str().unwrap_or_default();
        for (rule, name) in [(ModelRule::Kernel, "kernel"), (ModelRule::Simulation, "sim")] {
            let problems =
                check_model_answers(Path::new("example.ink"), text, rule, true, &check, || serde_json::json!({"ok": true, "requirements": case["rows"], "counts": case["counts"]}))
                    .unwrap();
            assert_eq!(problems.is_empty(), case["accept"].as_array().unwrap().iter().any(|r| r == name), "{name}: {case}: {problems:?}");
        }
    }
}
