use std::path::{Path, PathBuf};
use std::time::Duration;

use ink_agent::viewer_mcp::find_ink_cli;

const SOLVE_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

fn ink_cli_candidates(env_override: Option<std::ffi::OsString>, path: Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let exe = format!("ink{}", std::env::consts::EXE_SUFFIX);
    let mut out = Vec::new();
    if let Some(p) = env_override.filter(|p| !p.is_empty()) {
        out.push(PathBuf::from(p));
    }
    if let Some(path) = path {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(&exe);
            if candidate.is_file() && !out.contains(&candidate) {
                out.push(candidate);
            }
        }
    }
    out
}

/// After the CLI's own: the checkout's builds, the simulation packages' `ink` first, then the
/// one with the engine built in (app/, or engine/ in Ink's released source), then the kernel's
/// (which cannot solve).
fn ink_candidates(cli: Vec<PathBuf>, manifest_ink_dir: &Path) -> Vec<PathBuf> {
    let exe = format!("ink{}", std::env::consts::EXE_SUFFIX);
    let mut out = cli;
    for area in ["sim", "app", "engine", "kernel"] {
        for profile in ["release", "fast", "debug"] {
            let candidate = manifest_ink_dir.join(format!("{area}/target/{profile}")).join(&exe);
            if !out.contains(&candidate) {
                out.push(candidate);
            }
        }
    }
    out
}

fn ink_supports_solve_within(bin: &Path, timeout: Duration) -> bool {
    let Ok(mut child) = std::process::Command::new(bin)
        .args(["help", "solve"])
        .env("INK_NO_PLUGINS", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None)
                if let Some(rem) = deadline.checked_duration_since(std::time::Instant::now())
                    && !rem.is_zero() =>
            {
                std::thread::sleep(Duration::from_millis(5).min(rem));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

pub(super) fn find_ink_from(cli: Option<PathBuf>, manifest_ink_dir: &Path) -> Option<PathBuf> {
    cli.or_else(|| ink_candidates(Vec::new(), manifest_ink_dir).into_iter().find(|p| p.is_file()))
}

pub(super) fn find_ink_for_solve_within(
    env_override: Option<std::ffi::OsString>,
    path: Option<std::ffi::OsString>,
    manifest_ink_dir: &Path,
    probe_timeout: Duration,
) -> Option<PathBuf> {
    let cli = ink_cli_candidates(env_override, path);
    ink_candidates(cli, manifest_ink_dir).into_iter().find(|p| p.is_file() && ink_supports_solve_within(p, probe_timeout))
}

pub(super) fn find_ink_for_solve_from(env_override: Option<std::ffi::OsString>, path: Option<std::ffi::OsString>, manifest_ink_dir: &Path) -> Option<PathBuf> {
    find_ink_for_solve_within(env_override, path, manifest_ink_dir, SOLVE_PROBE_TIMEOUT)
}

pub fn find_ink() -> Option<PathBuf> {
    let sibling = std::env::current_exe().ok().and_then(|exe| {
        let cand = exe.parent()?.join(format!("ink{}", std::env::consts::EXE_SUFFIX));
        cand.is_file().then_some(cand)
    });
    find_ink_from(find_ink_cli().or(sibling), checkout_ink())
}

pub fn find_ink_for_solve() -> Option<PathBuf> {
    find_ink_for_solve_from(std::env::var_os("INK_BIN"), std::env::var_os("PATH"), checkout_ink())
}

/// The folder holding the kernel, sim and this crate's workspace.
fn checkout_ink() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).expect("three folders under ink/")
}

fn plugin_manifests_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".ink-plugin.json")))
        .collect();
    found.sort();
    found
}

pub(super) fn find_ink_plugins_from(configured: Option<&std::ffi::OsStr>, exe_dir: Option<&Path>, user_plugins: Option<&Path>, checkout_ink: &Path) -> Vec<PathBuf> {
    let mut plugins: Vec<_> = configured
        .into_iter()
        .flat_map(std::env::split_paths)
        .filter(|path| !path.as_os_str().is_empty())
        // The agent may launch ink with the project as its working directory.
        .map(|path| std::path::absolute(&path).unwrap_or(path))
        .collect();
    let push_manifest = |plugins: &mut Vec<PathBuf>, manifest: PathBuf| {
        if !manifest.is_file() || plugins.contains(&manifest) {
            return;
        }
        let name = manifest.file_name();
        if name.is_some() && plugins.iter().any(|p| p.file_name() == name) {
            return;
        }
        plugins.push(manifest);
    };
    for dir in [exe_dir.map(|d| d.join("plugins")), user_plugins.map(Path::to_path_buf)].into_iter().flatten() {
        for manifest in plugin_manifests_in(&dir) {
            push_manifest(&mut plugins, manifest);
        }
    }
    let checkout_manifest = checkout_ink.join("electronics/bin/ink-electronics.ink-plugin.json");
    push_manifest(&mut plugins, checkout_manifest);
    plugins
}

pub fn find_ink_plugins() -> Vec<PathBuf> {
    let exe_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    let user_plugins = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(|h| PathBuf::from(h).join(".ink").join("plugins"));
    find_ink_plugins_from(std::env::var_os("INK_PLUGINS").as_deref(), exe_dir.as_deref(), user_plugins.as_deref(), checkout_ink())
}
