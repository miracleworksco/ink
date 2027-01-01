//! Exporting `.ink` models to verified STEP, STL, and DXF through the `ink` binary (plugins off),
//! and measuring an exported STEP file's exact bounds.

use sha2::{Digest, Sha256};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The exact B-rep bounding-box size `[dx, dy, dz]` in mm of a STEP file, from `ink step inspect`.
pub fn step_bounds_size_mm(step: &Path) -> Result<[f64; 3], String> {
    let ink_exe = ink_exe();
    let output = Command::new(&ink_exe)
        .env_remove("INK_CLOUD_API_KEY")
        .env_remove("INK_CLOUD_API_SOCKET")
        .env("INK_NO_PLUGINS", "1")
        .args(["step", "inspect"])
        .arg(step)
        .output()
        .map_err(|e| format!("failed to run `{} step inspect`: {e}", ink_exe.display()))?;
    if !output.status.success() {
        return Err(format!("`{} step inspect {}` failed ({})", ink_exe.display(), step.display(), output.status));
    }
    parse_step_inspect_size(&String::from_utf8_lossy(&output.stdout))
}

/// `bounds.size_mm` from an `ink step inspect` answer.
pub(super) fn parse_step_inspect_size(raw: &str) -> Result<[f64; 3], String> {
    let v: serde_json::Value = serde_json::from_str(raw).map_err(|e| format!("`ink step inspect` answered non-JSON: {e}"))?;
    let size = v.pointer("/bounds/size_mm").and_then(|s| s.as_array()).ok_or("`ink step inspect` answered no bounds.size_mm")?;
    match size.iter().map(|d| d.as_f64().filter(|d| d.is_finite() && *d >= 0.0)).collect::<Option<Vec<f64>>>().as_deref() {
        Some(&[x, y, z]) => Ok([x, y, z]),
        _ => Err("`ink step inspect` bounds.size_mm is not three sizes".to_owned()),
    }
}

fn ink_exe() -> PathBuf {
    env::var("INK_BIN").ok().filter(|s| !s.trim().is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("ink"))
}

/// Run `ink <args...>` (plugins off) and require it to create `out_path`.
fn run_ink_export(subcmd: &str, args: Vec<std::ffi::OsString>, ink_file: &Path, out_path: &Path, ext: &str) -> Result<(), String> {
    let ink_exe = ink_exe();
    let mut cmd = Command::new(&ink_exe);
    cmd.env_remove("INK_CLOUD_API_KEY").env_remove("INK_CLOUD_API_SOCKET");
    cmd.env("INK_NO_PLUGINS", "1");
    let output = cmd
        .arg(subcmd)
        .args(args)
        .output()
        .map_err(|e| format!("failed to run `{} {subcmd}` on {}: {e} (set INK_BIN or pass an exported .{ext} file directly)", ink_exe.display(), ink_file.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() { stderr.trim() } else { stdout.trim() };
        return Err(format!("`{} {subcmd}` failed ({}): {detail}", ink_exe.display(), output.status));
    }
    if !out_path.is_file() {
        return Err(format!("`{} {subcmd}` succeeded but did not create {}", ink_exe.display(), out_path.display()));
    }
    Ok(())
}

/// Slice an `.ink` model (or one body of it, `target`) to a 1:1 DXF profile via `ink slice`.
/// Recheck the through-cut direction in the coordinates of the actual target.
pub fn export_ink_slice_to_dxf(ink_file: &Path, target: Option<&str>, axis: Option<&str>, out_path: &Path) -> Result<(), String> {
    let report = super::load_or_extract_bom(ink_file, &super::BomInvokeOptions { target: target.map(str::to_owned), skip_volume: true, no_bench: true, ..Default::default() })?;
    let [part] = report.cnc_laser.as_slice() else { return Err("DXF requires one verified sheet body".into()) };
    let proven = part
        .dxf_axis()
        .filter(|a| axis.is_none_or(|requested| requested == *a) && target.is_none_or(|t| Some(t) == part.body_target_name()))
        .ok_or("Through-profile not proven. Use verified STEP or review manually.")?;
    run_ink_export("slice", slice_args(ink_file, part.body_target_name(), Some(proven), out_path), ink_file, out_path, "dxf")
}

/// `ink slice` arguments: `<file> [--target T] [--axis A] --cut-only --out <out>`.
pub(super) fn slice_args(ink_file: &Path, target: Option<&str>, axis: Option<&str>, out_path: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![ink_file.into()];
    if let Some(t) = target {
        args.extend(["--target".into(), t.into()]);
    }
    if let Some(a) = axis {
        args.extend(["--axis".into(), a.into()]);
    }
    args.extend(["--cut-only".into(), "--out".into(), out_path.into()]);
    args
}

/// Export an `.ink` model (or one body of it, `target`) to a verified STEP file via `ink step
/// export`: the export's receipt must say the STEP was verified against Ink's exact geometry and
/// name these very bytes (its SHA-256), or the file is removed and the export fails. A vendor is
/// only ever sent a STEP that is provably the designed part.
pub fn export_ink_to_step(ink_file: &Path, target: Option<&str>, out_path: &Path) -> Result<(), String> {
    run_ink_export("step", step_export_args(ink_file, target, out_path), ink_file, out_path, "step")?;
    let checked = check_step_receipt(out_path);
    if checked.is_err() {
        let _ = std::fs::remove_file(out_path);
    }
    checked
}

/// `<out>.step-receipt.json` (where `ink step export` writes it) proves `out` is a verified export.
pub(super) fn check_step_receipt(step: &Path) -> Result<(), String> {
    let receipt_path = step.with_extension("step-receipt.json");
    let name = step.file_name().map_or_else(|| step.display().to_string(), |n| n.to_string_lossy().into_owned());
    let raw = std::fs::read_to_string(&receipt_path).map_err(|e| format!("`ink step export` wrote no receipt for {name} ({e}); refusing an unverified STEP"))?;
    let receipt: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("the STEP receipt for {name} is not JSON ({e}); refusing an unverified STEP"))?;
    if receipt.get("verified").and_then(serde_json::Value::as_bool) != Some(true) {
        let status = receipt.get("status").and_then(serde_json::Value::as_str).unwrap_or("unknown");
        return Err(format!("`ink step export` did not verify {name} against the Ink model (status: {status}); refusing an unverified STEP"));
    }
    let bytes = std::fs::read(step).map_err(|e| format!("cannot read exported {name}: {e}"))?;
    let actual = format!("{:x}", Sha256::digest(&bytes));
    match receipt.get("step_sha256").and_then(serde_json::Value::as_str) {
        Some(want) if want.eq_ignore_ascii_case(&actual) => Ok(()),
        Some(_) => Err(format!("{name} does not match the SHA-256 its verified receipt names; refusing a STEP that is not the verified export")),
        None => Err(format!("the STEP receipt for {name} names no step_sha256; cannot prove the file is the verified export")),
    }
}

/// `ink step export` arguments: `export <file> <out> [--target T]`.
pub(super) fn step_export_args(ink_file: &Path, target: Option<&str>, out_path: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec!["export".into(), ink_file.into(), out_path.into()];
    if let Some(t) = target {
        args.extend(["--target".into(), t.into()]);
    }
    args
}

/// Export an `.ink` model (or one body of it, `target`) to a binary STL mesh via `ink mesh`.
pub fn export_ink_to_stl(ink_file: &Path, target: Option<&str>, out_path: &Path) -> Result<(), String> {
    run_ink_export("mesh", mesh_args(ink_file, target, out_path), ink_file, out_path, "stl")
}

/// `ink mesh` arguments: `<file> [--target T] --out <out>`.
fn mesh_args(ink_file: &Path, target: Option<&str>, out_path: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![ink_file.into()];
    if let Some(t) = target {
        args.extend(["--target".into(), t.into()]);
    }
    args.extend(["--out".into(), out_path.into()]);
    args
}

/// Export an `.ink` model directly to STEP (`ink step export`), STL (`ink mesh`), or DXF (`ink slice`) via `INK_BIN` / `ink`.
pub fn export_ink_to_cad(ink_file: &Path, target: Option<&str>, ext: &str, out_path: &Path) -> Result<(), String> {
    match ext.trim().to_ascii_lowercase().as_str() {
        "step" | "stp" => export_ink_to_step(ink_file, target, out_path),
        "dxf" => export_ink_slice_to_dxf(ink_file, target, None, out_path),
        "stl" | "3mf" | "glb" => run_ink_export("mesh", mesh_args(ink_file, target, out_path), ink_file, out_path, ext),
        other => Err(format!("unsupported automatic Ink CAD export extension {other:?}; expected step, dxf, or stl")),
    }
}
