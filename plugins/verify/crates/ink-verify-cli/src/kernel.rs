//! Old names for questions the kernel's own commands answer. Each asks that command, on the model as the kernel loads it,
//! and says its answer in the words and keys this name has always used.

use ink_cli::meshes::Session;
use ink_lang::command::Args as Asked;
use ink_verify::AssemblyScene;
use ink_verify::report::{clearance_interval_mm, clearance_mm};
use ink_verify::scene::part_named;
use ink_verify::types::PairQueryResult;
use ink_verify_cli::CheckVerdict;
use ink_verify_cli::args::Args;
use ink_verify_cli::output::{Out, opt_mm, to_value, v3s, verdict, with};
use serde_json::{Value, json};
use std::path::Path;

/// Deep models recurse deeply where they are read, as `ink`'s own worker does.
const STACK: usize = 256 << 20;

/// Loads `file` once and asks of it on a stack of its own.
fn on_model<T: Send>(args: &Args, file: &str, ask: impl FnOnce(&mut Session) -> Result<T, String> + Send) -> Result<T, String> {
    if !Path::new(file).is_file() {
        return Err(format!("file not found: {file}"));
    }
    let at = args.at_time()?;
    std::thread::scope(|scope| {
        let run = move || ask(&mut AssemblyScene::view(Path::new(file), at, args.all("param"))?);
        std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, run).map_err(|e| e.to_string())?.join().map_err(|_| "internal error (panic); see stderr".to_string())?
    })
}

/// What `ink WORDS...` answers of a loaded model.
fn ink(s: &mut Session, words: &[&str]) -> Result<Value, String> {
    let words: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
    ink_cli::ask(s, &Asked::parse(&words)).map_err(|e| e.message)
}

/// `verify pair FILE A B`: `ink distance FILE A B --min-clearance MM --accuracy MM`, the accuracy its `--precision`'s.
pub(crate) fn cmd_pair(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file, a, b] = args.positionals(&["file.ink", "part_a", "part_b"])? else { unreachable!() };
    let required = args.f64("min-clearance")?.unwrap_or(0.0);
    let max_dist = args.f64_min("max-dist", 0.0)?.unwrap_or(f64::INFINITY);
    let (precision, target) = (args.precision()?, args.one("target")?);
    // Below 0 it allows that much overlap, which is what an accuracy says.
    let accuracy = precision.tol_mm().max(-required);
    let asked = std::time::Instant::now();
    let (names, found) = on_model(args, file, |s| {
        let items = match target {
            Some(t) => s.doc.items(t),
            None => s.doc.default_items(),
        }?;
        let labels: Vec<&str> = items.iter().map(|it| it.label.as_str()).collect();
        let [a, b] = [part_named(&labels, a, file)?, part_named(&labels, b, file)?];
        if a == b {
            return Err(format!("part_a and part_b are the same part ({})", labels[a]));
        }
        let [a, b] = [labels[a].to_owned(), labels[b].to_owned()];
        let found = ink(s, &["distance", file, "--a", &a, "--b", &b, "--accuracy", &accuracy.to_string(), "--min-clearance", &required.max(0.0).to_string()])?;
        Ok(([a, b], found))
    })?;
    let mut r = as_pair(&found, max_dist, accuracy);
    r.wall_ms = asked.elapsed().as_secs_f64() * 1e3;
    let kind = r.clearance_kind(precision);
    let decided = &found["clearance"];
    let passed = match decided["status"].as_str() {
        Some("holds") => CheckVerdict::Passed,
        Some("unknown") => CheckVerdict::Incomplete,
        _ => CheckVerdict::Failed,
    };
    let note = match decided["status"].as_str() {
        Some("unknown") => Some(match decided["accuracy_attained"].as_f64() {
            Some(short) => format!("Not settled: the gap is within {} mm of the one asked. Ask for a little less", ink_lang::claims::sig(short)),
            None => format!("Not settled{}", decided["note"].as_str().map_or_else(String::new, |n| format!(": {n}"))),
        }),
        _ => decided["note"]
            .as_str()
            .filter(|_| r.is_penetrating)
            .map(|n| n.replace("a smaller --accuracy is stricter", "a finer --precision, or ink distance --accuracy, is stricter")),
    };
    let mut body = with(json!({ "part_a": names[0], "part_b": names[1], "required_clearance_mm": required, "precision": precision, "clearance_kind": kind }), to_value(&r));
    if let Some(note) = &note {
        body["note"] = json!(note);
    }
    let open: Vec<String> = note.iter().filter(|_| passed == CheckVerdict::Incomplete).cloned().collect();
    out.emit_open("pair", passed, &open, body, || {
        format!(
            "{}  {} ↔ {}\n  signed clearance {} (certified {}, required ≥ {required:.4} mm)\n  penetrating {} · depth {:.6} mm · overlap {} · {} · {} evals · {:.2} ms\n  witness A {}\n  witness B {}{}",
            verdict(passed),
            names[0],
            names[1],
            clearance_mm(kind, r.signed_clearance_mm, r.witness_a.zip(r.witness_b).map(|_| r.upper_bound_mm)),
            clearance_interval_mm(r.lower_bound_mm, r.upper_bound_mm),
            r.is_penetrating,
            r.max_penetration_mm,
            r.overlap_mm3.map_or_else(|| "—".into(), |v| format!("{v:.4} mm³")),
            r.decided_by,
            r.n_evals,
            r.wall_ms,
            v3s(r.witness_a),
            v3s(r.witness_b),
            note.filter(|_| passed != CheckVerdict::Incomplete).map_or_else(String::new, |n| format!("\n  {n}"))
        )
    })
}

/// `ink distance`'s answer in the terms of a pair query. Parts at least `max_dist` apart are said to be that, no more.
fn as_pair(found: &Value, max_dist: f64, accuracy: f64) -> PairQueryResult {
    /// Two faces drawn in one plane, placed by rounded numbers, stand apart or share a sliver in the last digit.
    const ROUNDING_MM: f64 = 1e-9;
    let point = |v: &Value| serde_json::from_value::<[f64; 3]>(v.clone()).ok();
    let mut r = PairQueryResult {
        min_distance_mm: 0.0,
        max_penetration_mm: 0.0,
        signed_clearance_mm: 0.0,
        // Where nothing deeper than the accuracy is inside both, that is how far either may stand in the other.
        lower_bound_mm: if found["clearance"]["status"] == "holds" { -accuracy } else { f64::NEG_INFINITY },
        upper_bound_mm: f64::INFINITY,
        witness_a: None,
        witness_b: None,
        is_penetrating: false,
        overlap_mm3: Some(0.0),
        overlap_bounds_mm3: None,
        decided_by: "kernel_distance".into(),
        n_evals: found["boxes"].as_u64().unwrap_or(0) as usize,
        wall_ms: 0.0,
    };
    if found["overlapping"] == true {
        let depth = found["overlap"]["depth"].as_f64().unwrap_or(0.0);
        let at = point(&found["overlap"]["witness"]);
        r.is_penetrating = depth > ROUNDING_MM;
        (r.max_penetration_mm, r.signed_clearance_mm, r.upper_bound_mm) = if r.is_penetrating { (depth, -depth, -depth) } else { (0.0, 0.0, 0.0) };
        (r.witness_a, r.witness_b) = (at, at);
        r.overlap_mm3 = found["overlap_volume"]["estimate"].as_f64();
        r.decided_by = "kernel_overlap".into();
        return r;
    }
    let (lower, upper) = (found["distance"]["lower_proven"].as_f64().unwrap_or(0.0), found["distance"]["upper_witness"].as_f64());
    if lower > 0.0 || found["overlapping"] == false {
        r.lower_bound_mm = lower;
        r.overlap_bounds_mm3 = Some((0.0, 0.0));
    }
    if let Some(upper) = upper.map(|u| if u <= ROUNDING_MM { 0.0 } else { u }) {
        (r.upper_bound_mm, r.min_distance_mm, r.signed_clearance_mm) = (upper, upper, upper);
        (r.witness_a, r.witness_b) = (point(&found["witness"]["on_a"]), point(&found["witness"]["on_b"]));
    }
    if lower >= max_dist {
        (r.lower_bound_mm, r.min_distance_mm, r.signed_clearance_mm) = (max_dist, max_dist, max_dist);
    }
    r
}

/// `verify cables FILE`: `ink check FILE --cable-clearance MM`.
pub(crate) fn cmd_cables(args: &Args, out: &Out) -> Result<CheckVerdict, String> {
    let [file] = args.positionals(&["file.ink"])? else { unreachable!() };
    let margin = args.f64("min-clearance")?.unwrap_or(4.0).to_string();
    let target = args.one("target")?;
    let mut words = vec!["check", file, "--cable-clearance", &margin];
    words.extend(target.iter().flat_map(|t| ["--target", t]));
    let mut answer = on_model(args, file, |s| ink(s, &words))?;
    // A cable or a moving part with no value for its place or shape is not in the report, whatever the rest shows.
    let refused: Vec<String> = answer["not_available"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| format!("{}: {}", r["target"].as_str().unwrap_or("?"), r["reason"].as_str().unwrap_or("not available")))
        .collect();
    let report = answer["cable_clearance"].take();
    let rows = |key: &str| report[key].as_array().map_or(&[][..], Vec::as_slice);
    let mut open = Vec::new();
    for (key, what) in [("cables", "no flexible cable is here to keep clear of"), ("moving_parts", "no part moves, so none can reach a cable")] {
        if rows(key).is_empty() && refused.is_empty() {
            open.push(what.to_string());
        }
    }
    let passed = match rows("findings") {
        found if found.iter().any(|f| f["status"] == "failed") => CheckVerdict::Failed,
        _ if !refused.is_empty() => CheckVerdict::Incomplete,
        _ if !open.is_empty() => CheckVerdict::NothingToCheck,
        [] => CheckVerdict::Passed,
        _ => CheckVerdict::Incomplete,
    };
    open.extend(refused);
    out.emit_open("cables", passed, &open, report.clone(), || {
        let mut text =
            format!("{}  {} cables against {} moving parts at {} s, {margin} mm required", verdict(passed), rows("cables").len(), rows("moving_parts").len(), report["time_s"]);
        for f in rows("findings") {
            let said = |key: &str| f[key].as_str().unwrap_or("?");
            let at = serde_json::from_value(f["hazard_point_mm"].clone()).ok();
            text += &format!("\n  {}  {} / {}  {} at {}. {}", said("status"), said("cable"), said("hazard"), opt_mm(f["clearance_mm"].as_f64()), v3s(at), said("guidance"));
        }
        text
    })
}
