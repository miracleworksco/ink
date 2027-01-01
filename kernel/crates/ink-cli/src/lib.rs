use ink::eval::eval_points_many_par;
use ink::lang::command::{Args, Command, Records, Run, bounds, extend, inexact_fields, json_arg, json_v3, measured, n, parse_points, sources_json, to_compact, to_pretty, v3};
use ink::lang::{Attrs, Item, Reach, Registry, Value, Xf};
use ink::mesh::{self, Mesh};
use ink::query::{self, max_extent};
use ink::rigid::Rigid;
use ink::tape::Tape;
use ink::view::ModelView;
use ink::{InkError, V3, export, render};
use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

mod builtin;
mod cli;
mod help;
mod mcp;
mod plugin;
pub mod spelling;
pub mod winpath;
pub use builtin::{BuiltinTool, BuiltinWrites, builtin_tool, builtins};
pub use cli::doctor::{SelfTest, set_self_test};
pub use cli::plugins::set_plugin_hints;
pub use cli::shop::{run_bench, store as shop_store};
pub use cli::stage::readiness::{Evidence, Making, Probe, ScrewPullLimit, ScrewPullOpen, set_readiness_probe, set_screw_pull_hook};
use cli::*;
pub(crate) use help::option;
pub use help::{COMMANDS, MODEL_OPTIONS, NO_FILE, OPTION_HELP, commands, no_file, words};
use help::{check, help_asked, usage, usage_of};
pub use ink::lang::brake::is_finding as is_brake_finding;
pub use mcp::registry::{ActionSpec, option_names, set_action_specs, set_output_formats};
pub use mcp::{REFUSED, STOPPED};
pub use plugin::give_default_ink_path;

pub mod meshes {
    pub use crate::cli::queries::{
        Budget, MeshHow, Meshed, Plan, Playback, Quality, REPORTED, SEEN, drawn, glb_attrs, left_out_json, looks, make_meshes, paint_tapes, plan_meshes, reported, tape_of,
    };
    pub use crate::cli::session::{CliView, Session, union_bounds};
}

static DISTRIBUTION: std::sync::OnceLock<(&'static Registry, &'static str, &'static str, Option<Plug>)> = std::sync::OnceLock::new();

pub use cli::require::{Coverage, Plug, Solvers, interrupted_requirements};

pub(crate) fn solvers() -> Option<Plug> {
    DISTRIBUTION.get().and_then(|d| d.3)
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn version() -> String {
    let kernel = format!("ink {VERSION}");
    match DISTRIBUTION.get().map(|d| d.2) {
        Some(own) if own != kernel => format!("{own} (kernel {kernel})"),
        _ => kernel,
    }
}

/// The language's reference: here, not in `ink`, whose `code()` keys cached answers and would change with its text.
pub const SPEC: &str = include_str!("../../../docs/IR.md");

pub fn registry() -> &'static Registry {
    DISTRIBUTION.get().map_or_else(ink::registry, |d| d.0)
}

pub fn reference() -> &'static str {
    DISTRIBUTION.get().map_or(SPEC, |d| d.1)
}

pub fn main(reg: &'static Registry, spec: &'static str, version: &'static str, solvers: Option<Plug>) {
    main_with_builtins(reg, spec, version, solvers, &[])
}

/// `main`, with tools built into this binary (`BuiltinTool`): `ink NAME ARGS...` runs one
/// in-process, ahead of any external plugin of that name. Call it on the process's first thread,
/// before it starts another: a built-in tool is told it runs as `ink NAME` (`INK_PLUGIN_COMMAND`)
/// and given the catalog this `ink` finds (`INK_PATH`), as an external plugin's executable is.
pub fn main_with_builtins(reg: &'static Registry, spec: &'static str, version: &'static str, solvers: Option<Plug>, builtins: &'static [BuiltinTool]) {
    DISTRIBUTION.set((reg, spec, version, solvers)).ok();
    builtin::set(builtins);
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(t) = args.first().and_then(|c| builtin_tool(c)) {
        // SAFETY: the process's first thread, before it starts another (this function's contract).
        unsafe {
            std::env::set_var("INK_PLUGIN_COMMAND", t.name);
            plugin::give_default_ink_path();
        }
    }
    if args.first().is_some_and(|c| c == "mcp") {
        std::process::exit(run(args));
    }
    // `ink mcp` runs on this thread so it blocks signals before any other thread starts.
    let worker = std::thread::Builder::new().stack_size(256 << 20).spawn(move || run_inner(args, true)).expect("spawn");
    std::process::exit(worker.join().unwrap_or(2));
}

pub fn run(raw: Vec<String>) -> i32 {
    run_inner(raw, false)
}

fn run_inner(raw: Vec<String>, standalone: bool) -> i32 {
    let t0 = Instant::now();
    if raw == ["--version"] {
        out(&format!("{}\n", version()));
        return 0;
    }
    // Check only the supplied snapshot. Never evaluate it or fetch missing parts.
    if raw == ["--project-imports"] {
        let (Ok(root), Ok(files)) = (std::env::current_dir(), serde_json::from_reader(std::io::stdin().lock())) else { return 2 };
        out(&json!({"problem": ink::lang::project_import_problem(&root, &files)}).to_string());
        return 0;
    }
    if raw.first().is_some_and(|c| c == "capabilities") {
        return cli::capabilities::run(&raw[1..]);
    }
    if raw.first().is_some_and(|c| c == "shop") {
        return cli::shop::main(&raw[1..]);
    }
    if raw.first().is_some_and(|c| c == "plugins") {
        return cli::plugins::main(&raw[1..]);
    }
    if let Some(t) = raw.first().and_then(|c| builtin_tool(c)) {
        return builtin::run(t, &raw[1..]);
    }
    if let Some((p, c)) = raw.first().and_then(|c| plugin::command(c)) {
        return plugin::run(p, c, &raw[1..]);
    }
    let a = Args::parse(&help::spelled(registry(), raw));
    let a = help_asked(registry(), &a).unwrap_or(a);
    if a.cmd == mcp::WORKER {
        return mcp::worker::serve();
    }
    if a.cmd == "mcp" {
        return match check(registry(), &a) {
            Ok(()) => mcp::serve(&a),
            Err(e) => fail(e, &a),
        };
    }
    if a.cmd == "interfere" || a.cmd == "check" && a.get("stage").is_some() {
        watched::begin(&a.cmd);
    }
    if standalone && matches!(a.cmd.as_str(), "check" | "require" | "mass" | "inspect" | "render") {
        ink::lang::single_command(matches!(a.cmd.as_str(), "check" | "require") && a.get("load").is_none());
    }
    let (text, code) = respond(&a, t0, standalone);
    out(&text);
    code
}

/// What `ink` prints for `a` (any command but `mcp` and those `run` answers before it), and its exit code:
/// a process of its own, or `ink mcp`'s worker answering one call after another.
pub(crate) fn answered(a: &Args, t0: Instant) -> (String, i32) {
    respond(a, t0, false)
}

fn respond(a: &Args, t0: Instant, standalone: bool) -> (String, i32) {
    respond_with(a, t0, standalone, None)
}

fn respond_with(a: &Args, t0: Instant, standalone: bool, local: Option<&(dyn Fn() -> bool + Sync)>) -> (String, i32) {
    let request = stage::Request::new(a);
    let mut clean;
    let a = if request.supported() && a.get("require-proven").is_some() {
        if a.get("require-proven") != Some("true") {
            return (failed(InkError::msg("--require-proven takes no value"), a), 1);
        }
        clean = Args { cmd: a.cmd.clone(), file: a.file.clone(), extra: a.extra.clone(), opts: a.opts.clone() };
        clean.opts.remove("require-proven");
        &clean
    } else {
        a
    };
    if a.cmd == "check" && a.get("stage").is_some() {
        return cli::stage::answer(a, t0, standalone, request);
    }
    if let Err(e) = check(registry(), a) {
        return (failed(e, a), 1);
    }
    if let Some(stop) = local {
        return answer(a, t0, stop, &request);
    }
    let text = match a.cmd.as_str() {
        "help" | "--help" | "-h" => Some(a.file.as_deref().map_or_else(|| Ok(usage()), usage_of).map(|mut t| {
            t.push_str(match a.file.as_deref() {
                Some("interfere") => "\nExit 0 for passed, 3 for failed or incomplete, 1 for errors.\n",
                Some("require" | "print-check") => "\nExit 0 for passed or passed_on_estimates, 3 for failed or incomplete, 1 for errors. --require-proven: an estimate is no yes.\n",
                Some("check") => {
                    "\nWith --stage proof, --cable-clearance, --brake-profile or --die-opening: exit 0 for passed or passed_on_estimates, 3 for failed or incomplete, 1 for errors. --require-proven: an estimate is no yes, and any check exits so.\n"
                }
                Some("inspect" | "parts") => "\n--require-proven  Exit 0 for passed, 3 for failed or incomplete, 1 for errors. See ink help proof.\n",
                _ => "",
            });
            (t, 0)
        })),
        "std" => Some(std_lib(a).map(|t| (t, 0))),
        "spec" => Some(spec(a).map(|t| (t, 0))),
        "doctor" => Some(cmd_doctor(a)),
        _ => None,
    };
    if let Some(res) = text {
        return match res {
            // Words, given as JSON where it is asked for.
            Ok((text, code)) if a.cmd != "doctor" && a.get("json").is_some() => (format!("{}\n", format_json(&json!({"ok": true, "text": text}), a)), code),
            Ok((text, code)) => (text, code),
            Err(e) => (failed(e, a), 1),
        };
    }
    let timeout = match a.timeout() {
        Ok(t) => t,
        Err(e) => return (failed(e, a), 1),
    };
    ink::stop::alone();
    set_deadline(timeout);
    if standalone
        && a.cmd == "check"
        && a.opts.is_empty()
        && a.extra.is_empty()
        && let Some(dir) = std::env::var_os("INK_CHECK_SESSION")
    {
        return automatic(a, t0, &request, Path::new(&dir));
    }
    answer(a, t0, &ink::stop::reached, &request)
}

/// The engine only asks for the file's own scalar and geometric requirements.
pub fn quick_requirement(own: bool, kind: Option<&str>) -> bool {
    own && matches!(kind, Some("value" | "pair"))
}

/// Plain check with an optional second answer for the caller. Publishing the
/// first report atomically leaves stdout for the requirements. With no
/// applicable requirements (or an older CLI) stdout is the check as usual.
fn automatic(a: &Args, start: Instant, request: &stage::Request, dir: &Path) -> (String, i32) {
    let mut s = match session(registry(), a) {
        Ok(s) => s,
        Err(e) => return (failed(e, a), 1),
    };
    let claims = s.doc.asserts.iter().any(s.doc.asked_of_file()).then(|| s.claims_snapshot());
    let checked = match ask(&mut s, a) {
        Ok(v) => v,
        Err(e) => return (failed(e, a), 1),
    };
    drop(s);
    let code = status(&checked);
    let report = publish(checked, a, start.elapsed().as_secs_f64() * 1e3, request);
    let names: Vec<_> = report["requirements"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| quick_requirement(r["own"] == true, r["kind"].as_str()))
        .filter_map(|r| r["name"].as_str().map(str::to_owned))
        .collect();
    let exit = request.exit(&report, code);
    if exit != 0 || names.is_empty() || report["stopped"] == true {
        return (to_compact(&report), exit);
    }
    let Some(claims) = claims else { return (to_compact(&report), exit) };
    let save = || -> std::io::Result<()> {
        let tmp = dir.join("writing");
        use std::io::Write;
        std::fs::File::create_new(&tmp)?.write_all(to_compact(&report).as_bytes())?;
        std::fs::rename(tmp, dir.join("checked"))
    };
    if save().is_err() {
        return (to_compact(&report), exit);
    }
    drop(report);
    let args = Args { cmd: "require".into(), file: a.file.clone(), opts: HashMap::from([("name".into(), names)]), extra: vec![] };
    let mut inputs = J::Null;
    let now = Instant::now();
    let result = claims().and_then(|v| scoped(v, &args)).and_then(|v| require::require_with_budget(v, &args, &mut inputs, Some(10.)));
    finish_answer(&args, now, &stage::Request::new(&args), result, inputs)
}

/// Every search ends `timeout` seconds from now, or when the caller's own time does if that is sooner.
pub fn set_deadline(timeout: Option<f64>) {
    let env_deadline = ink::lang::command::limit();
    let flag_deadline = timeout.map(|s| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()) + s);
    if let Some(at) = flag_deadline {
        ink::lang::command::set_limit(at);
    }
    // One already past is still a limit: 0 is none.
    let stop_at = match (env_deadline.map(|d| (d - ANSWER_S).max(f64::MIN_POSITIVE)), flag_deadline) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    if let Some(at) = stop_at {
        ink::stop::at(at);
    }
}

/// Writes `text` to stdout. A reader that has gone (`ink ... | head`) stops writing quietly, keeping the
/// caller's exit code. Any other write error is printed on stderr and exits 1.
pub(crate) fn out(text: &str) {
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    match stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        Err(e) => {
            eprintln!("ink: cannot write the answer: {e}");
            std::process::exit(1);
        }
    }
}

/// A command that is asked for no verdict answers for what it can, and says so where that is not all of it.
fn status(v: &J) -> i32 {
    if v["not_available"].is_array() { NOT_PASSED } else { 0 }
}

/// Exit code of a proof that failed or is incomplete (`stage::Request::exit`), and where some of the targets are not
/// available; 1 is an error, 0 all answered.
pub const NOT_PASSED: i32 = 3;

fn answer(a: &Args, t0: Instant, stop: &(dyn Fn() -> bool + Sync), request: &stage::Request) -> (String, i32) {
    // Projection is presentation only. Evaluate claims using every evidence field.
    let mut unprojected;
    let model = if a.cmd == "require" && a.get("keys").is_some() {
        unprojected = Args { cmd: a.cmd.clone(), file: a.file.clone(), extra: a.extra.clone(), opts: a.opts.clone() };
        unprojected.opts.remove("keys");
        &unprojected
    } else {
        a
    };
    // A broken alternate input still belongs to the check. Return its identity
    // with the error so an editor can retry when that file is repaired.
    let mut inputs = J::Null;
    let answer = match words(registry(), &a.cmd) {
        Some(Command { run: Run::Words { run, .. }, .. }) => run(registry(), a, stop),
        _ if model.cmd == "require" => session(registry(), model).and_then(|s| cmd_require(s, model, &mut inputs)),
        _ => dispatch(registry(), model),
    };
    finish_answer(a, t0, request, answer, inputs)
}

fn finish_answer(a: &Args, t0: Instant, request: &stage::Request, answer: Result<J, InkError>, inputs: J) -> (String, i32) {
    let finish = |v: J, interactive| {
        let mut v = publish(v, a, t0.elapsed().as_secs_f64() * 1e3, request);
        if a.cmd == "require"
            && a.get("keys").is_some()
            && let J::Array(rows) = v["requirements"].take()
        {
            match Records::new(a).picked(rows, &["name"], &[]) {
                Ok(rows) => v["requirements"] = J::Array(rows),
                Err(e) => return (failed(e, a), 1),
            }
        }
        let code = request.exit(&v, interactive);
        // Under MCP the child carries both the human text and machine evidence.
        if let Some(text) = v["plain"].as_str()
            && !(a.cmd == "require" && ink::progress::reporting())
        {
            // Keep redirected legacy --plain streams byte-compatible.
            if request.supported() && (a.get("require-proven").is_some() || std::io::IsTerminal::is_terminal(&std::io::stderr())) {
                eprintln!("verdict {}  blockers {}", v["verdict"], v["blockers"]);
            }
            return (text.to_owned(), code);
        }
        (format!("{}\n", format_json(&v, a)), code)
    };
    match answer {
        Ok(v) => {
            let code = status(&v);
            finish(v, code)
        }
        Err(e) if e.open == Some(ink::lang::Open::Stopped) => {
            let mut v = json!({"stopped": true, "reason": e.message});
            if a.cmd == "require" {
                extend(&mut v, json!({"requirements": [], "all_yes": false}));
                extend(&mut v, inputs);
            } else if a.cmd == "interfere" {
                extend(&mut v, json!({"pairs": [], "planning_incomplete": true}));
            }
            if a.cmd == "require" && a.get("plain").is_some() {
                let mut text = format!("{}\n", e.message);
                for row in v["requirements"].as_array().into_iter().flatten().filter(|row| row["verdict"] == "no") {
                    let name = row["name"].as_str().unwrap_or("requirement");
                    let why = row["detail"].as_str().or_else(|| row["notes"][0].as_str()).unwrap_or("failed");
                    text += &format!("no  {name}  {why}\n");
                }
                v["plain"] = json!(text);
            }
            finish(v, 0)
        }
        Err(e) if a.cmd == "require" && a.get("plain").is_some() && !ink::progress::reporting() => {
            let caller = e.called_from.iter().find(|(_, file, ..)| file != "std").filter(|_| e.file == "std");
            eprintln!(
                "{}",
                match caller {
                    Some((f, file, line, _)) => format!("{file}:{line}: in ({f} ...): {}", e.message),
                    None if e.line > 0 => format!("{}:{}: {}", e.file, e.line, e.message),
                    None => e.message,
                }
            );
            if let Some(hint) = e.hint {
                eprintln!("  {hint}");
            }
            (String::new(), 1)
        }
        Err(e) => (failed_with(e, a, inputs), 1),
    }
}

pub fn answered_here(argv: &[String]) -> bool {
    let a = Args::parse(argv);
    matches!(words(registry(), &a.cmd), Some(Command { run: Run::Words { here, .. }, .. }) if here(&a))
}

pub fn printed(argv: &[String], stop: &(dyn Fn() -> bool + Sync)) -> (String, bool) {
    let t0 = Instant::now();
    let a = Args::parse(argv);
    let (text, code) = respond_with(&a, t0, false, Some(stop));
    (text, code != 1)
}

/// Searches stop this long before the limit: answering took 0.7–0.95 s on a 4-param
/// clearance (6 threads, Ryzen AI MAX+ 395).
const ANSWER_S: f64 = 3.0;

fn format_json(v: &J, a: &Args) -> String {
    match a.get("compact") {
        Some(_) => to_compact(v),
        None => to_pretty(v),
    }
}

pub(crate) fn round_ms(ms: f64) -> J {
    n((ms * 10.0).round() / 10.0)
}

fn publish(mut v: J, a: &Args, ms: f64, request: &stage::Request) -> J {
    if let J::Object(m) = &mut v {
        let mut out = serde_json::Map::new();
        out.insert("ok".into(), json!(true));
        out.append(m);
        if ink::stop::reached() {
            out.insert("stopped".into(), json!(true));
            out.insert("stopped_why".into(), json!(ink::stop::why()));
        }
        // Includes a stop while loading, a late deadline, and MCP's partial progress log.
        if a.cmd == "interfere" && out.get("stopped") == Some(&J::Bool(true)) {
            out.insert("all_pairs_proven_clear".into(), json!(false));
        }
        // Run and older clients count the rows. Use the same stopped
        // rows as a cooperative return for every known open question.
        if a.cmd == "require" && out.get("stopped") == Some(&J::Bool(true)) {
            if let Some(J::Array(open)) = out.get("unfinished_requirements").cloned()
                && let Some(J::Array(rows)) = out.get_mut("requirements")
            {
                rows.extend(open.into_iter().map(|name| json!({"name":name,"verdict":"stopped","proven":false})));
            }
            let left = out.get("counts").and_then(|c| c["stopped"].as_u64()).unwrap_or_default();
            if left > 0
                && let Some(J::String(text)) = out.get_mut("plain")
            {
                text.push_str(&format!("{left} unfinished requirement{}\n", if left == 1 { "" } else { "s" }));
            }
        }
        out.insert("ms".into(), round_ms(ms));
        v = J::Object(out);
    }
    request.reconcile(a, &mut v);
    v
}

fn fail(e: InkError, a: &Args) -> i32 {
    out(&failed(e, a));
    1
}

fn failed(e: InkError, a: &Args) -> String {
    failed_with(e, a, J::Null)
}

fn failed_with(e: InkError, a: &Args, inputs: J) -> String {
    let mut v = json!({"ok": false, "error": e.to_json()});
    extend(&mut v, inputs);
    if ink::stop::reached() {
        (v["stopped"], v["stopped_why"]) = (json!(true), json!(ink::stop::why()));
    }
    stage::Request::new(a).reconcile(a, &mut v);
    format!("{}\n", format_json(&v, a))
}

fn dispatch(reg: &'static Registry, a: &Args) -> Result<J, InkError> {
    ask(&mut session(reg, a)?, a)
}

/// What `ink interfere FILE OPTIONS...` prints, for a tool built on this kernel: its verdict is the whole answer to whether
/// parts clash, and no one else gives one. The file is loaded in the language `reg`.
pub fn interfere(reg: &'static Registry, words: &[String]) -> Result<J, InkError> {
    let t0 = Instant::now();
    let a = Args::parse(&[&["interfere".to_owned()], words].concat());
    check(reg, &a)?;
    set_deadline(a.timeout()?);
    let v = cmd_interfere(&mut session(reg, &a)?, &a)?;
    Ok(publish(v, &a, t0.elapsed().as_secs_f64() * 1e3, &stage::Request::new(&a)))
}

/// What `ink CMD FILE ...` answers of a model already loaded, before the fields every answer shares: how a tool built
/// on this kernel asks one of its commands without loading the file again.
pub fn ask(s: &mut Session, a: &Args) -> Result<J, InkError> {
    s.refused.clear();
    let mut out = match s.doc.registry.command(&a.cmd) {
        Some(Command { run: Run::Model(run), .. }) => return run(s, a).map(|out| say_refused(s, out)),
        _ => run_command(s, a)?,
    };
    let mut items: Vec<Item> = match a.cmd.as_str() {
        "eval" | "bounds" | "slice" | "mesh" | "components" | "render" | "print-check" | "ray" | "mass" | "describe" => ink::lang::command::items(s, a).unwrap_or_default(),
        "distance" => distance_targets(a)?.iter().filter_map(|t| s.doc.items(t).ok()).flatten().collect(),
        _ => vec![],
    };
    items.retain(|it| !s.refused.iter().any(|(who, _)| *who == it.label));
    let mut roots = s.doc.placed_reads(&items);
    for it in &items {
        roots.extend(attrs_read(a, &it.attrs).into_iter().map(|f| s.doc.place(f, it)));
    }
    let mut seen = std::collections::HashSet::new();
    roots.retain(|&f| seen.insert(f) && s.doc.unmeasured(&[f]).is_empty());
    ink::lang::command::inexact_reads(s, &mut out, &roots);
    Ok(say_refused(s, out))
}

/// The answer, and each target it could not be asked of (`CliView::available`) with why.
fn say_refused(s: &Session, mut out: J) -> J {
    if !s.refused.is_empty() && out.is_object() {
        let said = |(who, e): &(String, InkError)| {
            let mut one = json!({"target": who, "reason": e.message});
            if e.line > 0 {
                one["at"] = json!(format!("{}:{}", e.file, e.line));
            }
            one
        };
        out["not_available"] = s.refused.iter().map(said).collect();
    }
    out
}

/// The attributes the answer of `a` works out of a target, beside its shape and place.
pub(crate) fn attrs_asked(a: &Args, attrs: &Attrs) -> Vec<u32> {
    let r = Records::new(a);
    let look = |stl: bool| if stl { vec![] } else { ink::lang::look::Look::of(attrs).channels().into_iter().flatten().collect() };
    match a.cmd.as_str() {
        "eval" => attrs_read(a, attrs)
            .into_iter()
            .filter(|_| r.names("attrs"))
            .filter(|&f| attrs.iter().any(|(k, v)| matches!(v, Value::Field(g, _) if *g == f) && (r.names(&format!("attrs.{k}")) || r.names_exactly("attrs"))))
            .collect(),
        "render" => look(false),
        "mesh" => look(a.opts.get("out").is_some_and(|o| o.iter().all(|o| o.ends_with(".stl")))),
        _ => attrs_read(a, attrs),
    }
}

fn attrs_read(a: &Args, attrs: &Attrs) -> Vec<u32> {
    let names: Vec<&str> = match a.cmd.as_str() {
        "eval" if Records::new(a).wants("attrs") => attrs.iter().map(|(k, _)| k.as_str()).collect(),
        "mass" => match a.get("density") {
            Some(v) if ink::lang::materials::density_option(v).is_some() => vec![],
            v => vec![v.unwrap_or("density")],
        },
        _ => vec![],
    };
    fn fields(v: &Value, out: &mut Vec<u32>) {
        match v {
            Value::Field(f, _) => out.push(*f),
            Value::Vec(items) => items.iter().for_each(|x| fields(x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    attrs.iter().filter(|(k, _)| names.contains(&k.as_str())).for_each(|(_, v)| fields(v, &mut out));
    out
}

fn run_command(s: &mut Session, a: &Args) -> Result<J, InkError> {
    match a.cmd.as_str() {
        "check" => cmd_check(s, a),
        "inspect" => cli::inspect::run(s, a),
        "describe" => cmd_describe(s, a),
        "eval" => cmd_eval(s, a),
        "bounds" => cmd_bounds(s, a),
        "slice" => cmd_slice(s, a),
        "mesh" => cmd_mesh(s, a),
        "components" => cmd_components(s, a),
        "interfere" => cmd_interfere(s, a),
        "render" => cmd_render(s, a),
        "print-check" => cmd_print_check(s, a),
        "ray" => cmd_ray(s, a),
        "mass" => cmd_mass(s, a),
        "distance" => cmd_distance(s, a),
        other => Err(InkError {
            hint: Some(format!("commands: {}", commands(s.doc.registry).iter().map(|(c, _)| *c).collect::<Vec<_>>().join(" "))),
            ..InkError::msg(format!("unknown command '{other}'"))
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink::lang::command::Opt;
    use ink::lang::{Form, Package, Reader};
    use ink::sexp::Sexp;

    #[test]
    fn stopped_progress_cannot_publish_a_clear_interference_result() {
        let a = Args::parse(&["interfere".into(), "model.ink".into()]);
        let partial = json!({"stopped": true, "all_pairs_proven_clear": true, "pairs": [{"status":"holds", "accuracy":0.05}]});
        let answer = publish(partial, &a, 1.0, &stage::Request::new(&a));
        assert!(answer["ok"] == true && answer["all_pairs_proven_clear"] == false);
    }

    #[test]
    fn a_stopped_search_keeps_the_sources_it_read() {
        let a = Args::parse(&["require".into(), "model.ink".into()]);
        let inputs = json!({"sources": "0123456789abcdef0123456789abcdef"});
        let (text, code) = finish_answer(&a, Instant::now(), &stage::Request::new(&a), Err(InkError::time_limit("case")), inputs.clone());
        let answer: J = serde_json::from_str(&text).unwrap();
        assert_eq!(code, 3);
        assert_eq!(answer["sources"], inputs["sources"]);
        assert_eq!(answer["stopped"], true);
    }

    #[test]
    fn a_stopped_run_lists_unfinished_requirements_and_the_failing_case() {
        let answer = |plain| {
            let mut a = Args::parse(&["require".into(), "model.ink".into()]);
            if plain {
                a.opts.insert("plain".into(), vec!["true".into()]);
            }
            let inputs = json!({"counts":{"no":1,"stopped":2}, "all_proven":false, "unfinished_requirements":["a","b"],
                "requirements":[{"name":"bad","verdict":"no","detail":r#"case {"p":1.0}, t = 2, value 3"#,"witness_on_inputs":false}]});
            let (text, code) = finish_answer(&a, Instant::now(), &stage::Request::new(&a), Err(InkError::time_limit("case")), inputs);
            assert_eq!(code, 3);
            text
        };
        let report: J = serde_json::from_str(&answer(false)).unwrap();
        assert_eq!(report["verdict"], "failed");
        assert_eq!(report["requirements"].as_array().unwrap().iter().filter(|r| r["verdict"] == "stopped").count(), 2);
        let a = Args::parse(&["check".into(), "model.ink".into(), "--stage".into(), "proof".into()]);
        let mut proof = json!({"stopped":true, "checks":{"requirements":report}});
        proof["checks"]["requirements"]["verdict"] = json!("stopped");
        stage::Request::new(&a).reconcile(&a, &mut proof);
        let blocker = proof["blockers"].as_array().unwrap().iter().find(|b| b["check"] == "requirements" && b["reason"] == "failed").unwrap();
        assert!(blocker["detail"].as_str().unwrap().contains(r#"case {"p":1.0}"#), "{blocker}");
        let plain = answer(true);
        assert!(plain.contains("2 unfinished requirements") && plain.contains(r#"case {"p":1.0}"#), "{plain}");
    }

    struct Echo;

    fn echo(s: &mut ModelView, a: &Args) -> Result<J, InkError> {
        Ok(json!({"word": a.get("word"), "has_b": s.doc.body("b").is_some(), "t": s.ctx.t}))
    }

    static ECHO: [Command; 1] =
        [Command { name: "echo", options: &[Opt::reads("word"), Opt::reads("quiet")], help: "say --word", tool: r#"says the word. {"word": "hi"}"#, run: Run::Model(echo) }];

    impl Package for Echo {
        fn name(&self) -> &'static str {
            "echo"
        }
        fn forms(&self) -> &'static [&'static str] {
            &[]
        }
        fn read(&self, _: &mut Reader, _: &Sexp, head: &str, _: &[Sexp]) -> Result<Arc<dyn Form>, InkError> {
            Err(InkError::msg(format!("echo reads no form '{head}'")))
        }
        fn commands(&self) -> &'static [Command] {
            &ECHO
        }
        fn check_command(&self, cmd: &str, a: &Args) -> Result<(), InkError> {
            if cmd == "echo" && a.flag("quiet")? && a.get("word").is_some() {
                return Err(InkError::msg("--quiet does not combine with --word"));
            }
            Ok(())
        }
        fn check(&self, _: &mut ModelView) -> serde_json::Map<String, J> {
            serde_json::Map::from_iter([("echo_checked".to_string(), json!(true))])
        }
    }

    static REGISTRY: Registry = Registry::new(&[&Echo]);

    #[test]
    fn a_package_command_is_dispatched_through_the_registry() {
        let dir = std::env::temp_dir().join(format!("ink-echo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("m.ink");
        std::fs::write(&file, "(import \"std\")\n(body b (shape (sphere 1)))\n").unwrap();
        let argv = |more: &[&str]| Args::parse(&["echo", &file.to_string_lossy()].iter().chain(more).map(|s| s.to_string()).collect::<Vec<_>>());
        let a = argv(&["--word", "hi", "--t", "0.5"]);
        check(&REGISTRY, &a).unwrap();
        assert_eq!(dispatch(&REGISTRY, &a).unwrap(), json!({"word": "hi", "has_b": true, "t": 0.5}));
        assert!(commands(&REGISTRY).contains(&("echo", &[Opt::reads("word"), Opt::reads("quiet")][..])));
        let typo = check(&REGISTRY, &argv(&["--wrod", "hi"])).unwrap_err();
        assert_eq!(typo.message, "unknown option --wrod for 'echo'");
        let bad = Args::parse(&["echo", &dir.join("missing.ink").to_string_lossy(), "--quiet", "--word", "hi"].map(String::from));
        check(&REGISTRY, &bad).unwrap();
        assert_eq!(dispatch(&REGISTRY, &bad).unwrap_err().message, "--quiet does not combine with --word");
        let checked = dispatch(&REGISTRY, &Args::parse(&["check".to_string(), file.to_string_lossy().to_string()])).unwrap();
        assert_eq!(checked["echo_checked"], json!(true), "{checked}");
        let absent = dispatch(registry(), &a).unwrap_err();
        assert_eq!(absent.message, "unknown command 'echo'");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
