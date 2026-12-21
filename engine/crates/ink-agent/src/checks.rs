use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::Duration;

use anyhow::Context;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    Pass,
    Fail,
    Warn,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum CheckTarget {
    #[default]
    PathOrName,
    Body,
    Prefixes(Vec<String>),
    Witness {
        t: Option<f64>,
        pair: Option<[String; 2]>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct CheckResult {
    pub id: String,
    pub name: String,
    pub status: CheckOutcome,
    pub detail: String,
    pub part: Option<String>,
    pub target: CheckTarget,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct DeclaredRequirement {
    pub name: String,
    pub claim: String,
    pub kind: Option<String>,
    pub source: Option<String>,
    pub own: bool,
}

impl DeclaredRequirement {
    pub fn quick(&self) -> bool {
        self.own && matches!(self.kind.as_deref(), Some("value" | "pair"))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckRun {
    pub results: Vec<CheckResult>,
    /// Complete report and process diagnostics for agents. Only results belong on the Checks card.
    pub raw_output: String,
    pub passed: usize,
    pub failed: usize,
    pub sources: Option<u128>,
    pub case_sources: Vec<(PathBuf, Option<u128>)>,
    pub case_load_failed: bool,
    /// Ink answered with an error rather than a report: one failure, no
    /// verdicts and no fingerprint of the files it read.
    pub reported_error: bool,
    pub declared_requirements: Vec<DeclaredRequirement>,
    pub has_cases: bool,
    pub stopped: bool,
    pub not_checked: Vec<String>,
    pub not_checked_note: Option<String>,
    pub coverage_line: Option<String>,
    pub t_span: Option<[f64; 2]>,
}

pub fn parse_ink_check_output(stdout: &str, stderr: &str, success: bool) -> CheckRun {
    use CheckOutcome::{Fail, Pass, Warn};

    let mut raw_output = stdout.to_owned();
    if !stdout.is_empty() && !stdout.ends_with('\n') && !stderr.is_empty() {
        raw_output.push('\n');
    }
    raw_output.push_str(stderr);

    let mut results = Vec::new();
    let mut add = |id, name, status, detail, part, target| results.push(CheckResult { id, name, status, detail, part, target });
    let mut run = CheckRun::default();
    let parsed = serde_json::from_str::<Value>(stdout);
    let malformed = parsed.is_err() && !stdout.trim().is_empty();
    let document = parsed.unwrap_or(Value::Null);
    let warnings = document["warnings"].as_array().filter(|warnings| warnings.iter().all(Value::is_string));
    // Older reports can omit the inventory. Never silently discard a malformed
    // declaration and tell the viewer that there was nothing left to check.
    let requirements = document.get("requirements").map(Vec::<DeclaredRequirement>::deserialize).transpose();
    if success
        && document["ok"] == true
        && document["error"].is_null()
        && let (Some(warnings), Ok(requirements)) = (warnings, requirements)
    {
        run.sources = sources_of(&document["sources"]);
        run.has_cases = document["has_cases"] == true;
        run.declared_requirements = requirements.unwrap_or_default();
        run.stopped = document["stopped"].as_bool() == Some(true);
        run.coverage_line = document["coverage_line"].as_str().map(str::to_owned);
        run.not_checked_note = document["not_checked_note"].as_str().map(str::to_owned);
        run.t_span = <[f64; 2]>::deserialize(&document["t_span"]).ok();
        let body_names: Vec<&str> = document["bodies"].as_array().map(|arr| arr.iter().filter_map(|b| b["name"].as_str()).collect()).unwrap_or_default();
        for (index, warning) in warnings.iter().filter_map(Value::as_str).enumerate() {
            let (location, warning) = warning_location(warning);
            let part = extract_warning_body(warning, &body_names);
            let target = if part.is_some() { CheckTarget::Body } else { CheckTarget::PathOrName };
            let name = part.as_ref().map_or_else(|| "Model warning".into(), |part| format!("Body {part}"));
            let detail = warning_detail(warning, part.as_deref());
            add(format!("warning:{index}"), name, Warn, format!("{location}{detail}"), part, target);
        }
        if let Some(assemblies) = document["assemblies"].as_array() {
            let has_instances = assemblies.iter().any(|a| a.get("instances").and_then(Value::as_array).is_some());
            let prefixes_by_asm = if has_instances { assembly_prefixes(assemblies, &body_names) } else { HashMap::new() };
            for assembly in assemblies {
                let (Some(part), Some(mass)) = (assembly["name"].as_str(), assembly["mass"].as_object()) else { continue };
                let unsettled = mass.get("unsettled").and_then(Value::as_object).filter(|u| !u.is_empty());
                let status = match (mass.get("met"), unsettled.is_some()) {
                    (Some(Value::Bool(true)), true) => Warn,
                    (Some(Value::Bool(true)), false) => Pass,
                    (Some(Value::Bool(false)), _) => Fail,
                    (Some(Value::Null), _) => Warn,
                    _ => continue,
                };
                let detail = if let Some(why) = mass.get("why").and_then(Value::as_str) {
                    why.to_owned()
                } else if let Some(u) = unsettled {
                    let mut parts: Vec<String> = u
                        .iter()
                        .map(|(k, v)| match v.as_str() {
                            Some(msg) if !msg.is_empty() => format!("{k}: {msg}"),
                            _ => format!("{k}: measurement did not settle"),
                        })
                        .collect();
                    parts.sort();
                    format!("Published mass measurement unsettled ({}).", parts.join("; "))
                } else {
                    match status {
                        Pass => "Published mass is consistent.",
                        Fail => "Published mass cannot be met.",
                        Warn => "Published mass was not verified.",
                    }
                    .to_owned()
                };
                let target = if has_instances { CheckTarget::Prefixes(prefixes_by_asm.get(part).cloned().unwrap_or_default()) } else { CheckTarget::PathOrName };
                add(format!("mass:{part}"), format!("Published mass of {part}"), status, detail, Some(part.to_owned()), target);
            }
        }
        if run.stopped {
            add("stopped".into(), "Incomplete check".into(), Warn, "Ink stopped checking when its time limit was reached.".into(), None, CheckTarget::PathOrName);
        }
        if let Some(unchecked) = document["not_checked"].as_array().filter(|names| !names.is_empty()) {
            run.not_checked = unchecked.iter().filter_map(Value::as_str).map(str::to_owned).collect();
            let names = run.not_checked.join(", ");
            let detail = match &run.not_checked_note {
                Some(note) => format!("{names}. {note}"),
                None => names,
            };
            add("not-checked".into(), "Unchecked claims".into(), Warn, detail, None, CheckTarget::PathOrName);
        }
        if results.is_empty() {
            results.push(CheckResult {
                id: "ink-check".into(),
                name: "Model check".into(),
                status: Pass,
                detail: "Ink found no model warnings.".into(),
                part: None,
                target: CheckTarget::PathOrName,
            });
        }
    } else {
        let detail = match error_detail(&document["error"]) {
            Some(detail) => detail,
            None if !success && !malformed => "Ink stopped before it could finish checking the model. Try again.".into(),
            None => "Ink returned an unreadable check report. Try again.".into(),
        };
        add("ink-check".into(), "Model check".into(), Fail, detail, None, CheckTarget::PathOrName);
        run.reported_error = true;
    }
    // Some messages also quote a source inside the explanation, including
    // imported files and names with spaces. Keep the full paths in raw_output.
    let imports = document["imports"].as_array().into_iter().flatten();
    for source in [&document, &document["error"]["at"]].into_iter().chain(imports) {
        if let Some(path) = source["file"].as_str().filter(|p| p.contains(['/', '\\'])) {
            for result in &mut results {
                if result.detail.contains(path) {
                    result.detail = result.detail.replace(path, file_name(path));
                }
            }
        }
    }
    let passed = results.iter().filter(|result| result.status == Pass).count();
    let failed = results.iter().filter(|result| result.status == Fail).count();
    CheckRun { results, raw_output, passed, failed, ..run }
}

pub fn sources_of(v: &Value) -> Option<u128> {
    v.as_str().filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|s| u128::from_str_radix(s, 16).ok()).filter(|&v| v != 0)
}

/// Inputs beyond the open scene. A null key records a missing import candidate.
pub fn case_sources(doc: &Value) -> anyhow::Result<Vec<(PathBuf, Option<u128>)>> {
    let Some(files) = doc.get("case_sources") else { return Ok(vec![]) };
    files
        .as_object()
        .context("invalid case sources")?
        .iter()
        .map(|(path, key)| {
            let key = if key.is_null() { None } else { Some(sources_of(key).context("invalid case source key")?) };
            Ok((PathBuf::from(path), key))
        })
        .collect()
}

fn extract_warning_body(warning: &str, body_names: &[&str]) -> Option<String> {
    let rest = warning.strip_prefix("body '")?;
    let known = body_names
        .iter()
        .copied()
        .filter(|name| rest.strip_prefix(name).is_some_and(|after| after == "'" || after.starts_with("':") || after.starts_with("' ")))
        .max_by_key(|name| name.len());
    if let Some(name) = known {
        return Some(name.to_owned());
    }
    for (i, _) in rest.match_indices('\'') {
        let after = &rest[i + 1..];
        if after.is_empty() || after.starts_with(':') || after.starts_with(' ') {
            return Some(rest[..i].to_owned());
        }
    }
    None
}

fn assembly_prefixes(assemblies: &[Value], body_names: &[&str]) -> HashMap<String, Vec<String>> {
    let mut order: Vec<&str> = Vec::new();
    let mut insts: HashMap<&str, Vec<(&str, &str, &str)>> = HashMap::new();
    let mut referenced: HashSet<&str> = HashSet::new();
    for asm in assemblies {
        let Some(name) = asm["name"].as_str() else { continue };
        order.push(name);
        let mut list = Vec::new();
        if let Some(arr) = asm["instances"].as_array() {
            for i in arr {
                let (Some(inst_name), Some(child), Some(kind)) = (i["name"].as_str(), i["child"].as_str(), i["kind"].as_str()) else { continue };
                if kind == "assembly" {
                    referenced.insert(child);
                }
                list.push((inst_name, child, kind));
            }
        }
        insts.insert(name, list);
    }
    let displayed_root = if insts.contains_key("root") {
        Some("root")
    } else if body_names.contains(&"root") {
        None
    } else {
        order.iter().copied().find(|name| !referenced.contains(name))
    };
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let Some(root) = displayed_root else { return out };
    fn walk<'a>(asm: &'a str, prefix: String, insts: &HashMap<&'a str, Vec<(&'a str, &'a str, &'a str)>>, visiting: &mut HashSet<&'a str>, out: &mut HashMap<String, Vec<String>>) {
        out.entry(asm.to_owned()).or_default().push(prefix.clone());
        if !visiting.insert(asm) {
            return;
        }
        if let Some(children) = insts.get(asm) {
            for &(inst_name, child, kind) in children {
                if kind == "assembly" {
                    let child_prefix = format!("{prefix}/{inst_name}");
                    if insts.contains_key(child) {
                        walk(child, child_prefix, insts, visiting, out);
                    } else {
                        out.entry(child.to_owned()).or_default().push(child_prefix);
                    }
                }
            }
        }
        visiting.remove(asm);
    }
    let mut visiting = HashSet::new();
    walk(root, root.to_owned(), &insts, &mut visiting, &mut out);
    out
}

fn file_name(file: &str) -> &str {
    file.rsplit(['/', '\\']).next().unwrap_or_default()
}

fn location(file: &str, line: u64, col: Option<u64>) -> String {
    let mut at = match file_name(file) {
        "" | "stdin" | "<stdin>" | "-" => format!("Line {line}"),
        name => format!("{name}, line {line}"),
    };
    if let Some(col) = col {
        at.push_str(&format!(", column {col}"));
    }
    format!("{at}. ")
}

// Load warnings prefix the body with file:line. Split from the right for drive letters.
fn warning_location(text: &str) -> (String, &str) {
    if let Some((site, message)) = text.split_once(": ")
        && let Some((file, line)) = site.rsplit_once(':')
        && (file.ends_with(".ink") || file == "/dev/stdin")
        && let Ok(line) = line.parse()
    {
        return (location(file, line, None), message);
    }
    (String::new(), text)
}

fn warning_detail(warning: &str, body: Option<&str>) -> String {
    if let Some(names) =
        warning.strip_prefix("the file reads t but states no t-span, so require and interfere check only t = 0 (").and_then(|s| s.strip_suffix("). Add (t-span a b)"))
    {
        return format!("Ink checked {names} only at time zero. Set a time range to check the motion.");
    }
    if let Some(name) = body {
        let rest = warning.strip_prefix(&format!("body '{name}'")).unwrap_or(warning);
        if rest.starts_with(" is not proven bounded.") {
            return "Ink could only check a 1 m cube around the origin. Give the part a finite boundary so Ink can check the entire shape.".into();
        }
        if rest.starts_with(" is empty:") || rest.starts_with(" has no interior:") {
            return "Ink found no solid material. Check the part’s thickness and make sure intersecting shapes overlap.".into();
        }
        if let Some(detail) = rest.strip_prefix(": ") {
            if let Some(attr) = detail.strip_prefix("ink reads no attr ") {
                return format!("Ink does not recognize the attribute {attr}");
            }
            if let Some((material, _)) = detail.split_once(" is not in std/materials.ink: ") {
                return format!("Ink does not recognize {material}. Choose a listed material or supply its properties.");
            }
            return detail.to_owned();
        }
    }
    warning.to_owned()
}

fn error_detail(error: &Value) -> Option<String> {
    let message = error["message"].as_str().filter(|s| !s.trim().is_empty())?;
    let at = &error["at"];
    let mut detail = match (at["file"].as_str(), at["line"].as_u64()) {
        (Some(file), Some(line)) => location(file, line, at["col"].as_u64()),
        _ => String::new(),
    };
    let hint = error["hint"].as_str();
    if let Some((path, _)) = message.strip_prefix("cannot read ").and_then(|m| m.split_once(": ")) {
        detail.push_str(&format!("Ink could not read {}. ", file_name(path)));
        if let Some(suggestion) = hint.and_then(|h| h.strip_prefix("did you mean \"")).and_then(|h| h.strip_suffix("\"?")) {
            detail.push_str(&format!("Did you mean {}?", file_name(suggestion)));
        } else {
            detail.push_str("Check the file name and make sure Ink can open it.");
        }
        return Some(detail);
    }
    if let Some(chain) = message.strip_prefix("import cycle: ") {
        let files = chain.split(" -> ").map(file_name).collect::<Vec<_>>().join(" → ");
        return Some(format!("{detail}The imports form a loop ({files})."));
    }
    if let Some(name) = message.strip_prefix("unknown top-level form '").and_then(|s| s.strip_suffix('\'')) {
        detail.push_str(&format!("Ink does not recognize ‘{name}’ here."));
        if !hint.is_some_and(|h| h.starts_with("did you mean ")) {
            return Some(detail);
        }
    } else {
        detail.push_str(message);
    }
    if let Some(hint) = hint {
        detail.push('\n');
        detail.push_str(hint);
    }
    Some(detail)
}

fn ink_path_with(dirs: &[PathBuf], existing: Option<OsString>) -> Option<OsString> {
    if dirs.is_empty() {
        return None;
    }
    let mut all: Vec<PathBuf> = dirs.to_vec();
    all.extend(existing.as_deref().map(|p| std::env::split_paths(p).filter(|d| !d.as_os_str().is_empty()).collect::<Vec<_>>()).unwrap_or_default());
    std::env::join_paths(all).ok()
}

pub async fn run_ink_check_importing(ink_bin: &Path, model_path: &Path, dirs: &[PathBuf], timeout: Duration) -> anyhow::Result<CheckRun> {
    let (stdout, stderr, status) = run_ink(ink_bin, &[OsStr::new("check")], model_path, dirs, timeout).await?;
    Ok(parse_ink_check_output(&stdout, &stderr, status.success()))
}

// Ask only for the file's named scalar and geometric checks. The default
// scope of require is the declaring file's own t-span, with no overrides.
pub async fn run_ink_require(ink: &Path, model: &Path, names: &[String], dirs: &[PathBuf], timeout: Duration) -> anyhow::Result<CheckRun> {
    anyhow::ensure!(!names.is_empty(), "no requirements selected");
    // The search gets the interactive budget. Loading the model and writing
    // the report have the same process deadline as the initial check.
    let mut args = vec!["require".to_owned(), "--timeout=2".to_owned()];
    args.extend(names.iter().map(|name| format!("--name={name}")));
    let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    let (stdout, stderr, status) = run_ink(ink, &args, model, dirs, timeout).await?;
    // A case that failed to load can still identify inputs to watch. Never
    // take a verdict from an error, even if it also contains partial rows.
    let mut run = match status.code() {
        Some(0 | 3) => parse_require(&stdout, names)?,
        Some(1) => {
            let doc: Value = serde_json::from_str(&stdout)?;
            let files = case_sources(&doc)?;
            anyhow::ensure!(doc["ok"] == false && !files.is_empty(), "ink require failed: {stderr}");
            CheckRun { sources: sources_of(&doc["sources"]), case_sources: files, case_load_failed: true, ..unfinished_requirements(names) }
        }
        _ => anyhow::bail!("ink require failed: {stderr}"),
    };
    run.raw_output = stdout;
    run.raw_output.push_str(&stderr);
    Ok(run)
}

pub fn unfinished_requirements(names: &[String]) -> CheckRun {
    let results = names
        .iter()
        .map(|name| CheckResult {
            id: format!("require:{name}"),
            name: name.clone(),
            status: CheckOutcome::Warn,
            detail: "The automatic requirement check did not finish.".into(),
            part: None,
            target: CheckTarget::default(),
        })
        .collect();
    CheckRun { results, ..Default::default() }
}

fn parse_require(stdout: &str, names: &[String]) -> anyhow::Result<CheckRun> {
    use CheckOutcome::{Fail, Pass, Warn};

    let doc: Value = serde_json::from_str(stdout)?;
    let rows = doc["requirements"].as_array().filter(|_| doc["ok"] == true).context("invalid ink require report")?;
    let by_name: HashMap<_, _> = rows.iter().filter_map(|row| Some((row["name"].as_str()?, row))).collect();
    let mut run = CheckRun { sources: sources_of(&doc["sources"]), case_sources: case_sources(&doc)?, stopped: doc["stopped"] == true, ..Default::default() };
    for name in names {
        let row = by_name.get(name.as_str()).copied().unwrap_or(&Value::Null);
        let verdict = row["verdict"].as_str().unwrap_or("not checked");
        let strength = row["strength"].as_str();
        let at_one = doc["yes_at_one_value"].as_array().is_some_and(|a| a.iter().any(|v| v == name));
        // A proof over the allowed cases can still omit part of the requested set.
        let omitted = row["left_out"].as_array().and_then(|a| a.first()).and_then(Value::as_str);
        let status = match verdict {
            "no" => Fail,
            "yes" if matches!(strength, Some("proven" | "proven to its accuracy")) && !at_one && omitted.is_none() && doc["cases_not_loaded"].is_null() => Pass,
            _ => Warn,
        };
        let mut detail = row["detail"].as_str().map(str::to_owned).unwrap_or_else(|| {
            let reason = match status {
                Fail => "Requirement failed",
                Pass => strength.unwrap_or("Requirement met"),
                Warn if at_one => "Checked at one value only",
                Warn if !doc["cases_not_loaded"].is_null() => "Some cases were not checked",
                Warn if strength == Some("estimated") => "Estimate only",
                Warn if verdict == "yes" => "Not proven",
                Warn => verdict,
            };
            let reason = row["why"].as_str().or_else(|| row["hint"].as_str()).or(omitted).unwrap_or(reason);
            match row["accuracy"].as_f64().filter(|&v| v > 0.) {
                Some(accuracy) if reason == "proven to its accuracy" => format!("Proven to {accuracy}"),
                Some(accuracy) => format!("{reason} · accuracy {accuracy}"),
                None => reason.to_owned(),
            }
        });
        if status == Fail && strength == Some("estimated") {
            detail.insert_str(0, "Estimate only · ");
        }
        if let Some(claim) = row["claim"].as_str() {
            detail.push_str(&format!("\n{claim}"));
        }
        let target = if status == Fail && row["witness_on_inputs"] == true {
            let t = row["t"].as_f64().or_else(|| row["params"]["t"].as_f64());
            let pair = <[[String; 1]; 2]>::deserialize(&row["at_witness"]).ok().map(|[[a], [b]]| [a, b]);
            if t.is_some() || pair.is_some() { CheckTarget::Witness { t, pair } } else { CheckTarget::default() }
        } else {
            CheckTarget::default()
        };
        run.results.push(CheckResult { id: format!("require:{name}"), name: name.clone(), status, detail, part: None, target });
        run.passed += usize::from(status == Pass);
        run.failed += usize::from(status == Fail);
    }
    Ok(run)
}

/// `--t=T` for a finite time, with -0 written as 0.
pub(crate) fn time_arg(time: Option<f64>) -> Option<String> {
    time.filter(|t| t.is_finite()).map(|t| format!("--t={}", if t == 0.0 { 0.0 } else { t }))
}

pub async fn run_ink(ink_bin: &Path, args: &[&OsStr], model_path: &Path, dirs: &[PathBuf], timeout: Duration) -> anyhow::Result<(String, String, ExitStatus)> {
    let what = args.first().map_or_else(String::new, |a| a.to_string_lossy().into_owned());
    // Separate tempfiles avoid pipe deadlocks on stdout/stderr.
    let stdout = tempfile::tempfile().with_context(|| format!("creating a file for ink {what} stdout"))?;
    let stderr = tempfile::tempfile().with_context(|| format!("creating a file for ink {what} stderr"))?;
    let mut command = Command::new(ink_bin);
    // Plugins inherit this group, separate from the viewer's own processes.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    if let Some(path) = ink_path_with(dirs, std::env::var_os("INK_PATH")) {
        command.env("INK_PATH", path);
    }
    let child = command
        .args(args)
        .arg("--")
        .arg(model_path)
        .stdin(Stdio::null())
        .stdout(stdout.try_clone().with_context(|| format!("opening ink {what} stdout for writing"))?)
        .stderr(stderr.try_clone().with_context(|| format!("opening ink {what} stderr for writing"))?)
        .spawn()
        .with_context(|| format!("launching ink {what} with {}", ink_bin.display()))?;
    let child = KillOnDrop { child, reaped: false };
    let status = tokio::time::timeout(timeout, child.wait())
        .await
        .with_context(|| format!("ink {what} timed out after {timeout:?} for {}", model_path.display()))?
        .with_context(|| format!("waiting for ink {what} on {}", model_path.display()))?;
    tokio::task::spawn_blocking(move || {
        let out = read_output(stdout).with_context(|| format!("reading ink {what} stdout"))?;
        let err = read_output(stderr).with_context(|| format!("reading ink {what} stderr"))?;
        Ok((out, err, status))
    })
    .await
    .context("collecting ink's output")?
}

fn read_output(mut file: File) -> io::Result<String> {
    let len = file.seek(SeekFrom::End(0))?;
    file.rewind()?;
    let mut bytes = Vec::new();
    file.take(len).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

struct KillOnDrop {
    child: Child,
    reaped: bool,
}

impl KillOnDrop {
    // Ink can exit and leave a plugin running in its group. Find the exit
    // without reaping, so the PID still names the group, and kill the rest.
    async fn wait(mut self) -> io::Result<ExitStatus> {
        while !self.exited()? {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.kill_group();
        let status = self.child.wait();
        self.reaped = true;
        status
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    fn exited(&mut self) -> io::Result<bool> {
        unsafe extern "C" {
            fn waitid(idtype: i32, id: u32, info: *mut u64, options: i32) -> i32;
        }
        const P_PID: i32 = 1;
        const WNOHANG: i32 = 1;
        const WEXITED: i32 = 4;
        #[cfg(target_os = "linux")]
        const WNOWAIT: i32 = 0x0100_0000;
        #[cfg(target_vendor = "apple")]
        const WNOWAIT: i32 = 0x20;
        // Larger than any siginfo_t. A ready child sets si_signo, its first field.
        let mut info = [0u64; 32];
        // SAFETY: the buffer outlives the call and is larger and as aligned as siginfo_t.
        if unsafe { waitid(P_PID, self.child.id(), info.as_mut_ptr(), WEXITED | WNOHANG | WNOWAIT) } != 0 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(error) };
        }
        // SAFETY: si_signo is a C int at offset 0.
        Ok(unsafe { info.as_ptr().cast::<i32>().read() } != 0)
    }

    // Elsewhere checking reaps, and a reaped PID can name another group.
    #[cfg(not(any(target_os = "linux", target_vendor = "apple")))]
    fn exited(&mut self) -> io::Result<bool> {
        let status = self.child.try_wait()?;
        self.reaped = status.is_some();
        Ok(self.reaped)
    }

    fn kill_group(&self) {
        #[cfg(unix)]
        if !self.reaped
            && let Ok(pid) = i32::try_from(self.child.id())
        {
            unsafe extern "C" {
                fn killpg(pgrp: i32, sig: i32) -> i32;
            }
            const SIGKILL: i32 = 9;
            // SAFETY: killpg takes only integers. Signal before reaping, while the
            // child's PID still identifies our group even if the leader has exited.
            unsafe { killpg(pid, SIGKILL) };
        }
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        self.kill_group();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Writes an executable `/bin/sh` script as a fake `ink`. Written via a child so parallel
/// test forks cannot inherit an open write fd (ETXTBSY).
#[cfg(all(test, unix))]
pub(crate) fn fake_ink(dir: &Path, script: &str) -> PathBuf {
    use std::io::Write;
    let bin = dir.join("ink");
    let mut sh = Command::new("/bin/sh").args(["-c", "cat > \"$0\" && chmod 700 \"$0\""]).arg(&bin).stdin(Stdio::piped()).spawn().unwrap();
    sh.stdin.take().unwrap().write_all(format!("#!/bin/sh\n{script}\n").as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());
    bin
}

/// The state letter `ps` gives `pid` (`Z` a zombie), or None once it is reaped: alike on Linux and macOS.
#[cfg(all(test, unix))]
pub(crate) fn process_state(pid: &str) -> Option<char> {
    let out = Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().chars().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requirement_answers_preserve_uncertainty_and_only_seek_the_shown_inputs() {
        let report = r#"{"ok":true,"stopped":true,"requirements":[
            {"name":"tracking","verdict":"no","detail":"Value 2 at 0.453125 s","claim":"(value lift <= 0.15)","t":0.453125,"params":{"t":0.453125},
             "witness_on_inputs":true,"at_values_result":{"status":"fails"},"cases":[{"case":{"pitch":4}}]},
            {"name":"other","verdict":"no","strength":"estimated","at_values_result":{"status":"holds"},"cases":[{"case":{"pitch":4}}],"t":0.1},
            {"name":"tolerance","verdict":"no","witness_on_inputs":false,"params":{"pitch":4,"t":0.8},"t":0.8},
            {"name":"absent","verdict":"no","at_values":false,"t":0.2},
            {"name":"gap","verdict":"yes","strength":"proven to its accuracy","accuracy":0.05},
            {"name":"rough","verdict":"yes","strength":"estimated"},
            {"name":"fits","verdict":"yes","strength":"proven","left_out":["one text case was not allowed"]},
            {"name":"unfinished","verdict":"stopped","t":0.2},
            {"name":"static","verdict":"no","witness_on_inputs":true,"at_witness":[["root/post"],["root/tip"]]}
        ]}"#;
        let names = ["tracking", "other", "tolerance", "absent", "gap", "rough", "fits", "unfinished", "missing", "static"].map(String::from);
        let run = parse_require(report, &names).unwrap();
        assert_eq!((run.passed, run.failed, run.stopped), (1, 5, true));
        let (stationary, others) = run.results.split_last().unwrap();
        assert_eq!(stationary.target, CheckTarget::Witness { t: None, pair: Some(["root/post".into(), "root/tip".into()]) });
        assert_eq!(run.results[0].target, CheckTarget::Witness { t: Some(0.453125), pair: None });
        assert_eq!(run.results[0].detail, "Value 2 at 0.453125 s\n(value lift <= 0.15)");
        assert!(run.results[1].detail.starts_with("Estimate only"));
        assert!(others[1..].iter().all(|r| r.target == CheckTarget::default()));
        assert_eq!(run.results[4].detail, "Proven to 0.05");
        assert_eq!(run.results[6].detail, "one text case was not allowed");
        assert!(others[5..].iter().all(|r| r.status == CheckOutcome::Warn));
    }

    #[test]
    fn the_catalog_root_comes_before_ink_paths_own() {
        let joined = |v: &[&str]| std::env::join_paths(v).unwrap();
        assert_eq!(ink_path_with(&[], Some(joined(&["/a"]))), None, "nothing added: INK_PATH as it is");
        assert_eq!(ink_path_with(&["/cat".into()], None), Some(joined(&["/cat"])));
        assert_eq!(ink_path_with(&["/cat".into()], Some(joined(&["/a", "/b"]))), Some(joined(&["/cat", "/a", "/b"])));
        assert_eq!(ink_path_with(&["/cat".into()], Some(OsString::new())), Some(joined(&["/cat"])), "an empty INK_PATH adds no folder");
    }
}
