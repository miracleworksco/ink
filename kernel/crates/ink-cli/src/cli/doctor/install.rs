//! Executable discovery, engine version probe, and plugin diagnostics.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value as J, json};

use super::{CheckResult, CheckStatus, DoctorEnv};
use crate::{plugin, winpath};

const ENGINE_PROBE_TIMEOUT: Duration = Duration::from_millis(500);

pub(super) fn check_ink_binary(env: &DoctorEnv) -> CheckResult {
    let resolved = env.current_exe.as_ref().map(|p| p.display().to_string());
    let ink_bin = env.ink_bin.as_ref().map(|s| s.to_string_lossy());
    let (status, summary, fix) = match ink_bin.as_deref() {
        Some(raw) if !raw.is_empty() && winpath::resolve_executable_for_platform(&env.cwd, raw, env.is_windows).is_none() => {
            (CheckStatus::Fail, format!("INK_BIN points to missing file: {raw}"), Some("Unset INK_BIN or point it to your installed ink executable".into()))
        }
        _ => (CheckStatus::Pass, resolved.as_ref().map_or_else(|| env.ink_version.clone(), |p| format!("{p} ({})", env.ink_version)), None),
    };
    CheckResult { id: "ink_binary", name: "ink binary", status, summary, fix, details: json!({ "version": env.ink_version, "resolved_path": resolved, "ink_bin_env": ink_bin }) }
}

fn probe_version_bounded(bin: &Path, timeout: Duration) -> Result<String, &'static str> {
    let Ok(mut child) = Command::new(bin).arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() else {
        return Err("spawn_failed");
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err("nonzero_exit");
                }
                let out = child.wait_with_output().ok();
                let line = out
                    .and_then(|o| String::from_utf8(o.stdout).ok())
                    .and_then(|s| s.lines().next().map(|l| l.trim().to_string()))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "unknown".into());
                return Ok(line);
            }
            Ok(None) => {
                if let Some(rem) = deadline.checked_duration_since(Instant::now())
                    && !rem.is_zero()
                {
                    std::thread::sleep(Duration::from_millis(5).min(rem));
                } else {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("timeout");
                }
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("wait_failed");
            }
        }
    }
}

pub(super) fn check_engine_binary(env: &DoctorEnv, exe_dir: Option<&Path>) -> (CheckResult, Option<PathBuf>) {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    let mut found: Option<PathBuf> = None;

    if env.builtin_engine && env.ink_engine_bin.as_deref().is_none_or(|s| s.is_empty()) {
        let path = env.current_exe.as_ref().map(|p| p.display().to_string());
        return (
            CheckResult {
                id: "ink_engine",
                name: "ink-engine",
                status: CheckStatus::Pass,
                summary: format!("{} (built-in engine, {})", path.as_deref().unwrap_or("ink"), env.ink_version),
                fix: None,
                details: json!({ "found": true, "builtin": true, "path": path, "version": env.ink_version }),
            },
            env.current_exe.clone(),
        );
    }

    if let Some(raw) = env.ink_engine_bin.as_deref().filter(|s| !s.is_empty()) {
        let raw_str = raw.to_string_lossy();
        if let Some(p) = winpath::resolve_executable_for_platform(&env.cwd, &raw_str, env.is_windows) {
            found = Some(p);
        } else {
            return (
                CheckResult {
                    id: "ink_engine",
                    name: "ink-engine",
                    status: CheckStatus::Fail,
                    summary: format!("INK_ENGINE_BIN points to missing file: {raw_str}"),
                    fix: Some("Unset INK_ENGINE_BIN or point it to your ink-engine binary".into()),
                    details: json!({ "found": false, "ink_engine_bin_env": raw_str }),
                },
                None,
            );
        }
    }

    if let Some(d) = exe_dir {
        search_dirs.push(d.to_path_buf());
    }
    if let Some(h) = &env.home_dir {
        search_dirs.push(h.join(".ink").join("bin"));
    }
    if let Some(path_env) = &env.path_env {
        for dir in std::env::split_paths(path_env) {
            if !dir.as_os_str().is_empty() && !search_dirs.contains(&dir) {
                search_dirs.push(dir);
            }
        }
    }

    if found.is_none() {
        found = winpath::find_binary_in_dirs(&search_dirs, "ink-engine", env.is_windows);
    }

    let Some(engine_path) = found else {
        let (status, summary, fix) = if env.bundled {
            (CheckStatus::Warn, "not found beside ink or on PATH", Some("Place ink-engine beside ink or on PATH, or set INK_ENGINE_BIN".into()))
        } else {
            (CheckStatus::Pass, "not part of this build (the command line needs none)", None)
        };
        return (
            CheckResult { id: "ink_engine", name: "ink-engine", status, summary: summary.into(), fix, details: json!({ "found": false, "path": null, "version": null }) },
            None,
        );
    };

    let path = engine_path.display();
    let version_probe = env.probe_engine_version.then(|| probe_version_bounded(&engine_path, ENGINE_PROBE_TIMEOUT));
    let mut details = json!({ "found": true, "path": path.to_string(), "version": null });
    let (status, summary, fix) = match version_probe {
        Some(Err("timeout")) => {
            details["probe_error"] = json!("timeout");
            let fix = if env.is_windows {
                format!("Unblock-File -Path \"{path}\" and exclude its folder in Windows Defender")
            } else {
                format!("Run `{path} --version` directly to inspect why startup stalled")
            };
            (CheckStatus::Warn, format!("{path} timed out probing --version (>500ms; antivirus/SmartScreen may be scanning it)"), Some(fix))
        }
        Some(Ok(ver)) => {
            details["version"] = json!(ver);
            (CheckStatus::Pass, format!("{path} ({ver})"), None)
        }
        _ => (CheckStatus::Pass, path.to_string(), None),
    };
    (CheckResult { id: "ink_engine", name: "ink-engine", status, summary, fix, details }, Some(engine_path))
}

pub(super) fn check_plugins(env: &DoctorEnv, exe_dir: Option<&Path>) -> CheckResult {
    let own = plugin::own();
    let scan = plugin::scan_plugins(env.ink_no_plugins, env.ink_plugins.as_deref(), exe_dir, env.home_dir.as_deref(), &own, env.is_windows);

    let mut external: BTreeSet<&str> = BTreeSet::new();
    let mut manifest_entries: Vec<J> = Vec::new();
    for p in &scan.loaded {
        let cmds: Vec<&str> = p.commands.iter().map(|c| c.name.as_str()).collect();
        external.extend(cmds.iter().copied());
        manifest_entries.push(json!({
            "name": p.name,
            "executable": p.executable.display().to_string(),
            "root": p.root.display().to_string(),
            "commands": cmds,
        }));
    }
    let builtin: Vec<&str> = env.builtin_caps.iter().map(String::as_str).collect();
    let available: BTreeSet<&str> = builtin.iter().chain(&external).copied().collect();
    let broken_entries: Vec<J> = scan.broken.iter().map(|b| json!({ "manifest": b.manifest.display().to_string(), "error": b.error })).collect();

    let details = json!({
        "disabled": scan.disabled,
        "search_dirs": scan.search_dirs.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "manifests": manifest_entries,
        "broken": broken_entries,
        "available": available,
        "builtin": builtin,
    });
    let result = |status, summary, fix| CheckResult { id: "plugins", name: "plugins", status, summary, fix, details };

    if let Some(first) = scan.broken.first() {
        return result(
            CheckStatus::Fail,
            format!("{} broken plugin manifest(s); first: {} ({})", scan.broken.len(), first.manifest.display(), first.error),
            Some(format!("Fix or remove broken manifest {} (ink plugins uninstall NAME removes an installed one; ink plugins list shows each)", first.manifest.display())),
        );
    }
    let built_in = (!builtin.is_empty()).then(|| format!("built in: {}", builtin.join(", ")));
    if scan.disabled {
        return match built_in {
            Some(b) => result(CheckStatus::Pass, format!("{b}; external plugins disabled by INK_NO_PLUGINS"), None),
            None => result(CheckStatus::Warn, "disabled by INK_NO_PLUGINS".into(), Some("Unset INK_NO_PLUGINS to enable Ink plugins".into())),
        };
    }
    let n = scan.loaded.len();
    let external = (!external.is_empty()).then(|| format!("external: {} ({n} manifest{})", Vec::from_iter(external).join(", "), if n == 1 { "" } else { "s" }));
    let summary = match (built_in, external) {
        (None, None) => "none installed (ink plugins install PATH|NAME adds one; ink plugins list shows what ink finds)".into(),
        (b, e) => b.into_iter().chain(e).collect::<Vec<_>>().join("; "),
    };
    result(CheckStatus::Pass, summary, None)
}
