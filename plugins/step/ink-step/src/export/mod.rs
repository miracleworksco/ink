//! Step 1C: Pure-Rust Ink -> STEP Exporter (`ink step export`) powered by SolidCore.
//!
//! Replays Class 1 analytic Ink constructions directly in SolidCore, writes AP242DIS /
//! AP214IS / AP203 STEP (including named multi-part assemblies with prototype sharing,
//! rigid transforms, and RGB colors), ALWAYS self-certifies the written STEP back against
//! Ink's ground-truth SDF via Step 1A verification (including per-instance assembly
//! verification and honest shadow verification for `--threads tap-drill|nominal`), and
//! writes a `.step-receipt.json` provenance & accuracy receipt.

mod certify;
mod shadow;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use serde_json::{Value, json};
use solidcore_record::brep::Brep;

use crate::ink_cli::{InkCtx, assembly_of, ink_fingerprints};
use crate::ink_eval::{EvalError, ExportScene, InkEvaluator, LEFT_OUT, OpeningCall, SceneProduct, Shape, ThreadRecord};
use crate::kept::{self, KeptBody};
use crate::math::round3;
use crate::step_io::{ParsedStep, StepProductInput, StepReadError, canonicalize_brep_surfaces, load_step, parse_step, sha256_bytes, write_step_products};
use crate::verify::{PrefetchedInk, TempDir, VerifyOptions, verify_step_ink};

use self::certify::{FOLDED_TOL_MM, FREEFORM_TOL_MM, Facts, Known, Look, SceneInstances, is_fitted, verify_part, verify_scene};
use self::shadow::{build_shadow, rewrite_openings, shadow_thread_patches};

#[derive(Clone, Debug)]
pub struct ExportOptions {
    pub target: Option<String>,
    pub params: Vec<String>,
    pub schema: String,
    pub threads: String,
    pub tol_mm: f64,
    pub vol_tol_pct: f64,
    pub samples: usize,
    pub no_verify: bool,
    pub allow_unverified: bool,
    /// `--freeform`: let a bounded field operand exact replay cannot build supply a fitted
    /// B-spline body, certified per part within `FREEFORM_TOL_MM`. Never with a verification
    /// bypass.
    pub freeform: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            target: None,
            params: vec![],
            schema: "AP214IS".into(),
            threads: "refuse".into(),
            tol_mm: 0.05,
            vol_tol_pct: 0.5,
            samples: 4000,
            no_verify: false,
            allow_unverified: false,
            freeform: false,
        }
    }
}

/// Threads building an assembly's bodies at most: its biggest body bounds the time, and each
/// thread holds an evaluator of its own (Build C's 17 bodies: 3.2 GB at 8).
const PREBUILD_WORKERS: usize = 8;

fn error_payload(msg: impl Into<String>, elapsed: Option<Instant>) -> Value {
    let mut out = json!({
        "ok": false,
        "passed": false,
        "status": "error",
        "backend": "solidcore",
        "error": msg.into(),
    });
    if let Some(t0) = elapsed {
        out["seconds"] = json!(round3(t0.elapsed().as_secs_f64()));
    }
    out
}

pub fn export_step(ink_path: &Path, out_path: &Path, opts: &ExportOptions) -> Value {
    export_reusing(ink_path, out_path, opts, true, Instant::now())
}

/// With `reuse`, from what earlier exports kept where that is what this one would make. A check that fails with any of it
/// in hand is made again without: what is written, or refused, is what an export from nothing comes to.
fn export_reusing(ink_path: &Path, out_path: &Path, opts: &ExportOptions, reuse: bool, t0: Instant) -> Value {
    if opts.freeform && (opts.no_verify || opts.allow_unverified) {
        return error_payload("--freeform exports are always certified: --no-verify and --allow-unverified are refused with it", None);
    }
    let mut eval = match InkEvaluator::new(&opts.threads, &opts.params) {
        Ok(e) => e,
        Err(msg) => return error_payload(msg, None),
    };
    (eval.freeform, eval.reuse) = (opts.freeform, reuse);
    let sources = Arc::clone(&eval.read);

    let target = opts.target.as_deref();
    let ctx = InkCtx::default().with_warm_workers();
    // An assembly's distinct bodies are built side by side (`ink_eval::prebuild`).
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(PREBUILD_WORKERS);
    let mut scene = match eval.replay(&ctx, ink_path, target, &opts.params, workers, !opts.no_verify) {
        Ok(s) => s,
        Err(EvalError::Refused(mut r)) => {
            r.locate();
            return json!({
                "ok": false,
                "passed": false,
                "status": "refused_unsupported_geometry",
                "backend": "solidcore",
                "message": r.located_message(),
                "refusal": r,
                "seconds": round3(t0.elapsed().as_secs_f64()),
            });
        }
        Err(EvalError::Runtime(msg)) => return error_payload(msg, Some(t0)),
    };

    if (opts.no_verify || opts.allow_unverified) && scene.provenance.iter().chain(scene.products.iter().flat_map(|p| &p.provenance)).any(|op| op == crate::ink_eval::POLYGON_LEVEL)
    {
        return error_payload("Raw polygon offsets require verification, so omit --no-verify and --allow-unverified.", Some(t0));
    }

    // A fitted body is only ever written by an explicit `--freeform` export, and never unchecked.
    let fitted = is_fitted(&scene.provenance) || scene.products.iter().any(|p| is_fitted(&p.provenance));
    let ribbed = scene.provenance.iter().any(|p| p.starts_with("ribbed grip:"));
    if ribbed && opts.no_verify {
        return error_payload("The circular arc approximation of a ribbed grip requires verification", Some(t0));
    }
    if fitted && (!opts.freeform || opts.no_verify || opts.allow_unverified) {
        return error_payload("evaluator produced a fitted (freeform) body without a certified --freeform export", Some(t0));
    }

    let file_name = out_path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "export.step".into());
    let (step_text, product_solid_counts, written) = match scene_step_text_with_counts(&scene, &opts.schema, &file_name) {
        Ok(t) => t,
        Err(msg) => return error_payload(msg, Some(t0)),
    };
    // The solids are in the text and in `written`: a big assembly's take gigabytes, which its check has use for.
    let (ranged, source_replay, materials) = (matches!(eval.ranges.get(), Some(Ok(_))), eval.source_replay, std::mem::take(&mut eval.materials));
    let revision = eval.revision.take();
    drop(eval);
    let_go(&mut scene);
    // The receipt's `format` is read back from the header actually written, and must name the
    // schema that was asked for: `format`, `schema` and `FILE_SCHEMA` can never disagree.
    let fmt_kind = match receipt_format(&step_text, scene.is_assembly) {
        Some(f) if schema_family(&opts.schema) == f.split('-').next() => f,
        found => {
            return error_payload(format!("STEP writer emitted a header that does not match --schema {} (receipt format {found:?})", opts.schema), Some(t0));
        }
    };

    // Stage to temp file first so failed verification never leaves an uncertified `.step` on disk!
    let tmp = match TempDir::new("ink-step-export-") {
        Ok(t) => t,
        Err(e) => return error_payload(e, None),
    };
    let staged_step = tmp.path.join(&file_name);
    if let Err(e) = fs::write(&staged_step, &step_text) {
        return error_payload(format!("write staged step: {e}"), None);
    }

    let target = scene.target.clone().or_else(|| opts.target.clone());
    let vopts = VerifyOptions {
        target: target.clone(),
        params: opts.params.clone(),
        tol_mm: opts.tol_mm,
        vol_tol_pct: opts.vol_tol_pct,
        samples: opts.samples,
        freeform: opts.freeform,
        ..VerifyOptions::default()
    };
    let instances = (!opts.no_verify).then(|| SceneInstances::of_with_counts(&scene, &product_solid_counts));
    let Certification { verified, verification, per_inst_ver, opening_check, verification_note } =
        match certify_model(&ctx, ink_path, &staged_step, &scene, instances.as_ref(), &vopts, &opts.threads, ranged, reuse, &tmp, || parse_step(&staged_step)) {
            Ok(c) => c,
            Err(e) => return error_payload(e, Some(t0)),
        };
    // Read for the last time: what is written now is of one version of every file, or is not written.
    if let Some(file) = sources.changed() {
        let mut out = error_payload(changed_meanwhile(&file), Some(t0));
        out["status"] = json!("source_changed");
        return out;
    }
    // The parts whose check failed: none is kept, and only one whose solid was can be the store's doing.
    let failed = |target: &str| {
        [&per_inst_ver[..], opening_check["failed_instances"].as_array().map_or(&[], Vec::as_slice)].concat().iter().any(|v| v["target"] == target && v["ok"] != true)
    };
    let failed: Vec<(usize, bool)> = if verified || opts.no_verify {
        Vec::new()
    } else {
        let taken = |product: usize| scene.products[product].bodies.iter().any(|b| b.1.kept());
        scene.instance_targets.iter().filter(|t| failed(&t.0)).map(|t| (t.1, taken(t.1))).collect()
    };
    let to_keep = to_keep(&scene, &written, |product| failed.iter().any(|f| f.0 == product));
    drop(written);
    let next = std::sync::atomic::AtomicUsize::new(0);
    crate::step_io::run_workers(std::thread::available_parallelism().map_or(1, |n| n.get()).min(to_keep.len()), |_| {
        while let Some((key, body)) = to_keep.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
            kept::keep_body(*key, body.clone(), reuse);
        }
    });
    drop(to_keep);
    let taken = scene.products.iter().flat_map(|p| &p.bodies).any(|b| b.1.kept()) || per_inst_ver.iter().any(|v| v["kept"] == true);
    if reuse && taken && !opts.no_verify && !verified && (failed.is_empty() || failed.iter().any(|f| f.1)) {
        return export_reusing(ink_path, out_path, opts, false, t0);
    }
    if !opts.no_verify && !verified && (fitted || ribbed || !opts.allow_unverified) {
        let mut failure = json!({
            "ok": false,
            "passed": false,
            "status": "verification_failed",
            "backend": "solidcore",
            "verified": false,
            "verification": verification,
            "per_instance_verification": per_inst_ver,
            "verification_note": verification_note,
            "opening_check": opening_check,
            "target": target,
            "seconds": round3(t0.elapsed().as_secs_f64()),
        });
        if !reuse {
            failure["made_again_from_nothing"] = json!(true);
        }
        return failure;
    }

    let step_sha256 = sha256_bytes(step_text.as_bytes());
    let receipt_path = out_path.with_extension("step-receipt.json");
    let unique_prov: Vec<String> = {
        let mut seen = BTreeSet::new();
        scene.provenance.into_iter().filter(|p| seen.insert(p.clone())).collect()
    };
    let summarized_threads = summarize_threads(&scene.threads);
    let ok = verified || opts.no_verify;
    let status = if verified { "exported" } else { "exported_unverified" };
    let products = scene.products.iter().filter(|p| !p.bodies.is_empty()).collect::<Vec<_>>();
    let structured = products.iter().filter(|p| p.provenance.iter().any(|op| op == "construction-v1")).count();
    let mut payload = json!({
        "ok": ok,
        "passed": ok,
        "status": status,
        "backend": "solidcore",
        "sources": revision,
        "format": fmt_kind,
        "schema": opts.schema,
        "ink": ink_path.display().to_string(),
        "step": out_path.display().to_string(),
        "step_sha256": step_sha256,
        "receipt": receipt_path.display().to_string(),
        "files": [out_path.display().to_string(), receipt_path.display().to_string()],
        "verified": verified,
        "thread_mode": opts.threads,
        "threads": summarized_threads,
        "provenance": unique_prov,
        "construction": {
            "source_replay": source_replay,
            "structured_products": structured,
            "fallback_products": products.len()-structured,
            "kept_products": products.iter().filter(|p| p.bodies.iter().any(|b| b.1.kept())).count(),
            "materials": materials,
        },
        "verification": verification,
        "seconds": round3(t0.elapsed().as_secs_f64()),
    });
    if !reuse {
        payload["made_again_from_nothing"] = json!(true);
    }
    if !per_inst_ver.is_empty() {
        payload["per_instance_verification"] = Value::Array(per_inst_ver);
    }
    if let Some(note) = verification_note {
        payload["verification_note"] = Value::String(note);
    }
    if let Some(t) = &target {
        payload["target"] = Value::String(t.clone());
    }
    if !opening_check.is_null() {
        payload["opening_check"] = opening_check;
    }
    if fitted {
        payload["fitted"] = fitted_summary(&payload, opts.tol_mm.min(FREEFORM_TOL_MM));
    }
    if opts.schema == "AP242DIS" && scene.products.iter().any(|p| !p.pmi.is_empty()) {
        let pmi_products: Vec<Value> = scene.products.iter().filter(|p| !p.pmi.is_empty()).map(|p| json!({"product": p.name, "pmi": p.pmi})).collect();
        payload["pmi"] = Value::Array(pmi_products);
    }

    if let Err(e) = publish(out_path, &step_text, &receipt_path, &payload) {
        return error_payload(format!("publish {}: {e}", out_path.display()), None);
    }
    payload
}

fn changed_meanwhile(file: &Path) -> String {
    format!("{} changed while this ran, so its answer would be of two versions of the model: run it again", file.display())
}

/// Frees the solids `scene` was built as, once what is written of them is known.
fn let_go(scene: &mut ExportScene) {
    for (_, shape, _) in scene.products.iter_mut().flat_map(|p| &mut p.bodies).filter(|b| !b.1.kept()) {
        *shape = Shape::Written;
    }
}

struct Certification {
    verified: bool,
    verification: Value,
    per_inst_ver: Vec<Value>,
    opening_check: Value,
    verification_note: Option<String>,
}

/// Export and standalone assembly verification use the same shadows, readback precision,
/// per-part options, and second check against the sampled openings.
fn certify_model(
    ctx: &InkCtx,
    ink_path: &Path,
    staged_step: &Path,
    scene: &ExportScene,
    instances: Option<&SceneInstances>,
    opts: &VerifyOptions,
    threads: &str,
    ranged: bool,
    reuse: bool,
    tmp: &TempDir,
    read: impl FnOnce() -> Result<ParsedStep, StepReadError>,
) -> Result<Certification, String> {
    // Shadow Ink models the export is certified against: `--threads tap-drill|nominal`
    // substitutes thread-iso, and each exactly exported `opening-2d` becomes the exact rounded
    // polygon it was exported as (Ink's own opening is a sampled approximation).
    let mut verification_notes: Vec<String> = scene.provenance.iter().filter(|p| p.starts_with("ribbed grip:")).cloned().collect();
    if ranged || scene.provenance.iter().any(|op| op == "construction-v1") {
        verification_notes.push("STEP represents one pose. The full range of motion is outside the scope of STEP verification.".into());
    }
    let wires: BTreeSet<&str> = scene.provenance.iter().filter_map(|p| p.strip_prefix(LEFT_OUT)).collect();
    if !wires.is_empty() {
        verification_notes.push(format!("Not in this STEP: the wires of {}. Everything placed beside them is.", wires.into_iter().collect::<Vec<_>>().join(", ")));
    }
    let thread_patches = if instances.is_some() && !scene.threads.is_empty() && threads != "refuse" {
        verification_notes.push(format!("Verified against shadow Ink with {} thread profiles, retaining any axial taper.", threads));
        shadow_thread_patches(&scene.threads, threads)?
    } else {
        BTreeMap::new()
    };
    if opts.tol_mm > FOLDED_TOL_MM && scene.provenance.iter().any(|p| p == "sheet-folded") {
        verification_notes.push(format!("Folded sheet metal is certified within {FOLDED_TOL_MM} mm of Ink's folded field; --tol {} applies to the rest.", opts.tol_mm));
    }
    let mut exact_patches = thread_patches.clone();
    let mut opening_tol = 0.0f64;
    let has_openings = !scene.openings.is_empty() && scene.provenance.iter().any(|p| p == "opening-2d");
    if opts.freeform && instances.is_some_and(|s| s.fitted) {
        verification_notes.push(format!(
            "Fitted B-spline parts are certified within {} mm of Ink's field (sampled two-way deviation with every STEP sample bracketed inside the tolerance ball, not a continuous Hausdorff proof); every other part stays strictly analytic.",
            opts.tol_mm.min(FREEFORM_TOL_MM)
        ));
    }
    if has_openings {
        let mut by_file: BTreeMap<PathBuf, Vec<&OpeningCall>> = BTreeMap::new();
        for call in &scene.openings {
            let canon = fs::canonicalize(&call.file).unwrap_or_else(|_| call.file.clone());
            by_file.entry(canon).or_default().push(call);
            opening_tol = opening_tol.max(call.ink_tol_mm);
        }
        let mut unmatched = 0usize;
        for (file, calls) in by_file {
            let src = match exact_patches.get(&file) {
                Some(s) => s.clone(),
                None => fs::read_to_string(&file).unwrap_or_default(),
            };
            let (patched, missed) = rewrite_openings(&src, &calls);
            unmatched += missed;
            exact_patches.insert(file, patched);
        }
        verification_notes.push(if unmatched == 0 {
            "Verified against Ink's exact rounded polygons `(polygon (vec u v 0 r))` in place of each `opening-2d` (Ink's opening-2d is sampled, so its own field is also checked, to within how far its sampling can stand from the exact opening).".into()
        } else {
            format!("{unmatched} opening-2d call(s) were evaluated with differing arguments or could not be located in their source, so they are checked against Ink's sampled opening only.")
        });
    }
    let shadow = |patches: &BTreeMap<PathBuf, String>, dir: &str| -> Result<_, String> {
        if patches.is_empty() {
            return Ok((ink_path.to_path_buf(), ctx.clone()));
        }
        build_shadow(ink_path, patches, &scene.loaded_files, &tmp.path.join(dir))
    };
    let verification_note: Option<String> = (!verification_notes.is_empty()).then(|| verification_notes.join(" "));

    let mut verified = false;
    let mut verification: Value = Value::Null;
    let mut per_inst_ver: Vec<Value> = Vec::new();
    let mut opening_check: Value = Value::Null;

    if let Some(instances) = instances {
        let (verify_ink_path, ink_ctx) = shadow(&exact_patches, "shadow")?;
        let opening_model = has_openings.then(|| shadow(&thread_patches, "shadow_threads")).transpose()?;
        let is_asm_verify = instances.is_assembly && !instances.instances.is_empty();
        let warm_ctx = if is_asm_verify { ink_ctx.with_warm_workers() } else { ink_ctx };
        let mut looks = vec![Look { ink: &warm_ctx, model: &verify_ink_path, opts, tol_mm: opts.tol_mm, vol_tol_pct: opts.vol_tol_pct, only_openings: false }];
        looks.extend(opening_model.as_ref().map(|(model, ink)| Look { ink, model, opts, tol_mm: opening_tol, vol_tol_pct: 5.0, only_openings: true }));
        let mut found = if is_asm_verify {
            certify_instances(instances, &looks, read, instances.readback_chord(opts.tol_mm), reuse)
        } else {
            side_by_side(&looks, |look| {
                let (ok, v) = verify_part(instances, look, staged_step);
                (ok, v, Vec::new())
            })
        };
        let opening_res = if found.len() > 1 { found.pop() } else { None };
        (verified, verification, per_inst_ver) = found.remove(0);
        if let Some((ok, v, pv)) = opening_res {
            let h = v.get("surface").and_then(|s| s.get("hausdorff_mm")).or_else(|| v.get("max_hausdorff_mm")).cloned();
            let failed: Vec<&Value> = pv.iter().filter(|x| !x.get("ok").and_then(Value::as_bool).unwrap_or(false)).collect();
            // An assembly may mix folded parts and ordinary sampled profiles.
            // Report a common tolerance only if it applies to every checked part.
            let checked_tol = pv.first().unwrap_or(&v).get("tol_mm").filter(|tol| pv.iter().all(|part| part.get("tol_mm") == Some(*tol)));
            opening_check = json!({"ok": ok, "hausdorff_mm": h, "verification": v, "failed_instances": failed});
            if let Some(tol) = checked_tol {
                opening_check["tol_mm"] = tol.clone();
            }
            if !pv.is_empty() {
                opening_check["instances"] = Value::Array(pv.iter().map(|p| json!({"target": p["target"], "tol_mm": p["tol_mm"], "ok": p["ok"]})).collect());
            }
            verified = verified && ok;
        }
    }

    // verify_scene requires a certificate per fitted instance. Also reject a scene
    // marked fitted whose products lost every marker during assembly replay.
    if instances.is_some_and(|s| s.fitted) && !per_inst_ver.iter().chain([&verification]).any(|v| v.get("fitted").and_then(|f| f.get("ok")).and_then(Value::as_bool) == Some(true))
    {
        verified = false;
    }
    Ok(Certification { verified, verification, per_inst_ver, opening_check, verification_note })
}

/// `run` of each of `items`, each on a thread of its own as far as the system starts them.
fn side_by_side<T: Sync, R: Send>(items: &[T], run: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let (found, _) = crate::step_io::par_then(items, |item| (run(item), Vec::<()>::new()), |()| ());
    found
}

/// Certifies the parts of an assembly's file, in each of `looks`: those with a check kept from an earlier export by that,
/// the others by their solids, read back from the file. A check that passed is kept for the next.
fn certify_instances(
    instances: &SceneInstances,
    looks: &[Look<'_>],
    read: impl FnOnce() -> Result<ParsedStep, StepReadError>,
    chord: f64,
    reuse: bool,
) -> Vec<(bool, Value, Vec<Value>)> {
    let assembly = assembly_of(instances.instances.iter().map(|i| i.0.as_str()));
    let prints_of = |look: &Look<'_>| kept::enabled().then(|| ink_fingerprints(look.ink, look.model, assembly?, &look.opts.params).ok()).flatten();
    let (parsed, prints) = std::thread::scope(|s| {
        let asked: Vec<_> = looks.iter().map(|look| std::thread::Builder::new().spawn_scoped(s, move || prints_of(look))).collect();
        let parsed = read();
        (parsed, asked.into_iter().map(|h| h.ok()?.join().ok()?).collect::<Vec<_>>())
    });
    let facts = parsed.as_ref().map(Facts::of).map_err(|e| e.to_string());
    let known: Vec<Known> = looks.iter().zip(&prints).map(|(look, prints)| instances.known(look, facts.as_ref().ok(), prints.as_ref(), chord, reuse)).collect();
    let wanted = facts.as_ref().map_or_else(|_| Vec::new(), |f| instances.wanted(&looks.iter().zip(&known).collect::<Vec<_>>(), f.solids()));

    std::thread::scope(|s| {
        // The bounds and weights of every part, asked for while the solids are read.
        let (main, mut prefetched, mut loaded) = (&looks[0], None, None);
        if let (true, Ok(parsed)) = (wanted.contains(&true), parsed) {
            let (send, mass) = std::sync::mpsc::channel();
            let (ink, model, params) = (main.ink, main.model, &main.opts.params);
            let bounds = std::thread::Builder::new().spawn_scoped(s, move || crate::ink_cli::ink_bounds_all(ink, model, assembly, params).ok()).ok();
            let _ = std::thread::Builder::new().spawn_scoped(s, move || send.send(crate::ink_cli::ink_mass_all(ink, model, assembly, params).ok()));
            let parsed = if wanted.contains(&false) { parsed.of(&wanted) } else { parsed };
            loaded = Some(load_step(parsed, None, chord));
            let bounds = bounds.and_then(|h| h.join().ok()).flatten();
            prefetched = Some(PrefetchedInk { bounds, mass: std::sync::Mutex::new(mass) });
        }
        let prefetched = std::sync::Mutex::new(prefetched);
        let jobs: Vec<_> = looks.iter().zip(&known).zip(&prints).enumerate().collect();
        side_by_side(&jobs, |(i, ((look, known), prints))| {
            let ahead = if *i == 0 { prefetched.lock().unwrap_or_else(|e| e.into_inner()).take() } else { None };
            let (ok, all, each, to_keep) = verify_scene(instances, look, facts.as_ref(), loaded.as_ref(), &wanted, known, ahead);
            // What was checked is what the prints were of: the model was not edited meanwhile.
            if !to_keep.is_empty() && prints.is_some() && prints_of(look) == **prints {
                to_keep.iter().for_each(|(key, c)| kept::keep_checked(*key, c));
            }
            (ok, all, each)
        })
    })
}

// Stage both files on the destination filesystem. Publish the STEP last, so a
// failed receipt write cannot replace the previous verified model.
fn publish(step: &Path, text: &str, receipt: &Path, payload: &Value) -> std::io::Result<()> {
    let parent = step.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = TempDir::new_in(parent, ".ink-step-").map_err(std::io::Error::other)?;
    let model = tmp.path.join("model");
    let evidence = tmp.path.join("receipt");
    fs::write(&model, text)?;
    fs::write(&evidence, serde_json::to_vec_pretty(payload)?)?;
    let previous = tmp.path.join("previous");
    if receipt.try_exists()? {
        fs::copy(receipt, &previous)?;
    }
    fs::rename(evidence, receipt)?;
    if let Err(e) = fs::rename(model, step) {
        if previous.exists() {
            fs::rename(previous, receipt)?;
        } else {
            fs::remove_file(receipt)?;
        }
        return Err(e);
    }
    Ok(())
}

/// The application protocol (`ap203`, `ap214` or `ap242`) a `--schema` name writes.
pub fn schema_family(schema: &str) -> Option<&'static str> {
    match schema {
        "AP203" => Some("ap203"),
        "AP214IS" | "AP214" => Some("ap214"),
        "AP242DIS" => Some("ap242"),
        _ => None,
    }
}

/// The receipt `format` of a written STEP file (`ap214-part`, `ap242-assembly`, ...), read from
/// its `FILE_SCHEMA` header so it describes what is on disk; `None` for an unrecognized header.
pub fn receipt_format(step_text: &str, is_assembly: bool) -> Option<String> {
    let header = step_text.split("ENDSEC;").next()?;
    let schema = header.split("FILE_SCHEMA").nth(1)?;
    let name = schema.trim_start_matches(|c: char| c == '(' || c == '\'' || c.is_whitespace());
    let family = [("AUTOMOTIVE_DESIGN", "ap214"), ("CONFIG_CONTROL_DESIGN", "ap203"), ("AP242_MANAGED_MODEL_BASED_3D_ENGINEERING", "ap242")]
        .iter()
        .find(|(prefix, _)| name.to_ascii_uppercase().starts_with(prefix))?
        .1;
    let kind = if is_assembly { "assembly" } else { "part" };
    Some(format!("{family}-{kind}"))
}

/// Extract canonicalized B-rep records for every body of a product. When a product carries
/// `>= 16` identical translated bodies (e.g. mounting-tape stem beds with 450–1,275 mushrooms),
/// extract and canonicalize the copy closest to the origin once and translate its exact `Brep`
/// record to each verified copy's position, avoiding both O(N) `to_record` overhead and conic
/// NURBS rounding drift on tiny revolved solids far from the origin.
fn product_body_records(
    prod_name: &str,
    bodies: &[(String, std::rc::Rc<solidcore_ops::Body>, Option<[f32; 3]>)],
) -> Result<Vec<(String, solidcore_record::brep::Brep, Option<[f32; 3]>)>, String> {
    use solidcore_ops::measure::PointClass;
    use std::collections::HashMap;

    let n = bodies.len();
    let mut out: Vec<Option<(String, solidcore_record::brep::Brep, Option<[f32; 3]>)>> = vec![None; n];
    if n >= 16 {
        let body_refs: Vec<&solidcore_ops::Body> = bodies.iter().map(|(_, b, _)| b.as_ref()).collect();
        let meta: Vec<Option<([usize; 3], ([f64; 3], [f64; 3]))>> = {
            use std::sync::Mutex;
            use std::sync::atomic::{AtomicUsize, Ordering};
            let workers = std::thread::available_parallelism().map_or(1, |w| w.get()).min(n).min(16);
            let next = AtomicUsize::new(0);
            let slots: Vec<Mutex<Option<([usize; 3], ([f64; 3], [f64; 3]))>>> = (0..n).map(|_| Mutex::new(None)).collect();
            std::thread::scope(|s| {
                let run = || loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    if let (Ok(cnt), Ok(bb)) = (body_refs[i].counts(), body_refs[i].bounds()) {
                        *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some((cnt, bb));
                    }
                };
                let handles: Vec<_> = (1..workers).map_while(|_| std::thread::Builder::new().spawn_scoped(s, run).ok()).collect();
                run();
                for h in handles {
                    let _ = h.join();
                }
            });
            slots.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
        };
        let mut clusters: HashMap<([usize; 3], [i64; 5]), Vec<(usize, ([f64; 3], [f64; 3]))>> = HashMap::new();
        for (i, m) in meta.into_iter().enumerate() {
            if let Some((cnt, (lo, hi))) = m {
                let q = |v: f64| (v * 1e4).round() as i64;
                let key = (cnt, [q(hi[0] - lo[0]), q(hi[1] - lo[1]), q(hi[2] - lo[2]), q(lo[2]), q(hi[2])]);
                clusters.entry(key).or_default().push((i, (lo, hi)));
            }
        }
        for mut members in clusters.into_values() {
            if members.len() < 16 {
                continue;
            }
            members.sort_by(|a, b| {
                let d2 = |bb: ([f64; 3], [f64; 3])| {
                    let cx = 0.5 * (bb.0[0] + bb.1[0]);
                    let cy = 0.5 * (bb.0[1] + bb.1[1]);
                    cx * cx + cy * cy
                };
                d2(a.1).total_cmp(&d2(b.1))
            });
            let Some((p0_pos, (p0_idx, (p0_lo, p0_hi)))) =
                members.iter().enumerate().find(|(_, (idx, _))| crate::step_io::safe_to_record(&bodies[*idx].1).is_ok()).map(|(pos, m)| (pos, *m))
            else {
                continue;
            };
            let Ok((mut rec0, _)) = crate::step_io::safe_to_record(&bodies[p0_idx].1) else {
                continue;
            };
            canonicalize_brep_surfaces(&mut rec0);
            crate::step_io::orient_rim_arcs(&mut rec0);
            let sz0 = [p0_hi[0] - p0_lo[0], p0_hi[1] - p0_lo[1], p0_hi[2] - p0_lo[2]];
            let mid0 = [0.5 * (p0_lo[0] + p0_hi[0]), 0.5 * (p0_lo[1] + p0_hi[1]), 0.5 * (p0_lo[2] + p0_hi[2])];
            let probes = [
                mid0,
                [mid0[0] + 0.23 * sz0[0], mid0[1] + 0.11 * sz0[1], mid0[2] + 0.27 * sz0[2]],
                [mid0[0] - 0.19 * sz0[0], mid0[1] + 0.21 * sz0[1], mid0[2] - 0.29 * sz0[2]],
                [mid0[0] + 0.13 * sz0[0], mid0[1] - 0.25 * sz0[1], mid0[2] + 0.17 * sz0[2]],
                [mid0[0] - 0.27 * sz0[0], mid0[1] - 0.14 * sz0[1], mid0[2] + 0.31 * sz0[2]],
                [mid0[0] + 0.31 * sz0[0], mid0[1] + 0.29 * sz0[1], mid0[2] - 0.21 * sz0[2]],
            ];
            let Ok(cls0_res) = bodies[p0_idx].1.classify_points(&probes) else { continue };
            let cls0: Vec<Option<PointClass>> = cls0_res.into_iter().map(Result::ok).collect();
            let mut probe_rec = rec0.clone();
            if !crate::step_io::translate_brep(&mut probe_rec, [0.0, 0.0, 0.0]) {
                continue;
            }
            out[p0_idx] = Some((bodies[p0_idx].0.clone(), rec0.clone(), bodies[p0_idx].2));
            // Verify every translated copy in parallel across threads using `&Body` (Send + Sync).
            let body_refs: Vec<&solidcore_ops::Body> = bodies.iter().map(|(_, b, _)| b.as_ref()).collect();
            let verified: Vec<Option<[f64; 3]>> = {
                use std::sync::Mutex;
                use std::sync::atomic::{AtomicUsize, Ordering};
                let workers = std::thread::available_parallelism().map_or(1, |w| w.get()).min(members.len()).min(16);
                let next = AtomicUsize::new(0);
                let slots: Vec<Mutex<Option<[f64; 3]>>> = (0..members.len()).map(|_| Mutex::new(None)).collect();
                std::thread::scope(|s| {
                    let run = || loop {
                        let pos = next.fetch_add(1, Ordering::Relaxed);
                        if pos >= members.len() {
                            break;
                        }
                        if pos == p0_pos {
                            continue;
                        }
                        let (idx, (lo, hi)) = members[pos];
                        if (lo[2] - p0_lo[2]).abs() > 1e-6 || (hi[2] - p0_hi[2]).abs() > 1e-6 || ((hi[0] - lo[0]) - sz0[0]).abs() > 1e-6 || ((hi[1] - lo[1]) - sz0[1]).abs() > 1e-6
                        {
                            continue;
                        }
                        let d = [lo[0] - p0_lo[0], lo[1] - p0_lo[1], lo[2] - p0_lo[2]];
                        let shifted = probes.map(|p| [p[0] + d[0], p[1] + d[1], p[2] + d[2]]);
                        let Ok(clsi) = body_refs[idx].classify_points(&shifted) else { continue };
                        if clsi.into_iter().map(Result::ok).zip(&cls0).any(|(a, b)| a != *b) {
                            continue;
                        }
                        *slots[pos].lock().unwrap_or_else(|e| e.into_inner()) = Some(d);
                    };
                    let handles: Vec<_> = (1..workers).map_while(|_| std::thread::Builder::new().spawn_scoped(s, run).ok()).collect();
                    run();
                    for h in handles {
                        let _ = h.join();
                    }
                });
                slots.into_iter().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
            };
            for (pos, &(idx, _)) in members.iter().enumerate() {
                if let Some(d) = verified[pos] {
                    let mut rec = rec0.clone();
                    if crate::step_io::translate_brep(&mut rec, d) {
                        out[idx] = Some((bodies[idx].0.clone(), rec, bodies[idx].2));
                    }
                }
            }
        }
    }
    let mut pbodies = Vec::with_capacity(n);
    for (i, slot) in out.into_iter().enumerate() {
        if let Some(entry) = slot {
            pbodies.push(entry);
        } else {
            let (bname, body, color) = &bodies[i];
            let (mut rec, _) = crate::step_io::safe_to_record(body).map_err(|e| format!("to_record failed for {prod_name}/{bname}: {e}"))?;
            canonicalize_brep_surfaces(&mut rec);
            crate::step_io::orient_rim_arcs(&mut rec);
            pbodies.push((bname.clone(), rec, *color));
        }
    }
    Ok(pbodies)
}

/// The records of a product's bodies as the file is written from them: those an earlier export kept, or made here.
fn records_of(prod: &SceneProduct) -> Result<Vec<(String, Arc<Brep>, Option<[f32; 3]>)>, String> {
    let kept = prod.bodies.iter().map(|(name, shape, color)| match shape {
        Shape::Kept(rec) => Some((name.clone(), Arc::clone(rec), *color)),
        Shape::Built(_) | Shape::Written => None,
    });
    if let Some(all) = kept.collect::<Option<Vec<_>>>().filter(|all| !all.is_empty()) {
        return Ok(all);
    }
    let built = |(name, shape, color): &(String, Shape, _)| Some((name.clone(), Rc::clone(shape.built()?), *color));
    let bodies = prod.bodies.iter().map(built).collect::<Option<Vec<_>>>().ok_or("a product half kept and half built")?;
    Ok(product_body_records(&prod.name, &bodies)?.into_iter().map(|(name, rec, color)| (name, Arc::new(rec), color)).collect())
}

/// The bodies this export built, each to be kept with the records written of it, but for the products that `failed`.
fn to_keep(scene: &ExportScene, written: &[StepProductInput], failed: impl Fn(usize) -> bool) -> Vec<(u128, KeptBody)> {
    let mut out: Vec<(u128, KeptBody)> = Vec::new();
    for (i, (prod, input)) in scene.products.iter().zip(written).enumerate() {
        let Some((keep, mirrored)) = &prod.keep else { continue };
        if failed(i) || prod.bodies.iter().any(|b| b.1.kept()) || prod.bodies.is_empty() {
            continue;
        }
        let i = out.iter().position(|(key, _)| *key == keep.key).unwrap_or_else(|| {
            out.push((keep.key, (*keep.body).clone()));
            out.len() - 1
        });
        out[i].1.solids[usize::from(*mirrored)] = Some(input.bodies.iter().map(|b| Arc::clone(&b.1)).collect());
    }
    out
}

/// A B-rep may write several disconnected solids. Count the writer's actual topology,
/// independently of how many solids the reference file claims for this instance.
fn step_product(prod: &SceneProduct) -> Result<(StepProductInput, usize), String> {
    let bodies = records_of(prod)?;
    let mut count = 0;
    for (name, rec, _) in &bodies {
        let layout = solidcore_step::write::topology::layout(rec).map_err(|e| format!("STEP layout for {name}: {e}"))?;
        // all of a body's open shells are written as one item, and all its loose closed ones as another
        count += layout.solids.len() + [layout.sheets, layout.closed_sheets].iter().filter(|shells| !shells.is_empty()).count();
    }
    Ok((StepProductInput { name: prod.name.clone(), bodies, children: prod.children.clone(), pmi: prod.pmi.clone() }, count))
}

/// The STEP text of `scene` (`file_name` in its header) together with each product's written
/// solid+sheet count, reusing the already-extracted B-rep records without re-running `to_record`,
/// and those records.
fn scene_step_text_with_counts(scene: &ExportScene, schema: &str, file_name: &str) -> Result<(String, Vec<usize>, Vec<StepProductInput>), String> {
    let mut step_products: Vec<StepProductInput> = Vec::with_capacity(scene.products.len());
    let mut solid_counts: Vec<usize> = Vec::with_capacity(scene.products.len());
    for prod in &scene.products {
        let (product, count) = step_product(prod)?;
        solid_counts.push(count);
        step_products.push(product);
    }
    let text = write_step_products(&step_products, scene.root_idx, schema, file_name, &scene.root_name)?;
    Ok((text, solid_counts, step_products))
}

/// The STEP text of `scene` (`file_name` in its header): each SolidCore body as a neutral B-rep
/// record, its surfaces canonical, in a named product tree.
#[cfg(test)]
pub fn scene_step_text(scene: &ExportScene, schema: &str, file_name: &str) -> Result<String, String> {
    scene_step_text_with_counts(scene, schema, file_name).map(|(text, ..)| text)
}

/// Match the file to Ink's expanded target paths before replay. Read each product in
/// STEP occurrence order, even if the file lists siblings in a different order.
pub fn verify_assembly(ink_path: &Path, step: &Path, mode: &str, opts: &VerifyOptions, targets: &[&str]) -> Result<Value, String> {
    let t0 = Instant::now();
    let parsed = crate::step_io::parse_step(step).map_err(|e| e.to_string())?;
    let mismatch = |reason: String| {
        json!({
            "ok": false, "passed": false, "verdict": "FAIL", "backend": "solidcore", "mode": "per-instance",
            "target": opts.target, "reasons": [reason], "seconds": round3(t0.elapsed().as_secs_f64()),
        })
    };
    if let Err(reason) = parsed.check_assembly(targets) {
        return Ok(mismatch(reason));
    }

    let mut eval = InkEvaluator::new(mode, &opts.params)?;
    eval.freeform = opts.freeform;
    let ctx = InkCtx::default().with_warm_workers();
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get()).min(PREBUILD_WORKERS);
    let mut scene = eval.replay(&ctx, ink_path, opts.target.as_deref(), &opts.params, workers, true).map_err(eval_error)?;
    if !scene.is_assembly || scene.instance_targets.len() != targets.len() {
        return Err("STEP replay did not resolve the same assembly as Ink".into());
    }
    let counts = scene.products.iter().map(|p| step_product(p).map(|(_, count)| count)).collect::<Result<Vec<_>, _>>()?;
    let (ranged, sources) = (matches!(eval.ranges.get(), Some(Ok(_))), Arc::clone(&eval.read));
    drop(eval);
    let_go(&mut scene);
    let mut instances = SceneInstances::of_with_counts(&scene, &counts);
    let mut by_path: BTreeMap<_, _> = instances.instances.into_iter().map(|item| (item.0.clone(), item)).collect();
    instances.instances = Vec::with_capacity(targets.len());
    for (path, count) in &parsed.leaves {
        let item = by_path.remove(path).ok_or_else(|| format!("STEP replay missing Ink instance {path}"))?;
        if item.1 != *count {
            return Ok(mismatch(format!("STEP instance {path} has {count} solids, expected {}", item.1)));
        }
        instances.instances.push(item);
    }

    let sha256 = parsed.sha256.clone();
    let tmp = TempDir::new("ink-step-verify-")?;
    let Certification { verified, mut verification, per_inst_ver, opening_check, verification_note } =
        certify_model(&ctx, ink_path, step, &scene, Some(&instances), opts, mode, ranged, true, &tmp, || Ok(parsed))?;
    if let Some(file) = sources.changed() {
        return Err(changed_meanwhile(&file));
    }
    verification["ok"] = json!(verified);
    verification["passed"] = json!(verified);
    verification["verdict"] = json!(if verified { "PASS" } else { "FAIL" });
    verification["backend"] = json!("solidcore");
    verification["ink"] = json!(ink_path);
    verification["step"] = json!(step);
    verification["step_sha256"] = json!(sha256);
    verification["target"] = json!(opts.target);
    verification["thread_mode"] = json!(mode);
    verification["threads"] = json!(summarize_threads(&scene.threads));
    verification["per_instance_verification"] = Value::Array(per_inst_ver);
    if let Some(note) = verification_note {
        verification["verification_note"] = Value::String(note);
    }
    if !opening_check.is_null() {
        verification["opening_check"] = opening_check;
    }
    if instances.fitted {
        verification["fitted"] = fitted_summary(&verification, opts.tol_mm.min(FREEFORM_TOL_MM));
    }
    verification["seconds"] = json!(round3(t0.elapsed().as_secs_f64()));
    Ok(verification)
}

fn eval_error(e: EvalError) -> String {
    match e {
        EvalError::Refused(mut r) => {
            r.locate();
            r.located_message()
        }
        EvalError::Runtime(m) => m,
    }
}

/// `ink step verify --threads tap-drill|nominal`: `step` (an export made with those threads)
/// against the shadow of the model its export was certified against, each helical thread the
/// cylinder it was written as. Evaluates the model once to find its threads and sources.
pub fn verify_with_threads(ink_path: &Path, step: &Path, mode: &str, opts: &VerifyOptions) -> Result<Value, String> {
    let mut eval = InkEvaluator::new(mode, &opts.params)?;
    eval.freeform = opts.freeform;
    let scene = eval.evaluate_file(ink_path, opts.target.as_deref()).map_err(eval_error)?;
    let patches = shadow_thread_patches(&scene.threads, mode)?;
    let tmp = TempDir::new("ink-step-verify-")?;
    let (root, ctx) =
        if patches.is_empty() { (ink_path.to_path_buf(), InkCtx::default()) } else { build_shadow(ink_path, &patches, &scene.loaded_files, &tmp.path.join("shadow"))? };
    let mut res = verify_step_ink(&ctx, &root, step, opts).map_err(|e| e.to_string())?;
    let summarized = summarize_threads(&scene.threads);
    res["thread_mode"] = json!(mode);
    res["verification_note"] = json!(format!(
        "Verified against a shadow of the model with its {} helical thread(s) made {mode} profiles, retaining any axial taper, as `ink step export --threads {mode}` writes them.",
        summarized.len()
    ));
    res["threads"] = json!(summarized);
    Ok(res)
}

/// The receipt's fitted tier: its tolerance and the worst measured maxima, both ways, over the
/// fitted parts.
fn fitted_summary(payload: &Value, tol_mm: f64) -> Value {
    let parts: Vec<&Value> = match payload.get("per_instance_verification").and_then(Value::as_array) {
        Some(pv) => pv.iter().filter_map(|v| v.get("fitted")).collect(),
        None => payload.get("verification").and_then(|v| v.get("fitted")).into_iter().collect(),
    };
    let worst = |k: &str| parts.iter().filter_map(|p| p.get(k).and_then(Value::as_f64)).fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))));
    json!({
        "tier": "sampled-fitted",
        "tol_mm": tol_mm,
        "parts": parts.len(),
        "step_to_ink_max_mm": worst("step_to_ink_max_mm"),
        "ink_to_step_max_mm": worst("ink_to_step_max_mm"),
        "bracket_max_mm": worst("bracket_max_mm"),
        "evidence": "sampled, not a continuous Hausdorff proof",
    })
}

fn summarize_threads(records: &[ThreadRecord]) -> Vec<ThreadRecord> {
    let mut out: Vec<ThreadRecord> = Vec::new();
    for r in records {
        let dup = out.iter().any(|x| {
            x.op == r.op
                && (x.nominal_diameter_mm - r.nominal_diameter_mm).abs() < 1e-6
                && (x.pitch_mm - r.pitch_mm).abs() < 1e-6
                && x.mode == r.mode
                && (x.radial_offset_mm - r.radial_offset_mm).abs() < 1e-6
        });
        if !dup {
            out.push(r.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_publication_preserves_the_other_file() {
        let tmp = TempDir::new("ink-step-publish-").unwrap();
        let model = tmp.path.join("part.step");
        let receipt = tmp.path.join("part.step-receipt.json");
        fs::create_dir(&model).unwrap();
        fs::write(&receipt, "old").unwrap();
        assert!(publish(&model, "new", &receipt, &json!({})).is_err());
        assert_eq!(fs::read_to_string(&receipt).unwrap(), "old");
        assert!(publish(&receipt, "new", &model, &json!({})).is_err());
        assert_eq!(fs::read_to_string(&receipt).unwrap(), "old");
    }

    #[test]
    fn receipt_format_reads_the_written_header() {
        let header = |s: &str| format!("ISO-10303-21;\nHEADER;\nFILE_SCHEMA(({s}));\nENDSEC;\nDATA;\n");
        let cases = [
            ("'AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'", "ap214"),
            ("'CONFIG_CONTROL_DESIGN'", "ap203"),
            ("'AP242_MANAGED_MODEL_BASED_3D_ENGINEERING_MIM_LF { 1 0 10303 442 1 1 4 }'", "ap242"),
        ];
        for (schema, family) in cases {
            assert_eq!(receipt_format(&header(schema), false), Some(format!("{family}-part")));
            assert_eq!(receipt_format(&header(schema), true), Some(format!("{family}-assembly")));
        }
        assert_eq!(receipt_format(&header("'IFC4'"), false), None);
        assert_eq!(receipt_format("DATA;\n#1=FILE_SCHEMA;", false), None);
    }
}
