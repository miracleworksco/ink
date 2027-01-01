//! Finding the `ink` command line and its plugins.

use std::path::{Path, PathBuf};

const INK_BIN_NAME: &str = if cfg!(windows) { "ink.exe" } else { "ink" };

fn resolve_override_bin(raw: std::ffi::OsString, is_windows: bool) -> PathBuf {
    let p = PathBuf::from(&raw);
    if !is_windows || p.is_file() {
        return p;
    }
    if p.extension().is_none() {
        let mut with_exe = raw;
        with_exe.push(".exe");
        let cand = PathBuf::from(with_exe);
        if cand.is_file() {
            return cand;
        }
    }
    p
}

fn find_ink_cli_in(env_override: Option<std::ffi::OsString>, path: Option<std::ffi::OsString>) -> Option<PathBuf> {
    if let Some(p) = env_override.filter(|p| !p.is_empty()) {
        return Some(resolve_override_bin(p, cfg!(windows)));
    }
    std::env::split_paths(&path?).map(|dir| dir.join(INK_BIN_NAME)).find(|p| p.is_file())
}

fn find_ink_cli() -> Option<PathBuf> {
    find_ink_cli_in(std::env::var_os("INK_BIN"), std::env::var_os("PATH"))
}

/// Prefer the unified runtime to older builds left in a checkout.
fn find_ink_from(cli: Option<PathBuf>, sibling: Option<PathBuf>, manifest_ink_dir: &Path) -> Option<PathBuf> {
    // A standalone engine built in app/ can still have an obsolete ink beside it.
    // Keep installed siblings and the running unified executable ahead of checkout builds.
    let sibling = sibling.filter(|p| !p.starts_with(manifest_ink_dir.join("app/target")));
    cli.or(sibling).or_else(|| {
        let areas = ["runtime", "sim", "app", "engine", "kernel"];
        let builds = areas.into_iter().flat_map(|area| ["release", "fast", "debug"].map(|profile| format!("{area}/target/{profile}/{INK_BIN_NAME}")));
        builds.map(|build| manifest_ink_dir.join(build)).find(|p| p.is_file())
    })
}

pub fn find_ink() -> Option<PathBuf> {
    let sibling = std::env::current_exe().ok().and_then(|exe| {
        let cand = exe.parent()?.join(INK_BIN_NAME);
        cand.is_file().then_some(cand)
    });
    find_ink_from(find_ink_cli(), sibling, checkout_ink())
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

fn find_ink_plugins_from(configured: Option<&std::ffi::OsStr>, exe_dir: Option<&Path>, user_plugins: Option<&Path>, checkout_ink: &Path) -> Vec<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_ink_cli_prefers_env_override_then_path() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::create_dir_all(first.join(INK_BIN_NAME)).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let on_path = second.join(INK_BIN_NAME);
        std::fs::write(&on_path, "").unwrap();
        let path_env = std::env::join_paths([&first, &second]).unwrap();

        let override_bin = PathBuf::from("/custom/ink");
        assert_eq!(find_ink_cli_in(Some(override_bin.clone().into_os_string()), Some(path_env.clone())), Some(override_bin));
        assert_eq!(find_ink_cli_in(Some(std::ffi::OsString::new()), Some(path_env.clone())), Some(on_path.clone()));
        assert_eq!(find_ink_cli_in(None, Some(path_env)), Some(on_path));

        let empty_dir = tempfile::tempdir().unwrap();
        let empty_path = std::env::join_paths([empty_dir.path()]).unwrap();
        assert_eq!(find_ink_cli_in(None, Some(empty_path)), None);
        assert_eq!(find_ink_cli_in(None, None), None);

        let win_dir = tempfile::tempdir().unwrap();
        let exe_bin = win_dir.path().join("ink.exe");
        std::fs::write(&exe_bin, "").unwrap();
        let bare = win_dir.path().join("ink");
        assert_eq!(resolve_override_bin(bare.clone().into_os_string(), true), exe_bin);
        assert_eq!(resolve_override_bin(bare.clone().into_os_string(), false), bare);
    }

    #[test]
    fn checkout_prefers_runtime_builds_over_legacy_targets() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_ink_from(None, None, dir.path()), None);
        for area in ["kernel", "engine", "app", "sim"] {
            let build = dir.path().join(area).join("target/debug").join(INK_BIN_NAME);
            std::fs::create_dir_all(build.parent().unwrap()).unwrap();
            std::fs::write(&build, "").unwrap();
            assert_eq!(find_ink_from(None, None, dir.path()), Some(build), "{area}");
        }
        for profile in ["debug", "fast", "release"] {
            let build = dir.path().join("runtime/target").join(profile).join(INK_BIN_NAME);
            std::fs::create_dir_all(build.parent().unwrap()).unwrap();
            std::fs::write(&build, "").unwrap();
            let stale = dir.path().join("app/target/debug").join(INK_BIN_NAME);
            assert_eq!(find_ink_from(None, Some(stale), dir.path()), Some(build), "{profile}");
        }
        let installed = dir.path().join("bin").join(INK_BIN_NAME);
        assert_eq!(find_ink_from(None, Some(installed.clone()), dir.path()), Some(installed.clone()));
        assert_eq!(find_ink_from(Some("/custom/ink".into()), Some(installed), dir.path()), Some("/custom/ink".into()));
    }

    #[test]
    fn find_ink_plugins_combines_configured_bundled_user_and_checkout_manifests() {
        let dir = std::env::temp_dir().join(format!("ink-engine-plugins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let exe_dir = dir.join("app-bin");
        let user_plugins = dir.join("home/.ink/plugins");
        let checkout_root = dir.join("checkout");
        let relative = Path::new("custom.ink-plugin.json");
        let custom = std::path::absolute(relative).unwrap();
        let bundled = exe_dir.join("plugins/bundled.ink-plugin.json");
        let user_elec = user_plugins.join("ink-electronics.ink-plugin.json");
        let checkout = checkout_root.join("electronics/bin/ink-electronics.ink-plugin.json");
        let configured = std::env::join_paths([relative, Path::new("")]).unwrap();

        assert!(find_ink_plugins_from(None, Some(&exe_dir), Some(&user_plugins), &checkout_root).is_empty());
        assert!(find_ink_plugins_from(Some(std::ffi::OsStr::new("")), Some(&exe_dir), Some(&user_plugins), &checkout_root).is_empty());
        assert_eq!(find_ink_plugins_from(Some(&configured), Some(&exe_dir), Some(&user_plugins), &checkout_root), std::slice::from_ref(&custom));

        std::fs::create_dir_all(checkout.parent().unwrap()).unwrap();
        std::fs::write(&checkout, "{}").unwrap();
        assert_eq!(find_ink_plugins_from(None, Some(&exe_dir), Some(&user_plugins), &checkout_root), std::slice::from_ref(&checkout));
        assert_eq!(find_ink_plugins_from(Some(&configured), Some(&exe_dir), Some(&user_plugins), &checkout_root), [custom.clone(), checkout.clone()]);
        let both = std::env::join_paths([relative, &checkout]).unwrap();
        assert_eq!(find_ink_plugins_from(Some(&both), Some(&exe_dir), Some(&user_plugins), &checkout_root), [custom.clone(), checkout.clone()]);

        // Shipped/user-installed electronics manifest wins over the repo checkout fallback without duplicating it.
        std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
        std::fs::write(&bundled, "{}").unwrap();
        std::fs::create_dir_all(&user_plugins).unwrap();
        std::fs::write(&user_elec, "{}").unwrap();
        assert_eq!(find_ink_plugins_from(None, Some(&exe_dir), Some(&user_plugins), &checkout_root), [bundled.clone(), user_elec.clone()]);
        assert_eq!(find_ink_plugins_from(Some(&configured), Some(&exe_dir), Some(&user_plugins), &checkout_root), [custom, bundled, user_elec]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
