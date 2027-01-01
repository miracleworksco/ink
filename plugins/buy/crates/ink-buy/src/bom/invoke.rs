//! Running `ink bom inspect --json` (or reading a saved `bom.json`) into a [`BomReport`].

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::BomReport;

/// Options forwarded to `ink bom inspect` when running on an `.ink` file.
#[derive(Clone, Debug)]
pub struct BomInvokeOptions {
    pub target: Option<String>,
    pub params: Vec<String>,
    pub at_time_s: Option<f64>,
    pub pcb_files: Vec<PathBuf>,
    pub auto_pcb: bool,
    pub skip_volume: bool,
    pub bench_path: Option<PathBuf>,
    pub no_bench: bool,
    /// Number of complete assembly builds to scale for (`--units N`, default 1).
    pub units: usize,
}

impl Default for BomInvokeOptions {
    fn default() -> Self {
        Self { target: None, params: Vec::new(), at_time_s: None, pcb_files: Vec::new(), auto_pcb: false, skip_volume: false, bench_path: None, no_bench: false, units: 1 }
    }
}

/// A positional input with this extension is already a parts list.
pub fn is_bom_json(input: &Path) -> bool {
    input.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
}

/// Load a [`BomReport`] from either a `.json` file (already exported by `ink bom`) or by invoking
/// `ink bom inspect <file.ink> --json`.
pub fn load_or_extract_bom(input: &Path, opts: &BomInvokeOptions) -> Result<BomReport, String> {
    if is_bom_json(input) {
        let raw = fs::read_to_string(input).map_err(|e| format!("failed to read BOM JSON {}: {e}", input.display()))?;
        return parse_bom_json(&raw).map_err(|e| format!("invalid BOM JSON {}: {e}", input.display()));
    }
    parse_bom_stdout(invoke_ink_bom(input, opts)?)
}

/// Optional measurement can proceed without a working BOM tool. A report it does return
/// must still satisfy the same contract as a report used for planning.
pub fn extract_bom_if_available(input: &Path, opts: &BomInvokeOptions) -> Result<Option<BomReport>, String> {
    invoke_ink_bom(input, opts).ok().map(parse_bom_stdout).transpose()
}

fn parse_bom_stdout(stdout: Vec<u8>) -> Result<BomReport, String> {
    parse_bom_json(std::str::from_utf8(&stdout).map_err(|e| format!("invalid UTF-8 from ink bom: {e}"))?)
}

/// Parse a `BomReport` JSON string (accepts both raw `BomReport` and wrapped `ink bom --json` answers).
/// Rejects arbitrary unrelated JSON objects that lack core BOM fields.
pub fn parse_bom_json(raw: &str) -> Result<BomReport, String> {
    let val: serde_json::Value = serde_json::from_str(raw).map_err(|e| format!("malformed JSON: {e}"))?;
    let obj = val.as_object().ok_or_else(|| "expected a JSON object for BomReport".to_owned())?;
    if obj.get("passed").and_then(|v| v.as_bool()) == Some(false) {
        let err = obj.get("error").and_then(|v| v.as_str()).unwrap_or("ink bom failed");
        return Err(err.to_owned());
    }
    if !obj.contains_key("assembly_name") || !obj.contains_key("buy_by_vendor") {
        return Err("JSON is not an `ink bom` report (missing required `assembly_name` / `buy_by_vendor` fields)".to_owned());
    }
    let mut report: BomReport = serde_json::from_value(val).map_err(|e| format!("could not decode BomReport: {e}"))?;
    report.hold_unchecked_cuts();
    report.hold_unchecked_sources();
    Ok(report)
}

/// Resolve the best available command to execute `ink bom inspect`:
/// 1. Explicit `INK_BOM_BIN` env var; inside the unified `ink` runtime (`INK_UNIFIED=1`), the
///    running `ink` itself (`INK_BIN`), whose `bom` is built in: never a stale installed `ink-bom`.
/// 2. Installed plugin binary (`$INK_PLUGIN_DIR`, `$INK_PLUGINS_DIR`, or `~/.ink/plugins/bom/bin/ink-bom`).
/// 3. `INK_BIN` (`ink bom inspect ...`).
/// 4. `ink-bom` or `ink` on `PATH`.
fn resolve_bom_command() -> (PathBuf, Vec<String>) {
    if let Ok(bin) = env::var("INK_BOM_BIN")
        && !bin.trim().is_empty()
    {
        return (PathBuf::from(bin), vec!["inspect".to_owned()]);
    }
    if let Some(unified) = unified_bom_command(env::var("INK_UNIFIED").ok().as_deref(), env::var("INK_BIN").ok().as_deref()) {
        return unified;
    }
    let bom = format!("ink-bom{}", env::consts::EXE_SUFFIX);
    for env_key in ["INK_PLUGIN_DIR", "INK_PLUGINS_DIR"] {
        if let Ok(pdir) = env::var(env_key)
            && !pdir.trim().is_empty()
        {
            let candidate = PathBuf::from(pdir).join("bom").join("bin").join(&bom);
            if candidate.is_file() {
                return (candidate, vec!["inspect".to_owned()]);
            }
        }
    }
    if let Ok(home) = env::var("HOME").or_else(|_| env::var("USERPROFILE")) {
        let candidate = PathBuf::from(home).join(".ink").join("plugins").join("bom").join("bin").join(&bom);
        if candidate.is_file() {
            return (candidate, vec!["inspect".to_owned()]);
        }
    }
    if let Ok(ink_bin) = env::var("INK_BIN")
        && !ink_bin.trim().is_empty()
    {
        return (PathBuf::from(ink_bin), vec!["bom".to_owned(), "inspect".to_owned()]);
    }
    if let Some(path) = env::var_os("PATH")
        && let Some(exe) = env::split_paths(&path).map(|dir| dir.join(&bom)).find(|exe| exe.is_file())
    {
        return (exe, vec!["inspect".to_owned()]);
    }
    (PathBuf::from("ink"), vec!["bom".to_owned(), "inspect".to_owned()])
}

/// The unified runtime's own `ink bom inspect`, when this runs inside it (`INK_UNIFIED=1`) and knows
/// its binary (`INK_BIN`).
pub(super) fn unified_bom_command(unified: Option<&str>, ink_bin: Option<&str>) -> Option<(PathBuf, Vec<String>)> {
    let ink_bin = ink_bin.filter(|b| unified == Some("1") && !b.trim().is_empty())?;
    Some((PathBuf::from(ink_bin), vec!["bom".to_owned(), "inspect".to_owned()]))
}

fn invoke_ink_bom(input: &Path, opts: &BomInvokeOptions) -> Result<Vec<u8>, String> {
    let (exe, prefix) = resolve_bom_command();
    let mut cmd = Command::new(&exe);
    cmd.env_remove("INK_CLOUD_API_KEY").env_remove("INK_CLOUD_API_SOCKET");
    cmd.args(&prefix).arg(input).arg("--json");
    if let Some(target) = &opts.target {
        cmd.arg("--target").arg(target);
    }
    for param in &opts.params {
        cmd.arg("--param").arg(param);
    }
    if let Some(at_time) = opts.at_time_s {
        cmd.arg("--at-time").arg(at_time.to_string());
    }
    for pcb in &opts.pcb_files {
        cmd.arg("--pcb").arg(pcb);
    }
    if opts.auto_pcb {
        cmd.arg("--auto-pcb");
    }
    if opts.skip_volume {
        cmd.arg("--skip-volume");
    }
    if let Some(bench) = &opts.bench_path {
        cmd.arg("--bench").arg(bench);
    }
    if opts.no_bench {
        cmd.arg("--no-bench");
    }
    if opts.units > 1 {
        cmd.arg("--units").arg(opts.units.to_string());
    }

    let output =
        cmd.output().map_err(|e| format!("failed to invoke {} to extract BOM for {}: {e} (set INK_BOM_BIN / INK_BIN, or pass a bom.json file)", exe.display(), input.display()))?;

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = if let Ok(v) = serde_json::from_str::<serde_json::Value>(&stdout)
            && let Some(err) = v.get("error").and_then(|e| e.as_str())
        {
            err.to_owned()
        } else if !stderr.trim().is_empty() {
            stderr.trim().to_owned()
        } else {
            stdout.trim().to_owned()
        };
        return Err(format!("`{} {}` exited with {}: {}", exe.display(), prefix.join(" "), output.status, detail));
    }

    Ok(output.stdout)
}
