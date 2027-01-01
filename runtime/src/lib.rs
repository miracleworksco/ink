//! The unified `ink`: the full engineering command line with the live 3D engine and built-in
//! tools in one binary. Each tool here is the plugin's own library, run in-process as
//! `ink NAME ARGS...`, described as its manifest (`*.ink-plugin.json`) describes it, with its
//! guide embedded for `ink spec`. Run under a plugin's old binary name (`ink-verify`, a link to
//! this binary), it is that binary.

mod readiness;

use ink_cli::{BuiltinTool, BuiltinWrites};
use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Worker stack size for in-process model evaluation, matching `ink_cli::main_with_builtins`
/// so deep CSG trees never overflow small default stacks (especially Windows' 1 MiB main thread).
const WORKER_STACK_BYTES: usize = 256 << 20;

struct Description {
    name: &'static str,
    now: Option<&'static str>,
    summary: &'static str,
    section: &'static str,
    help: &'static str,
    read_help: &'static str,
    write_help: &'static str,
    writes: BuiltinWrites,
    reads_words: bool,
    image_fields: &'static [&'static str],
}

include!(concat!(env!("OUT_DIR"), "/descriptions.rs"));

impl Description {
    // Only these plugins are offered over MCP. Their read/write boundary stays explicit here.
    const fn bind(self, aliases: &'static [&'static str], guide: &'static str, run: fn(&[String]) -> i32) -> BuiltinTool {
        BuiltinTool {
            name: self.name,
            capability: self.name,
            aliases,
            now: self.now,
            summary: self.summary,
            help: self.help,
            read_help: self.read_help,
            write_help: self.write_help,
            writes: self.writes,
            reads_words: self.reads_words,
            image_fields: self.image_fields,
            spec_section: Some(self.section),
            spec_text: Some(guide),
            mcp_exposed: true,
            run,
        }
    }
}

/// The tools built into this binary, in `ink --help`'s order. Each is described by its manifest
/// (build.rs); this binds the guide and the library that runs it.
pub const BUILTINS: &[BuiltinTool] = &[
    ink_engine::cli::BUILTIN,
    VERIFY.bind(&[], include_str!("../../plugins/verify/GUIDE.md"), ink_verify_cli::run_verify),
    BOM.bind(&[], include_str!("../../plugins/bom/GUIDE.md"), |args| ink_bom_cli::run_bom(args, ink_hosted::registry)),
    BENCH.bind(&[], include_str!("../../plugins/bom/BENCH-GUIDE.md"), ink_bom_cli::run_bench),
    BUY.bind(&[], include_str!("../../plugins/buy/GUIDE.md"), ink_buy_cli::run_buy),
    DRAWING.bind(&["draw"], include_str!("../../plugins/drawings/GUIDE.md"), ink_drawings::cli::run_cli),
    PRINT.bind(&["slicer"], include_str!("../../plugins/slicer/GUIDE.md"), ink_slicer::cli::run_cli),
    #[cfg(feature = "step")]
    STEP.bind(&[], include_str!("../../plugins/step/GUIDE.md"), ink_step::run_cli),
];

/// Each word a flag, `=` when it takes a value: `["out= json"]` is `[("out", true), ("json", false)]`.
fn flags(lists: &[&'static str]) -> Vec<(&'static str, bool)> {
    lists.iter().flat_map(|l| l.split_whitespace()).map(|w| w.strip_suffix('=').map_or((w, false), |name| (name, true))).collect()
}

// The MCP registry treats `file` as one positional argument (including spaces), not --file.
// It drops --report on reads and keeps it on writes.
const BOM_READ: &str = "units= target= param= at-time= pcb= auto-pcb skip-volume accuracy= bench= no-bench format= quiet";
const BUY_PLAN: &str = "units= target= param= at-time= pcb= auto-pcb skip-volume bench= no-bench vendor= in-house= bom=";
const BUY_QUOTE: &str = "file= target= vendor= process= material= dims= thickness-mm= bends= min-hole-mm= min-edge-mm= min-bridge-mm= service= dir= manifest= name= qty= color= sku= bench= no-bench refresh";
const PRINT_FIT: &str = "machine= target= param= profile-dir= machine-profile= filament-profile= process-profile= extruder=";
const PRINT_COMMON: &str = "verify targets= all-printable copies= spacing= bed-margin= no-rotate orient= plate-index= material= intent= quality= infill= \
    no-arcs adaptive arachne scarf= nonplanar supports support-mode= support-interface-material= support-z-gap= support-dissimilar-interface \
    support-xy-gap= support-build-plate-only no-support-bridge-exclude toolhead= conformal-passes= \
    gcode= gcode-3mf= plate= filament-color= nozzle-slot= plan= report= preview-html= preview-svg= preview-layer=";
const PRINT_COLOR: &str = "spectrum-mixes= optical-axis= optical-pass-mm= spectrum-weave spectrum= photo-width= photo-cell= photo-colors= no-dither h3c-palette=";
const DRAWING_FLAGS: &str = "target= param= out= package= all-parts hole-table svg= dxf= png= dpi= projection= profile-z= note= tolerance= fit= sheet= scale= section= no-detail simplify-threads hidden no-hidden \
    title= date= revision= drawn-by= owner= approved-by= number= decimal= thread= gdt= datum= pitch= die-opening= brake-profile=";
const HW_FLAGS: &str = "file= contract= cad= pcb= mcu= board= name= ecosystem= logic-voltage= root= json";

/// Bind the built-in tools' parser tables and the readiness probe so `ink capabilities --json` and
/// `ink mcp` match the compiled binary. Idempotent.
pub fn register_operations() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        ink_cli::set_readiness_probe(readiness::probe);
        ink_cli::set_screw_pull_hook(readiness::screw_pull_limits);
        ink_cli::set_action_specs(action_specs());
        ink_cli::set_output_formats(|id| match id {
            "drawing" => Some(serde_json::json!({"out_file_extensions": ink_drawings::cli::OUT_FILE_EXTENSIONS})),
            "print.slice" => {
                let profiles = ink_slicer::BuiltInProfile::all();
                Some(serde_json::json!({
                    "gcode": profiles.iter().filter(|p| p.qualification.verified_gcode_export).map(|p| &p.id).collect::<Vec<_>>(),
                    "gcode-3mf": profiles.iter().filter(|p| p.qualification.builtin_bambu_3mf_export).map(|p| &p.id).collect::<Vec<_>>(),
                }))
            }
            _ => None,
        });
        ink_cli::set_self_test(ink_verify_cli::self_test);
    });
}

/// Each action's flags: verify's own CLI table, the other tools', and the optional external `hw`
/// and `pcb` plugins', which cost nothing unless installed.
fn action_specs() -> Vec<ink_cli::ActionSpec> {
    let mut specs: Vec<ink_cli::ActionSpec> = ink_verify_cli::CLI
        .commands
        .iter()
        .map(|c| {
            let mut flags = c.flags.to_vec();
            flags.push(("quiet", false));
            if c.scene {
                flags.extend([("target", true), ("at-time", true), ("param", true)]);
            }
            if c.precision {
                flags.push(("precision", true));
            }
            ink_cli::ActionSpec { command: "verify", action: c.name, summary: c.about, now: c.now, flags }
        })
        .collect();
    let spec = |command, action, summary, lists: &[&'static str]| ink_cli::ActionSpec { command, action, summary, now: None, flags: flags(lists) };
    specs.extend([
        spec("drawing", "", DRAWING.help, &[DRAWING_FLAGS]),
        spec("bom", "inspect", BOM.read_help, &[BOM_READ]),
        spec("bom", "export", BOM.write_help, &[BOM_READ, "out= vendor-csv= report="]),
        spec("buy", "plan", BUY.read_help, &[BUY_PLAN]),
        spec("buy", "export", BUY.write_help, &["out= vendor-csv=", BUY_PLAN, "live live-catalog refresh report="]),
        spec("buy", "preflight", BUY.read_help, &[BUY_QUOTE]),
        spec("buy", "quote", BUY.read_help, &[BUY_QUOTE]),
        spec("print", "fit", PRINT.read_help, &[PRINT_FIT]),
        spec("print", "slice", PRINT.write_help, &[PRINT_FIT, PRINT_COMMON, PRINT_COLOR, "directives= support-body= support-interface-body="]),
        spec("print", "nest", "Lay out printable parts from file. Add verify or an output path to slice one plate.", &[PRINT_FIT, PRINT_COMMON]),
        spec("hw", "extract", "Extract hardware.json from Ink CAD and a tscircuit PCB or load a saved contract.", &[HW_FLAGS, "out="]),
        spec("hw", "generate", "Write hardware.json and deterministic C, ESPHome, Rust, and Python pin bindings.", &[HW_FLAGS, "out= targets= allow-lint-errors"]),
        spec("hw", "diagram", "Export a shop-floor SVG and/or Markdown pinout & harness wiring sheet.", &[HW_FLAGS, "format= out= title="]),
        spec("hw", "check", "Check committed hardware.json and bindings for drift.", &[HW_FLAGS, "dir="]),
        spec(
            "hw",
            "lint",
            "Check pin safety, logic levels, shared drivers, I²C pull-ups, E-Stop wiring, power and thermal budgets, overcurrent and reverse polarity protection, MOSFETs and flyback.",
            &[HW_FLAGS],
        ),
        spec(
            "hw",
            "sim",
            "Run closed-loop firmware software-in-the-loop simulation against the board and mechanism.",
            &["file= contract= pcb= firmware= command= init= switch= expect= dt= steps= settle target-tolerance= stop-on-fault timeout-ms= pin-max-ma= root= json trace args="],
        ),
        spec(
            "pcb",
            "erc",
            "Check a board's power, bypass capacitors, ampacity and pair skew. Check routed copper for fabrication clearances, exposed pad cooling and differential pair returns.",
            &["board= contract= no-contract max-pair-skew= root= file= args="],
        ),
        spec(
            "pcb",
            "check",
            "Check board DRC, routing and contract on ink_run. With parts-engine, get approval and use ink_write for supplier lookups.",
            &["contract= no-contract parts-engine no-parts-engine omit-placeholders external-model= root= file= args="],
        ),
        spec(
            "pcb",
            "build",
            "Compile, autoroute, DRC, and emit board .ink, Circuit JSON, GLB, and summary.",
            &["out= contract= no-contract parts-engine no-parts-engine no-routing omit-placeholders external-model= root= file= args="],
        ),
        spec("pcb", "inspect", "Render PCB, schematic, and 3D inspection views.", &["out= views= camera= root= file= args="]),
        spec(
            "pcb",
            "export",
            "Export fabrication files (gerbers, bom, cpl, kicad, step, glb). Check verified and warnings for Gerber and drill file issues even when ok is true.",
            &["out= formats= contract= no-contract parts-engine no-parts-engine external-model= allow-failing root= file= args="],
        ),
        spec(
            "pcb",
            "simulate",
            "DC functional check, no files written: which LEDs light, each switch, resistor, transistor, supply and output. A short, or a supply, part or trace past what it is good for, fails the run; one with no known limit is in notChecked, with what to pass, and is not ok.",
            &["supply= switch= load= rating= led-vf= engine= root= file= args="],
        ),
        spec(
            "pcb",
            "search",
            "Search JLCPCB and tscircuit by default. Get approval and use ink_write for suppliers (jlcpcb, digikey, mouser, ti). Use ink_run for tscircuit, kicad or datasheets alone.",
            &["sources= limit= verbose args="],
        ),
        spec(
            "pcb",
            "import",
            "Import a component into TSX and smoke-check it. Get approval for JLCPCB/LCSC lookups through the user's Ink account. Use registry:PACKAGE or tscircuit for public packages.",
            &["dir= out= root= tscircuit args="],
        ),
        spec("pcb", "contract", "Validate a board-contract.json and emit board-contract.gen.tsx.", &["root= file= args="]),
        spec("pcb", "topper", "Verify, auto-route, and build a 3D-printed breadboard topper.", &["out= check route max-layers= kit= breadboard= bench= root= file= args="]),
        spec(
            "pcb",
            "catalog-board",
            "Write a catalog board in pure SDF (NAME.ink) and its record (NAME.json) from a tscircuit board or a declarative spec.",
            &["out= probes lit supply= switch= load= rating= led-vf= engine= root= file= args="],
        ),
    ]);
    specs
}

/// What `ink plugins install NAME` and an unknown `ink NAME` add about a capability this binary
/// lacks: electronics (`ink pcb`) and hw-contract (`ink hw`) are external Bun plugins (not built
/// into a release); STEP is left out only of a source build without its feature.
pub const PLUGIN_HINTS: &[(&str, &str)] = &[
    ("electronics", ELECTRONICS),
    ("pcb", ELECTRONICS),
    ("hw", HW_CONTRACT),
    ("hw-contract", HW_CONTRACT),
    #[cfg(not(feature = "step"))]
    ("step", STEP_LEFT_OUT),
];

/// Said by an `ink` built without the `step` feature, where `ink plugins install step` cannot
/// help: the plugin's source folder holds no built executable, only the installed layout's manifest.
#[cfg(not(feature = "step"))]
const STEP_LEFT_OUT: &str = "This ink was built without STEP. Released binaries include it (ink --version shows +step).
From a source checkout, build it with (cd runtime && cargo build --locked --profile fast --features step --bin ink)
The source folder plugins/step lacks the compiled plugin required by the installer.";

const ELECTRONICS: &str = "Electronics (ink pcb) is available in Ink Cloud (https://inkbuild.com) with no local install.
To run it locally (needs Bun), install it from a source checkout: ink plugins install path/to/electronics";

const HW_CONTRACT: &str = "Hardware-software contract (ink hw) is an optional local Bun plugin (needs Bun).
To install it from a source checkout: ink plugins install path/to/plugins/hw (or run plugins/hw/install.sh)";

/// `ink --version`: this binary, the share format it writes, and `+step` when STEP is built in
/// (`ink_cli` adds the kernel's).
pub fn version_string() -> &'static str {
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION.get_or_init(|| {
        let step = if cfg!(feature = "step") { " +step" } else { "" };
        format!("ink-runtime {} share {}{step}", env!("CARGO_PKG_VERSION"), ink_share::VERSION)
    })
}

/// Writes `ink --version` directly to stdout without initializing the language registry,
/// concatenating the full reference spec, or spawning a 256 MiB worker thread. A closed pipe
/// exits quietly with 0 (matching `ink_cli::out`).
pub fn print_version_and_exit() -> ! {
    let line = format!("{} (kernel ink {})\n", version_string(), ink_cli::VERSION);
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(line.as_bytes()).and_then(|()| stdout.flush()) {
        Ok(()) => std::process::exit(0),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => std::process::exit(0),
        Err(e) => {
            eprintln!("ink: cannot write the answer: {e}");
            std::process::exit(1);
        }
    }
}

/// The name this binary was run as, as a lowercase file stem: `/opt/ink/bin/ink-verify`,
/// `C:\Ink\bin\INK-VERIFY.EXE`, and `C:\Ink\bin\ink-verify.cmd` are all `ink-verify`.
pub fn argv0_stem(arg0: &OsStr) -> String {
    let arg0 = arg0.to_string_lossy();
    let file = arg0.rsplit(['/', '\\']).next().unwrap_or_default().to_lowercase();
    for ext in [".exe", ".cmd", ".bat"] {
        if let Some(stem) = file.strip_suffix(ext) {
            return stem.to_string();
        }
    }
    file
}

/// Whether `stem` (from [`argv0_stem`]) dispatches to a built-in tool rather than `ink` itself.
/// Such a binary path must not be exported as `INK_BIN`, because child invocations like
/// `$INK_BIN bom inspect` or `$INK_BIN check` would re-enter that tool instead of `ink`.
pub fn is_argv0_alias(stem: &str) -> bool {
    stem.strip_prefix("ink-").is_some_and(|name| matches!(name, "drawings" | "step") || find_tool(name).is_some())
}

/// Resolves the `ink` executable path suitable for `INK_BIN`: follows symlinks (important on
/// macOS where `current_exe` keeps the symlink name), strips Windows `\\?\` verbatim prefixes,
/// and when the resolved executable is a hardlinked, copied, or `.cmd`/`.bat`-shimmed plugin
/// alias (`ink-buy`, `ink-engine.exe`, `ink-draw.cmd`), prefers the sibling `ink` / `ink.exe`
/// rather than exporting a self-recursing alias path.
fn resolve_ink_bin(exe: &Path, is_windows: bool) -> Option<PathBuf> {
    let resolved = ink_cli::winpath::canonical_clean(exe).unwrap_or_else(|_| ink_cli::winpath::clean_path(exe));
    if !is_argv0_alias(&argv0_stem(resolved.as_os_str())) {
        return Some(resolved);
    }
    let sibling = resolved.parent()?.join(if is_windows { "ink.exe" } else { "ink" });
    sibling.is_file().then_some(sibling)
}

/// The `INK_BIN` to set, `None` to keep what is there: a non-empty inherited value is kept unless it
/// names an alias (`ink-buy`, `ink-buy.cmd`), which is repaired to its sibling `ink` or else to this
/// unified `ink` (`exe`), the value given when nothing is inherited.
fn ink_bin(inherited: Option<&OsStr>, exe: Option<&Path>, is_windows: bool) -> Option<PathBuf> {
    let this = || exe.and_then(|exe| resolve_ink_bin(exe, is_windows));
    match inherited.filter(|v| !v.to_string_lossy().trim().is_empty()) {
        Some(val) if is_argv0_alias(&argv0_stem(val)) => resolve_ink_bin(Path::new(val), is_windows).or_else(this),
        Some(_) => None,
        None => this(),
    }
}

unsafe fn name_this_binary() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    // SAFETY: the caller's.
    unsafe { std::env::set_var("INK_UNIFIED", "1") };
    if let Some(bin) = ink_bin(std::env::var_os("INK_BIN").as_deref(), exe.as_deref(), cfg!(windows)) {
        // SAFETY: the caller's.
        unsafe { std::env::set_var("INK_BIN", bin) };
    }
    exe
}

/// Catalog directories beside `exe` after resolving symlinks (`<exe_dir>/catalog` or
/// `<exe_dir>/../catalog` containing `parts/`).
fn catalog_dirs_beside(exe: &Path) -> Vec<PathBuf> {
    let resolved = ink_cli::winpath::canonical_clean(exe).unwrap_or_else(|_| ink_cli::winpath::clean_path(exe));
    let Some(dir) = resolved.parent() else { return Vec::new() };
    let mut out = Vec::new();
    for cand in [Some(dir.join("catalog")), dir.parent().map(|p| p.join("catalog"))].into_iter().flatten() {
        if cand.join("parts").is_dir() {
            let clean = ink_cli::winpath::canonical_clean(&cand).unwrap_or(cand);
            if !out.contains(&clean) {
                out.push(clean);
            }
        }
    }
    out
}

/// Points an unset `INK_PATH` at the catalog beside `exe`'s resolved location, if there is one.
unsafe fn give_catalog_beside(exe: &Path) {
    if std::env::var_os("INK_PATH").is_some_and(|v| std::env::split_paths(&v).any(|d| !d.as_os_str().is_empty())) {
        return;
    }
    if let Ok(joined) = std::env::join_paths(catalog_dirs_beside(exe))
        && !joined.is_empty()
    {
        // SAFETY: the caller's.
        unsafe { std::env::set_var("INK_PATH", joined) };
    }
}

/// Sets `INK_UNIFIED`, `INK_BIN`, and, when `ink` runs through a symlink whose `current_exe` stays
/// in the link's directory (macOS, Homebrew), `INK_PATH` to the target layout's `catalog/`.
///
/// # Safety
/// As `std::env::set_var`: call it on the process's first thread, before it starts another.
pub unsafe fn prepare_runtime_env() {
    // SAFETY: the caller's.
    unsafe {
        let exe = name_this_binary();
        if let Some(exe) = exe.as_deref()
            && ink_cli::winpath::canonical_clean(exe).is_ok_and(|c| c != ink_cli::winpath::clean_path(exe))
        {
            give_catalog_beside(exe);
        }
    }
}

/// Whether `args` is a pure version/help/profile-list query that needs no catalog lookup,
/// `INK_BIN`, or 256 MiB worker stack.
fn is_metadata_query(tool: &BuiltinTool, args: &[String]) -> bool {
    let is_flag = |s: &str| matches!(s, "--version" | "-V" | "--help" | "-h");
    let has_help_action = (tool.reads_words || tool.name == "engine") && tool.name != "print";
    match args {
        [a] => is_flag(a) || (has_help_action && a == "help") || (tool.name == "print" && matches!(a.as_str(), "--list-builtin-profiles" | "--directives-schema")),
        [a, b] => {
            (is_flag(a) && (is_flag(b) || b == "--json"))
                || (is_flag(b) && (a == "--json" || (!a.starts_with('-') && (tool.reads_words || tool.name == "engine"))))
                || (has_help_action && a == "help" && b == "--json")
                || (tool.name == "engine" && a == "--spacemouse-bridge" && is_flag(b))
                || (tool.name == "print" && ((a == "--list-builtin-profiles" && b == "--json") || (a == "--json" && b == "--list-builtin-profiles")))
        }
        _ => false,
    }
}

/// Whether a built-in invocation needs neither `INK_BIN` nor catalog path discovery: metadata
/// queries plus `ink engine --spacemouse-bridge`, which only streams native HID events over stdio.
fn skips_runtime_env(tool: &BuiltinTool, args: &[String]) -> bool {
    is_metadata_query(tool, args) || (tool.name == "engine" && matches!(args, [a] if a == "--spacemouse-bridge"))
}

/// Runs a built-in tool in this process, its exit code. Unless the call is metadata only, the tool
/// is first given `INK_UNIFIED`, `INK_BIN` (never an alias), the catalog this `ink` finds, and, as
/// `ink NAME` (`as_command`), `INK_PLUGIN_COMMAND`, which the engine daemon never inherits.
unsafe fn run_tool(tool: &'static BuiltinTool, args: &[String], as_command: bool) -> i32 {
    if !skips_runtime_env(tool, args) {
        // SAFETY: the caller's.
        unsafe {
            let exe = name_this_binary();
            if tool.name == "engine" {
                std::env::remove_var("INK_PLUGIN_COMMAND");
            } else if as_command {
                std::env::set_var("INK_PLUGIN_COMMAND", tool.name);
            }
            ink_cli::give_default_ink_path();
            if let Some(exe) = exe.as_deref() {
                give_catalog_beside(exe);
            }
        }
    }
    // The engine runs its own tokio runtime on the calling thread; metadata queries need no worker.
    if tool.name == "engine" || is_metadata_query(tool, args) {
        return (tool.run)(args);
    }
    let owned = args.to_vec();
    match std::thread::Builder::new().stack_size(WORKER_STACK_BYTES).spawn(move || (tool.run)(&owned)) {
        Ok(worker) => worker.join().unwrap_or(2),
        Err(_) => (tool.run)(args),
    }
}

fn find_tool(name: &str) -> Option<&'static BuiltinTool> {
    BUILTINS.iter().find(|t| t.name == name || t.aliases.contains(&name))
}

/// `ink help verify dfm`, `ink help verify.dfm` and `ink help dfm` are all `ink verify dfm --help`:
/// the tool and what it is asked. `None` where the words name a command, whose help is `ink help`'s.
fn help_of_action(words: &[String]) -> Option<(&'static BuiltinTool, Vec<String>)> {
    let words: Vec<&str> = words.iter().flat_map(|w| w.split('.')).collect();
    let (tool, action) = match words[..] {
        [tool, action] if !action.starts_with('-') => (find_tool(tool)?, action),
        [action] if find_tool(action).is_none() && !ink_cli::commands(ink_hosted::registry()).iter().any(|c| c.0 == action) => {
            ink_verify_cli::CLI.commands.iter().find(|c| c.name == action)?;
            (find_tool("verify")?, action)
        }
        _ => return None,
    };
    Some((tool, vec![action.to_owned(), "--help".to_owned()]))
}

/// `println!` panics when its reader has gone (`ink print --help | head`). What was read is what was asked for, so
/// end as `ink_cli` does for its own answers: quietly, with 0.
pub fn end_quietly_when_the_reader_has_gone() {
    let otherwise = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let said = info.payload().downcast_ref::<String>().map_or("", String::as_str);
        if said.starts_with("failed printing to stdout") && said.contains("Broken pipe") {
            std::process::exit(0);
        }
        otherwise(info);
    }));
}

/// Run as a plugin's old binary (`argv0_stem`), that binary's command line on `args` (those after
/// the program name), and its exit code; `None` for `ink` itself, or any other name.
///
/// # Safety
/// As `std::env::set_var`: call it on the process's first thread, before it starts another.
pub unsafe fn dispatch_argv0(stem: &str, args: &[String]) -> Option<i32> {
    let name = match stem.strip_prefix("ink-")? {
        "drawings" => "drawing",
        #[cfg(not(feature = "step"))]
        "step" => {
            eprintln!("ink-step: {STEP_LEFT_OUT}");
            return Some(2);
        }
        name => name,
    };
    // SAFETY: the caller's.
    find_tool(name).map(|tool| unsafe { run_tool(tool, args, false) })
}

/// Run `ink NAME ARGS...` for a built-in tool without initializing the hosted language registry
/// or concatenating the full spec. Drops one leading `--`, matching `ink_cli::builtin::run`.
///
/// # Safety
/// As `std::env::set_var`: call it on the process's first thread, before it starts another.
pub unsafe fn dispatch_builtin(args: &[String]) -> Option<i32> {
    let (first, rest) = args.split_first()?;
    // The slicer's long-running printer processes for desktop clients: in no help or MCP list,
    // and they prepare no environment.
    match first.as_str() {
        "print-server" => return Some(ink_slicer::print_server::serve(rest)),
        "print-bridge" => return Some(ink_slicer::print_server::bridge(rest)),
        _ => {}
    }
    if first == "help" {
        let (tool, args) = help_of_action(rest)?;
        // SAFETY: the caller's.
        return Some(unsafe { run_tool(tool, &args, true) });
    }
    let tool = find_tool(first)?;
    let rest = match rest.split_first() {
        Some((sep, tail)) if sep == "--" => tail,
        _ => rest,
    };
    if tool.name == "engine" {
        // SAFETY: the caller's.
        return Some(unsafe { run_tool(tool, rest, true) });
    }
    register_operations();
    let rest = &match ink_cli::option_names(tool.name, rest) {
        Some(takes) => ink_cli::spelling::words(rest, |k| takes.contains(&k)),
        None => rest.to_vec(),
    };
    if let Some(asked) = ink_cli::spelling::compact(rest, true)
        && let Ok(ink) = std::env::current_exe()
    {
        let mut run = std::process::Command::new(ink);
        run.arg(tool.name).args(asked);
        if let Ok(code) = ink_cli::spelling::print_compact(run) {
            return Some(code);
        }
    }
    // SAFETY: the caller's.
    Some(unsafe { run_tool(tool, rest, true) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_name_is_its_lowercase_stem() {
        for (arg0, stem) in [
            ("ink", "ink"),
            ("/opt/ink/bin/ink-verify", "ink-verify"),
            (r"C:\Program Files\Ink\bin\INK-ENGINE.EXE", "ink-engine"),
            (r"C:\Program Files\Ink\bin\INK-VERIFY.CMD", "ink-verify"),
            (r"C:\Ink\bin\ink-draw.bat", "ink-draw"),
            (r"C:\Ink\bin\ink-slicer.cmd", "ink-slicer"),
            (r"C:\Ink\bin\ink-catalog.cmd", "ink-catalog"),
            (r"\\?\C:\Program Files\Ink\bin\Ink-Slicer.EXE", "ink-slicer"),
            ("./ink-draw.exe", "ink-draw"),
            ("./ink-print.exe", "ink-print"),
            ("bin/ink.exe", "ink"),
            (r"bin\INK.CMD", "ink"),
            ("", ""),
            ("/opt/ink/bin/", ""),
        ] {
            assert_eq!(argv0_stem(OsStr::new(arg0)), stem, "{arg0}");
        }
    }

    #[test]
    fn is_argv0_alias_matches_every_builtin_and_excludes_ink() {
        for alias in ["ink-engine", "ink-verify", "ink-bom", "ink-bench", "ink-buy", "ink-drawing", "ink-draw", "ink-drawings", "ink-print", "ink-slicer", "ink-step"] {
            assert!(is_argv0_alias(alias), "{alias}");
        }
        for plain in ["", "ink", "ink-runtime", "ink-hosted", "ink-catalog", "ink-v0.3.4", "inkwell"] {
            assert!(!is_argv0_alias(plain), "{plain}");
            // SAFETY: no name here is a tool's, so nothing is set.
            assert_eq!(unsafe { dispatch_argv0(plain, &["--version".to_string()]) }, None, "{plain}");
        }
    }

    #[test]
    fn resolve_ink_bin_handles_symlinks_hardlinks_spaces_and_windows_exe() {
        let dir = std::env::temp_dir().join(format!("ink-runtime-resolve-{}", std::process::id())).join("My Ink Install");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        let bin = dir.join("bin");
        let solo = dir.join("solo");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&solo).unwrap();
        let ink = bin.join("ink");
        let ink_exe = bin.join("ink.exe");
        let buy_copy = bin.join("ink-buy");
        let buy_exe = bin.join("ink-buy.exe");
        let buy_cmd = bin.join("ink-buy.cmd");
        let draw_bat = bin.join("ink-draw.bat");
        let solo_buy = solo.join("ink-buy");
        for f in [&ink, &ink_exe, &buy_copy, &buy_exe, &buy_cmd, &draw_bat, &solo_buy] {
            std::fs::write(f, "").unwrap();
        }
        let canon_ink = ink_cli::winpath::canonical_clean(&ink).unwrap();
        let canon_ink_exe = ink_cli::winpath::canonical_clean(&ink_exe).unwrap();
        assert_eq!(resolve_ink_bin(&ink, false), Some(canon_ink.clone()));
        assert_eq!(resolve_ink_bin(&buy_copy, false), Some(canon_ink.clone()));
        assert_eq!(resolve_ink_bin(&buy_exe, true), Some(canon_ink_exe.clone()));
        assert_eq!(resolve_ink_bin(&buy_cmd, true), Some(canon_ink_exe.clone()));
        assert_eq!(resolve_ink_bin(&draw_bat, true), Some(canon_ink_exe));
        assert_eq!(resolve_ink_bin(&solo_buy, false), None);
        #[cfg(unix)]
        {
            let sym = solo.join("ink-buy-sym");
            std::os::unix::fs::symlink(&ink, &sym).unwrap();
            assert_eq!(resolve_ink_bin(&sym, false), Some(canon_ink));
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn an_inherited_alias_ink_bin_is_repaired_to_a_sibling_or_this_ink() {
        let dir = std::env::temp_dir().join(format!("ink-runtime-ink-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (bin, solo) = (dir.join("bin"), dir.join("solo"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&solo).unwrap();
        let (ink, buy, solo_buy) = (bin.join("ink"), bin.join("ink-buy"), solo.join("ink-buy"));
        for f in [&ink, &buy, &solo_buy] {
            std::fs::write(f, "").unwrap();
        }
        let this = ink_cli::winpath::canonical_clean(&ink).unwrap();
        assert_eq!(ink_bin(None, Some(&ink), false), Some(this.clone()));
        assert_eq!(ink_bin(Some(OsStr::new(" ")), Some(&ink), false), Some(this.clone()));
        assert_eq!(ink_bin(Some(OsStr::new("/opt/mine/ink")), Some(&ink), false), None);
        assert_eq!(ink_bin(Some(buy.as_os_str()), None, false), Some(this.clone()));
        // An alias with no `ink` beside it would run that tool again for each `$INK_BIN CMD`.
        assert_eq!(ink_bin(Some(solo_buy.as_os_str()), Some(&ink), false), Some(this));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn metadata_query_fast_path_covers_help_and_profiles_without_catching_runs() {
        let tool = |name: &str| BUILTINS.iter().find(|t| t.name == name).unwrap();
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for name in ["engine", "verify", "bom", "bench", "buy", "drawing", "print"] {
            let t = tool(name);
            assert!(is_metadata_query(t, &words(&["--version"])), "{name}");
            assert!(is_metadata_query(t, &words(&["-V"])), "{name}");
            assert!(is_metadata_query(t, &words(&["--help"])), "{name}");
            assert!(is_metadata_query(t, &words(&["-h"])), "{name}");
            assert!(is_metadata_query(t, &words(&["--version", "--json"])), "{name}");
            assert!(!is_metadata_query(t, &[]), "{name} empty");
        }
        for name in ["engine", "verify", "bom", "bench", "buy"] {
            assert!(is_metadata_query(tool(name), &words(&["help"])), "{name} help");
            assert!(is_metadata_query(tool(name), &words(&["help", "--json"])), "{name} help --json");
        }
        assert!(!is_metadata_query(tool("drawing"), &words(&["help"])));
        assert!(!is_metadata_query(tool("print"), &words(&["help"])));
        assert!(is_metadata_query(tool("verify"), &words(&["dfm", "--help"])));
        assert!(is_metadata_query(tool("verify"), &words(&["fastener-fit", "--help"])));
        assert!(is_metadata_query(tool("engine"), &words(&["--spacemouse-bridge", "--help"])));
        assert!(skips_runtime_env(tool("engine"), &words(&["--spacemouse-bridge"])));
        assert!(!skips_runtime_env(tool("engine"), &words(&["--project", "."])));
        assert!(is_metadata_query(tool("print"), &words(&["nest", "--help"])));
        assert!(is_metadata_query(tool("print"), &words(&["--list-builtin-profiles"])));
        assert!(is_metadata_query(tool("print"), &words(&["--list-builtin-profiles", "--json"])));
        assert!(is_metadata_query(tool("print"), &words(&["--directives-schema"])));
        assert!(!is_metadata_query(tool("verify"), &words(&["check", "model.ink"])));
        assert!(!is_metadata_query(tool("print"), &words(&["fit", "model.ink"])));
        assert!(!is_metadata_query(tool("engine"), &words(&["--project", "--help"])));
    }

    #[test]
    fn catalog_dirs_beside_follows_symlinks_in_spaced_layout() {
        let dir = std::env::temp_dir().join(format!("ink-runtime-cat-{}", std::process::id())).join("My Ink Install");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        let bin = dir.join("bin");
        let parts = dir.join("catalog").join("parts");
        let sym_dir = dir.parent().unwrap().join("usr-bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&parts).unwrap();
        std::fs::create_dir_all(&sym_dir).unwrap();
        let ink = bin.join("ink");
        std::fs::write(&ink, "").unwrap();
        let expected = ink_cli::winpath::canonical_clean(&dir.join("catalog")).unwrap();
        assert_eq!(catalog_dirs_beside(&ink), vec![expected.clone()]);
        #[cfg(unix)]
        {
            let link = sym_dir.join("ink");
            std::os::unix::fs::symlink(&ink, &link).unwrap();
            assert_eq!(catalog_dirs_beside(&link), vec![expected]);
        }
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn every_built_in_tool_is_described_as_its_manifest_and_has_its_guide() {
        let names: Vec<&str> = BUILTINS.iter().map(|t| t.name).collect();
        let mut want = vec!["engine", "verify", "bom", "bench", "buy", "drawing", "print"];
        if cfg!(feature = "step") {
            want.push("step");
        }
        assert_eq!(names, want);
        for t in BUILTINS.iter().filter(|t| t.name != "engine") {
            let name = t.name;
            let &(_, _, text) = MANIFESTS.iter().find(|m| m.0 == name).unwrap_or_else(|| panic!("{name}: no manifest"));
            let m: serde_json::Value = serde_json::from_str(text).unwrap();
            let c = &m["commands"][0];
            assert_eq!((c["name"].as_str(), m["summary"].as_str(), c["help"].as_str()), (Some(name), Some(t.summary), Some(t.help)), "{name}");
            assert_eq!(m["spec_section"].as_str(), t.spec_section, "{name}");
            assert!(t.spec_text.is_some_and(|g| g.starts_with('#')) && t.mcp_exposed, "{name}");
            for (key, ours) in [("read_help", t.read_help), ("write_help", t.write_help)] {
                assert_eq!(c[key].as_str().unwrap_or(""), ours, "{name} {key}");
            }
            assert_eq!(c["reads_words"] == true, t.reads_words, "{name}");
            fn words(v: &serde_json::Value) -> Option<Vec<&str>> {
                v.as_array().map(|l| l.iter().filter_map(|w| w.as_str()).collect())
            }
            assert_eq!(words(&c["image_fields"]).unwrap_or_default(), t.image_fields, "{name}");
            let writes = match t.writes {
                BuiltinWrites::No => ("no", None, None),
                BuiltinWrites::Yes => ("yes", None, None),
                BuiltinWrites::ByAction { writes, reads } => ("by_action", Some(writes.to_vec()), reads.map(<[&str]>::to_vec)),
            };
            assert_eq!((c["writes"].as_str().unwrap_or("no"), words(&c["writes_when_action"]), words(&c["reads_when_action"])), writes, "{name}");
        }
    }
}
