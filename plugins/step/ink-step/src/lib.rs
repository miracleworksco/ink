//! Pure-Rust SolidCore STEP interop plugin for Ink.
//!
//! Exit codes:
//!   0: ok / verified PASS
//!   1: geometric verification FAIL / refused unsupported geometry / needs agent fallback
//!   2: tool / usage / input error

#![allow(clippy::collapsible_if)]

mod brep_ops;
mod bvh;
mod class2;
mod export;
mod frames;
mod import;
mod ink_cli;
mod ink_eval;
mod jobs;
mod kept;
mod math;
mod opening;
mod region;
mod rounding;
mod sources;
mod step_io;
mod sweep;
mod timing;
mod verify;

/// The kernel's own reader of `(attr threads ...)` (`ink-lang/src/threads.rs`), compiled here
/// from its source: STEP links no other area, and reads a body's threads exactly as Ink does
/// (what Ink warns of at load, STEP refuses to export).
#[path = "../../../../kernel/crates/ink-lang/src/threads.rs"]
pub mod threads;

/// An attribute's value as [`threads`] reads it: text, a vec, or another kind it refuses.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Str(String),
    Vec(std::sync::Arc<Vec<Value>>),
    /// Neither, by its kind's name.
    Other(&'static str),
}

impl Value {
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Str(_) => "string",
            Value::Vec(_) => "vec",
            Value::Other(kind) => kind,
        }
    }
}

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value as Json, json};

use crate::export::{ExportOptions, export_step, verify_assembly, verify_with_threads};
use crate::import::{ImportOptions, import_step};
use crate::ink_cli::InkCtx;
use crate::ink_eval::implicit_target;
use crate::step_io::StepReadError;
use crate::verify::{VerifyOptions, inspect_step_json, verify_step_ink};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const EMBEDDED_GUIDE: &str = include_str!("../../GUIDE.md");
// Match ink-cli for recursive Ink calls, including speculative source walks
// of models whose final solids come entirely from the kernel.
const REPLAY_STACK: usize = 256 << 20;

fn emit(payload: &Json, code: u8) -> i32 {
    println!("{}", serde_json::to_string_pretty(payload).unwrap_or_else(|_| "{}".to_string()));
    i32::from(code)
}

/// A source tree can be the checkout itself, or its `ink` subdirectory.
fn source_roots(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    path.ancestors().flat_map(|dir| [dir.to_path_buf(), dir.join("ink")]).filter(|root| root.join("plugins/step").is_dir())
}

fn find_guide_text() -> String {
    if let Ok(exe) = env::current_exe() {
        let exe_dir = exe.parent().unwrap_or_else(|| Path::new("."));
        // Installed plugin layout: <plugins>/step/bin/ink-step -> <plugins>/step/GUIDE.md
        let sibling = exe_dir.join("../GUIDE.md");
        if sibling.is_file() {
            if let Ok(s) = fs::read_to_string(&sibling) {
                return s;
            }
        }
        for root in source_roots(&exe) {
            let cand = root.join("plugins/step/GUIDE.md");
            if cand.is_file() {
                if let Ok(s) = fs::read_to_string(&cand) {
                    return s;
                }
            }
        }
    }
    EMBEDDED_GUIDE.to_string()
}

/// Accept explicit SolidCore selections from existing callers, before or after the action.
fn cli_args(raw: &[String]) -> Result<Vec<String>, String> {
    let mut args = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if is_flag(&raw[i], "--backend") {
            let value = take_opt_val(raw, &mut i, "--backend")?;
            if value.eq_ignore_ascii_case("occt") {
                return Err("The legacy OCCT export backend was removed. Rust SolidCore is the STEP exporter. Omit --backend.".into());
            }
            if !value.eq_ignore_ascii_case("solidcore") {
                return Err(format!("unknown --backend '{value}' (expected 'solidcore')"));
            }
        } else {
            args.push(raw[i].clone());
            i += 1;
        }
    }
    Ok(args)
}

fn help_payload() -> Json {
    json!({
        "ok": true,
        "command": "ink step",
        "version": VERSION,
        "backend": "solidcore",
        "backends": ["solidcore"],
        "actions": {
            "verify": "ink step verify MODEL.ink REF.step [--target NAME] [--t T] [--tol 0.05] [--vol-tol 0.5] [--require-analytic] [--freeform] [--threads refuse|tap-drill|nominal]",
            "inspect": "ink step inspect REF.step [--deflection 0.02]",
            "import": "ink step import REF.step [OUT.ink] [--assembly | --solid N] [--no-frames] [--tol 0.05]",
            "export": "ink step export MODEL.ink [OUT.step | --out OUT.step] [--target NAME] [--t T] [--schema AP214IS|AP242DIS|AP203] [--threads refuse|tap-drill|nominal] [--freeform]",
            "guide": "ink step guide (or `ink spec --section STEP`)",
        },
    })
}

/// `--t T`: the moment (s) a model that reads `t` is exported or verified at, as the kernel's
/// `--t` (default 0); carried as the param `t=T`.
fn moment_param(v: &str) -> Result<String, String> {
    let t = v.trim().strip_suffix('s').unwrap_or(v.trim());
    match t.parse::<f64>() {
        Ok(f) if f.is_finite() => Ok(format!("t={f}")),
        _ => Err(format!("--t expects a moment, a finite number of seconds, got '{v}'")),
    }
}

fn take_opt_val(args: &[String], i: &mut usize, flag: &str) -> Result<String, String> {
    if let Some(eq) = args[*i].strip_prefix(&format!("{flag}=")) {
        *i += 1;
        return Ok(eq.to_string());
    }
    if *i + 1 >= args.len() {
        return Err(format!("{flag} requires a value"));
    }
    let v = args[*i + 1].clone();
    *i += 2;
    Ok(v)
}

fn parse_pos_f64(flag: &str, s: &str) -> Result<f64, String> {
    let v = s.parse::<f64>().map_err(|_| format!("invalid float for {flag}: '{s}'"))?;
    if !v.is_finite() || v <= 0.0 {
        return Err(format!("{flag} must be a positive finite number, got '{s}'"));
    }
    Ok(v)
}

fn parse_usize(flag: &str, s: &str) -> Result<usize, String> {
    s.parse::<usize>().map_err(|_| format!("invalid integer for {flag}: '{s}'"))
}

fn parse_pos_usize(flag: &str, s: &str) -> Result<usize, String> {
    let v = parse_usize(flag, s)?;
    if v == 0 {
        return Err(format!("{flag} must be >= 1, got '{s}'"));
    }
    Ok(v)
}

fn parse_u64(flag: &str, s: &str) -> Result<u64, String> {
    s.parse::<u64>().map_err(|_| format!("invalid integer for {flag}: '{s}'"))
}

fn take_f64(args: &[String], i: &mut usize, flag: &str) -> Result<f64, String> {
    parse_pos_f64(flag, &take_opt_val(args, i, flag)?)
}

fn take_pos_usize(args: &[String], i: &mut usize, flag: &str) -> Result<usize, String> {
    parse_pos_usize(flag, &take_opt_val(args, i, flag)?)
}

fn is_flag(arg: &str, name: &str) -> bool {
    arg == name || arg.starts_with(&format!("{name}="))
}

fn run_verify(args: &[String]) -> Result<(Json, u8), String> {
    let mut pos: Vec<String> = Vec::new();
    let mut opts = VerifyOptions::default();
    let mut threads: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--json" {
            i += 1;
        } else if a == "-h" || a == "--help" {
            return Ok((help_payload(), 0));
        } else if is_flag(a, "--solid") {
            opts.solid = Some(parse_usize("--solid", &take_opt_val(args, &mut i, "--solid")?)?);
        } else if is_flag(a, "--target") {
            opts.target = Some(take_opt_val(args, &mut i, "--target")?);
        } else if is_flag(a, "--threads") {
            let v = take_opt_val(args, &mut i, "--threads")?;
            if !matches!(v.as_str(), "tap-drill" | "nominal" | "refuse") {
                return Err(format!("--threads must be refuse, tap-drill or nominal, not {v}"));
            }
            threads = (v != "refuse").then_some(v);
        } else if is_flag(a, "--param") {
            opts.params.push(take_opt_val(args, &mut i, "--param")?);
        } else if is_flag(a, "--t") {
            opts.params.push(moment_param(&take_opt_val(args, &mut i, "--t")?)?);
        } else if is_flag(a, "--tol") {
            opts.tol_mm = take_f64(args, &mut i, "--tol")?;
        } else if is_flag(a, "--vol-tol") {
            opts.vol_tol_pct = take_f64(args, &mut i, "--vol-tol")?;
        } else if is_flag(a, "--samples") {
            opts.samples = take_pos_usize(args, &mut i, "--samples")?;
        } else if is_flag(a, "--per-face-min") {
            opts.per_face_min = take_pos_usize(args, &mut i, "--per-face-min")?;
        } else if is_flag(a, "--res") {
            opts.mesh_res_mm = Some(take_f64(args, &mut i, "--res")?);
        } else if is_flag(a, "--mass-res") {
            opts.mass_res_mm = Some(take_f64(args, &mut i, "--mass-res")?);
        } else if a == "--require-analytic" {
            opts.require_analytic = true;
            i += 1;
        } else if a == "--freeform" {
            opts.freeform = true;
            i += 1;
        } else if a == "--allow-untessellated" {
            opts.allow_untessellated = true;
            i += 1;
        } else if is_flag(a, "--seed") {
            opts.seed = parse_u64("--seed", &take_opt_val(args, &mut i, "--seed")?)?;
        } else if a.starts_with('-') {
            return Err(format!("unknown option for verify: {a}"));
        } else {
            pos.push(a.clone());
            i += 1;
        }
    }
    if pos.len() != 2 {
        return Err("usage: ink step verify MODEL.ink REF.step [--solid N] [--target NAME] [--tol MM]".to_string());
    }
    let (model, step) = (Path::new(&pos[0]), Path::new(&pos[1]));
    let implicit = opts.target.is_none();
    if implicit {
        opts.target = implicit_target(model, &opts.params, None, true)?;
    }
    // Resolve target cardinality before tessellation, mass, mesh and field sampling. A
    // selected body (including a single-instance assembly) keeps the single-target gates.
    let bounds = ink_cli::run_ink(&InkCtx::default(), "bounds", model, &ink_cli::common_args(opts.target.as_deref(), &opts.params))?;
    if implicit
        && opts.target.is_some()
        && opts.solid.is_none()
        && let Some(rows) = bounds["targets"].as_array().filter(|rows| rows.len() > 1)
    {
        let targets = rows.iter().map(|row| row["target"].as_str().ok_or("ink bounds: missing instance path")).collect::<Result<Vec<_>, _>>()?;
        let report = verify_assembly(model, step, threads.as_deref().unwrap_or("refuse"), &opts, &targets)?;
        let code = u8::from(report["ok"] != true);
        return Ok((report, code));
    }
    ink_cli::pick_single_target(&bounds, "targets", "bounds")?;
    // Fitted evidence is held to the fitted cap, as `export --freeform` certified it.
    if opts.freeform {
        opts.tol_mm = opts.tol_mm.min(crate::verify::FREEFORM_TOL_MM);
    }
    let res = match &threads {
        Some(mode) => verify_with_threads(model, step, mode, &opts).map_err(StepReadError::Failed),
        None => verify_step_ink(&InkCtx::default(), model, step, &opts),
    };
    match res {
        Ok(res) => {
            let code = if res["ok"].as_bool().unwrap_or(false) { 0 } else { 1 };
            Ok((res, code))
        }
        Err(StepReadError::Failed(e)) => Err(e),
    }
}

fn run_inspect(args: &[String]) -> Result<(Json, u8), String> {
    let mut pos: Vec<String> = Vec::new();
    let mut deflection = 0.02_f64;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--json" {
            i += 1;
        } else if a == "-h" || a == "--help" {
            return Ok((help_payload(), 0));
        } else if is_flag(a, "--deflection") {
            deflection = take_f64(args, &mut i, "--deflection")?;
        } else if a.starts_with('-') {
            return Err(format!("unknown option for inspect: {a}"));
        } else {
            pos.push(a.clone());
            i += 1;
        }
    }
    if pos.len() != 1 {
        return Err("usage: ink step inspect REF.step [--deflection MM]".to_string());
    }
    match inspect_step_json(Path::new(&pos[0]), deflection) {
        Ok(res) => Ok((res, 0)),
        Err(StepReadError::Failed(e)) => Err(e),
    }
}

fn run_import(args: &[String]) -> Result<(Json, u8), String> {
    let mut pos: Vec<String> = Vec::new();
    let mut opts = ImportOptions::default();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--json" {
            i += 1;
        } else if a == "-h" || a == "--help" {
            return Ok((help_payload(), 0));
        } else if is_flag(a, "--solid") {
            opts.solid = Some(parse_usize("--solid", &take_opt_val(args, &mut i, "--solid")?)?);
        } else if a == "--assembly" {
            opts.assembly = true;
            i += 1;
        } else if a == "--no-frames" {
            opts.extract_frames = false;
            i += 1;
        } else if is_flag(a, "--tol") {
            opts.tol_mm = take_f64(args, &mut i, "--tol")?;
        } else if is_flag(a, "--vol-tol") {
            opts.vol_tol_pct = take_f64(args, &mut i, "--vol-tol")?;
        } else if is_flag(a, "--samples") {
            opts.samples = take_pos_usize(args, &mut i, "--samples")?;
        } else if a == "--no-verify" {
            opts.no_verify = true;
            i += 1;
        } else if a == "--no-keep-step" {
            opts.keep_step_copy = false;
            i += 1;
        } else if is_flag(a, "--attr") {
            opts.attrs.push(take_opt_val(args, &mut i, "--attr")?);
        } else if a.starts_with('-') {
            return Err(format!("unknown option for import: {a}"));
        } else {
            pos.push(a.clone());
            i += 1;
        }
    }
    if pos.is_empty() || pos.len() > 2 {
        return Err("usage: ink step import REF.step [OUT.ink] [--assembly | --solid N] [--no-frames]".to_string());
    }
    let out = pos.get(1).map(|s| Path::new(s.as_str()));
    let res = import_step(Path::new(&pos[0]), out, &opts)?;
    let code = if res["ok"].as_bool().unwrap_or(false) { 0 } else { 1 };
    Ok((res, code))
}

fn run_export(args: &[String]) -> Result<(Json, u8), String> {
    let mut pos: Vec<String> = Vec::new();
    let mut out = None;
    let mut opts = ExportOptions::default();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--json" {
            i += 1;
        } else if a == "-h" || a == "--help" {
            return Ok((help_payload(), 0));
        } else if is_flag(a, "--target") {
            opts.target = Some(take_opt_val(args, &mut i, "--target")?);
        } else if is_flag(a, "--param") {
            opts.params.push(take_opt_val(args, &mut i, "--param")?);
        } else if is_flag(a, "--t") {
            opts.params.push(moment_param(&take_opt_val(args, &mut i, "--t")?)?);
        } else if is_flag(a, "--out") {
            out = Some(take_opt_val(args, &mut i, "--out")?);
        } else if is_flag(a, "--schema") {
            let v = take_opt_val(args, &mut i, "--schema")?;
            if v != "AP203" && v != "AP214IS" && v != "AP242DIS" {
                return Err(format!("invalid --schema '{v}' (expected AP203, AP214IS, or AP242DIS)"));
            }
            opts.schema = v;
        } else if is_flag(a, "--threads") {
            let v = take_opt_val(args, &mut i, "--threads")?;
            if v != "refuse" && v != "tap-drill" && v != "nominal" {
                return Err(format!("invalid --threads '{v}' (expected refuse, tap-drill, or nominal)"));
            }
            opts.threads = v;
        } else if is_flag(a, "--tol") {
            opts.tol_mm = take_f64(args, &mut i, "--tol")?;
        } else if is_flag(a, "--vol-tol") {
            opts.vol_tol_pct = take_f64(args, &mut i, "--vol-tol")?;
        } else if is_flag(a, "--samples") {
            opts.samples = take_pos_usize(args, &mut i, "--samples")?;
        } else if a == "--no-verify" {
            opts.no_verify = true;
            i += 1;
        } else if a == "--allow-unverified" {
            opts.allow_unverified = true;
            i += 1;
        } else if a == "--freeform" {
            opts.freeform = true;
            i += 1;
        } else if a.starts_with('-') {
            return Err(format!("unknown option for export: {a}"));
        } else {
            pos.push(a.clone());
            i += 1;
        }
    }
    pos.extend(out);
    if pos.is_empty() || pos.len() > 2 {
        return Err("usage: ink step export MODEL.ink [OUT.step] [--target NAME] [--t T] [--schema AP214IS|AP242DIS|AP203]".to_string());
    }
    if opts.freeform && (opts.no_verify || opts.allow_unverified) {
        return Err("--freeform exports are always certified: drop --no-verify / --allow-unverified".into());
    }
    let ink_path = Path::new(&pos[0]);
    if !ink_path.is_file() {
        return Err(format!("Ink file not found: {}", ink_path.display()));
    }
    let out_buf: PathBuf = match pos.get(1) {
        Some(s) => PathBuf::from(s),
        None => ink_path.with_extension("step"),
    };
    let res = export_step(ink_path, &out_buf, &opts);
    let code = if res["ok"].as_bool().unwrap_or(false) {
        0
    } else if res["status"].as_str() == Some("error") {
        2
    } else {
        1
    };
    Ok((res, code))
}

/// Runs `ink-step ARGS...` (the arguments after the program name) and returns its exit code.
pub fn run_cli(raw_args: &[String]) -> i32 {
    let args = match cli_args(raw_args) {
        Ok(v) => v,
        Err(e) => {
            return emit(&json!({"ok": false, "passed": false, "error": e, "type": "UsageError"}), 2);
        }
    };

    // Parse leading global flags (--json, -V/--version, -h/--help) before action
    let mut json_flag = false;
    let mut version_flag = false;
    let mut action_idx = 0;
    while action_idx < args.len() {
        let a = &args[action_idx];
        if a == "--json" {
            json_flag = true;
            action_idx += 1;
        } else if a == "--version" || a == "-V" {
            version_flag = true;
            action_idx += 1;
        } else if a == "-h" || a == "--help" {
            return emit(&help_payload(), 0);
        } else {
            break;
        }
    }

    if version_flag {
        if json_flag || args[action_idx..].iter().any(|a| a == "--json") {
            return emit(
                &json!({
                    "ok": true,
                    "passed": true,
                    "name": "ink-step",
                    "version": VERSION,
                    "backend": "solidcore",
                }),
                0,
            );
        }
        println!("ink-step {VERSION} (solidcore)");
        return 0;
    }

    if action_idx >= args.len() {
        return emit(&help_payload(), 0);
    }

    let action = args[action_idx].as_str();
    let sub_args = &args[action_idx + 1..];
    if sub_args.iter().any(|a| a == "--json") {
        json_flag = true;
    }

    match action {
        "help" => emit(&help_payload(), 0),
        "guide" => {
            let text = find_guide_text();
            if json_flag {
                emit(&json!({"ok": true, "guide": text}), 0)
            } else {
                print!("{text}");
                0
            }
        }
        "verify" | "inspect" | "import" | "export" => {
            let res = match action {
                "inspect" => run_inspect(sub_args),
                "import" => run_import(sub_args),
                _ => std::thread::scope(|scope| {
                    let run = if action == "verify" { run_verify } else { run_export };
                    std::thread::Builder::new()
                        .stack_size(REPLAY_STACK)
                        .spawn_scoped(scope, move || run(sub_args))
                        .map_err(|e| format!("starting STEP replay: {e}"))?
                        .join()
                        .map_err(|_| "STEP replay panicked".to_string())?
                }),
            };
            match res {
                Ok((v, c)) => emit(&v, c),
                Err(e) => emit(&json!({"ok": false, "error": e, "type": "RuntimeError"}), 2),
            }
        }
        other => emit(
            &json!({
                "ok": false,
                "error": format!("unknown action '{other}' (expected verify, inspect, import, export, guide, or help)"),
                "type": "UsageError",
            }),
            2,
        ),
    }
}
