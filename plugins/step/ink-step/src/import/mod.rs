//! Pure-Rust deterministic STEP -> Ink importer (`ink step import`).
//!
//! Reads each solid's faces as exact surfaces (`faces`), finds a construction that has every one
//! of them: a base and the features cut into and added to it (`solve`, on the planar regions of
//! `geom2`), and writes it as Ink with named numbers (`emit`). It then injects the extracted
//! mounting `(frame ...)` definitions, keeps the original beside it as `.source.step`, and
//! certifies the result via `ink check` and `verify_step_ink`.
//!
//! What it cannot explain whole, or cannot certify, it does not call an import: the answer is
//! `needs_agent_fallback` or `verification_failed`, with the faces that are missing, the full
//! B-rep inventory, and what was understood as a `.draft.ink` that fails its own requirement.

mod emit;
mod faces;
mod geom2;
mod layers;
mod outputs;
mod recognize;
mod solve;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{Value, json};

use crate::frames::{MountingFrame, build_assembly_ink, extract_mounting_frames, inject_frames_into_body};
use crate::ink_cli::{InkCtx, ink_check, ink_eval};
use crate::math::round3;
use crate::step_io::{LoadedStep, StepReadError, read_step};
use crate::verify::{TempDir, VerifyOptions, inspect_loaded_step_json, verify_loaded_step_ink, verify_many_loaded_step_ink};

use self::layers::Asked;
use self::outputs::Outputs;
use self::recognize::{Recognized, recognize};

pub struct ImportOptions {
    pub solid: Option<usize>,
    pub assembly: bool,
    pub extract_frames: bool,
    pub tol_mm: f64,
    pub vol_tol_pct: f64,
    pub samples: usize,
    pub no_verify: bool,
    pub keep_step_copy: bool,
    pub attrs: Vec<String>,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self { solid: None, assembly: false, extract_frames: true, tol_mm: 0.05, vol_tol_pct: 0.5, samples: 4000, no_verify: false, keep_step_copy: true, attrs: Vec::new() }
    }
}

fn with_suffix(path: &Path, new_suffix: &str) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "out".to_string());
    let file_name = format!("{stem}{new_suffix}");
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.join(file_name),
        _ => PathBuf::from(file_name),
    }
}

fn solid_frames_for(extract_frames: bool, by_solid: &BTreeMap<String, Vec<MountingFrame>>, s_idx: usize) -> Vec<MountingFrame> {
    if extract_frames { by_solid.get(&s_idx.to_string()).cloned().unwrap_or_default() } else { Vec::new() }
}

fn extract_check_warnings(check_res: &Value) -> Vec<Value> {
    check_res.get("warnings").and_then(|v| v.as_array()).cloned().unwrap_or_default()
}

/// The original, to keep beside what was read from it.
fn kept_step(keep: bool, step_abs: &Path, kept: &Path) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    if !keep {
        return Ok(Vec::new());
    }
    let bytes = fs::read(step_abs).map_err(|e| format!("failed reading {}: {e}", step_abs.display()))?;
    Ok(vec![(kept.to_path_buf(), bytes)])
}

/// What was understood of a part that did not import, for `<out>.draft.ink`: what is wrong with
/// it at its head, and a requirement that fails for as long as it is a draft.
fn draft_of(out: &Path, header: &str, ink: &str, wrong: &[String]) -> (PathBuf, Vec<u8>) {
    let list: String = wrong.iter().map(|w| format!(";   {}\n", w.replace('\n', " "))).collect();
    let text = format!(
        "; DRAFT, NOT THE PART: it differs from the STEP file where listed here.\n{list}\
         ; Once `ink step verify` passes, delete this note and the requirement at the end.\n{header}{ink}\n\
         (require unfinished-step-draft (value {} <= 0))\n",
        wrong.len().max(1)
    );
    (with_suffix(out, ".draft.ink"), text.into_bytes())
}

/// The text to go on with, why it is no import if it is not, and what is wrong with it: a
/// construction that has everything is still only as good as its words, so they are asked at the
/// same layers, and beside the surface all over it.
fn settled(ctx: &InkCtx, tmp: &Path, found: &Recognized) -> Result<(Result<String, String>, Option<String>, Vec<String>), String> {
    let refusal = found.refusal();
    let (Ok(text), None) = (&found.ink, &refusal) else { return Ok((found.ink.clone(), refusal, found.wrong_lines())) };
    let mut first = Vec::new();
    for t in std::iter::once(text).chain(found.drafted.as_ref().filter(|d| *d != text)) {
        let wrong = text_differs(ctx, t, tmp, &found.asked)?;
        if wrong.is_empty() {
            return Ok((Ok(t.clone()), None, wrong));
        }
        if first.is_empty() {
            first = wrong;
        }
    }
    Ok((Ok(text.clone()), Some(first[0].clone()), first))
}

/// Where `text` is not what the solid is.
fn text_differs(ctx: &InkCtx, text: &str, tmp: &Path, asked: &[Asked]) -> Result<Vec<String>, String> {
    let file = tmp.join("asked.ink");
    fs::write(&file, text).map_err(|e| format!("failed writing staged ink: {e}"))?;
    let points: Vec<[f64; 3]> = asked.iter().map(|a| a.at).collect();
    let got = ink_eval(ctx, &file, &points, tmp, "asked", None, &[])?;
    // By a face, a few microns of rounding turn the answer; more than that is a difference.
    let wrong = asked.iter().zip(&got.signed_dists).filter(|(a, v)| (**v < 0.0) != a.solid && (a.clear || v.abs() > 0.01));
    let say = |(a, _): (&Asked, &f64)| {
        let [x, y, z] = a.at.map(round3);
        let (is, not) = if a.solid { ("air", "solid") } else { ("solid", "air") };
        format!("every face is in the construction found, but written as Ink it is {is} at ({x} {y} {z}), where the solid has {} mm of {not}", round3(a.thick))
    };
    Ok(wrong.map(say).take(5).collect())
}

pub fn import_step(step_path: &Path, out_ink: Option<&Path>, opts: &ImportOptions) -> Result<Value, String> {
    let t0 = Instant::now();
    if !step_path.is_file() {
        return Err(format!("STEP file not found: {}", step_path.display()));
    }
    let step_abs = fs::canonicalize(step_path).unwrap_or_else(|_| step_path.to_path_buf());
    let out_path = match out_ink {
        Some(p) if p.is_absolute() => p.to_path_buf(),
        Some(p) => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(p),
        None => with_suffix(&step_abs, ".ink"),
    };
    let ctx = InkCtx::default();
    let outputs = Outputs::open(&out_path, &step_abs)?;

    // Read STEP ONCE at verification chord deflection (or 0.02mm when --no-verify),
    // eliminating the duplicate inspect + read_step + N verify re-reads!
    let read_chord = if opts.no_verify { 0.02 } else { (opts.tol_mm * 0.1).clamp(0.002, 0.01) };
    let loaded = match read_step(&step_abs, None, read_chord) {
        Ok(d) => d,
        Err(StepReadError::Failed(e)) => return Err(e),
    };
    let step_hash = loaded.sha256.clone();
    let inspection = inspect_loaded_step_json(&loaded, t0.elapsed().as_secs_f64());

    let n_solids = loaded.solid_summaries.len();
    let step_name = step_abs.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "input.step".to_string());

    if !loaded.read_failures.is_empty() {
        let mut answer = json!({
            "ok": false,
            "passed": false,
            "status": "needs_agent_fallback",
            "backend": "solidcore",
            "reason": crate::verify::unread(&loaded),
            "step": step_abs.to_string_lossy(),
            "step_sha256": step_hash,
            "inspection": inspection,
            "next_step": "Re-export the file from the source CAD system: some of its solids cannot be read here.",
            "seconds": round3(t0.elapsed().as_secs_f64()),
        });
        outputs.put(Vec::new(), &mut answer)?;
        return Ok(answer);
    }
    if n_solids > 1 && opts.solid.is_none() && !opts.assembly {
        return Ok(json!({
            "ok": false,
            "passed": false,
            "status": "needs_agent_fallback",
            "backend": "solidcore",
            "reason": format!(
                "STEP contains {n_solids} solids (multi-body or assembly). \
                 Specify --assembly to import all solids as a verified Ink assembly, \
                 --solid N (0-indexed) to import one solid, or author an Ink assembly \
                 using the extracted per-solid bounds, features, and mounting frames below."
            ),
            "step": step_abs.to_string_lossy(),
            "step_sha256": step_hash,
            "inspection": inspection,
            "next_step": format!(
                "Run `ink step import {step_name} <out.ink> --assembly` for a multi-body Ink assembly, \
                 or `--solid 0` for a single body."
            ),
            "seconds": round3(t0.elapsed().as_secs_f64()),
        }));
    }

    let frame_bundle = extract_mounting_frames(&loaded);
    let ref_step_path = with_suffix(&out_path, ".source.step");
    let rel_ref = if opts.keep_step_copy {
        ref_step_path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| step_name.clone())
    } else {
        step_abs.to_string_lossy().to_string()
    };

    // Multi-solid assembly import
    if n_solids > 1 && opts.assembly && opts.solid.is_none() {
        return import_assembly(&ctx, &loaded, &step_abs, &out_path, &ref_step_path, &rel_ref, &step_name, &step_hash, &frame_bundle.by_solid, inspection, opts, outputs, t0);
    }

    // Single solid import (or `--solid N`)
    let s_idx = opts.solid.unwrap_or(0);
    if s_idx >= loaded.solid_summaries.len() {
        return Err(format!("STEP has {} solid(s); --solid {s_idx} is out of range (0-indexed)", loaded.solid_summaries.len()));
    }
    let solid_flag = opts.solid.map(|i| format!(" --solid {i}")).unwrap_or_default();
    let found = recognize(&loaded, s_idx, "part", &opts.attrs);
    let tmp = TempDir::new("ink-step-import-")?;
    let (text, refusal, wrong) = settled(&ctx, &tmp.path, &found)?;
    let solid_header = opts.solid.map(|i| format!("; source-step-solid: {i}\n")).unwrap_or_default();
    let header = format!(
        "; imported-from-step: {rel_ref}\n\
         ; source-step-sha256: {step_hash}\n\
         ; source-step-original: {step_name}\n\
         {solid_header}"
    );
    let mut raw_ink = match (text, refusal) {
        (Ok(code), None) => code,
        (draft, reason) => {
            let draft = draft.ok().map(|d| draft_of(&out_path, &header, &d, &wrong));
            let mut answer = json!({
                "ok": false,
                "passed": false,
                "status": "needs_agent_fallback",
                "backend": "solidcore",
                "reason": reason,
                "draft": draft.as_ref().map(|d| d.0.to_string_lossy()),
                "missed_faces": found.missed,
                "wrong_layers": found.layers,
                "wrong": wrong,
                "step": step_abs.to_string_lossy(),
                "step_sha256": step_hash,
                "solid_index": opts.solid,
                "inspection": inspection,
                "next_step": format!(
                    "Finish the draft (`missed_faces` are faces it lacks, `wrong_layers` places it differs in with every face there), or author the part from `inspection.features` \
                     and `inspection.mounting_frames`, then validate with `ink step verify <model.ink> {}{solid_flag}`.",
                    step_abs.display()
                ),
                "seconds": round3(t0.elapsed().as_secs_f64()),
            });
            answer_with(outputs, draft.into_iter().collect(), kept_step(opts.keep_step_copy, &step_abs, &ref_step_path)?, &mut answer)?;
            return Ok(answer);
        }
    };

    let solid_frames = solid_frames_for(opts.extract_frames, &frame_bundle.by_solid, s_idx);
    if !solid_frames.is_empty() {
        raw_ink = inject_frames_into_body(&raw_ink, &solid_frames);
    }

    let final_ink = format!("{header}{raw_ink}");

    let staged_final = tmp.path.join(out_path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "imported.ink".to_string()));
    fs::write(&staged_final, &final_ink).map_err(|e| format!("failed writing staged ink: {e}"))?;

    let check_warnings = extract_check_warnings(&ink_check(&ctx, &staged_final, &[])?);

    let mut verification = Value::Null;
    if !opts.no_verify {
        let vopts = VerifyOptions { solid: opts.solid, tol_mm: opts.tol_mm, vol_tol_pct: opts.vol_tol_pct, samples: opts.samples, ..VerifyOptions::default() };
        let v = if opts.solid.is_some() {
            let slice = loaded.slice_solids(s_idx..s_idx + 1);
            verify_loaded_step_ink(&ctx, &staged_final, &slice, &vopts)
        } else {
            verify_loaded_step_ink(&ctx, &staged_final, &loaded, &vopts)
        }
        .map_err(|e| e.to_string())?;
        let ok = v["ok"].as_bool().unwrap_or(false) && check_warnings.is_empty();
        verification = v;
        if !ok {
            let text = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_string);
            let wrong: Vec<String> = verification["reasons"].as_array().into_iter().flatten().chain(&check_warnings).map(text).collect();
            let draft = draft_of(&out_path, &header, &raw_ink, &wrong);
            let mut answer = json!({
                "ok": false,
                "passed": false,
                "status": "verification_failed",
                "backend": "solidcore",
                "reason": "Generated Ink did not pass independent STEP<->Ink verification or `ink check`.",
                "wrong": wrong,
                "draft": draft.0.to_string_lossy(),
                "ink_check_warnings": check_warnings,
                "verification": verification,
                "inspection": inspection,
                "next_step": format!(
                    "Inspect `verification.reasons` and `verification.surface.*.worst` coordinates, \
                     repair the draft and re-run \
                     `ink step verify <model.ink> {}{solid_flag}`.",
                    step_abs.display()
                ),
                "seconds": round3(t0.elapsed().as_secs_f64()),
            });
            answer_with(outputs, vec![draft], kept_step(opts.keep_step_copy, &step_abs, &ref_step_path)?, &mut answer)?;
            return Ok(answer);
        }
    }

    let mut files = kept_step(opts.keep_step_copy, &step_abs, &ref_step_path)?;
    files.push((out_path.clone(), final_ink.into_bytes()));

    let mut receipt = json!({
        "ok": true,
        "passed": true,
        "status": if opts.no_verify { "imported_unverified" } else { "imported" },
        "backend": "solidcore",
        "verified": !opts.no_verify,
        "ink": out_path.to_string_lossy(),
        "files": [out_path.to_string_lossy()],
        "source_step": step_abs.to_string_lossy(),
        "kept_step_reference": opts.keep_step_copy.then(|| ref_step_path.to_string_lossy()),
        "source_step_sha256": step_hash,
        "solid_index": opts.solid,
        "converter": "solidcore-step2ink",
        "mounting_frames_injected": solid_frames.len(),
        "mounting_frames": solid_frames,
        "ink_check_warnings": check_warnings,
        "verification": verification,
        "seconds": round3(t0.elapsed().as_secs_f64()),
    });
    outputs.put(files, &mut receipt)?;
    Ok(receipt)
}

/// Leaves drafts and the original they are of, or nothing, where the last answer stood.
fn answer_with(outputs: Outputs, drafts: Vec<(PathBuf, Vec<u8>)>, mut kept: Vec<(PathBuf, Vec<u8>)>, answer: &mut Value) -> Result<(), String> {
    if drafts.is_empty() {
        kept.clear();
    }
    kept.extend(drafts);
    // The receipt says what this was; the inventory stays in the answer.
    let mut receipt = answer.clone();
    receipt.as_object_mut().map(|r| r.remove("inspection"));
    outputs.put(kept, &mut receipt)?;
    answer["receipt"] = receipt["receipt"].clone();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn import_assembly(
    ctx: &InkCtx,
    loaded: &LoadedStep,
    step_abs: &Path,
    out_path: &Path,
    ref_step_path: &Path,
    rel_ref: &str,
    step_name: &str,
    step_hash: &str,
    frames_by_solid: &BTreeMap<String, Vec<MountingFrame>>,
    inspection: Value,
    opts: &ImportOptions,
    outputs: Outputs,
    t0: Instant,
) -> Result<Value, String> {
    let n_solids = loaded.solid_summaries.len();
    let tmp = TempDir::new("ink-step-asm-import-")?;
    let stem = out_path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "assembly".to_string());

    let mut converted: Vec<(usize, String, String, Vec<MountingFrame>)> = Vec::new();
    let mut failed_solids: Vec<Value> = Vec::new();
    let mut drafts: Vec<(PathBuf, Vec<u8>)> = Vec::new();

    let slots: Vec<std::sync::Mutex<Option<Recognized>>> = (0..n_solids).map(|_| std::sync::Mutex::new(None)).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    crate::step_io::run_workers(std::thread::available_parallelism().map_or(1, |n| n.get()).min(n_solids), |_| {
        while let Some(slot) = {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            slots.get(i).map(|s| (i, s))
        } {
            *slot.1.lock().unwrap_or_else(|e| e.into_inner()) = Some(recognize(loaded, slot.0, "part", &opts.attrs));
        }
    });
    for (s_idx, slot) in slots.into_iter().enumerate() {
        let part_name = format!("{stem}_solid_{s_idx}.ink");
        let Some(found) = slot.into_inner().unwrap_or_else(|e| e.into_inner()) else { continue };
        let (text, refusal, wrong) = settled(ctx, &tmp.path, &found)?;
        let part_header = format!(
            "; imported-from-step: {rel_ref}\n\
             ; source-step-sha256: {step_hash}\n\
             ; source-step-original: {step_name}\n\
             ; source-step-solid: {s_idx}\n"
        );
        match (text, refusal) {
            (Ok(mut raw_ink), None) => {
                let solid_frames = solid_frames_for(opts.extract_frames, frames_by_solid, s_idx);
                if !solid_frames.is_empty() {
                    raw_ink = inject_frames_into_body(&raw_ink, &solid_frames);
                }
                let final_part = format!("{part_header}{raw_ink}");
                fs::write(tmp.path.join(&part_name), &final_part).map_err(|e| format!("failed writing staged part: {e}"))?;
                converted.push((s_idx, part_name, final_part, solid_frames));
            }
            (draft, reason) => {
                let draft = draft.ok().map(|d| draft_of(&out_path.with_file_name(&part_name), &part_header, &d, &wrong));
                failed_solids.push(json!({
                    "solid_idx": s_idx,
                    "reason": reason,
                    "draft": draft.as_ref().map(|d| d.0.to_string_lossy()),
                    "missed_faces": found.missed,
                    "wrong_layers": found.layers,
                }));
                drafts.extend(draft);
            }
        }
    }

    if !failed_solids.is_empty() {
        let mut answer = json!({
            "ok": false,
            "passed": false,
            "status": "needs_agent_fallback",
            "backend": "solidcore",
            "reason": format!(
                "Multi-solid STEP assembly import failed on {}/{n_solids} solid(s).",
                failed_solids.len()
            ),
            "step": step_abs.to_string_lossy(),
            "step_sha256": step_hash,
            "converted_solids": converted.iter().map(|c| c.0).collect::<Vec<_>>(),
            "failed_solids": failed_solids,
            "inspection": inspection,
            "next_step": format!(
                "Author clean parametric `.ink` for the failed solid(s) using `inspection.features` and \
                 `inspection.mounting_frames` or verify each solid with \
                 `ink step verify <asm.ink> {step_name} --solid N --target root/solid_N`."
            ),
            "seconds": round3(t0.elapsed().as_secs_f64()),
        });
        answer_with(outputs, drafts, kept_step(opts.keep_step_copy, step_abs, ref_step_path)?, &mut answer)?;
        return Ok(answer);
    }

    let asm_header = format!(
        "; imported-from-step-assembly: {rel_ref}\n\
         ; source-step-sha256: {step_hash}\n\
         ; source-step-original: {step_name}\n\
         ; source-step-solids: {n_solids}\n"
    );
    let part_entries: Vec<(usize, String, Vec<MountingFrame>)> = converted.iter().map(|(i, name, _, f)| (*i, name.clone(), f.clone())).collect();
    let asm_ink = build_assembly_ink(&asm_header, &part_entries, "root");
    let staged_asm = tmp.path.join(out_path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "assembly.ink".to_string()));
    fs::write(&staged_asm, &asm_ink).map_err(|e| format!("failed writing staged assembly: {e}"))?;

    let check_warnings = extract_check_warnings(&ink_check(ctx, &staged_asm, &[])?);

    let mut per_solid_ver: Vec<Value> = Vec::new();
    if !opts.no_verify {
        let mut all_ok = check_warnings.is_empty();
        let slices: Vec<(LoadedStep, VerifyOptions)> = converted
            .iter()
            .map(|(s_idx, _, _, _)| {
                (
                    loaded.slice_solids(*s_idx..*s_idx + 1),
                    VerifyOptions {
                        solid: Some(*s_idx),
                        target: Some(format!("root/solid_{s_idx}")),
                        tol_mm: opts.tol_mm,
                        vol_tol_pct: opts.vol_tol_pct,
                        samples: opts.samples,
                        ..VerifyOptions::default()
                    },
                )
            })
            .collect();
        let batch_items: Vec<(&LoadedStep, VerifyOptions)> = slices.iter().map(|(slice, vopts)| (slice, vopts.clone())).collect();
        for res in verify_many_loaded_step_ink(ctx, &staged_asm, &batch_items) {
            let v = res.map_err(|e| e.to_string())?;
            if !v["ok"].as_bool().unwrap_or(false) {
                all_ok = false;
            }
            per_solid_ver.push(v);
        }
        if !all_ok {
            let mut answer = json!({
                "ok": false,
                "passed": false,
                "status": "verification_failed",
                "backend": "solidcore",
                "reason": "One or more solids in the imported assembly failed independent STEP<->Ink verification or `ink check`.",
                "ink_check_warnings": check_warnings,
                "per_solid_verification": per_solid_ver,
                "inspection": inspection,
                "seconds": round3(t0.elapsed().as_secs_f64()),
            });
            answer_with(outputs, Vec::new(), Vec::new(), &mut answer)?;
            return Ok(answer);
        }
    }

    let mut files = kept_step(opts.keep_step_copy, step_abs, ref_step_path)?;
    let mut written_parts: Vec<String> = Vec::new();
    for (_, part_name, final_part, _) in &converted {
        let p_dest = out_path.with_file_name(part_name);
        written_parts.push(p_dest.to_string_lossy().to_string());
        files.push((p_dest, final_part.clone().into_bytes()));
    }
    files.push((out_path.to_path_buf(), asm_ink.into_bytes()));

    let total_frames: usize = converted.iter().map(|c| c.3.len()).sum();
    let mut receipt = json!({
        "ok": true,
        "passed": true,
        "status": if opts.no_verify { "imported_assembly_unverified" } else { "imported_assembly" },
        "backend": "solidcore",
        "verified": !opts.no_verify,
        "ink": out_path.to_string_lossy(),
        "files": written_parts.iter().cloned().chain(std::iter::once(out_path.to_string_lossy().to_string())).collect::<Vec<_>>(),
        "part_files": written_parts,
        "n_solids": n_solids,
        "source_step": step_abs.to_string_lossy(),
        "kept_step_reference": opts.keep_step_copy.then(|| ref_step_path.to_string_lossy()),
        "source_step_sha256": step_hash,
        "converter": "solidcore-step2ink",
        "mounting_frames_injected": total_frames,
        "mounting_frames": if opts.extract_frames {
            inspection["mounting_frames"].clone()
        } else {
            json!({"count": 0, "frames": [], "by_solid": {}})
        },
        "ink_check_warnings": check_warnings,
        "per_solid_verification": if opts.no_verify { Value::Null } else { Value::Array(per_solid_ver) },
        "seconds": round3(t0.elapsed().as_secs_f64()),
    });
    outputs.put(files, &mut receipt)?;
    Ok(receipt)
}
