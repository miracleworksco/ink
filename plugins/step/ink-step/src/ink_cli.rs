//! Subprocess interface to the `ink` CLI binary (honoring `INK_BIN`, `INK`,
//! `CARGO_TARGET_DIR`, `INK_PATH`, and `INK_NO_PLUGINS`).

use std::env;
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use serde::Deserialize;
use serde_json::Value;

use crate::verify::TempDir;

const WORKER_MARK: &str = "\u{1e}ink-mcp-worker ";
const WORKER_MAX_CALLS: u32 = 512;
const WORKER_MAX_RSS_BYTES: u64 = 2 << 30;
const WORKER_MAX_IDLE: usize = 24;

/// Scoped pool of warm `ink mcp-worker` processes keeping `ink_lang::warm` module caches alive
/// across `eval`/`ray`/`mesh`/`bounds`/`mass` calls. All workers are killed and reaped on Drop.
struct WorkerPool {
    binary: PathBuf,
    ink_path: Option<OsString>,
    dir: TempDir,
    idle: Mutex<Vec<WarmWorker>>,
    disabled: AtomicBool,
    seq: AtomicU64,
}

struct WarmWorker {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    out_buf: Vec<u8>,
    err_state: Arc<(Mutex<(Vec<u8>, bool)>, Condvar)>,
    calls: u32,
}

impl Drop for WarmWorker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn find_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn resident_bytes(pid: u32) -> Option<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kb: u64 = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb * 1024)
}

impl WarmWorker {
    fn spawn(binary: &Path, ink_path: Option<&OsString>) -> Option<Self> {
        let mut cmd = Command::new(binary);
        cmd.arg("mcp-worker").env_remove("INK_PROGRESS").env_remove("INK_DEADLINE").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(paths) = ink_path {
            cmd.env("INK_PATH", paths);
        }
        let mut child = cmd.spawn().ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let mut stderr = child.stderr.take()?;
        let err_state: Arc<(Mutex<(Vec<u8>, bool)>, Condvar)> = Arc::default();
        let err_bg = Arc::clone(&err_state);
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match stderr.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut g = err_bg.0.lock().unwrap_or_else(|e| e.into_inner());
                        g.0.extend_from_slice(&buf[..n]);
                        err_bg.1.notify_all();
                    }
                }
            }
            let mut g = err_bg.0.lock().unwrap_or_else(|e| e.into_inner());
            g.1 = true;
            err_bg.1.notify_all();
        });
        Some(Self { child, stdin, stdout, out_buf: Vec::with_capacity(64 * 1024), err_state, calls: 0 })
    }

    fn run_call(&mut self, dir: &Path, nonce: &str, command: &str, model: &Path, args: &[String]) -> Option<(Result<Vec<u8>, String>, bool)> {
        let mut argv = Vec::with_capacity(args.len() + 2);
        argv.push(command.to_string());
        argv.push(model.to_string_lossy().into_owned());
        argv.extend(args.iter().cloned());

        let call_file = dir.join(format!("call-{nonce}.json"));
        let payload = serde_json::json!({
            "argv": argv,
            "nonce": nonce,
            "deadline": 0.0,
            "progress": Value::Null,
        });
        fs::write(&call_file, payload.to_string()).ok()?;
        if writeln!(self.stdin, "{}", call_file.to_string_lossy()).and_then(|()| self.stdin.flush()).is_err() {
            let _ = fs::remove_file(&call_file);
            return None;
        }

        let out_mark = format!("{WORKER_MARK}{nonce} ");
        let out_mark_bytes = out_mark.as_bytes();
        let mut tmp = [0u8; 64 * 1024];
        // Large construction documents span many reads. Search each byte
        // once, keeping the possible prefix of a split trailer.
        let mut start = 0;
        let (mark_pos, nl_pos) = loop {
            if let Some(pos) = find_bytes(&self.out_buf[start..], out_mark_bytes).map(|i| i + start) {
                if let Some(rel_nl) = self.out_buf[pos + out_mark_bytes.len()..].iter().position(|&b| b == b'\n') {
                    break (pos, pos + out_mark_bytes.len() + rel_nl);
                }
                start = pos;
            } else {
                start = self.out_buf.len().saturating_sub(out_mark_bytes.len() - 1);
            }
            match self.stdout.read(&mut tmp) {
                Ok(0) | Err(_) => {
                    let _ = fs::remove_file(&call_file);
                    return None;
                }
                Ok(n) => self.out_buf.extend_from_slice(&tmp[..n]),
            }
        };

        let stdout_bytes = self.out_buf[..mark_pos].to_vec();
        let trailer = std::str::from_utf8(&self.out_buf[mark_pos + out_mark_bytes.len()..nl_pos]).ok()?.trim();
        let (code_str, kept_str) = trailer.split_once(' ')?;
        let code: i32 = code_str.parse().ok()?;
        let kept = kept_str == "kept";
        self.out_buf.drain(..=nl_pos);

        let err_mark = format!("{WORKER_MARK}{nonce}\n");
        let err_mark_bytes = err_mark.as_bytes();
        let stderr_bytes = {
            let mut g = self.err_state.0.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(pos) = find_bytes(&g.0, err_mark_bytes) {
                    let out = g.0[..pos].to_vec();
                    g.0.drain(..pos + err_mark_bytes.len());
                    break out;
                }
                if g.1 {
                    let out = std::mem::take(&mut g.0);
                    break out;
                }
                g = self.err_state.1.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        };

        self.calls += 1;
        let keep = kept && self.calls < WORKER_MAX_CALLS && resident_bytes(self.child.id()).is_none_or(|b| b < WORKER_MAX_RSS_BYTES);
        if stdout_bytes.is_empty() {
            let stderr = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
            return Some((Err(format!("ink {command} failed (rc=Some({code})): {stderr}")), keep));
        }
        Some((Ok(stdout_bytes), keep))
    }
}

impl WorkerPool {
    fn new(ink_path: Option<OsString>) -> Option<Self> {
        if !cfg!(unix) || env::var_os("INK_STEP_COLD_INK").is_some() {
            return None;
        }
        let binary = find_ink_bin().ok()?;
        let dir = TempDir::new("ink-step-workers-").ok()?;
        Some(Self { binary, ink_path, dir, idle: Mutex::new(Vec::new()), disabled: AtomicBool::new(false), seq: AtomicU64::new(0) })
    }

    fn call(&self, command: &str, model: &Path, args: &[String]) -> Option<Result<Vec<u8>, String>> {
        if self.disabled.load(Ordering::Relaxed) {
            return None;
        }
        let popped = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop();
        let reused = popped.is_some();
        let mut worker = match popped {
            Some(w) => w,
            None => match WarmWorker::spawn(&self.binary, self.ink_path.as_ref()) {
                Some(w) => w,
                None => {
                    self.disabled.store(true, Ordering::Relaxed);
                    return None;
                }
            },
        };
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let nonce = format!("{:x}-{:x}", std::process::id(), seq);
        match worker.run_call(&self.dir.path, &nonce, command, model, args) {
            Some((res, keep)) => {
                if keep {
                    let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
                    if idle.len() < WORKER_MAX_IDLE {
                        idle.push(worker);
                    }
                }
                Some(res)
            }
            None => {
                // If a freshly spawned worker failed immediately, disable warm workers so we
                // never pay repeated spawn failures on an older `ink` binary without `mcp-worker`.
                if !reused {
                    self.disabled.store(true, Ordering::Relaxed);
                }
                None
            }
        }
    }
}

/// Context for `ink` CLI invocations (ordered `INK_PATH` override for shadow verification, plus
/// optional scoped warm `ink mcp-worker` pool).
#[derive(Clone, Default)]
pub struct InkCtx {
    pub ink_path: Option<OsString>,
    pool: Option<Arc<WorkerPool>>,
}

impl fmt::Debug for InkCtx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InkCtx").field("ink_path", &self.ink_path).field("warm_pool", &self.pool.is_some()).finish()
    }
}

impl InkCtx {
    pub fn with_ink_path(ink_path: OsString) -> Self {
        Self { ink_path: Some(ink_path), pool: None }
    }

    /// Return a context with a scoped warm `ink mcp-worker` pool attached (unless one is already
    /// present, running off Unix, or `INK_STEP_COLD_INK` is set).
    pub fn with_warm_workers(&self) -> Self {
        if self.pool.is_some() {
            return self.clone();
        }
        Self { ink_path: self.ink_path.clone(), pool: WorkerPool::new(self.ink_path.clone()).map(Arc::new) }
    }
}

static CACHED_INK_BIN: OnceLock<PathBuf> = OnceLock::new();

/// Locate the `ink` executable from `INK_BIN`, `INK`, `CARGO_TARGET_DIR`, repo target, or `PATH`.
pub fn find_ink_bin() -> Result<PathBuf, String> {
    if let Some(p) = CACHED_INK_BIN.get() {
        return Ok(p.clone());
    }
    let found = find_ink_bin_uncached()?;
    let _ = CACHED_INK_BIN.set(found.clone());
    Ok(found)
}

fn find_ink_bin_uncached() -> Result<PathBuf, String> {
    for key in ["INK_BIN", "INK"] {
        if let Ok(val) = env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                let p = PathBuf::from(trimmed);
                if p.is_file() {
                    return Ok(p);
                }
            }
        }
    }
    if let Ok(td) = env::var("CARGO_TARGET_DIR") {
        let base = PathBuf::from(td);
        for prof in ["release", "fast", "debug"] {
            let cand = base.join(prof).join(exe_name("ink"));
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    if let Ok(cur_exe) = env::current_exe() {
        if let Some(sibling) = cur_exe.parent().map(|d| d.join(exe_name("ink"))).filter(|p| p.is_file()) {
            return Ok(sibling);
        }
        if let Some(found) = checkout_ink(&cur_exe, &["release", "fast", "debug"]) {
            return Ok(found);
        }
    }
    if let Ok(cwd) = env::current_dir() {
        if let Some(found) = checkout_ink(&cwd, &["release", "fast"]) {
            return Ok(found);
        }
    }
    if let Some(path_env) = env::var_os("PATH") {
        for dir in env::split_paths(&path_env) {
            let cand = dir.join(exe_name("ink"));
            if cand.is_file() {
                return Ok(cand);
            }
        }
    }
    Err("Cannot find `ink` binary. Set INK_BIN=/path/to/ink or build the Ink runtime.".into())
}

fn checkout_ink(path: &Path, profiles: &[&str]) -> Option<PathBuf> {
    let name = exe_name("ink");
    for root in crate::source_roots(path) {
        let local = root.join("plugins/step/.ink-target/release").join(&name);
        if local.is_file() {
            return Some(local);
        }
        for area in ["runtime", "sim", "kernel"] {
            let target = root.join(area).join("target");
            if let Some(ink) = profiles.iter().map(|p| target.join(p).join(&name)).find(|p| p.is_file()) {
                return Some(ink);
            }
        }
    }
    None
}

fn exe_name(base: &str) -> String {
    format!("{base}{}", env::consts::EXE_SUFFIX)
}

pub fn common_args(target: Option<&str>, params: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(t) = target {
        out.push("--target".into());
        out.push(t.to_string());
    }
    for p in params {
        // `--t` rides in params as `t=T` so the kernel certifies at the moment the export used.
        match p.strip_prefix("t=") {
            Some(t) => out.extend(["--t".to_string(), t.to_string()]),
            None => out.extend(["--param".to_string(), p.clone()]),
        }
    }
    out
}

fn run_ink_raw(ctx: &InkCtx, command: &str, model: &Path, args: &[String]) -> Result<Vec<u8>, String> {
    if let Some(pool) = &ctx.pool
        && let Some(res) = pool.call(command, model, args)
    {
        return res;
    }
    let binary = find_ink_bin()?;
    let mut cmd = Command::new(&binary);
    cmd.arg(command).arg(model).args(args);
    // Inherit INK_NO_PLUGINS. Forcing it on also hides the installed parts
    // catalog when the built-in STEP command runs without an explicit INK_PATH.
    if let Some(paths) = &ctx.ink_path {
        cmd.env("INK_PATH", paths);
    }
    let output = cmd.output().map_err(|e| format!("failed to run `{}` {command}: {e}", binary.display()))?;
    if output.stdout.is_empty() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("ink {command} failed (rc={:?}): {stderr}", output.status.code()));
    }
    Ok(output.stdout)
}

fn error_message(err: Option<&Value>, fallback: impl FnOnce() -> String) -> String {
    err.and_then(|e| e.get("message").and_then(Value::as_str).or_else(|| e.as_str())).map(String::from).unwrap_or_else(fallback)
}

pub fn run_ink(ctx: &InkCtx, command: &str, model: &Path, args: &[String]) -> Result<Value, String> {
    let stdout_bytes = run_ink_raw(ctx, command, model, args)?;
    let val: Value = serde_json::from_slice(&stdout_bytes).map_err(|_| {
        let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_string();
        format!("ink {command} returned invalid JSON: {}", stdout.chars().take(1000).collect::<String>())
    })?;
    if !val.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        return Err(format!("ink {command}: {}", error_message(val.get("error"), || val.to_string())));
    }
    // An answer for the other targets alone: a part would be missing from what is written.
    if let Some(gone) = val.get("not_available").and_then(|v| v.get(0)) {
        let said = |k: &str| gone.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        return Err(format!("'{}' is not available: {}", said("target"), said("reason")));
    }
    Ok(val)
}

/// Ink's raw polygon level, clipped by its own shifted bounds. A tangent
/// join can change which chord is active when the level moves.
#[derive(Deserialize)]
pub(crate) struct PolygonLevel {
    pub bounds: [[f64; 2]; 2],
    pub region: PolygonRegion,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PolygonRegion {
    HalfPlane { normal: [f64; 2], offset: f64 },
    Disc { center: [f64; 2], radius: f64 },
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
}

pub(crate) fn polygon_level(vertices: &[[f64; 3]], level: f64) -> Result<PolygonLevel, String> {
    use std::fmt::Write;
    let tmp = crate::verify::TempDir::new("ink-step-polygon-")?;
    let file = tmp.path.join("profile.ink");
    let mut src = String::from("(def vertices (vec");
    for [x, y, b] in vertices {
        let _ = write!(src, " (vec {x} {y} {b})");
    }
    src.push_str("))\n");
    fs::write(&file, src).map_err(|e| e.to_string())?;
    let args = ["--name".into(), "vertices".into(), "--polygon-level".into(), level.to_string()];
    let mut reply = run_ink(&InkCtx::default(), "check", &file, &args)?;
    serde_json::from_value(reply["polygon_level"].take()).map_err(|e| format!("Cannot read Ink's polygon level: {e}"))
}

pub fn pick_single_target<'a>(val: &'a Value, field: &str, command: &str) -> Result<&'a Value, String> {
    let arr = val.get(field).and_then(Value::as_array).ok_or_else(|| format!("ink {command}: missing `{field}` array"))?;
    if arr.len() != 1 {
        let names: Vec<String> = arr.iter().map(|t| t.get("target").and_then(Value::as_str).unwrap_or("?").to_string()).collect();
        return Err(format!("ink {command} found {} targets ({}); specify one with --target", arr.len(), names.join(", ")));
    }
    Ok(&arr[0])
}

#[derive(Clone, Debug)]
pub struct InkEvalResult {
    pub values: Vec<f64>,
    pub unit_grads: Vec<[f64; 3]>,
    pub signed_dists: Vec<f64>,
}

#[derive(Deserialize)]
struct EvalResponse {
    ok: bool,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    targets: Vec<EvalTarget>,
}

#[derive(Deserialize)]
struct EvalTarget {
    #[serde(default)]
    target: Option<String>,
    results: EvalRows,
}

#[derive(Deserialize)]
struct EvalRows {
    rows: Vec<(f64, Option<[f64; 3]>)>,
}

#[derive(Deserialize)]
struct RayResponse {
    ok: bool,
    #[serde(default)]
    error: Option<Value>,
    rays: Option<RayRows>,
}

#[derive(Deserialize)]
struct RayRows {
    rows: Vec<(Option<[f64; 3]>, Option<[f64; 3]>)>,
}

pub fn ink_eval(ctx: &InkCtx, model: &Path, points: &[[f64; 3]], tmp_dir: &Path, name: &str, target: Option<&str>, params: &[String]) -> Result<InkEvalResult, String> {
    if points.is_empty() {
        return Ok(InkEvalResult { values: vec![], unit_grads: vec![], signed_dists: vec![] });
    }
    let pt_file = tmp_dir.join(format!("{name}.json"));
    let mut json = String::with_capacity(points.len() * 44 + 2);
    json.push('[');
    use std::fmt::Write as _;
    for (idx, p) in points.iter().enumerate() {
        if idx > 0 {
            json.push(',');
        }
        let x = (p[0] * 1e8).round() * 1e-8;
        let y = (p[1] * 1e8).round() * 1e-8;
        let z = (p[2] * 1e8).round() * 1e-8;
        let _ = write!(&mut json, "[{x},{y},{z}]");
    }
    json.push(']');
    fs::write(&pt_file, json).map_err(|e| format!("write points: {e}"))?;

    let mut args = common_args(target, params);
    args.push("--points".into());
    args.push(format!("@{}", pt_file.display()));
    args.push("--keys".into());
    args.push("value,grad".into());
    args.push("--compact".into());

    let raw = run_ink_raw(ctx, "eval", model, &args)?;
    let parsed: EvalResponse = serde_json::from_slice(&raw).map_err(|e| {
        let s = String::from_utf8_lossy(&raw);
        format!("ink eval parse failed: {e}: {}", s.chars().take(500).collect::<String>())
    })?;
    if !parsed.ok {
        return Err(format!("ink eval: {}", error_message(parsed.error.as_ref(), || "eval returned ok=false".to_string())));
    }
    if parsed.targets.len() != 1 {
        let names: Vec<String> = parsed.targets.iter().map(|t| t.target.clone().unwrap_or_else(|| "?".to_string())).collect();
        return Err(format!("ink eval found {} targets ({}); specify one with --target", parsed.targets.len(), names.join(", ")));
    }
    let rows = parsed.targets.into_iter().next().unwrap().results.rows;
    if rows.len() != points.len() {
        return Err(format!("ink eval returned {} rows for {} input points", rows.len(), points.len()));
    }

    let mut values = Vec::with_capacity(rows.len());
    let mut unit_grads = Vec::with_capacity(rows.len());
    let mut signed_dists = Vec::with_capacity(rows.len());
    for (v, g_opt) in rows {
        let g = g_opt.unwrap_or([0.0; 3]);
        let norm = (g[0] * g[0] + g[1] * g[1] + g[2] * g[2]).sqrt();
        if norm > 1e-8 {
            signed_dists.push(v / norm);
            unit_grads.push([g[0] / norm, g[1] / norm, g[2] / norm]);
        } else {
            signed_dists.push(v);
            unit_grads.push([0.0, 0.0, 0.0]);
        }
        values.push(v);
    }
    Ok(InkEvalResult { values, unit_grads, signed_dists })
}

/// Where each ray first meets the target; with an `accuracy` (mm), but for material it is in for less than that.
pub fn ink_ray(
    ctx: &InkCtx,
    model: &Path,
    rays: &[([f64; 3], [f64; 3])],
    tmp_dir: &Path,
    name: &str,
    target: Option<&str>,
    params: &[String],
    accuracy: Option<f64>,
) -> Result<Vec<Option<([f64; 3], [f64; 3])>>, String> {
    if rays.is_empty() {
        return Ok(vec![]);
    }
    let ray_file = tmp_dir.join(format!("{name}.json"));
    let mut json = String::with_capacity(rays.len() * 88 + 2);
    json.push('[');
    use std::fmt::Write as _;
    for (idx, (o, d)) in rays.iter().enumerate() {
        if idx > 0 {
            json.push(',');
        }
        let _ = write!(&mut json, "[[{},{},{}],[{},{},{}]]", o[0], o[1], o[2], d[0], d[1], d[2]);
    }
    json.push(']');
    fs::write(&ray_file, json).map_err(|e| format!("write rays: {e}"))?;

    let mut args = common_args(target, params);
    args.push("--rays".into());
    args.push(format!("@{}", ray_file.display()));
    args.push("--keys".into());
    args.push("nearest.point,nearest.normal".into());
    if let Some(mm) = accuracy {
        args.extend(["--accuracy".into(), mm.to_string()]);
    }
    args.push("--compact".into());

    let raw = run_ink_raw(ctx, "ray", model, &args)?;
    let parsed: RayResponse = serde_json::from_slice(&raw).map_err(|e| {
        let s = String::from_utf8_lossy(&raw);
        format!("ink ray parse failed: {e}: {}", s.chars().take(500).collect::<String>())
    })?;
    if !parsed.ok {
        return Err(format!("ink ray: {}", error_message(parsed.error.as_ref(), || "ray returned ok=false".to_string())));
    }
    let rows = parsed.rays.ok_or_else(|| "ink ray: missing rays.rows".to_string())?.rows;
    if rows.len() != rays.len() {
        return Err(format!("ink ray returned {} rows for {} input rays", rows.len(), rays.len()));
    }
    let mut out = Vec::with_capacity(rows.len());
    for (pt, nrm) in rows {
        match (pt, nrm) {
            (Some(p), Some(n)) => out.push(Some((p, n))),
            _ => out.push(None),
        }
    }
    Ok(out)
}

pub fn parse_vec3(v: &Value) -> Option<[f64; 3]> {
    let arr = v.as_array()?;
    if arr.len() < 3 {
        return None;
    }
    Some([arr[0].as_f64()?, arr[1].as_f64()?, arr[2].as_f64()?])
}

#[derive(Clone, Debug)]
pub struct InkBoundsInfo {
    pub min_mm: [f64; 3],
    pub max_mm: [f64; 3],
    pub cell_mm: f64,
}

fn parse_bounds_target(tgt: &Value) -> Result<InkBoundsInfo, String> {
    let b = tgt.get("bounds").unwrap_or(tgt);
    let min_mm = b.get("min").and_then(parse_vec3).ok_or_else(|| "ink bounds: missing min".to_string())?;
    let max_mm = b.get("max").and_then(parse_vec3).ok_or_else(|| "ink bounds: missing max".to_string())?;
    let cell_mm = b.get("cell").or_else(|| tgt.get("cell")).and_then(Value::as_f64).unwrap_or(0.05);
    Ok(InkBoundsInfo { min_mm, max_mm, cell_mm })
}

/// The innermost assembly all of `targets` are placed in (`enclosure` of `enclosure/base/chassis`
/// and `enclosure/lid`): a read of every part of it, with none of the model's others.
pub fn assembly_of<'a>(targets: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let mut targets = targets.into_iter();
    let first = targets.next()?;
    let mut end = first.rfind('/')?;
    for t in targets {
        while !(t.starts_with(&first[..end]) && t[end..].starts_with('/')) {
            end = first[..end].rfind('/')?;
        }
    }
    Some(&first[..end])
}

/// The bounds of every part of `assembly` (the model's default one if `None`), by instance path.
pub fn ink_bounds_all(ctx: &InkCtx, model: &Path, assembly: Option<&str>, params: &[String]) -> Result<std::collections::HashMap<String, InkBoundsInfo>, String> {
    let res = run_ink(ctx, "bounds", model, &common_args(assembly, params))?;
    let arr = res.get("targets").and_then(Value::as_array).ok_or_else(|| "ink bounds: missing `targets` array".to_string())?;
    let mut map = std::collections::HashMap::with_capacity(arr.len());
    for tgt in arr {
        if let Some(name) = tgt.get("target").and_then(Value::as_str) {
            if let Ok(info) = parse_bounds_target(tgt) {
                map.insert(name.to_string(), info);
            }
        }
    }
    Ok(map)
}

pub fn ink_bounds(ctx: &InkCtx, model: &Path, target: Option<&str>, params: &[String]) -> Result<InkBoundsInfo, String> {
    let res = run_ink(ctx, "bounds", model, &common_args(target, params))?;
    parse_bounds_target(pick_single_target(&res, "targets", "bounds")?)
}

/// What each part of `assembly` is where it is placed, by instance path: one number for all that `ink` answers from about it
/// (`ink inspect --fingerprint`), the program that answers included.
pub fn ink_fingerprints(ctx: &InkCtx, model: &Path, assembly: &str, params: &[String]) -> Result<std::collections::HashMap<String, u128>, String> {
    let mut args = common_args(None, params);
    args.extend(["--targets".into(), serde_json::json!([assembly]).to_string(), "--fingerprint".into()]);
    let res = run_ink(ctx, "inspect", model, &args)?;
    let parts = res["targets"][0]["instances"].as_array().ok_or_else(|| format!("ink inspect: {}", res["targets"][0]["error"]))?;
    Ok(parts.iter().filter_map(|p| Some((p["path"].as_str()?.to_owned(), crate::kept::named(&p["fingerprint"])?))).collect())
}

#[derive(Clone, Debug)]
pub struct InkMassInfo {
    pub volume_mm3: f64,
    pub vol_min_mm3: Option<f64>,
    pub vol_max_mm3: Option<f64>,
    /// Grid actually used when Ink fell back to sampling after its adaptive search.
    pub sampled_res_mm: Option<f64>,
    pub field_only: bool,
}

fn parse_mass_target(tgt: &Value) -> Result<InkMassInfo, String> {
    let vol_obj = tgt.get("volume");
    let volume_mm3 = tgt
        .get("volume_mm3")
        .and_then(Value::as_f64)
        .or_else(|| vol_obj.and_then(Value::as_f64))
        .or_else(|| vol_obj.and_then(|v| v.get("estimate")).and_then(Value::as_f64))
        .ok_or_else(|| format!("ink mass: missing volume in {tgt}"))?;
    let vol_bounds = vol_obj.and_then(|v| v.get("bounds")).or_else(|| tgt.get("volume_bounds"));
    let field_only = vol_bounds.is_none() && vol_obj.is_some_and(|v| v.get("field_bounds").is_some());
    let vol_bounds = vol_bounds.or_else(|| vol_obj?.get("field_bounds"));
    let vol_min_mm3 = tgt.get("volume_min_mm3").or_else(|| vol_bounds.and_then(|v| v.get(0))).and_then(Value::as_f64);
    let vol_max_mm3 = tgt.get("volume_max_mm3").or_else(|| vol_bounds.and_then(|v| v.get(1))).and_then(Value::as_f64);
    let sampled_res_mm = tgt["res"].as_f64().filter(|r| tgt["sampled"] == true && *r > 0.);
    Ok(InkMassInfo { volume_mm3, vol_min_mm3, vol_max_mm3, sampled_res_mm, field_only })
}

/// The mass and volume of every part of `assembly`, as [`ink_bounds_all`].
pub fn ink_mass_all(ctx: &InkCtx, model: &Path, assembly: Option<&str>, params: &[String]) -> Result<std::collections::HashMap<String, InkMassInfo>, String> {
    let res = run_ink(ctx, "mass", model, &common_args(assembly, params))?;
    let arr = res.get("targets").and_then(Value::as_array).ok_or_else(|| "ink mass: missing `targets` array".to_string())?;
    let mut map = std::collections::HashMap::with_capacity(arr.len());
    for tgt in arr {
        let Some(name) = tgt.get("target").and_then(Value::as_str) else {
            continue;
        };
        if let Ok(info) = parse_mass_target(tgt) {
            map.insert(name.to_string(), info);
        }
    }
    Ok(map)
}

pub fn ink_mass(ctx: &InkCtx, model: &Path, res_mm: Option<f64>, target: Option<&str>, params: &[String], volume_only: bool) -> Result<InkMassInfo, String> {
    let mut args = common_args(target, params);
    if let Some(r) = res_mm {
        args.push("--res".into());
        args.push(format!("{r}"));
    }
    if volume_only {
        args.extend(["--keys".into(), "volume".into()]);
    }
    let res = run_ink(ctx, "mass", model, &args)?;
    let tgt = pick_single_target(&res, "targets", "mass")?;
    parse_mass_target(tgt)
}

pub fn ink_check(ctx: &InkCtx, model: &Path, params: &[String]) -> Result<Value, String> {
    let args = common_args(None, params);
    run_ink(ctx, "check", model, &args)
}

/// Ink's mesh of a target, and where the kernel says it may miss features.
pub struct InkMesh {
    pub tris: Vec<[[f64; 3]; 3]>,
    pub multiple_shells: bool,
    /// Boxes (world `lo`, `hi`, mm) holding every cell where the mesh's field bounds could not
    /// rule out material or a gap thinner than its resolution that the mesh leaves out
    /// (`unresolved.regions`, at most 16 a target: the kernel merges more into fewer).
    pub unresolved: Vec<MeshRegion>,
}

pub struct MeshRegion {
    pub bounds: ([f64; 3], [f64; 3]),
    /// One witness or undecided cell, even when the region merges distant boxes.
    pub at: [f64; 3],
}

/// Every `unresolved.regions` box of `ink mesh`'s answer, of each target it meshed.
fn unresolved_regions(res: &Value) -> Vec<MeshRegion> {
    fn walk(v: &Value, out: &mut Vec<MeshRegion>) {
        match v {
            Value::Object(o) => {
                if let Some(rs) = o.get("unresolved").and_then(|u| u.get("regions")).and_then(Value::as_array) {
                    out.extend(rs.iter().filter_map(|r| {
                        let bounds = (parse_vec3(r.get("lo")?)?, parse_vec3(r.get("hi")?)?);
                        let at = r.get("at").and_then(parse_vec3).unwrap_or_else(|| std::array::from_fn(|k| 0.5 * (bounds.0[k] + bounds.1[k])));
                        Some(MeshRegion { bounds, at })
                    }));
                }
                o.iter().filter(|(k, _)| k.as_str() != "unresolved").for_each(|(_, v)| walk(v, out));
            }
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(res, &mut out);
    out
}

pub fn ink_mesh_stl(ctx: &InkCtx, model: &Path, out_stl: &Path, res_mm: Option<f64>, target: Option<&str>, params: &[String]) -> Result<InkMesh, String> {
    let mut args = common_args(target, params);
    if let Some(r) = res_mm {
        args.push("--res".into());
        args.push(format!("{r}"));
    }
    args.push("--out".into());
    args.push(out_stl.display().to_string());

    let res = run_ink(ctx, "mesh", model, &args)?;
    if target.is_none() {
        let _ = pick_single_target(&res, "objects", "mesh")?;
    }
    let multiple_shells = res["objects"].as_array().is_none_or(|objects| objects.len() != 1 || objects[0]["shells"] != 1);
    Ok(InkMesh { tris: read_binary_stl(out_stl)?, multiple_shells, unresolved: unresolved_regions(&res) })
}

pub fn read_binary_stl(path: &Path) -> Result<Vec<[[f64; 3]; 3]>, String> {
    let raw = fs::read(path).map_err(|e| format!("read stl {}: {e}", path.display()))?;
    if raw.len() < 84 {
        return Err(format!("invalid binary STL (too short): {}", path.display()));
    }
    let count = u32::from_le_bytes([raw[80], raw[81], raw[82], raw[83]]) as usize;
    if 84 + 50 * count != raw.len() {
        return Err(format!("not a valid binary STL: {}", path.display()));
    }
    let mut tris = Vec::with_capacity(count);
    let mut off = 84;
    for _ in 0..count {
        // skip 12 bytes normal
        off += 12;
        let mut tri = [[0.0f64; 3]; 3];
        for v in &mut tri {
            for c in v.iter_mut() {
                let f = f32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]);
                *c = f as f64;
                off += 4;
            }
        }
        // skip 2 bytes attribute
        off += 2;
        tris.push(tri);
    }
    Ok(tris)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_step_finds_the_unified_runtime_in_either_layout() {
        let dir = crate::verify::TempDir::new("ink-step-source-").unwrap();
        for (root, from) in [("portable", "portable/plugins/step"), ("workspace/ink", "workspace")] {
            let source = dir.path.join(root);
            let target = source.join("runtime/target/release");
            std::fs::create_dir_all(source.join("plugins/step")).unwrap();
            std::fs::create_dir_all(&target).unwrap();
            let ink = target.join(exe_name("ink"));
            std::fs::write(&ink, []).unwrap();
            assert_eq!(checkout_ink(&dir.path.join(from), &["release"]), Some(ink));
        }
    }

    #[test]
    fn an_assembly_is_what_its_parts_paths_share() {
        let of = |t: &[&str]| assembly_of(t.iter().copied()).map(str::to_owned);
        assert_eq!(of(&["case/base/chassis", "case/lid"]), Some("case".into()));
        assert_eq!(of(&["root/arm/a", "root/arm/b/c"]), Some("root/arm".into()));
        assert_eq!(of(&["root/arm-2/a", "root/arm/a"]), Some("root".into()));
        assert_eq!((of(&["a/x", "b/x"]), of(&["plate"]), of(&[])), (None, None, None));
    }
}
