//! Agent skill, cache and temporary directories, and platform diagnostics.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value as J, json};

use super::{CheckResult, CheckStatus, DoctorEnv};
use crate::winpath;

pub(super) fn check_skill(env: &DoctorEnv, exe_dir: Option<&Path>) -> CheckResult {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(raw) = env.ink_skill_path.as_deref().filter(|s| !s.is_empty()) {
        let p = winpath::join_normalized(&env.cwd, &raw.to_string_lossy());
        candidates.push(p);
    }
    if let Some(d) = exe_dir {
        candidates.push(d.join("SKILL.md"));
        candidates.push(d.join("skills").join("ink").join("SKILL.md"));
        if let Some(parent) = d.parent() {
            candidates.push(parent.join("SKILL.md"));
            candidates.push(parent.join("skills").join("ink").join("SKILL.md"));
        }
    }
    if let Some(h) = &env.home_dir {
        candidates.push(h.join(".ink").join("SKILL.md"));
        candidates.push(h.join(".claude").join("skills").join("ink").join("SKILL.md"));
        candidates.push(h.join(".codex").join("skills").join("ink").join("SKILL.md"));
        candidates.push(h.join(".agents").join("skills").join("ink").join("SKILL.md"));
    }
    for anc in env.cwd.ancestors().take(6) {
        candidates.push(anc.join("SKILL.md"));
        candidates.push(anc.join("skills").join("ink").join("SKILL.md"));
        candidates.push(anc.join("ink").join("plugins").join("agent").join("skills").join("ink").join("SKILL.md"));
    }

    let found = candidates.into_iter().find(|p| p.is_file());
    let path = found.as_ref().map(|p| winpath::canonical_clean(p).unwrap_or_else(|_| p.clone()).display().to_string());
    let mut details = json!({ "found": path.is_some(), "path": path });
    let (status, summary, fix) = match (&found, &path) {
        (Some(file), Some(path)) => match std::fs::read_to_string(file) {
            Ok(text) => {
                let bytes = text.len();
                let has_frontmatter = text.starts_with("---\n") || text.starts_with("---\r\n");
                details["bytes"] = json!(bytes);
                details["has_frontmatter"] = json!(has_frontmatter);
                let issue = validate_skill_text(&text);
                details["valid"] = json!(issue.is_none());
                match issue {
                    None => (CheckStatus::Pass, path.clone(), None),
                    Some((reason, fix)) => (CheckStatus::Warn, format!("{path} ({reason})"), Some(fix.into())),
                }
            }
            Err(e) => {
                details["valid"] = json!(false);
                (CheckStatus::Fail, format!("{path} unreadable: {e}"), Some("Check permissions or reinstall SKILL.md".into()))
            }
        },
        _ if env.bundled => {
            (CheckStatus::Warn, "SKILL.md not found in standard agent skill paths".into(), Some("Install the Ink skill into ~/.ink/SKILL.md or set INK_SKILL_PATH".into()))
        }
        _ => (CheckStatus::Pass, "none installed (optional: agents learn ink from `ink spec`)".into(), None),
    };
    CheckResult { id: "skill", name: "agent skill", status, summary, fix, details }
}

const MAX_SKILL_BYTES: usize = 4096;

fn validate_skill_text(text: &str) -> Option<(&'static str, &'static str)> {
    if text.trim().is_empty() {
        return Some(("empty file", "Restore a valid Ink SKILL.md into ~/.ink/SKILL.md or set INK_SKILL_PATH"));
    }
    if text.starts_with("---\n") || text.starts_with("---\r\n") {
        let rest = text.trim_start_matches("---").trim_start_matches(['\r', '\n']);
        let Some((frontmatter, _)) = rest.split_once("\n---").or_else(|| rest.split_once("\r\n---")) else {
            return Some(("unclosed YAML frontmatter", "Close SKILL.md frontmatter with a --- line and declare name: ink"));
        };
        if !frontmatter.lines().any(|l| l.trim() == "name: ink") {
            return Some(("frontmatter missing name: ink", "Ensure SKILL.md frontmatter includes `name: ink`"));
        }
    }
    if text.len() > MAX_SKILL_BYTES {
        return Some(("oversized (> 4096 bytes)", "Keep SKILL.md concise (< 700 tokens / <= 4096 bytes) to avoid agent context bloat"));
    }
    None
}

fn probe_writable_dir(dir: &Path) -> Result<(), String> {
    if !dir.exists() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    if !dir.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let probe = dir.join(format!(".ink-doctor-probe-{}-{nanos}.tmp", std::process::id()));
    std::fs::write(&probe, b"ok").map_err(|e| format!("cannot write to {}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

pub(super) fn check_writable_dirs(env: &DoctorEnv) -> CheckResult {
    let temp_res = probe_writable_dir(&env.temp_dir);
    let cache_res = probe_writable_dir(&env.cache_dir);
    let details = json!({
        "temp_dir": env.temp_dir.display().to_string(),
        "temp_writable": temp_res.is_ok(),
        "temp_error": temp_res.as_ref().err(),
        "cache_dir": env.cache_dir.display().to_string(),
        "cache_writable": cache_res.is_ok(),
        "cache_error": cache_res.as_ref().err(),
    });
    let (status, summary, fix) = match (temp_res, cache_res) {
        (Ok(()), Ok(())) => (CheckStatus::Pass, format!("writable (temp: {}, cache: {})", env.temp_dir.display(), env.cache_dir.display()), None),
        (Err(e), _) => {
            (CheckStatus::Fail, format!("temp dir not writable: {e}"), Some(format!("Ensure {} is writable or set TMPDIR/TEMP to a writable directory", env.temp_dir.display())))
        }
        (_, Err(e)) => (
            CheckStatus::Fail,
            format!("cache dir not writable: {e}"),
            Some(format!("Ensure {} is writable or set INK_CACHE_DIR to a writable directory", env.cache_dir.display())),
        ),
    };
    CheckResult { id: "writable_dirs", name: "cache & temp", status, summary, fix, details }
}

pub(super) fn check_platform(env: &DoctorEnv, engine_path: Option<&Path>) -> (CheckResult, Option<J>) {
    let exe_str = env.current_exe.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
    let exe_has_spaces = exe_str.contains(' ');
    let long_path = exe_str.len() > 240 || env.cache_dir.to_string_lossy().len() > 240;

    if env.is_windows {
        let motw_ink = env.simulate_motw || env.current_exe.as_deref().is_some_and(winpath::has_windows_zone_identifier);
        let motw_engine = engine_path.is_some_and(winpath::has_windows_zone_identifier);
        let motw = motw_ink || motw_engine;
        let mut hints = json!({
            "motw_detected": motw,
            "exe_has_spaces": exe_has_spaces,
            "long_path_risk": long_path,
            "smartscreen": "If SmartScreen blocks or stalls first launch, unblock the extracted folder in PowerShell: Get-ChildItem -Recurse | Unblock-File",
            "defender": "If Windows Defender delays startup (>10s), add an exclusion for ink's folder",
        });
        if env.bundled {
            hints["webgpu"] = json!("The 3D viewport needs WebGPU (DX12/Vulkan). Update GPU drivers or check GPU acceleration if it is blank");
        }
        let details = json!({
            "os": env.os,
            "arch": env.arch,
            "exe_has_spaces": exe_has_spaces,
            "long_path_risk": long_path,
            "motw_detected": motw,
        });
        if motw {
            return (
                CheckResult {
                    id: "platform",
                    name: "platform",
                    status: CheckStatus::Warn,
                    summary: format!("{} {} — Mark-of-the-Web (SmartScreen quarantine) detected on binary", env.os, env.arch),
                    fix: Some("Run PowerShell in ink's folder: Get-ChildItem -Recurse | Unblock-File".into()),
                    details,
                },
                Some(hints),
            );
        }
        if long_path {
            return (
                CheckResult {
                    id: "platform",
                    name: "platform",
                    status: CheckStatus::Warn,
                    summary: format!("{} {} — install/cache path exceeds 240 chars (Windows MAX_PATH risk)", env.os, env.arch),
                    fix: Some("Move ink to a shorter path such as C:\\Ink".into()),
                    details,
                },
                Some(hints),
            );
        }
        return (
            CheckResult {
                id: "platform",
                name: "platform",
                status: CheckStatus::Pass,
                summary: format!("{} {}{}", env.os, env.arch, if exe_has_spaces { " (spaces in path handled)" } else { "" }),
                fix: None,
                details,
            },
            Some(hints),
        );
    }

    (
        CheckResult {
            id: "platform",
            name: "platform",
            status: CheckStatus::Pass,
            summary: format!("{} {}", env.os, env.arch),
            fix: None,
            details: json!({
                "os": env.os,
                "arch": env.arch,
                "exe_has_spaces": exe_has_spaces,
            }),
        },
        None,
    )
}
