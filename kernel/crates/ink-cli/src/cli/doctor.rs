//! `ink doctor`: fast (<2s) self-diagnostics for local Ink installations, plugins,
//! catalog discovery, agent toolbelt (`SKILL.md`), writable cache/temp dirs, and
//! Windows/macOS/Linux platform readiness.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

use ink::InkError;
use ink::lang::command::Args;
use serde_json::{Value as J, json};

use crate::winpath;

mod catalog;
mod checks;
mod install;
#[cfg(test)]
mod tests;

use catalog::check_catalog;
use checks::{check_platform, check_skill, check_writable_dirs};
use install::{check_engine_binary, check_ink_binary, check_plugins};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
}

impl CheckStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Self::Pass => "PASS",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
        }
    }
}

#[derive(Clone, Debug)]
pub struct CheckResult {
    pub id: &'static str,
    pub name: &'static str,
    pub status: CheckStatus,
    pub summary: String,
    pub fix: Option<String>,
    pub details: J,
}

impl CheckResult {
    fn to_json(&self) -> J {
        let mut obj = json!({
            "id": self.id,
            "name": self.name,
            "status": self.status.as_str(),
            "summary": self.summary,
            "details": self.details,
        });
        if let Some(fix) = &self.fix {
            obj["fix"] = json!(fix);
        }
        obj
    }
}

/// Environment snapshot used by `run_doctor`, injectable for deterministic cross-platform tests.
#[derive(Clone, Debug)]
pub struct DoctorEnv {
    pub ink_version: String,
    pub current_exe: Option<PathBuf>,
    pub cwd: PathBuf,
    pub home_dir: Option<PathBuf>,
    pub temp_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub ink_bin: Option<OsString>,
    pub ink_engine_bin: Option<OsString>,
    pub ink_path: Option<OsString>,
    /// The catalog's server, asked for parts where no catalog is installed.
    pub catalog_server: Option<String>,
    pub ink_plugins: Option<OsString>,
    pub ink_no_plugins: bool,
    pub ink_skill_path: Option<OsString>,
    pub path_env: Option<OsString>,
    pub os: String,
    pub arch: String,
    pub is_windows: bool,
    pub probe_engine_version: bool,
    pub simulate_motw: bool,
    /// Capabilities this binary answers itself: its built-in tools' (but the engine's) and the
    /// commands its distribution's packages add to the kernel's.
    pub builtin_caps: Vec<String>,
    /// This binary is the engine too (`ink engine`).
    pub builtin_engine: bool,
    /// A distribution that builds tools in (`BuiltinTool`) ships beside them what they read: an
    /// engine, a part catalog and the agent skill, so a missing one is a problem. The kernel's own
    /// `ink` needs none of them, and says so.
    pub bundled: bool,
}

impl DoctorEnv {
    pub fn from_process() -> Self {
        let is_windows = cfg!(windows);
        let home_dir = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| winpath::clean_path(Path::new(&h)));
        let temp_dir = winpath::clean_path(&std::env::temp_dir());
        let cache_dir = ink::cache::root();
        let current_exe = std::env::current_exe().ok().map(|p| winpath::clean_path(&p));
        let cwd = std::env::current_dir().map(|p| winpath::clean_path(&p)).unwrap_or_else(|_| PathBuf::from("."));
        let ink_no_plugins = matches!(std::env::var("INK_NO_PLUGINS").as_deref(), Ok("1" | "true"));
        let packaged = crate::registry().commands().map(|c| c.name).filter(|n| ink::registry().command(n).is_none());
        let mut builtin_caps: Vec<String> = crate::builtins().iter().map(|b| b.capability).filter(|c| *c != "engine").chain(packaged).map(str::to_string).collect();
        builtin_caps.sort();
        builtin_caps.dedup();
        Self {
            ink_version: crate::version(),
            current_exe,
            cwd,
            home_dir,
            temp_dir,
            cache_dir,
            ink_bin: std::env::var_os("INK_BIN"),
            ink_engine_bin: std::env::var_os("INK_ENGINE_BIN"),
            ink_path: std::env::var_os("INK_PATH"),
            catalog_server: ink::lang::catalog_server(),
            ink_plugins: std::env::var_os("INK_PLUGINS"),
            ink_no_plugins,
            ink_skill_path: std::env::var_os("INK_SKILL_PATH"),
            path_env: std::env::var_os("PATH"),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            is_windows,
            probe_engine_version: true,
            simulate_motw: false,
            builtin_caps,
            builtin_engine: crate::builtin_tool("engine").is_some(),
            bundled: !crate::builtins().is_empty(),
        }
    }
}

pub struct DoctorReport {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub ms: u64,
    pub checks: Vec<CheckResult>,
    pub windows_hints: Option<J>,
}

impl DoctorReport {
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut pass = 0;
        let mut warn = 0;
        let mut fail = 0;
        for c in &self.checks {
            match c.status {
                CheckStatus::Pass => pass += 1,
                CheckStatus::Warn => warn += 1,
                CheckStatus::Fail => fail += 1,
            }
        }
        (pass, warn, fail)
    }

    pub fn overall_status(&self) -> CheckStatus {
        let (_, warn, fail) = self.counts();
        if fail > 0 {
            CheckStatus::Fail
        } else if warn > 0 {
            CheckStatus::Warn
        } else {
            CheckStatus::Pass
        }
    }

    pub fn exit_code(&self) -> i32 {
        if self.overall_status() == CheckStatus::Fail { 1 } else { 0 }
    }

    pub fn to_json(&self) -> J {
        let (pass, warn, fail) = self.counts();
        let status = self.overall_status();
        let mut root = json!({
            "ok": fail == 0,
            "status": status.as_str(),
            "version": self.version,
            "os": self.os,
            "arch": self.arch,
            "ms": self.ms,
            "summary": { "pass": pass, "warn": warn, "fail": fail },
            "checks": self.checks.iter().map(CheckResult::to_json).collect::<Vec<_>>(),
        });
        if let Some(hints) = &self.windows_hints {
            root["windows_hints"] = hints.clone();
        }
        root
    }

    pub fn format_human(&self) -> String {
        let (mut pass, warn, fail) = self.counts();
        let mut out = format!("ink doctor — {} ({}/{})\n\n", self.version, self.os, self.arch);
        for c in &self.checks {
            // Keep the optional engine probe in JSON, but only display actionable or installed engines.
            if c.id == "ink_engine" && c.status == CheckStatus::Pass && c.details["found"] == false {
                pass -= 1;
                continue;
            }
            out.push_str(&format!("[{}] {:<16} {}\n", c.status.tag(), c.name, c.summary));
            if let Some(fix) = &c.fix {
                out.push_str(&format!("       fix: {fix}\n"));
            }
        }
        if let Some(hints) = &self.windows_hints {
            out.push_str("\nWindows hints:\n");
            if let Some(s) = hints["smartscreen"].as_str() {
                out.push_str(&format!("  - SmartScreen: {s}\n"));
            }
            if let Some(s) = hints["defender"].as_str() {
                out.push_str(&format!("  - Defender:    {s}\n"));
            }
            if let Some(s) = hints["webgpu"].as_str() {
                out.push_str(&format!("  - WebGPU:      {s}\n"));
            }
        }
        out.push_str(&format!("\nSummary: {pass} passed, {warn} {}, {fail} failed ({} ms)\n", if warn == 1 { "warning" } else { "warnings" }, self.ms));
        out
    }
}

pub fn cmd_doctor(a: &Args) -> Result<(String, i32), InkError> {
    let as_json = a.flag("json")? || a.flag("compact")?;
    let report = run_doctor(&DoctorEnv::from_process());
    let code = report.exit_code();
    let text = if as_json { crate::format_json(&report.to_json(), a) + "\n" } else { report.format_human() };
    Ok((text, code))
}

/// A distribution's own test of its arithmetic on shapes whose answer is known: whether it held, a line on it, and what it measured.
pub type SelfTest = fn() -> (bool, String, J);
static SELF_TEST: std::sync::OnceLock<SelfTest> = std::sync::OnceLock::new();

/// Has `ink doctor` run `test` too.
pub fn set_self_test(test: SelfTest) {
    _ = SELF_TEST.set(test);
}

fn check_arithmetic(test: SelfTest) -> CheckResult {
    let (held, summary, details) = test();
    let (status, fix) = if held { (CheckStatus::Pass, None) } else { (CheckStatus::Fail, Some("Reinstall ink: this build measures a known gap or clash wrong".into())) };
    CheckResult { id: "arithmetic", name: "arithmetic", status, summary, fix, details }
}

pub fn run_doctor(env: &DoctorEnv) -> DoctorReport {
    let t0 = Instant::now();
    let exe_dir = env.current_exe.as_deref().and_then(Path::parent).map(Path::to_path_buf);

    let ink_check = check_ink_binary(env);
    let (engine_check, engine_path) = check_engine_binary(env, exe_dir.as_deref());
    let plugins_check = check_plugins(env, exe_dir.as_deref());
    let catalog_check = check_catalog(env, exe_dir.as_deref());
    let skill_check = check_skill(env, exe_dir.as_deref());
    let mut dirs_check = check_writable_dirs(env);
    let enabled = ink::cache::enabled();
    dirs_check.details["cache_enabled"] = json!(enabled);
    if !enabled {
        dirs_check.summary.push_str(". Caching disabled by INK_NO_CACHE");
        let fix = dirs_check.fix.get_or_insert_with(String::new);
        if !fix.is_empty() {
            fix.push_str(". ");
        }
        fix.push_str("Unset INK_NO_CACHE to enable caching");
    }
    let (platform_check, windows_hints) = check_platform(env, engine_path.as_deref());

    DoctorReport {
        version: env.ink_version.clone(),
        os: env.os.clone(),
        arch: env.arch.clone(),
        ms: t0.elapsed().as_millis() as u64,
        checks: [ink_check, engine_check, plugins_check, catalog_check, skill_check, dirs_check, platform_check]
            .into_iter()
            .chain(SELF_TEST.get().map(|&test| check_arithmetic(test)))
            .collect(),
        windows_hints,
    }
}
