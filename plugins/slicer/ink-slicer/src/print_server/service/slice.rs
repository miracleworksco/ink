//! Slicing for the queue. Only output whose every verdict passed becomes a job.

use super::registry::{Config, Driver};
use super::{Error, Result, problem};
use serde_json::{Map, Value, json};
use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TIME_LIMIT: Duration = Duration::from_secs(300);
const FAILED: &str = "slice or verification failed; inspect ink slicer --verify";
const NO_VERDICT: &str = "slicer gave no printability verdict; update ink-slicer and slice again";

/// Slices `file`, which must be under `root`, with the program at `binary`. Returns what the queue
/// says about it and the verified file. A fingerprint names files relative to the import
/// folders, so a checked slice must use the same folders as the approved model.
pub fn slice(root: &Path, binary: &Path, config: &Config, file: &str, supports: bool, sources: Option<&str>, imports: Option<&str>) -> Result<(Map<String, Value>, Vec<u8>)> {
    let source = std::fs::canonicalize(root.join(file))
        .ok()
        .filter(|source| !file.is_empty() && source.starts_with(root) && source.extension() == Some(OsStr::new("ink")) && source.is_file());
    let Some(source) = source else { return problem("choose an .ink file under the configured project root") };
    let bambu = config.driver == Driver::Bambu;
    let folder = Folder::new()?;
    let output = folder.0.join(if bambu { "part.gcode.3mf" } else { "part.gcode" });
    let mut command = slicer(binary)?;
    if sources.is_some() {
        command.env("INK_PATH", imports.unwrap_or_default());
    }
    command.arg(source).args(["--machine", &config.machine, "--material", &config.material, "--verify", "--json", "--no-arcs"]);
    command.arg(if bambu { "--gcode-3mf" } else { "--gcode" }).arg(&output);
    if supports {
        command.arg("--supports");
    }
    let (succeeded, stdout) = run(command.current_dir(root))?;
    let Ok(Value::Object(report)) = serde_json::from_slice(&stdout) else { return problem(FAILED) };
    check(&report, supports, bambu)?;
    // Compare what the slicer actually read before any client can see or upload the job.
    if let Some(expected) = sources {
        let Some(actual) = report.get("sources").and_then(Value::as_str) else {
            return problem("Update the print service's slicer to verify the queued model.");
        };
        if actual != expected {
            return problem("The open model changed. Check the model and slice again. If this repeats, update the local print service.");
        }
    }
    let data = std::fs::read(&output).ok().filter(|_| succeeded);
    let Some(data) = data else { return problem(FAILED) };
    Ok((summary(report)?, data))
}

/// `binary` as a slicer. The unified `ink`, which is this server's own program when `ink` runs it,
/// slices as `ink print FILE`. It is asked rather than told by its name: links and copies of it
/// answer to other names, and as `ink-slicer` it takes the file directly.
fn slicer(binary: &Path) -> Result<Command> {
    let mut command = Command::new(binary);
    let (_, version) = run(Command::new(binary).arg("--version"))?;
    if version.starts_with(b"ink-runtime ") {
        command.arg("print");
    }
    Ok(command)
}

/// A private temporary folder, deleted with this.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Result<Self> {
        let path = std::env::temp_dir().join(format!("ink-print-{}", super::hex(&super::random::<8>())));
        std::fs::DirBuilder::new().mode(0o700).create(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs a command to its end, or kills it. Returns whether it succeeded and what it printed.
fn run(command: &mut Command) -> Result<(bool, Vec<u8>)> {
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut stdout = child.stdout.take().ok_or(Error::Internal)?;
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        stdout.read_to_end(&mut text).map(|_| text)
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() > TIME_LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            return problem("slicer timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let text = reader.join().map_err(|_| Error::Internal)??;
    Ok((status.success(), text))
}

/// Verified means every verdict in the report agrees.
///
/// The slicer must say the part prints in the mode that was asked for, supports or none: a failed
/// verdict is a refusal, and a slicer that says nothing (an older `--binary`) or answers for the
/// other mode is no pass. Without supports both counts of starts over air must also be exactly zero.
fn check(report: &Map<String, Value>, supports: bool, bambu: bool) -> Result<()> {
    let at = |path: &str| {
        let mut keys = path.split('.');
        let first = report.get(keys.next()?)?;
        keys.try_fold(first, |value, key| value.get(key))
    };
    let passed = |path| at(path) == Some(&Value::Bool(true));
    let error = at("error").and_then(Value::as_str).unwrap_or_default();
    if error.contains("exceed build volume") {
        return problem("part exceeds printer build volume");
    }
    if error.contains("designed support bodies") {
        return problem("part contains designed support bodies; pass --supports");
    }
    let words = |value: Option<&Value>| value.map_or_else(|| "None".into(), |value| value.as_str().map_or_else(|| value.to_string(), str::to_owned));
    if at("printability.passed") == Some(&Value::Bool(false)) {
        let (how, fix) = if supports { ("with", "") } else { ("without", "; try --supports") };
        return problem(format!("not printable {how} supports: {}{fix}", words(at("printability.reason"))));
    }
    let mut stated = passed("printability.passed") && at("printability.supports") == Some(&Value::Bool(supports));
    if !supports {
        let starts = [at("risk_counts.floating_islands"), at("risk_counts.unanchored_walls")];
        let counts = starts.map(|count| count.and_then(Value::as_i64));
        if counts.iter().flatten().any(|count| *count > 0) {
            let [islands, walls] = starts.map(words);
            return problem(format!("not printable without supports: {islands} floating island(s) and {walls} closed wall(s) start over air; try --supports"));
        }
        stated &= counts == [Some(0), Some(0)];
    }
    if !stated {
        return problem(NO_VERDICT);
    }
    if passed("passed") && passed("verification.passed") && (!bambu || passed("bambu_3mf_verification.passed")) { Ok(()) } else { problem(FAILED) }
}

/// What the queue keeps of the slicer's report.
fn summary(mut report: Map<String, Value>) -> Result<Map<String, Value>> {
    let mut kept = Map::new();
    for key in ["part_name", "machine", "material", "summary", "placement", "risk_counts", "warnings", "mode"] {
        kept.insert(key.into(), report.remove(key).ok_or(Error::Internal)?);
    }
    for key in ["timing", "profile_qualification"] {
        if let Some(value) = report.remove(key).filter(|value| !value.is_null()) {
            kept.insert(key.into(), value);
        }
    }
    kept.insert("verified".into(), json!(true));
    kept.insert("bed_fit".into(), json!(true));
    Ok(kept)
}
