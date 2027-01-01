//! Taking parts out and putting them in: swept withdrawal and assembly sequences.

use ink_verify::manifest::{SequenceGateSpec, init_sequence_manifest};
use ink_verify::sequence::{SequenceOptions, check_sequence};
use ink_verify::swept::check_swept;
use ink_verify::types::{SequenceStepSpec, SweptOptions, SweptPath, SweptResult};
use ink_verify_cli::CheckVerdict;
use ink_verify_cli::args::{Args, part_name};
use ink_verify_cli::output::{Out, opt_mm, to_value, v3s, verdict, with, write_stdout};
use ink_verify_cli::paths::write_outputs_atomically;
use serde_json::{Value, json};
use std::path::Path;

pub(crate) fn cmd_swept(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let raw_parts = args.list("part");
    if raw_parts.is_empty() {
        return Err("swept needs at least one --part".into());
    }
    let dir = args.axis("dir")?.ok_or("swept needs --dir (e.g. +z or 0,0,1)")?;
    let travel = args.f64_min("travel", 0.0)?.ok_or("swept needs --travel MM")?;
    let scene = args.load_scene(file)?;
    let moving: Vec<String> = scene.parts_like(raw_parts)?.iter().map(|p| part_name(&scene, p)).collect::<Result<_, _>>()?;
    let sliding: Vec<String> = scene.parts_like(args.list("sliding"))?.iter().map(|p| part_name(&scene, p)).collect::<Result<_, _>>()?;
    let ignored: Vec<String> = scene.parts_like(args.list("ignore"))?.iter().map(|p| part_name(&scene, p)).collect::<Result<_, _>>()?;
    for name in &ignored {
        if moving.contains(name) {
            return Err(format!("--ignore '{name}' conflicts with --part '{name}'"));
        }
        if sliding.contains(name) {
            return Err(format!("--ignore '{name}' conflicts with --sliding '{name}'"));
        }
    }
    let obstacles: Option<Vec<String>> =
        if ignored.is_empty() { None } else { Some(scene.parts.iter().map(|p| p.name.clone()).filter(|n| !moving.contains(n) && !ignored.contains(n)).collect()) };
    let path = match args.f64("pitch")? {
        Some(pitch_mm) => SweptPath::Helical { axis_origin: args.vec3("axis-origin")?.ok_or("--pitch needs --axis-origin X,Y,Z")?, axis: dir, pitch_mm, travel_mm: travel },
        None if args.flag("axis-origin") => return Err("--axis-origin only applies with --pitch".into()),
        None => SweptPath::Linear { direction: dir, travel_mm: travel },
    };
    let opts = SweptOptions { min_clearance_mm: args.f64("min-clearance")?.unwrap_or(0.0), precision: args.precision()?, sliding_parts: sliding, at_time_s: scene.ctx.t };
    let r = check_swept(&scene, &moving, obstacles.as_deref(), &path, &opts)?;
    let body = with(to_value(&r), json!({ "path": path, "precision": opts.precision }));
    let alone = r.passed && obstacles.as_ref().map_or(scene.parts.len() == moving.len(), Vec::is_empty);
    let answer = if alone { CheckVerdict::NothingToCheck } else { r.passed.into() };
    let mut open = if alone { vec!["no other part is left for it to hit".to_string()] } else { Vec::new() };
    if !ignored.is_empty() {
        open.push(format!("whether it clears {}, which --ignore leaves out", ignored.join(", ")));
    }
    out.emit_open("swept", answer, &open, body, || {
        let mut s = format!(
            "{}  {} · {} · certified {:.4} of {:.4} mm travel · {} evals · {:.1} ms\n",
            verdict(answer),
            r.moving.join(", "),
            r.status,
            r.certified_travel_mm,
            r.total_travel_mm,
            r.n_evals,
            r.wall_ms
        );
        if !r.passed {
            s += &format!("  {}\n", stopped(&r));
        }
        s
    })
}

/// Why a swept proof failed, on one line: the reason, then for a block what was proven (the
/// floor on the gap and a point inside both bodies). An unresolved proof proved neither, so it
/// has only its reason, which says how far it got and what to change.
fn stopped(r: &SweptResult) -> String {
    match (r.status.as_str(), r.witness_point) {
        ("blocked", Some(p)) => format!("{} · min gap {} · witness {}", r.reason, opt_mm(r.min_gap_mm), v3s(Some(p))),
        _ => r.reason.clone(),
    }
}

/// A sequence file holds a gate spec (`{"steps": [...]}`), a bare step list, or a full
/// verify manifest with a `"sequence"` gate.
pub(crate) fn read_sequence_spec(path: &str) -> Result<SequenceGateSpec, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read sequence manifest {path}: {e}"))?;
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("invalid JSON in {path}: {e}"))?;
    let spec = match v {
        Value::Array(_) => serde_json::from_value::<Vec<SequenceStepSpec>>(v).map(|steps| SequenceGateSpec { steps, welds: Vec::new(), min_clearance_mm: 0.0 }),
        Value::Object(mut m) if m.contains_key("sequence") => serde_json::from_value(m.remove("sequence").unwrap_or_default()),
        other => serde_json::from_value(other),
    };
    let spec = spec.map_err(|e| format!("invalid sequence manifest {path}: {e}"))?;
    if spec.steps.is_empty() {
        return Err("sequence: specify at least one installation step".into());
    }
    Ok(spec)
}

pub(crate) fn cmd_sequence(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let file = args.pos.first().ok_or("sequence expects <file.ink> [<manifest.json>]")?;
    if args.pos.len() > 2 {
        return Err("sequence expects <file.ink> [<manifest.json>]".into());
    }
    let manifest = args.pos.get(1);
    if args.flag("init-manifest") {
        let dir = args.axis("dir")?.unwrap_or([0.0, 0.0, 1.0]);
        let travel = args.f64_min("travel", 0.0)?.unwrap_or(100.0);
        let scene = args.load_scene(file)?;
        let mut spec = init_sequence_manifest(&scene, dir, travel);
        spec.min_clearance_mm = args.f64("min-clearance")?.unwrap_or(0.0);
        let text = serde_json::to_string_pretty(&spec).map_err(|e| e.to_string())? + "\n";
        let stepped: std::collections::HashSet<&str> = spec.steps.iter().flat_map(|s| s.parts.iter().map(String::as_str)).collect();
        let base: Vec<&str> = scene.parts.iter().map(|p| p.name.as_str()).filter(|n| !stepped.contains(n)).collect();
        if let Some(path) = manifest {
            write_outputs_atomically(&[Path::new(file)], &[(Path::new(path), text.as_str())])?;
        } else if !out.json && !out.quiet {
            // The scaffold itself is the output: pipe it to a file.
            write_stdout(&text)?;
            return Ok(CheckVerdict::Passed);
        }
        let mut body = json!({ "action": "init_manifest", "manifest": manifest, "base": base, "n_steps": spec.steps.len(), "spec": spec });
        if let Some(path) = manifest {
            body["files"] = json!({ "manifest": path });
        }
        return out.emit("sequence", true, body, || {
            format!(
                "Wrote {} ({} steps, base: {}). Edit directions/travel, then run: ink-verify sequence {file} {}",
                manifest.map_or("-", String::as_str),
                spec.steps.len(),
                base.join(", "),
                manifest.map_or("-", String::as_str)
            )
        });
    }
    if args.flag("dir") || args.flag("travel") {
        return Err("--dir/--travel only apply with --init-manifest".into());
    }
    let manifest = manifest.ok_or("sequence needs <manifest.json> (or --init-manifest to scaffold one)")?;
    let mut spec = read_sequence_spec(manifest)?;
    if let Some(c) = args.f64("min-clearance")? {
        spec.min_clearance_mm = c;
    }
    let scene = args.load_scene(file)?;
    let opts = SequenceOptions {
        default_min_clearance_mm: spec.min_clearance_mm,
        precision: args.precision()?,
        welds: spec.welds.clone(),
        stop_on_first_failure: false,
        at_time_s: scene.ctx.t,
    };
    let r = check_sequence(&scene, &spec.steps, &opts)?;
    out.emit_open("sequence", r.passed, &[], to_value(&r), || {
        let ok = r.per_step.iter().filter(|s| s.passed()).count();
        let mut s = format!("{}  sequence · {ok}/{} steps proven · {} · {} evals · {:.1} ms", verdict(r.passed), spec.steps.len(), r.status, r.n_evals, r.wall_ms);
        if !r.installed_base.is_empty() {
            s += &format!(" · installed base {}", r.installed_base.join(", "));
        }
        s.push('\n');
        for note in &r.scope_notes {
            s += &format!("  {note}\n");
        }
        // Each failing step's reason is also its entry in `problems`: printed once, here.
        for st in r.per_step.iter().filter(|s| !s.passed()) {
            let id = st.step_id.as_ref().map_or_else(String::new, |id| format!(" ({id})"));
            if !st.swept.passed {
                s += &format!("  step {}{id} {}: {}\n", st.step, st.swept.moving.join(", "), stopped(&st.swept));
            }
            for t in st.tool_checks.iter().filter(|t| !t.passed) {
                s += &format!("  step {}{id}: {}\n", st.step, t.reason);
            }
        }
        s
    })
}
