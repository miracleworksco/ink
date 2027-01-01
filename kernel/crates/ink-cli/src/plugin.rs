//! External plugins: a `*.ink-plugin.json` manifest names an executable and the commands it
//! answers, so `ink CMD ARGS...` runs `EXECUTABLE ARGS...` and `ink --help`, `ink help`,
//! `ink spec` and `ink mcp` list CMD as their own. Manifests are read from `INK_PLUGINS`
//! (files, or directories of them), `<ink's directory>/plugins/` and `~/.ink/plugins/`,
//! the first found first; `INK_NO_PLUGINS=1` reads none. Finding one runs nothing: an
//! executable runs only when one of its commands is called. A command ink or an earlier
//! plugin answers is never a plugin's, nor is one a built-in tool answers (crate::builtin): those
//! are listed here too, first, so `ink mcp` offers them as it does a plugin's, run by this binary.

use serde_json::Value as J;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub struct Plugin {
    pub name: String,
    pub summary: String,
    pub spec_section: Option<String>,
    pub spec_file: Option<PathBuf>,
    pub executable: PathBuf,
    /// The exact manifest selected at discovery. Built-in tools have none.
    pub manifest: Option<PathBuf>,
    /// The manifest's directory, given to the executable as `INK_PLUGIN_DIR`.
    pub root: PathBuf,
    pub commands: Vec<Cmd>,
    /// The manifest's `version`, when it gives one.
    pub version: Option<String>,
    /// Commands the manifest names that ink, a built-in tool or an earlier plugin answers instead.
    pub shadowed: Vec<String>,
    /// A tool built into this binary, which `process` runs as `ink NAME`: no manifest's.
    pub builtin: Option<&'static crate::BuiltinTool>,
}

#[derive(Debug, PartialEq)]
pub enum Writes {
    No,
    Yes,
    /// Writes when its first word is one of `writes`; with `reads` given, only reads when it
    /// is one of those, and any other first word is refused on both tools.
    ByAction {
        writes: Vec<String>,
        reads: Option<Vec<String>>,
    },
}

pub struct Cmd {
    pub name: String,
    /// The command that is now the way to ask what this answers (`BuiltinTool::now`).
    pub now: Option<String>,
    pub help: String,
    pub read_help: String,
    pub write_help: String,
    pub writes: Writes,
    pub reads_words: bool,
    /// Dot paths into the JSON answer whose values are PNGs to show (`files.3d.png`: a key may hold a dot).
    pub image_fields: Vec<String>,
}

impl Cmd {
    /// Whether a call with these words writes a file: `None` when its first word is no action
    /// the command lists, which neither tool runs.
    pub fn writes(&self, words: &[String]) -> Option<bool> {
        let first = words.first();
        match &self.writes {
            Writes::No => Some(false),
            Writes::Yes => Some(true),
            Writes::ByAction { writes, .. } if first.is_some_and(|w| writes.contains(w)) => Some(true),
            Writes::ByAction { reads: None, .. } => Some(false),
            Writes::ByAction { reads: Some(reads), .. } => first.is_some_and(|w| reads.contains(w)).then_some(false),
        }
    }

    /// The actions a call may start with, when the command lists them all.
    pub fn actions(&self) -> Option<Vec<&str>> {
        match &self.writes {
            Writes::ByAction { writes, reads: Some(reads) } => Some(writes.iter().chain(reads).map(String::as_str).collect()),
            _ => None,
        }
    }

    /// Whether the MCP tool that writes (or the one that reads) runs it.
    pub fn on_tool(&self, write: bool) -> bool {
        match self.writes {
            Writes::No => !write,
            Writes::Yes => write,
            Writes::ByAction { .. } => true,
        }
    }
}

/// The commands no plugin may answer: ink's own, its packages', and its built-in tools' (and aliases).
pub fn own() -> Vec<&'static str> {
    crate::commands(crate::registry()).into_iter().map(|c| c.0).chain(crate::builtin::names()).chain(["--help", "-h", "--version"]).collect()
}

/// The external plugins, from their manifests.
pub fn plugins() -> &'static [Plugin] {
    static ALL: OnceLock<Vec<Plugin>> = OnceLock::new();
    ALL.get_or_init(|| {
        if matches!(std::env::var("INK_NO_PLUGINS").as_deref(), Ok("1" | "true")) {
            return Vec::new();
        }
        load(&manifests(), &own())
    })
}

/// The built-in tools `ink mcp` offers, each as a plugin of one command this binary runs.
pub fn builtin_plugins() -> &'static [Plugin] {
    static ALL: OnceLock<Vec<Plugin>> = OnceLock::new();
    ALL.get_or_init(|| {
        let exe = std::env::current_exe().map_or_else(|_| PathBuf::from("ink"), |e| crate::winpath::clean_path(&e));
        let root = exe.parent().map_or_else(PathBuf::new, Path::to_path_buf);
        crate::builtins().iter().filter(|t| t.mcp_exposed).map(|t| builtin_plugin(t, exe.clone(), root.clone())).collect()
    })
}

fn builtin_plugin(t: &'static crate::BuiltinTool, executable: PathBuf, root: PathBuf) -> Plugin {
    let words = |l: &[&str]| l.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let writes = match t.writes {
        crate::BuiltinWrites::No => Writes::No,
        crate::BuiltinWrites::Yes => Writes::Yes,
        crate::BuiltinWrites::ByAction { writes, reads } => Writes::ByAction { writes: words(writes), reads: reads.map(words) },
    };
    let or_help = |h: &str| if h.is_empty() { t.help.to_string() } else { h.to_string() };
    Plugin {
        name: t.name.to_string(),
        summary: t.summary.to_string(),
        spec_section: t.spec_section.map(str::to_string),
        spec_file: None,
        executable,
        manifest: None,
        root,
        commands: vec![Cmd {
            name: t.name.to_string(),
            now: t.now.map(str::to_string),
            help: t.help.to_string(),
            read_help: or_help(t.read_help),
            write_help: or_help(t.write_help),
            writes,
            reads_words: t.reads_words,
            image_fields: words(t.image_fields),
        }],
        version: None,
        shadowed: Vec::new(),
        builtin: Some(t),
    }
}

/// Every plugin command a tool runs: the built-in tools' MCP offers, then the external plugins'.
pub fn commands() -> impl Iterator<Item = (&'static Plugin, &'static Cmd)> {
    builtin_plugins().iter().chain(plugins()).flat_map(|p| p.commands.iter().map(move |c| (p, c)))
}

/// Whether `ink NAME` runs: a built-in tool's or a plugin's command (ink's own are not asked).
pub(crate) fn runs(name: &str) -> bool {
    crate::builtin::names().any(|n| n == name) || commands().any(|(_, c)| c.name == name)
}

/// The external plugins' commands only.
pub fn external() -> impl Iterator<Item = (&'static Plugin, &'static Cmd)> {
    plugins().iter().flat_map(|p| p.commands.iter().map(move |c| (p, c)))
}

pub fn command(name: &str) -> Option<(&'static Plugin, &'static Cmd)> {
    commands().find(|(_, c)| c.name == name)
}

// Windows does not interpret a script's shebang. Invoke Bun directly so CLI and MCP
// pass arguments (including paths with spaces) exactly as they do on Unix.
fn plugin_command(exe: &Path, windows: bool) -> Command {
    use std::io::Read;
    let mut header = [0; 128];
    if windows
        && exe.extension().is_none()
        && let Ok(n) = std::fs::File::open(exe).and_then(|mut file| file.read(&mut header))
        && let Some(end) = header[..n].iter().position(|b| *b == b'\n')
    {
        let line = header[..end].strip_suffix(b"\r").unwrap_or(&header[..end]);
        let isolated = line == b"#!/usr/bin/env -S PATH=${HOME}/.bun/bin:${PATH} bun --no-install --no-env-file --config=/dev/null";
        if line == b"#!/usr/bin/env bun" || isolated {
            let mut cmd = Command::new(crate::cli::plugins::find_bun().unwrap_or_else(|| "bun".into()));
            if isolated {
                // Electronics starts in a project. Use the plugin's empty config
                // in place of /dev/null. Bun needs --config=PATH as one argument.
                let Some(root) = exe.parent().and_then(Path::parent) else { return Command::new(exe) };
                let mut config = std::ffi::OsString::from("--config=");
                config.push(root.join("src").join("bunfig.toml"));
                cmd.args(["--no-install", "--no-env-file"]).arg(config);
            }
            cmd.arg(exe);
            return cmd;
        }
    }
    Command::new(exe)
}

// Electronics 0.3.10 shipped both with and without account-only suppliers. The old one
// contacted suppliers directly, even offline, and --parts-engine beat --no-parts-engine.
// Keep its local actions working. Never guess an action after leading CLI options.
fn needs_supplier_protocol(args: &[String]) -> bool {
    match args.first().map(String::as_str) {
        None | Some("help" | "guide" | "-h" | "erc" | "inspect" | "simulate" | "contract" | "topper" | "catalog-board") => false,
        Some("--help") => args.len() > 1,
        Some("check") => args.iter().any(|w| matches!(w.split('=').next(), Some("--parts-engine" | "--parts_engine"))),
        _ => true,
    }
}

/// The plugin's executable, told which plugin, command, and `ink` binary it runs for. A built-in
/// tool's is this binary, given the tool's name first (`ink NAME ARGS...`).
pub fn process(p: &Plugin, c: &Cmd, args: &[String]) -> Result<Command, &'static str> {
    if c.name == "pcb" && p.builtin.is_none() && needs_supplier_protocol(args) {
        // MCP can outlive a reinstall. Check the manifest still describes this executable.
        let manifest = p.manifest.as_deref().and_then(|path| read_manifest(path).ok());
        if !manifest.is_some_and(|m| {
            m["supplier_protocol"] == "ink-account-v1"
                && m["executable"].as_str().and_then(|exe| crate::winpath::resolve_executable_for_platform(&p.root, exe, cfg!(windows))).as_ref() == Some(&p.executable)
        }) {
            return Err(
                "This electronics plugin may contact suppliers directly. Update your electronics source, run ink plugins install path/to/electronics, then restart any running Ink MCP server.",
            );
        }
    }
    let mut run = plugin_command(&p.executable, cfg!(windows));
    match p.builtin {
        Some(t) => run.arg(t.name),
        None => run.env("INK_PLUGIN_DIR", &p.root),
    };
    run.env("INK_PLUGIN_COMMAND", &c.name);
    if std::env::var_os("INK_BIN").is_none()
        && let Ok(exe) = std::env::current_exe()
    {
        run.env("INK_BIN", crate::winpath::clean_path(&exe));
    }
    if let Some(dirs) = default_ink_path() {
        run.env("INK_PATH", dirs);
    }
    Ok(run)
}

/// The `INK_PATH` a tool is given when the user set none: the catalog this `ink` finds on its own
/// (`ink::lang::default_catalog_dirs`), which a plugin reading only `INK_PATH` would miss. `None`
/// when `INK_PATH` names a directory, or no catalog is found.
pub fn default_ink_path() -> Option<std::ffi::OsString> {
    let has_ink_path = std::env::var_os("INK_PATH").is_some_and(|v| std::env::split_paths(&v).any(|d| !d.as_os_str().is_empty()));
    let defaults = if has_ink_path { Vec::new() } else { ink::lang::default_catalog_dirs() };
    (!defaults.is_empty()).then(|| std::env::join_paths(&defaults).ok()).flatten()
}

/// Gives this process `default_ink_path`, for a built-in tool run in it: it then finds the catalog
/// an external plugin's executable is given (`process`).
///
/// # Safety
/// As `std::env::set_var`: call it on the process's first thread, before it starts another.
pub unsafe fn give_default_ink_path() {
    if let Some(dirs) = default_ink_path() {
        // SAFETY: the caller's.
        unsafe { std::env::set_var("INK_PATH", dirs) };
    }
}

/// Warn once per process, including a long-lived MCP server. Only raise the minimum
/// with the plugin manifest when a fix warrants reinstalling, never just for an Ink release.
pub fn update_notice(p: &Plugin, c: &Cmd) -> Option<String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WARNED: AtomicBool = AtomicBool::new(false);

    if p.builtin.is_some() || p.name != "electronics" || c.name != "pcb" || !p.executable.ends_with("ink-electronics") {
        return None;
    }
    // Before the chip pad check, the manifest had no version. Both installers
    // copy it, but neither saves the source path.
    let reason = match &p.version {
        None => "is an old copy and can draw the wrong pads for a chip".to_string(),
        Some(v) => {
            let mut parts = v.split('.');
            let mut number = || parts.next()?.parse::<u32>().ok();
            let version = (number()?, number()?, number()?);
            if parts.next().is_some() || version >= (0, 3, 10) {
                return None;
            }
            format!("({v}) is older than Ink ({})", crate::VERSION)
        }
    };
    (!WARNED.swap(true, Ordering::Relaxed))
        .then(|| format!("This electronics plugin {reason}. Update your electronics source, run ink plugins install path/to/electronics, then build the board again."))
}

/// `ink CMD ARGS...`: the executable's exit code, its output ink's.
pub fn run(p: &Plugin, c: &Cmd, args: &[String]) -> i32 {
    if let Some(line) = update_notice(p, c) {
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "{line}");
    }
    let args = match args.split_first() {
        Some((first, rest)) if first == "--" => rest,
        _ => args,
    };
    let takes = crate::option_names(&c.name, args);
    let args = &takes.as_ref().map_or_else(|| args.to_vec(), |t| crate::spelling::words(args, |k| t.contains(&k)));
    let compact = crate::spelling::compact(args, takes.is_some_and(|t| t.contains(&"json")));
    let args = compact.as_deref().unwrap_or(args);
    let mut run = match process(p, c, args) {
        Ok(run) => run,
        Err(e) => return crate::fail(ink::InkError::msg(e), &crate::Args::parse(std::slice::from_ref(&c.name))),
    };
    run.args(args);
    let ran = if compact.is_some() { crate::spelling::print_compact(run) } else { run.status().map(|s| s.code().unwrap_or(1)) };
    match ran {
        Ok(code) => code,
        Err(e) => {
            let a = crate::Args::parse(std::slice::from_ref(&c.name));
            crate::fail(ink::InkError::msg(format!("plugin {} cannot run {}: {e}", p.name, p.executable.display())), &a)
        }
    }
}

/// The value at a dot path, a key holding dots matched whole (`files.3d.png` finds `{"files": {"3d.png": ...}}`).
pub fn at<'a>(v: &'a J, path: &str) -> Option<&'a J> {
    v.get(path).or_else(|| path.match_indices('.').find_map(|(i, _)| at(v.get(&path[..i])?, &path[i + 1..])))
}

pub struct ManifestError {
    pub manifest: PathBuf,
    pub error: String,
    shadowed: bool,
}

pub struct PluginScan {
    pub disabled: bool,
    pub search_dirs: Vec<PathBuf>,
    pub loaded: Vec<Plugin>,
    pub broken: Vec<ManifestError>,
}

pub fn plugin_places(ink_plugins: Option<&std::ffi::OsStr>, exe_dir: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = ink_plugins.map_or_else(Vec::new, |v| std::env::split_paths(v).collect());
    places.extend(exe_dir.map(|e| crate::winpath::clean_path(e).join("plugins")));
    places.extend(home.map(|h| crate::winpath::clean_path(h).join(".ink").join("plugins")));
    places.into_iter().filter(|p| !p.as_os_str().is_empty()).collect()
}

pub(crate) fn manifests_in(places: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for place in places {
        if place.is_file() {
            found.push(place.clone());
        } else if let Ok(dir) = std::fs::read_dir(place) {
            let mut here: Vec<PathBuf> = dir.filter_map(|e| Some(e.ok()?.path())).filter(|f| f.to_string_lossy().ends_with(".ink-plugin.json") && f.is_file()).collect();
            here.sort();
            found.extend(here);
        }
    }
    found
}

fn manifests() -> Vec<PathBuf> {
    let ink_plugins = std::env::var_os("INK_PLUGINS");
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let places = plugin_places(ink_plugins.as_deref(), exe_dir.as_deref(), home.as_deref());
    manifests_in(&places)
}

pub fn scan_plugins(disabled: bool, ink_plugins: Option<&std::ffi::OsStr>, exe_dir: Option<&Path>, home: Option<&Path>, own: &[&str], is_windows: bool) -> PluginScan {
    let search_dirs = plugin_places(ink_plugins, exe_dir, home);
    if disabled {
        return PluginScan { disabled: true, search_dirs, loaded: Vec::new(), broken: Vec::new() };
    }
    let files = manifests_in(&search_dirs);
    let (loaded, broken) = load_with_errors(&files, own, is_windows);
    PluginScan { disabled: false, search_dirs, loaded, broken }
}

fn load_with_errors(files: &[PathBuf], own: &[&str], is_windows: bool) -> (Vec<Plugin>, Vec<ManifestError>) {
    let (mut read, mut taken): (Vec<PathBuf>, Vec<String>) = (Vec::new(), own.iter().map(|c| c.to_string()).collect());
    let mut out = Vec::new();
    let mut broken = Vec::new();
    for f in files {
        let Ok(f) = crate::winpath::canonical_clean(f) else { continue };
        if read.contains(&f) {
            continue;
        }
        let manifest = read_manifest(&f);
        // Doctor inspects every installation. During dispatch a stale copy of
        // built-in commands cannot affect any command, even if its binary is gone.
        let shadowed = manifest
            .as_ref()
            .ok()
            .and_then(|m| m["commands"].as_array())
            .is_some_and(|cmds| !cmds.is_empty() && cmds.iter().all(|c| c["name"].as_str().is_some_and(|name| own.contains(&name))));
        match manifest.and_then(|m| parse_manifest(&f, is_windows, m)) {
            Ok(mut p) => {
                let mut shadowed = Vec::new();
                p.commands.retain(|c| {
                    let free = !taken.contains(&c.name);
                    match free {
                        true => taken.push(c.name.clone()),
                        false => shadowed.push(c.name.clone()),
                    }
                    free
                });
                p.shadowed = shadowed;
                out.push(p);
            }
            Err(error) => broken.push(ManifestError { manifest: f.clone(), error, shadowed }),
        }
        read.push(f);
    }
    (out, broken)
}

fn load(files: &[PathBuf], own: &[&str]) -> Vec<Plugin> {
    let (loaded, broken) = load_with_errors(files, own, cfg!(windows));
    for err in broken.iter().filter(|e| !e.shadowed) {
        eprintln!("ink: plugin {} left out: {}", err.manifest.display(), err.error);
    }
    loaded
}

#[cfg(test)]
fn manifest(file: &Path) -> Result<Plugin, String> {
    manifest_for_platform(file, cfg!(windows))
}

pub(crate) fn manifest_for_platform(file: &Path, is_windows: bool) -> Result<Plugin, String> {
    parse_manifest(file, is_windows, read_manifest(file)?)
}

fn read_manifest(file: &Path) -> Result<J, String> {
    serde_json::from_str(&std::fs::read_to_string(file).map_err(|e| e.to_string())?).map_err(|e| format!("not JSON: {e}"))
}

fn parse_manifest(file: &Path, is_windows: bool, m: J) -> Result<Plugin, String> {
    let root = crate::winpath::clean_path(file.parent().unwrap_or(Path::new("/")));
    let text = |v: &J, k: &str| v[k].as_str().map(str::to_string);
    let need = |v: &J, k: &str| text(v, k).filter(|s| !s.trim().is_empty()).ok_or_else(|| format!("it gives no \"{k}\""));
    let words = |v: &J| v.as_array().map_or_else(Vec::new, |l| l.iter().filter_map(J::as_str).map(str::to_string).collect());
    // A list of actions, each a word: anything else would let a call past the tool it belongs on.
    let actions = |c: &J, k: &str, name: &str| -> Result<Vec<String>, String> {
        let all = c[k]
            .as_array()
            .filter(|l| !l.is_empty())
            .map(|l| l.iter().map(|w| w.as_str().filter(|w| !w.is_empty() && !w.starts_with('-') && !w.contains(char::is_whitespace))).collect::<Option<Vec<_>>>());
        all.flatten().map(|l| l.into_iter().map(str::to_string).collect()).ok_or_else(|| format!("{name}'s {k} is a list of action words, not {}", c[k]))
    };
    let raw_exe = need(&m, "executable")?;
    let Some(executable) = crate::winpath::resolve_executable_for_platform(&root, &raw_exe, is_windows) else {
        let attempted = crate::winpath::join_normalized(&root, &raw_exe);
        return Err(format!("its executable {} is not there", attempted.display()));
    };
    let commands = m["commands"].as_array().ok_or("it gives no \"commands\"")?.iter().map(|c| {
        let (name, help) = (need(c, "name")?, need(c, "help")?);
        if name.starts_with('-') || name.contains(char::is_whitespace) {
            return Err(format!("'{name}' is no command name"));
        }
        let writes = match &c["writes"] {
            J::Null => Writes::No,
            J::String(w) if w == "no" => Writes::No,
            J::String(w) if w == "yes" => Writes::Yes,
            J::String(w) if w == "by_action" => {
                let writes = actions(c, "writes_when_action", &name)?;
                let reads = if c["reads_when_action"].is_null() { None } else { Some(actions(c, "reads_when_action", &name)?) };
                if let Some(both) = reads.iter().flatten().find(|w| writes.contains(w)) {
                    return Err(format!("{name}'s action '{both}' both writes and reads"));
                }
                Writes::ByAction { writes, reads }
            }
            w => return Err(format!("{name}'s writes is \"no\", \"yes\" or \"by_action\", not {w}")),
        };
        if !matches!(writes, Writes::ByAction { .. }) && !c["reads_when_action"].is_null() {
            return Err(format!("{name}'s reads_when_action goes with \"writes\": \"by_action\""));
        }
        Ok(Cmd {
            read_help: text(c, "read_help").unwrap_or_else(|| help.clone()),
            write_help: text(c, "write_help").unwrap_or_else(|| help.clone()),
            reads_words: c["reads_words"] == true,
            image_fields: words(&c["image_fields"]),
            now: text(c, "now"),
            name,
            help,
            writes,
        })
    });
    Ok(Plugin {
        name: need(&m, "name")?,
        summary: text(&m, "summary").unwrap_or_default(),
        spec_section: text(&m, "spec_section").filter(|s| !s.trim().is_empty()),
        spec_file: text(&m, "spec_file").map(|f| crate::winpath::join_normalized(&root, &f)),
        commands: commands.collect::<Result<_, _>>()?,
        version: text(&m, "version").filter(|s| !s.trim().is_empty()),
        shadowed: Vec::new(),
        executable,
        manifest: Some(file.to_path_buf()),
        root,
        builtin: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_dot_path_finds_a_key_holding_dots() {
        let v = json!({"files": {"3d.png": "a.png", "pcb": {"png": "b.png"}}, "out": "c.png"});
        assert_eq!(at(&v, "files.3d.png"), Some(&json!("a.png")));
        assert_eq!(at(&v, "files.pcb.png"), Some(&json!("b.png")));
        assert_eq!(at(&v, "out"), Some(&json!("c.png")));
        assert_eq!(at(&v, "files.2d.png"), None);
    }

    #[test]
    fn manifests_load_first_found_first_and_never_over_ink() {
        let dir = std::env::temp_dir().join(format!("ink-plugin-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/tool"), "").unwrap();
        let write = |name: &str, m: J| {
            let f = dir.join(name);
            std::fs::write(&f, m.to_string()).unwrap();
            f
        };
        let cmd = |name: &str, writes: &str| json!({"name": name, "help": format!("{name} help"), "writes": writes, "writes_when_action": ["make"]});
        let a = write(
            "a.ink-plugin.json",
            json!({"name": "a", "executable": "bin/tool", "spec_section": "A", "spec_file": "A.md", "commands": [cmd("pcb", "by_action"), cmd("check", "no")]}),
        );
        let b = write("b.ink-plugin.json", json!({"name": "b", "executable": "bin/tool", "commands": [cmd("pcb", "yes"), cmd("cnc", "yes")]}));
        let gone = write("gone.ink-plugin.json", json!({"name": "gone", "executable": "bin/none", "commands": [cmd("gone", "no")]}));
        let bad = write("bad.ink-plugin.json", json!({"name": "bad", "executable": "bin/tool", "commands": [cmd("bad", "sometimes")]}));
        let loaded = load(&[a.clone(), gone, bad, b, a], &["check"]);
        let names: Vec<(&str, Vec<&str>)> = loaded.iter().map(|p| (p.name.as_str(), p.commands.iter().map(|c| c.name.as_str()).collect())).collect();
        assert_eq!(names, [("a", vec!["pcb"]), ("b", vec!["cnc"])]);
        let (p, c) = (&loaded[0], &loaded[0].commands[0]);
        assert!(p.executable.is_absolute() && p.spec_file == Some(p.root.join("A.md")) && c.read_help == "pcb help" && !c.reads_words && c.image_fields.is_empty());
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(
            c.writes(&words(&["make", "x"])) == Some(true)
                && c.writes(&words(&["look", "make"])) == Some(false)
                && c.writes(&[]) == Some(false)
                && c.on_tool(true)
                && c.on_tool(false)
        );
        assert!(loaded[1].commands[0].writes(&[]) == Some(true) && !loaded[1].commands[0].on_tool(false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_built_in_tool_is_never_shadowed_by_a_stale_manifest_and_others_still_load() {
        let dir = std::env::temp_dir().join(format!("ink-plugin-builtin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/tool"), "").unwrap();
        let write = |name: &str, m: J| {
            let f = dir.join(name);
            std::fs::write(&f, m.to_string()).unwrap();
            f
        };
        let stale = write(
            "ink-verify.ink-plugin.json",
            json!({"name": "verify", "executable": "bin/tool", "commands": [{"name": "verify", "help": "stale"}, {"name": "draw", "help": "stale"}]}),
        );
        let custom = write("custom.ink-plugin.json", json!({"name": "custom", "executable": "bin/tool", "commands": [{"name": "hello-ext", "help": "h"}]}));
        // What `own()` adds for a binary whose built-in tools are verify and drawing (alias draw).
        let loaded = load(&[stale, custom], &["check", "verify", "drawing", "draw"]);
        let names: Vec<(&str, Vec<&str>)> = loaded.iter().map(|p| (p.name.as_str(), p.commands.iter().map(|c| c.name.as_str()).collect())).collect();
        assert_eq!(names, [("verify", vec![]), ("custom", vec!["hello-ext"])]);
        assert!(loaded.iter().all(|p| p.builtin.is_none()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_built_in_tool_is_offered_as_a_plugin_this_binary_runs() {
        static TOOL: crate::BuiltinTool =
            crate::builtin::test_tool("bom", crate::BuiltinWrites::ByAction { writes: &["export"], reads: Some(&["inspect", "help"]) }, Some("BOM"), None);
        let exe = PathBuf::from("/opt/ink/bin/ink");
        let p = builtin_plugin(&TOOL, exe.clone(), PathBuf::from("/opt/ink/bin"));
        let c = &p.commands[0];
        assert!(p.builtin.is_some() && p.executable == exe && p.spec_section.as_deref() == Some("BOM") && p.spec_file.is_none());
        assert_eq!((c.name.as_str(), c.read_help.as_str(), c.write_help.as_str()), ("bom", "a built-in tool", "a built-in tool"));
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!([c.writes(&words(&["export"])), c.writes(&words(&["inspect"])), c.writes(&words(&["order"]))], [Some(true), Some(false), None]);
        assert!(c.reads_words && c.on_tool(true) && c.on_tool(false));
        let run = process(&p, c, &[]).unwrap();
        assert_eq!(run.get_program(), exe.as_os_str());
        assert_eq!(run.get_args().collect::<Vec<_>>(), ["bom"]);
        let envs: std::collections::HashMap<_, _> = run.get_envs().collect();
        assert_eq!(envs.get(std::ffi::OsStr::new("INK_PLUGIN_COMMAND")), Some(&Some(std::ffi::OsStr::new("bom"))));
        assert!(!envs.contains_key(std::ffi::OsStr::new("INK_PLUGIN_DIR")));
        static ALWAYS: crate::BuiltinTool = crate::BuiltinTool { name: "drawing", writes: crate::BuiltinWrites::Yes, ..TOOL };
        let always = builtin_plugin(&ALWAYS, exe, PathBuf::new());
        assert!(always.commands[0].on_tool(true) && !always.commands[0].on_tool(false));
    }

    #[test]
    fn writes_is_read_strictly_and_listed_reads_fail_closed() {
        let dir = std::env::temp_dir().join(format!("ink-plugin-writes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/tool"), "").unwrap();
        let file = dir.join("p.ink-plugin.json");
        let one = |c: J| {
            std::fs::write(&file, json!({"name": "p", "executable": "bin/tool", "commands": [c]}).to_string()).unwrap();
            manifest(&file)
        };
        for bad in [
            json!({"name": "pcb", "help": "h", "writes": true}),
            json!({"name": "pcb", "help": "h", "writes": "by_action"}),
            json!({"name": "pcb", "help": "h", "writes": "by_action", "writes_when_action": []}),
            json!({"name": "pcb", "help": "h", "writes": "by_action", "writes_when_action": ["make", ""]}),
            json!({"name": "pcb", "help": "h", "writes": "by_action", "writes_when_action": ["make", 3]}),
            json!({"name": "pcb", "help": "h", "writes": "by_action", "writes_when_action": "make"}),
            json!({"name": "pcb", "help": "h", "writes": "by_action", "writes_when_action": ["make"], "reads_when_action": []}),
            json!({"name": "pcb", "help": "h", "writes": "by_action", "writes_when_action": ["make"], "reads_when_action": ["make"]}),
            json!({"name": "pcb", "help": "h", "writes": "no", "reads_when_action": ["look"]}),
        ] {
            assert!(one(bad.clone()).is_err(), "{bad} is no manifest");
        }
        assert_eq!(one(json!({"name": "pcb", "help": "h"})).unwrap().commands[0].writes, Writes::No);
        let p = one(json!({"name": "pcb", "help": "h", "writes": "by_action", "writes_when_action": ["make"], "reads_when_action": ["look"]})).unwrap();
        let c = &p.commands[0];
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!([c.writes(&words(&["make"])), c.writes(&words(&["look"])), c.writes(&words(&["tsci"])), c.writes(&[])], [Some(true), Some(false), None, None]);
        assert_eq!(c.actions(), Some(vec!["make", "look"]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn process_passes_running_ink_bin_when_unset() {
        let dir = std::env::temp_dir().join(format!("ink-plugin-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin/tool"), "").unwrap();
        let file = dir.join("p.ink-plugin.json");
        std::fs::write(&file, json!({"name": "p", "executable": "bin/tool", "commands": [{"name": "step", "help": "h"}]}).to_string()).unwrap();
        let p = manifest(&file).unwrap();
        let cmd = process(&p, &p.commands[0], &[]).unwrap();
        let envs: std::collections::HashMap<_, _> = cmd.get_envs().collect();
        assert_eq!(envs.get(std::ffi::OsStr::new("INK_PLUGIN_COMMAND")), Some(&Some(std::ffi::OsStr::new("step"))));
        if std::env::var_os("INK_BIN").is_none() {
            let expected = std::env::current_exe().unwrap();
            assert_eq!(envs.get(std::ffi::OsStr::new("INK_BIN")), Some(&Some(expected.as_os_str())));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manifest_resolves_windows_exe_and_backslashes_in_spaced_dir() {
        let dir = std::env::temp_dir().join(format!("ink-plugin-win-{}", std::process::id())).join("My Ink Plugins");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        std::fs::create_dir_all(dir.join("verify").join("bin")).unwrap();
        let exe = dir.join("verify").join("bin").join("ink-verify.exe");
        std::fs::write(&exe, "").unwrap();
        let file = dir.join("ink-verify.ink-plugin.json");
        std::fs::write(
            &file,
            json!({
                "name": "verify",
                "executable": r"verify\bin\ink-verify",
                "spec_file": r"verify\GUIDE.md",
                "commands": [{"name": "verify", "help": "h"}]
            })
            .to_string(),
        )
        .unwrap();
        let p = manifest_for_platform(&file, true).unwrap();
        assert_eq!(p.executable, exe);
        assert_eq!(p.spec_file, Some(dir.join("verify").join("GUIDE.md")));
        assert!(manifest_for_platform(&file, false).is_err());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn windows_launches_bun_scripts_without_a_shell() {
        let dir = std::env::temp_dir().join(format!("Ink Bun {}", std::process::id()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let script = dir.join("tool");
        let pcb = dir.join("bin").join("ink-electronics");
        let launcher = include_str!("../../../../electronics/bin/ink-electronics");
        for ending in ["\n", "\r\n"] {
            std::fs::write(&script, format!("#!/usr/bin/env bun{ending}import './tool.ts';")).unwrap();
            let command = plugin_command(&script, true);
            assert_eq!(command.get_args().collect::<Vec<_>>(), [script.as_os_str()]);
            assert_eq!(plugin_command(&script, false).get_program(), script);

            std::fs::write(&pcb, format!("{}{ending}", launcher.lines().next().unwrap())).unwrap();
            let mut command = plugin_command(&pcb, true);
            command.args(["check", "board with spaces.tsx"]);
            let config = format!("--config={}", dir.join("src").join("bunfig.toml").display());
            assert_eq!(command.get_args().collect::<Vec<_>>(), ["--no-install", "--no-env-file", &config, pcb.to_str().unwrap(), "check", "board with spaces.tsx"]);
            assert_eq!(command.get_current_dir(), None);
            assert_eq!(plugin_command(&pcb, false).get_program(), pcb);
        }
        std::fs::write(&script, "#!/usr/bin/env bunny\n").unwrap();
        assert_eq!(plugin_command(&script, true).get_program(), script);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
