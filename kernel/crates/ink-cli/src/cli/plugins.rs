//! `ink plugins`: what answers `ink NAME` besides ink's own commands, and installing or removing
//! an external plugin (a `*.ink-plugin.json` manifest, src/plugin.rs) in `~/.ink/plugins/`.
//!
//! An install copies the plugin's folder to `DIR/NAME/` (staged beside it, then renamed), installs
//! a Bun plugin's packages from its lockfile, and writes the manifest last, its paths rewritten to
//! the copy, so ink never finds a half-installed plugin. Nothing runs but `bun install`, and only
//! for a folder holding a `package.json`: no shell, no plugin script. An install that fails
//! leaves what was there before.

use crate::plugin;
use crate::winpath::canonical_clean;
use serde_json::{Map, Value as J, json};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const USAGE: &str = "usage: ink plugins [list|install|uninstall] [TARGET] [options]
External plugins: a *.ink-plugin.json manifest names an executable and the commands it answers
(ink COMMAND ...); ink finds them in INK_PLUGINS, beside ink, and in ~/.ink/plugins/.
  list               the tools built into this ink, then each plugin found: commands, version, path, health
  install PATH       a folder holding a *.ink-plugin.json (at its top or in its bin/), or a manifest's
                     path: copied into ~/.ink/plugins/NAME/, a Bun plugin's packages installed from its lockfile
  install NAME       the folder NAME in INK_PLUGINS_SOURCE_DIR (folders of plugin folders, : separated), or
                     a source checkout: NAME/ or plugins/NAME/ in this folder, one above it, or one just
                     inside it (and the same from ink's own folder)
  uninstall NAME     remove an installed plugin's manifest and folder (a tool built into ink stays)
options: --json (answer JSON), --dir DIR (install into or remove from DIR, not ~/.ink/plugins)
";

static HINTS: OnceLock<&'static [(&'static str, &'static str)]> = OnceLock::new();

/// What a distribution adds when `ink plugins install NAME` finds no NAME: `(NAME, words)` pairs,
/// such as another way to reach that plugin's commands. Set before `main`.
pub fn set_plugin_hints(hints: &'static [(&'static str, &'static str)]) {
    HINTS.set(hints).ok();
}

/// What the distribution says of the plugin or command `name`, if anything.
pub(crate) fn plugin_hint(name: &str) -> Option<&'static str> {
    HINTS.get().copied().unwrap_or_default().iter().find(|(n, _)| *n == name).map(|(_, hint)| *hint)
}

#[derive(Default)]
struct Req {
    action: String,
    words: Vec<String>,
    json: bool,
    compact: bool,
    dir: Option<PathBuf>,
}

/// `ink plugins ...` on the command line: 0 done, 1 refused or failed, 2 a usage error.
pub fn main(args: &[String]) -> i32 {
    let mut r = Req::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => r.json = true,
            "--compact" => (r.json, r.compact) = (true, true),
            "-h" | "--help" => r.action = "help".into(),
            "--dir" => match it.next().filter(|d| !d.is_empty()) {
                Some(d) => r.dir = Some(PathBuf::from(d)),
                None => return usage_error("--dir needs a folder", r.json),
            },
            _ if a.starts_with("--dir=") => r.dir = Some(PathBuf::from(&a[6..])).filter(|d| !d.as_os_str().is_empty()),
            _ if a.starts_with('-') => return usage_error(&format!("unknown option {a}; ink plugins takes --json and --dir DIR"), r.json),
            _ if r.action.is_empty() => r.action = a.clone(),
            _ => r.words.push(a.clone()),
        }
    }
    let one = |what: &str| match r.words.as_slice() {
        [w] => Ok(w.clone()),
        [] => Err(format!("ink plugins {} takes {what}", r.action)),
        more => Err(format!("ink plugins {} takes one {what}, given {}: {}", r.action, more.len(), more.join(" "))),
    };
    let answer = match r.action.as_str() {
        "" | "help" => {
            crate::out(USAGE);
            return 0;
        }
        "list" | "ls" if r.words.is_empty() => list(&r),
        "list" | "ls" => return usage_error(&format!("ink plugins list takes no words, given {}", r.words.join(" ")), r.json),
        "install" | "add" => match one("folder, manifest or name") {
            Ok(t) => install(&t, &r),
            Err(e) => return usage_error(&e, r.json),
        },
        "uninstall" | "remove" | "rm" => match one("plugin name") {
            Ok(n) => uninstall(&n, &r),
            Err(e) => return usage_error(&e, r.json),
        },
        other => return usage_error(&format!("unknown action '{other}'; one of: list, install, uninstall"), r.json),
    };
    match answer {
        Ok((v, text)) => {
            match r.json {
                true => {
                    let mut all = Map::from_iter([("ok".to_string(), json!(true))]);
                    all.extend(v.as_object().cloned().unwrap_or_default());
                    let all = J::Object(all);
                    crate::out(&format!("{}\n", if r.compact { all.to_string() } else { serde_json::to_string_pretty(&all).unwrap_or_default() }));
                }
                false => crate::out(&format!("{}\n", text.trim_end())),
            }
            0
        }
        Err(e) => fail(&e, r.json, 1),
    }
}

fn usage_error(e: &str, as_json: bool) -> i32 {
    fail(&format!("{e}\n{}", USAGE.lines().next().unwrap_or_default()), as_json, 2)
}

fn fail(e: &str, as_json: bool, code: i32) -> i32 {
    match as_json {
        true => crate::out(&format!("{}\n", json!({"ok": false, "error": {"message": e}}))),
        false => eprintln!("ink plugins: {e}"),
    }
    code
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|h| !h.is_empty()).map(PathBuf::from)
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(crate::winpath::clean_path))
}

/// Where install puts a plugin and uninstall removes one: `--dir`, else `~/.ink/plugins`.
fn install_dir(r: &Req) -> Result<PathBuf, String> {
    match &r.dir {
        Some(d) => Ok(d.clone()),
        None => home().map(|h| h.join(".ink").join("plugins")).ok_or_else(|| "no home folder (HOME): give --dir DIR".to_string()),
    }
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

pub(crate) fn find_bun() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).filter(|d| !d.as_os_str().is_empty()).collect()).unwrap_or_default();
    dirs.extend(home().map(|h| h.join(".bun").join("bin")));
    crate::winpath::find_binary_in_dirs(&dirs, "bun", cfg!(windows))
}

const BUN_STEPS: &str =
    "Install Bun (https://bun.sh), then this again:\n  curl -fsSL https://bun.sh/install | bash        (Windows: powershell -c \"irm bun.sh/install.ps1 | iex\")";

/// The folder of the plugin's `package.json`, from its executable's folder up to its root: a Bun plugin's.
fn package_dir(exe: &Path, root: &Path) -> Option<PathBuf> {
    exe.ancestors().skip(1).take_while(|d| d.starts_with(root)).find(|d| d.join("package.json").is_file()).map(Path::to_path_buf)
}

/// Whether a found plugin can run: `ok`, or what is wrong and how to fix it.
fn health(p: &plugin::Plugin) -> (&'static str, Option<String>) {
    if !is_executable(&p.executable) {
        return ("not executable", Some(format!("its executable {} cannot run: chmod +x it, or install the plugin again", p.executable.display())));
    }
    if p.commands.is_empty() {
        return ("shadowed", Some(format!("ink or an earlier plugin answers every command it names ({}); ink plugins uninstall {}", p.shadowed.join(", "), p.name)));
    }
    if let Some(pkg) = package_dir(&p.executable, &p.root) {
        if find_bun().is_none() {
            return ("needs bun", Some(BUN_STEPS.replace("this again", "its commands run")));
        }
        if !pkg.join("node_modules").is_dir() {
            return ("packages missing", Some(format!("its packages are not installed: bun install --frozen-lockfile in {}, or install it again", pkg.display())));
        }
    }
    ("ok", None)
}

fn list(r: &Req) -> Result<(J, String), String> {
    let (home, exe_dir) = (home(), exe_dir());
    let own = plugin::own();
    let disabled = matches!(std::env::var("INK_NO_PLUGINS").as_deref(), Ok("1" | "true"));
    let scan = plugin::scan_plugins(false, std::env::var_os("INK_PLUGINS").as_deref(), exe_dir.as_deref(), home.as_deref(), &own, cfg!(windows));
    let installed = install_dir(r).ok().and_then(|d| canonical_clean(&d).ok());
    let beside = exe_dir.and_then(|d| canonical_clean(&d.join("plugins")).ok());
    let version = crate::version();

    let builtin: Vec<J> = crate::builtins()
        .iter()
        .filter(|t| t.now.is_none())
        .map(|t| json!({"name": t.name, "commands": [t.name], "aliases": t.aliases, "summary": t.summary, "guide": t.spec_section, "source": "built in", "version": version}))
        .collect();
    let mut text = String::new();
    if !builtin.is_empty() {
        let names: Vec<String> = crate::builtins()
            .iter()
            .filter(|t| t.now.is_none())
            .map(|t| if t.aliases.is_empty() { t.name.to_string() } else { format!("{} (also {})", t.name, t.aliases.join(", ")) })
            .collect();
        text += &format!("built into this ink ({version}):\n  {}\n", names.join(", "));
    }

    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for p in &scan.loaded {
        let source = match Some(&p.root) {
            r if r == installed.as_ref() => "installed",
            r if r == beside.as_ref() => "beside ink",
            _ => "INK_PLUGINS",
        };
        let manifest = p.root.join(manifest_file(p).unwrap_or_default());
        let (status, fix) = health(p);
        let commands: Vec<&str> = p.commands.iter().map(|c| c.name.as_str()).collect();
        rows.push(json!({
            "name": p.name, "commands": commands, "shadowed": p.shadowed, "version": p.version, "summary": p.summary, "guide": p.spec_section,
            "source": source, "manifest": manifest, "root": p.root, "executable": p.executable, "health": status, "fix": fix,
        }));
        let cmds = if commands.is_empty() { "-".to_string() } else { commands.join(", ") };
        let v = p.version.as_deref().map_or(String::new(), |v| format!(" {v}"));
        lines.push(format!("  {:<14} {:<12} {:<16} {}{v} ({source})", p.name, cmds, status, manifest.display()));
        if let Some(fix) = fix {
            lines.push(format!("  {:<14} {}", "", fix.replace('\n', "\n                 ")));
        }
    }
    let broken: Vec<J> = scan.broken.iter().map(|b| json!({"manifest": b.manifest, "error": b.error})).collect();
    text += &match lines.is_empty() {
        true => "plugins: none found (ink plugins install PATH|NAME adds one)\n".to_string(),
        false => format!("plugins:\n{}\n", lines.join("\n")),
    };
    if !scan.broken.is_empty() {
        text += "broken manifests (ink leaves them out):\n";
        for b in &scan.broken {
            text += &format!("  {}: {}\n", b.manifest.display(), b.error);
        }
    }
    if disabled {
        text += "INK_NO_PLUGINS is set: ink runs none of these plugins until it is unset.\n";
    }
    let v = json!({
        "action": "list", "builtin": builtin, "plugins": rows, "broken": broken, "disabled": disabled,
        "install_dir": installed, "search_dirs": scan.search_dirs,
    });
    Ok((v, text))
}

/// The manifest file a found plugin came from, by its name and root: the plugin keeps no path to it.
fn manifest_file(p: &plugin::Plugin) -> Option<String> {
    let files = plugin::manifests_in(std::slice::from_ref(&p.root));
    files.into_iter().find(|f| loose(f).is_some_and(|m| m["name"] == p.name.as_str())).and_then(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()))
}

fn loose(manifest: &Path) -> Option<J> {
    serde_json::from_str(&std::fs::read_to_string(manifest).ok()?).ok()
}

/// A plugin's name names its folder: a word of letters, digits, `-`, `_` and `.`, not a dot's.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name.len() <= 64 && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn answers(m: &J, name: &str) -> bool {
    m["name"] == name || m["commands"].as_array().is_some_and(|l| l.iter().any(|c| c["name"] == name))
}

/// The manifests a plugin folder holds: at its top, else in its `bin/`.
fn manifests_of(dir: &Path) -> Vec<PathBuf> {
    let top = plugin::manifests_in(&[dir.to_path_buf()]);
    if top.is_empty() { plugin::manifests_in(&[dir.join("bin")]) } else { top }
}

/// A manifest's plugin folder: its own, or its parent's when it sits in a `bin/`.
fn root_of(manifest: &Path) -> PathBuf {
    let dir = manifest.parent().unwrap_or(Path::new("."));
    match dir.file_name().is_some_and(|n| n == "bin") {
        true => dir.parent().unwrap_or(dir).to_path_buf(),
        false => dir.to_path_buf(),
    }
}

/// `TARGET` as a manifest and its plugin folder; a name is never found in `dest`, where it installs.
fn resolve(target: &str, dest: &Path) -> Result<(PathBuf, PathBuf), String> {
    let path = Path::new(target);
    if !path.exists() {
        let lower = target.to_ascii_lowercase();
        if lower.contains("://") || lower.starts_with("git@") || [".zip", ".tar.gz", ".tgz", ".tar"].iter().any(|e| lower.ends_with(e)) {
            return Err(format!(
                "ink plugins installs from a folder on this machine, not from {target}: download and unpack it, then\n  ink plugins install ./the-unpacked-folder"
            ));
        }
        if target.contains(['/', '\\']) || target.starts_with('.') || target.ends_with(".json") {
            return Err(format!("no such file or folder: {target}"));
        }
        return by_name(target, dest);
    }
    let path = canonical_clean(path).map_err(|e| format!("{target}: {e}"))?;
    if path.is_file() {
        if !path.to_string_lossy().ends_with(".ink-plugin.json") {
            return Err(format!("{} is no plugin manifest (a *.ink-plugin.json) nor a folder holding one", path.display()));
        }
        let root = root_of(&path);
        return Ok((path, root));
    }
    match manifests_of(&path).as_slice() {
        [] => Err(format!("{} holds no plugin manifest (a *.ink-plugin.json at its top or in its bin/)", path.display())),
        [one] => Ok((one.clone(), path)),
        several => {
            let names: Vec<String> = several.iter().map(|m| m.display().to_string()).collect();
            Err(format!("{} holds several plugin manifests; install one by its path:\n  {}", path.display(), names.join("\n  ")))
        }
    }
}

/// The folders `ink plugins install NAME` looks in, first first.
fn sources(name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(v) = std::env::var_os("INK_PLUGINS_SOURCE_DIR") {
        for d in std::env::split_paths(&v).filter(|d| !d.as_os_str().is_empty()) {
            out.push(d.join(name));
            out.push(d);
        }
    }
    // A source checkout: this folder or ink's, a folder above, or one just inside (a repository's root).
    for start in [std::env::current_dir().ok(), exe_dir()].into_iter().flatten() {
        let inside = std::fs::read_dir(&start).map(|d| d.filter_map(|e| Some(e.ok()?.path())).filter(|p| p.is_dir()).collect::<Vec<_>>()).unwrap_or_default();
        for a in start.ancestors().map(Path::to_path_buf).chain(inside) {
            out.push(a.join(name));
            out.push(a.join("plugins").join(name));
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|d| seen.insert(d.clone()));
    out
}

fn by_name(name: &str, dest: &Path) -> Result<(PathBuf, PathBuf), String> {
    if !valid_name(name) {
        return Err(format!("'{name}' is no plugin name (letters, digits, - _ .), file or folder"));
    }
    for dir in sources(name).into_iter().filter(|d| d.is_dir()) {
        let Ok(dir) = canonical_clean(&dir) else { continue };
        if canonical_clean(dest).is_ok_and(|d| dir.starts_with(d)) {
            continue;
        }
        let all = manifests_of(&dir);
        if let Some(m) = all.iter().find(|m| loose(m).is_some_and(|m| answers(&m, name))) {
            return Ok((m.clone(), dir));
        }
    }
    if name == "step"
        && let Some(hint) = plugin_hint(name)
    {
        return Err(format!("no plugin named '{name}' found.\n{hint}"));
    }
    let set = std::env::var_os("INK_PLUGINS_SOURCE_DIR").is_some_and(|v| !v.is_empty());
    let mut e = format!(
        "no plugin named '{name}' found{}.\nInstall one from a folder on this machine:\n  ink plugins install ./path/to/plugin                  (a folder holding a *.ink-plugin.json)\n  ink plugins install ./path/to/plugin/NAME.ink-plugin.json\nor point INK_PLUGINS_SOURCE_DIR at a folder of plugin folders, then: ink plugins install {name}",
        if set { " in INK_PLUGINS_SOURCE_DIR or a source checkout here" } else { " (INK_PLUGINS_SOURCE_DIR is unset, and no source checkout here holds it)" }
    );
    if let Some(hint) = plugin_hint(name) {
        e += &format!("\n{hint}");
    }
    Err(e)
}

/// A manifest in the install folder: its name, the commands it names, and its own folder there.
struct Installed {
    manifest: PathBuf,
    name: Option<String>,
    commands: Vec<String>,
    dir: Option<PathBuf>,
}

/// Every manifest in `dir`, read loosely so a broken one can be found and removed too.
fn installed(dir: &Path) -> Vec<Installed> {
    plugin::manifests_in(&[dir.to_path_buf()])
        .into_iter()
        .map(|manifest| {
            let m = loose(&manifest).unwrap_or(J::Null);
            let commands = m["commands"].as_array().map_or_else(Vec::new, |l| l.iter().filter_map(|c| c["name"].as_str().map(str::to_string)).collect());
            // Its folder: the executable's first step, when it is a folder of its own beside the manifest.
            let steps: Vec<&str> = m["executable"].as_str().unwrap_or_default().split(['/', '\\']).filter(|s| !s.is_empty() && *s != ".").collect();
            let own = steps.first().filter(|s| steps.len() > 1 && valid_name(s) && !s.contains(':'));
            Installed { name: m["name"].as_str().map(str::to_string), commands, dir: own.map(|s| dir.join(s)), manifest }
        })
        .collect()
}

impl Installed {
    fn is(&self, name: &str) -> bool {
        let file = self.manifest.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let stem = file.strip_suffix(".ink-plugin.json").unwrap_or_default();
        self.name.as_deref() == Some(name) || self.commands.iter().any(|c| c == name) || (self.name.is_none() && (stem == name || stem == format!("ink-{name}")))
    }
}

fn is_builtin(name: &str) -> bool {
    crate::builtin_tool(name).is_some() || plugin::own().contains(&name)
}

fn install(target: &str, r: &Req) -> Result<(J, String), String> {
    let dest = install_dir(r)?;
    if is_builtin(target) && !Path::new(target).exists() {
        return Err(format!("'{target}' is built into this ink (ink {target}): nothing to install. ink plugins list shows what is built in."));
    }
    let (manifest, root) = resolve(target, &dest)?;
    let m = loose(&manifest).ok_or_else(|| format!("{} is not a JSON plugin manifest", manifest.display()))?;
    let name = m["name"].as_str().unwrap_or_default().to_string();
    if !valid_name(&name) {
        return Err(format!("{}: its name '{name}' is no plugin name (letters, digits, - _ .)", manifest.display()));
    }
    if is_builtin(&name) {
        return Err(format!("'{name}' is built into this ink (ink {name}): nothing to install. ink plugins list shows what is built in."));
    }
    // A manifest that does not load here (a source folder's names the installed layout) gets the
    // distribution's word on that plugin too.
    let p = plugin::manifest_for_platform(&manifest, cfg!(windows))
        .map_err(|e| format!("{}: {e}{}", manifest.display(), plugin_hint(&name).map(|h| format!("\n{h}")).unwrap_or_default()))?;
    let own = plugin::own();
    let (shadowed, free): (Vec<&str>, Vec<&str>) = p.commands.iter().map(|c| c.name.as_str()).partition(|c| own.contains(c));
    if free.is_empty() {
        return Err(format!("every command {name} names ({}) is built into this ink: nothing to install", shadowed.join(", ")));
    }
    let root = canonical_clean(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    let exe = canonical_clean(&p.executable).map_err(|e| format!("{}: {e}", p.executable.display()))?;
    let rel_exe = exe
        .strip_prefix(&root)
        .map_err(|_| format!("{name}'s executable {} lies outside its folder {}: install a folder that holds both", exe.display(), root.display()))?
        .to_path_buf();
    if !is_executable(&exe) {
        return Err(format!("{name}'s executable {} cannot run: chmod +x it, then install again", exe.display()));
    }
    std::fs::create_dir_all(&dest).map_err(|e| format!("cannot make {}: {e}", dest.display()))?;
    let dest = canonical_clean(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let target_dir = dest.join(&name);
    if root == target_dir {
        return Err(format!("{} is {name}'s installed copy: install from its source folder", root.display()));
    }
    if dest.starts_with(&root) {
        return Err(format!("{} lies inside {name}'s folder {}: install into another folder", dest.display(), root.display()));
    }
    let (old, others): (Vec<Installed>, Vec<Installed>) = installed(&dest).into_iter().partition(|i| i.name.as_deref() == Some(name.as_str()));
    if target_dir.exists() && !old.iter().any(|i| i.dir.as_ref() == Some(&target_dir)) {
        return Err(format!("{} is there and is no install of {name}: move it away, then install again", target_dir.display()));
    }
    let file = manifest.file_name().map_or_else(|| format!("{name}.ink-plugin.json"), |f| f.to_string_lossy().into_owned());
    let final_manifest = dest.join(&file);
    if let Some(o) = others.iter().find(|o| o.manifest == final_manifest) {
        return Err(format!("{} is {}'s manifest, not {name}'s: uninstall that first", final_manifest.display(), o.name.as_deref().unwrap_or("another plugin")));
    }

    let tag = format!("{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    let stage = dest.join(format!(".{name}.stage-{tag}"));
    let staged = stage_copy(&p, &name, &root, &rel_exe, &stage, target);
    let (spec_rel, deps, mut warnings) = match staged {
        Ok(s) => s,
        Err(e) => {
            _ = std::fs::remove_dir_all(&stage);
            return Err(e);
        }
    };
    if !shadowed.is_empty() {
        warnings.push(format!("ink answers {} itself; {name} adds {}", shadowed.join(", "), free.join(", ")));
    }

    // Swap the copy in, then write the manifest: until then ink finds the old install, or none.
    let backup = dest.join(format!(".{name}.old-{tag}"));
    let replaced = target_dir.exists();
    let undo_dir = |backup_made: bool| {
        _ = std::fs::remove_dir_all(&target_dir);
        if backup_made {
            _ = std::fs::rename(&backup, &target_dir);
        }
    };
    if replaced && let Err(e) = std::fs::rename(&target_dir, &backup) {
        _ = std::fs::remove_dir_all(&stage);
        return Err(format!("cannot move the earlier {} aside: {e}", target_dir.display()));
    }
    if let Err(e) = std::fs::rename(&stage, &target_dir) {
        _ = std::fs::remove_dir_all(&stage);
        if replaced {
            _ = std::fs::rename(&backup, &target_dir);
        }
        return Err(format!("cannot move the copy into {}: {e}", target_dir.display()));
    }
    let mut out = m.clone();
    let slash = |p: &Path| p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    out["executable"] = json!(format!("{name}/{}", slash(&rel_exe)));
    match &spec_rel {
        Some(s) => out["spec_file"] = json!(format!("{name}/{}", slash(s))),
        None => _ = out.as_object_mut().map(|o| o.remove("spec_file")),
    }
    let prior = std::fs::read(&final_manifest).ok();
    let tmp = dest.join(format!(".{file}.{tag}"));
    let written = std::fs::write(&tmp, format!("{}\n", serde_json::to_string_pretty(&out).unwrap_or_default()))
        .and_then(|()| std::fs::rename(&tmp, &final_manifest))
        .map_err(|e| e.to_string())
        .and_then(|()| plugin::manifest_for_platform(&final_manifest, cfg!(windows)).map(|_| ()));
    if let Err(e) = written {
        _ = std::fs::remove_file(&tmp);
        match &prior {
            Some(bytes) => _ = std::fs::write(&final_manifest, bytes),
            None => _ = std::fs::remove_file(&final_manifest),
        }
        undo_dir(replaced);
        return Err(format!("the installed manifest {} does not load ({e}); the earlier install is back", final_manifest.display()));
    }
    if replaced {
        _ = std::fs::remove_dir_all(&backup);
    }
    // An earlier install under another manifest file: gone, so one plugin is found once.
    for o in old.iter().filter(|o| o.manifest != final_manifest) {
        _ = std::fs::remove_file(&o.manifest);
        if let Some(d) = o.dir.as_ref().filter(|d| **d != target_dir && !others.iter().any(|k| k.dir.as_ref() == Some(*d))) {
            _ = std::fs::remove_dir_all(d);
        }
    }
    let searched = plugin::plugin_places(std::env::var_os("INK_PLUGINS").as_deref(), exe_dir().as_deref(), home().as_deref());
    if !searched.iter().any(|d| canonical_clean(d).is_ok_and(|d| d == dest)) {
        warnings.push(format!("ink looks for plugins in {} only with INK_PLUGINS={}", dest.display(), dest.display()));
    }
    let guide = m["spec_section"].as_str().map(|s| format!("\nIts guide: ink spec --section {s}")).unwrap_or_default();
    let version = p.version.as_deref().map(|v| format!(" {v}")).unwrap_or_default();
    let mut text = format!(
        "{} {name}{version} into {} (from {}): {}.{guide}",
        if replaced { "Reinstalled" } else { "Installed" },
        target_dir.display(),
        root.display(),
        free.iter().map(|c| format!("ink {c}")).collect::<Vec<_>>().join(", ")
    );
    for w in &warnings {
        text += &format!("\nnote: {w}");
    }
    let v = json!({
        "action": "install", "name": name, "version": p.version, "commands": free, "shadowed": shadowed,
        "manifest": final_manifest, "dir": target_dir, "source": root, "replaced": replaced, "dependencies": deps, "warnings": warnings,
    });
    Ok((v, text))
}

/// The plugin's folder copied to `stage`, its guide in it and a Bun plugin's packages installed:
/// the guide's path in the copy, how its packages were installed, and what to tell.
fn stage_copy(p: &plugin::Plugin, name: &str, root: &Path, rel_exe: &Path, stage: &Path, target: &str) -> Result<(Option<PathBuf>, Option<String>, Vec<String>), String> {
    let mut warnings = Vec::new();
    copy_tree(root, stage, Path::new(""), rel_exe).map_err(|e| format!("cannot copy {} to {}: {e}", root.display(), stage.display()))?;
    let spec_rel = match &p.spec_file {
        Some(f) => match canonical_clean(f) {
            Ok(f) => match f.strip_prefix(root) {
                Ok(rel) => Some(rel.to_path_buf()),
                Err(_) => {
                    let rel = PathBuf::from(f.file_name().unwrap_or_default());
                    std::fs::copy(&f, stage.join(&rel)).map_err(|e| format!("cannot copy its guide {}: {e}", f.display()))?;
                    Some(rel)
                }
            },
            Err(_) => {
                warnings.push(format!("its guide {} is not there: ink spec will not show it", f.display()));
                None
            }
        },
        None => None,
    };
    let staged_exe = stage.join(rel_exe);
    let deps = match package_dir(&staged_exe, stage) {
        None => None,
        Some(pkg) => {
            let Some(bun) = find_bun() else {
                return Err(format!("{name} is a Bun plugin (it has a package.json) and Bun is not installed.\n{}\n  ink plugins install {target}", BUN_STEPS));
            };
            let locked = ["bun.lock", "bun.lockb"].iter().any(|l| pkg.join(l).is_file());
            let mut args = vec!["install", "--production"];
            if locked {
                args.push("--frozen-lockfile");
            }
            let status = std::process::Command::new(&bun)
                .args(&args)
                .current_dir(&pkg)
                .stdin(std::process::Stdio::null())
                .stdout(std::io::stderr())
                .status()
                .map_err(|e| format!("cannot run {}: {e}", bun.display()))?;
            if !status.success() {
                return Err(format!("bun {} failed in {} ({status}); nothing was installed", args.join(" "), pkg.display()));
            }
            // The mark a Bun plugin's launcher reads as its packages being current.
            _ = std::fs::write(pkg.join("node_modules").join(".bun-installed"), "");
            Some(format!("bun {}", args.join(" ")))
        }
    };
    if !is_executable(&staged_exe) {
        return Err(format!("the copied executable {} cannot run", staged_exe.display()));
    }
    Ok((spec_rel, deps, warnings))
}

/// Folders a copy leaves out, unless the executable lies in one: packages (installed afresh),
/// build output, and hidden folders (`.git`).
const LEFT_OUT: [&str; 2] = ["node_modules", "target"];

/// Copies `src` into `dst`, following links to files and skipping links to folders (no cycles).
fn copy_tree(src: &Path, dst: &Path, rel: &Path, keep: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for e in std::fs::read_dir(src)? {
        let e = e?;
        let (name, from) = (e.file_name(), e.path());
        let here = rel.join(&name);
        let Ok(meta) = std::fs::metadata(&from) else { continue };
        if meta.is_dir() {
            let n = name.to_string_lossy();
            let skipped = e.file_type()?.is_symlink() || n.starts_with('.') || LEFT_OUT.contains(&n.as_ref());
            if !skipped || keep.starts_with(&here) {
                copy_tree(&from, &dst.join(&name), &here, keep)?;
            }
        } else if meta.is_file() {
            std::fs::copy(&from, dst.join(&name))?;
        }
    }
    Ok(())
}

fn uninstall(name: &str, r: &Req) -> Result<(J, String), String> {
    let dest = install_dir(r)?;
    let all = installed(&dest);
    let (gone, kept): (Vec<&Installed>, Vec<&Installed>) = all.iter().partition(|i| i.is(name));
    if gone.is_empty() {
        if is_builtin(name) {
            return Err(format!("'{name}' is built into this ink (ink {name}): it cannot be uninstalled. ink plugins list shows what is built in and what is installed."));
        }
        let own = plugin::own();
        let scan = plugin::scan_plugins(false, std::env::var_os("INK_PLUGINS").as_deref(), exe_dir().as_deref(), home().as_deref(), &own, cfg!(windows));
        if let Some(p) = scan.loaded.iter().find(|p| p.name == name || p.commands.iter().any(|c| c.name == name)) {
            return Err(format!(
                "{name} is not installed in {}; ink finds it in {}, which ink plugins does not manage: remove it there, or drop that folder from INK_PLUGINS",
                dest.display(),
                p.root.display()
            ));
        }
        return Err(format!("no plugin '{name}' is installed in {} (ink plugins list shows what is)", dest.display()));
    }
    let mut removed = Vec::new();
    for i in &gone {
        std::fs::remove_file(&i.manifest).map_err(|e| format!("cannot remove {}: {e}", i.manifest.display()))?;
        removed.push(i.manifest.clone());
        // Its folder, unless a manifest that stays runs from it too.
        if let Some(d) = i.dir.as_ref().filter(|d| d.is_dir() && !kept.iter().any(|k| k.dir.as_ref() == Some(*d))) {
            std::fs::remove_dir_all(d).map_err(|e| format!("cannot remove {}: {e}", d.display()))?;
            removed.push(d.clone());
        }
    }
    let names: Vec<String> = gone.iter().map(|i| i.name.clone().unwrap_or_else(|| name.to_string())).collect();
    let mut text = format!("Removed {} from {}:\n  {}", names.join(", "), dest.display(), removed.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\n  "));
    if is_builtin(name) {
        text += &format!("\nink {name} stays: it is built into this ink.");
    }
    Ok((json!({"action": "uninstall", "name": name, "removed": removed, "builtin": is_builtin(name)}), text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_name_is_one_folder() {
        for ok in ["electronics", "ink-cam", "a_b", "v1.2"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", ".", "..", ".hidden", "a/b", "a\\b", "a b", "c:", "x;rm"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_manifest_in_bin_belongs_to_the_folder_above() {
        assert_eq!(root_of(Path::new("/src/pcb/bin/pcb.ink-plugin.json")), Path::new("/src/pcb"));
        assert_eq!(root_of(Path::new("/src/cam/cam.ink-plugin.json")), Path::new("/src/cam"));
    }

    #[test]
    fn an_installed_manifest_owns_the_folder_its_executable_starts_in() {
        let dir = std::env::temp_dir().join(format!("ink-plugins-installed-{}", std::process::id()));
        _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let write = |f: &str, m: J| std::fs::write(dir.join(f), m.to_string()).unwrap();
        write("ink-pcb.ink-plugin.json", json!({"name": "pcb-tools", "executable": "pcb-tools/bin/run", "commands": [{"name": "pcb", "help": "h"}]}));
        write("flat.ink-plugin.json", json!({"name": "flat", "executable": "run-flat", "commands": []}));
        write("escape.ink-plugin.json", json!({"name": "escape", "executable": "../../bin/sh", "commands": []}));
        std::fs::write(dir.join("ink-gone.ink-plugin.json"), "{ broken").unwrap();
        let all = installed(&dir);
        let by = |n: &str| all.iter().find(|i| i.is(n)).unwrap_or_else(|| panic!("{n}"));
        assert_eq!(by("pcb-tools").dir, Some(dir.join("pcb-tools")));
        assert!(by("pcb").name.as_deref() == Some("pcb-tools"), "a command finds its plugin");
        assert_eq!(by("flat").dir, None, "an executable beside the manifest owns no folder");
        assert_eq!(by("escape").dir, None, "a path out of the install folder is never its");
        assert!(by("gone").name.is_none(), "a broken manifest is found by its file's name");
        _ = std::fs::remove_dir_all(&dir);
    }
}
