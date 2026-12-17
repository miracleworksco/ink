//! `ink shop`: the user's Shop Profile, plain Markdown memory under a three-key frontmatter
//! (`name`, `altitude`, `capabilities`). `~/.ink/profiles/<id>.md` holds one profile each,
//! `~/.ink/active-profile` names the active one, a project's `.ink/shop.md` overrides it, and a
//! legacy `~/.ink/bench.json` migrates once into `profiles/default.md` (and stays as a backup).
//! The legacy `ink-bench` spelling uses this same command with its original options and replies.

pub mod store;

use serde_json::{Map, Value as J, json};
use std::env;
use std::path::Path;
use store::{ALTITUDES, Remember, SHOP_PRESETS, ShopProfile};

pub const USAGE: &str = "usage: ink shop [read|list|presets|init|use|remember] [words] [options]
The user's Shop Profile: Markdown memory in ~/.ink/profiles/<id>.md (active: ~/.ink/active-profile;
a project's .ink/shop.md overrides it). Notes are for future sessions, not this one.
  read [ID]                    the active profile (or ID) as Markdown
  list                         saved profiles, the active one marked *
  presets                      starter presets: home-maker, makerspace, frc-team, machine-shop
  init PRESET [--as ID] [--name NAME] [--force]   start a profile from a preset, made active
  use ID                       make a saved profile the active one
  remember NOTE... [--section SEC] [--add-capability CAP] [--remove-capability CAP] [--altitude adaptive|guided|direct] [--name NAME]
options: --profile ID|PATH (instead of the active one), --json (answer JSON)
";

pub const WRITES: [&str; 3] = ["remember", "init", "use"];
pub const READS: [&str; 3] = ["read", "list", "presets"];

/// One call: an action, its words, and its options by name (`section`, `add-capability`, ...).
#[derive(Default)]
struct Req {
    bench: bool,
    action: String,
    words: Vec<String>,
    opts: Map<String, J>,
}

impl Req {
    fn action(&self) -> &str {
        if self.bench && self.action == "show" { "read" } else { &self.action }
    }
    fn get(&self, k: &str) -> Option<String> {
        self.opts.get(k).and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.is_number().then(|| v.to_string())))
    }
    fn list(&self, k: &str) -> Vec<String> {
        let all: Vec<String> = match self.opts.get(k) {
            Some(J::Array(l)) => l.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
            _ => self.get(k).into_iter().collect(),
        };
        // The store splits commas too. Bench counted even an empty tag list as an edit.
        if self.bench {
            return all;
        }
        all.iter().flat_map(|v| v.split(',')).map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned).collect()
    }
}

const OPTIONS: [&str; 10] = ["profile", "section", "name", "altitude", "add-capability", "remove-capability", "as", "force", "json", "note"];

// Validate before accessing the store. Bench distinguishes usage errors (2) from failed operations (1).
fn validate(r: &Req) -> Result<(), String> {
    if let Some(k) = r.opts.keys().find(|k| !OPTIONS.contains(&k.as_str())) {
        return Err(format!("unknown option --{k} for 'shop'; it takes --{}", OPTIONS.join(" --")));
    }
    let n = r.words.len();
    let arity = match r.action() {
        "read" => n <= 1,
        "list" | "presets" => n == 0,
        "init" | "use" => n == 1,
        "remember" => true,
        other if r.bench => return Err(format!("unknown action {other:?}; expected one of: read, show, list, presets, init, use, remember, help")),
        other => return Err(format!("unknown action '{other}' for 'shop'; one of: {}, {}", READS.join(", "), WRITES.join(", "))),
    };
    if !arity && r.bench {
        let takes = if matches!(r.action(), "init" | "use") { "exactly one id" } else { "no more words" };
        return Err(format!("{} takes {takes}; got {:?}", r.action, r.words));
    }
    if !arity {
        return Err(format!("ink shop {} takes {}, given {:?}", r.action, if n == 0 { "one id" } else { "fewer words" }, r.words));
    }
    if r.bench && r.action != "remember" && ["section", "altitude", "add-capability", "remove-capability"].iter().any(|k| r.opts.contains_key(*k)) {
        return Err(format!("{} takes none of --section, --altitude, --add-capability, --remove-capability", r.action));
    }
    Ok(())
}

/// Execute one validated command for both CLI spellings and MCP.
fn run(r: &Req, cwd: Option<&Path>) -> Result<(J, String), String> {
    let command = if r.bench { "bench" } else { "shop" };
    let saved = |p: &ShopProfile, verb: &str| {
        let path = p.path.as_ref().map_or_else(String::new, |x| x.display().to_string());
        if r.bench {
            let verb = if r.action == "use" { "Active profile is now" } else { verb };
            return (json!({"action": r.action, "profile": p.to_json(), "files": {"profile": path}}), format!("{verb} {} ({path}). Applies to future sessions.", p.id));
        }
        let text = format!("{verb} shop profile '{}' ({path}). The file is updated for future sessions; this session's context is unchanged.", p.id);
        (json!({"action": r.action, "profile": p.id, "path": path, "saved": true}), text)
    };
    let explicit = r.words.first().filter(|_| r.action() == "read").cloned().or(r.get("profile"));
    match r.action() {
        "read" => {
            let p = store::load_active_shop_profile(explicit.as_deref(), cwd)?;
            let text = match p.is_empty() {
                true => {
                    let id = if r.bench { p.id.clone() } else { format!("'{}'", p.id) };
                    format!("No shop profile yet ({id}). Start one: ink {command} presets, then ink {command} init <preset>; or ink {command} remember <note>.")
                }
                false => store::render_shop_markdown(&p).trim_end().to_owned(),
            };
            Ok((json!({"action": r.action, "exists": p.path.as_ref().is_some_and(|x| x.exists()), "profile": p.to_json()}), text))
        }
        "list" => {
            let (all, active) = (store::list_shop_profiles()?, store::active_profile_id());
            let rows: Vec<String> = all
                .iter()
                .map(|p| format!("{} {:<14} {} · {} · [{}]", if Some(&p.id) == active.as_ref() { "*" } else { " " }, p.id, p.name, p.altitude, p.capabilities.join(", ")))
                .collect();
            let text = if rows.is_empty() { format!("No saved profiles yet: ink {command} init <preset>, or ink {command} remember <note>.") } else { rows.join("\n") };
            let profiles: Vec<J> = all.iter().map(|p| json!({"id": p.id, "name": p.name, "altitude": p.altitude, "capabilities": p.capabilities, "path": p.path})).collect();
            let mut doc = json!({"action": "list", "active": active});
            if r.bench {
                doc["count"] = json!(profiles.len());
            }
            doc["profiles"] = J::Array(profiles);
            Ok((doc, text))
        }
        "presets" => {
            let all: Vec<ShopProfile> = SHOP_PRESETS.iter().map(|p| p.profile()).collect();
            let rows: Vec<String> = all.iter().map(|p| format!("{:<13} {} · {} · [{}]", p.id, p.name, p.altitude, p.capabilities.join(", "))).collect();
            Ok((
                json!({"action": "presets", "presets": all.iter().map(ShopProfile::to_json).collect::<Vec<_>>()}),
                format!("{}\n\nStart one: ink {command} init <preset> [--as <id>]", rows.join("\n")),
            ))
        }
        "init" => {
            let force = r.opts.get("force").is_some_and(|f| f != &json!(false));
            Ok(saved(&store::init_profile_from_preset(&r.words[0], r.get("as").as_deref(), r.get("name").as_deref(), force)?, "Saved and activated"))
        }
        "use" => Ok(saved(&store::set_active_profile(&r.words[0])?, "Activated")),
        "remember" => {
            let note = Some(r.words.join(" ")).filter(|n| !n.trim().is_empty()).or(r.get("note"));
            let (section, name, altitude) = (r.get("section"), r.get("name"), r.get("altitude"));
            let m = Remember { note, section, name, altitude, add_capabilities: r.list("add-capability"), remove_capabilities: r.list("remove-capability") };
            Ok(saved(&store::remember_in_profile(explicit.as_deref(), cwd, &m)?, "Remembered in"))
        }
        _ => unreachable!("validated action"),
    }
}

/// `ink shop ...` on the command line.
pub fn main(args: &[String]) -> i32 {
    cli(args, USAGE, None)
}

/// Compatibility entry point for distributions that ship `ink-bench`. Its package
/// supplies the original help and version, independent of the kernel version.
pub fn run_bench(args: &[String], usage: &str, version: &str) -> i32 {
    cli(args, usage, Some(version))
}

fn cli(args: &[String], usage: &str, bench_version: Option<&str>) -> i32 {
    let bench = bench_version.is_some();
    let mut r = Req { bench, ..Req::default() };
    let output = |text: &str| if bench { print!("{text}") } else { crate::out(text) };
    // Even errors before a trailing --json have a JSON reply in bench.
    let fail = |e: String, code: i32, as_json: bool| {
        if bench {
            if args.iter().any(|a| a == "--json" || a.starts_with("--json=")) {
                println!("{}", json!({"command": "bench", "passed": false, "error": e, "exit_code": code}));
            } else {
                eprintln!("error: {e}");
            }
            return code;
        }
        if as_json {
            crate::out(&format!("{}\n", json!({"ok": false, "error": {"message": e}})));
        } else {
            eprintln!("ink shop: {e}");
        }
        1
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if let Some(version) = bench_version.filter(|_| matches!(a.as_str(), "-V" | "--version")) {
            println!("ink-bench {version}");
            return 0;
        }
        if matches!(a.as_str(), "-h" | "--help") || (a == "help" && r.action.is_empty()) {
            r.action = "help".into();
            if bench {
                break;
            }
            continue;
        }
        match a.strip_prefix("--").map(|f| f.split_once('=').map_or((f, None), |(k, v)| (k, Some(v)))) {
            Some(("help", _)) if !bench => r.action = "help".into(),
            Some((k @ ("force" | "json"), None)) => _ = r.opts.insert(k.into(), json!(true)),
            Some((key, inline)) => {
                let k = if bench && key == "bench" { "profile" } else { key };
                if bench && (!OPTIONS.contains(&k) || matches!(k, "force" | "json" | "note")) {
                    let msg = if inline.is_some() { format!("--{key} takes no value, got {a:?}") } else { format!("unexpected option {a:?}") };
                    return fail(msg, 2, false);
                }
                let value = inline.or_else(|| it.next().map(String::as_str));
                let Some(v) = value.filter(|v| !bench || (!v.is_empty() && !v.starts_with("--"))) else {
                    return fail(format!("--{key} {} a value", if bench { "requires" } else { "needs" }), 2, false);
                };
                match r.opts.get_mut(k) {
                    Some(prev) if bench && !matches!(k, "add-capability" | "remove-capability") => *prev = json!(v),
                    Some(J::Array(l)) => l.push(json!(v)),
                    Some(prev) => *prev = json!([prev.clone(), v]),
                    None => _ = r.opts.insert(k.into(), json!(v)),
                }
            }
            None if bench && a.starts_with('-') && a.len() > 1 => return fail(format!("unexpected option {a:?}"), 2, false),
            None if r.action.is_empty() => r.action = a.clone(),
            None => r.words.push(a.clone()),
        }
    }
    if matches!(r.action.as_str(), "help" | "") {
        output(usage);
        return 0;
    }
    let as_json = r.opts.remove("json").is_some();
    for k in ["profile", "section", "name", "altitude", "as"] {
        if let Some(J::Array(_)) = r.opts.get(k) {
            return fail(format!("--{k} takes one value"), 2, as_json);
        }
    }
    if let Err(e) = validate(&r) {
        return fail(e, 2, as_json);
    }
    match run(&r, env::current_dir().ok().as_deref()) {
        Ok((mut v, text)) => {
            if as_json {
                let mut out = if bench { json!({"command": "bench", "passed": true}) } else { json!({"ok": true}) };
                out.as_object_mut().unwrap().append(v.as_object_mut().unwrap());
                output(&format!("{out:#}\n"));
            } else {
                output(&format!("{text}\n"));
            }
            0
        }
        Err(e) => fail(e, 1, as_json),
    }
}

/// The `ink`/`ink_write` tools' `{"command": "shop", "query": "ACTION WORDS", "options": {...}}`,
/// action also as `options.action`; `write` is which tool was called (None: a typed shop tool).
pub fn mcp(args: &J, write: Option<bool>) -> Result<String, String> {
    let mut opts = args["options"].as_object().cloned().unwrap_or_default();
    let mut words: Vec<String> = args["query"].as_str().unwrap_or("").split_whitespace().map(str::to_owned).collect();
    let action = match opts.remove("action") {
        Some(J::String(a)) => a,
        Some(v) => return Err(format!("options.action is one of {}, {}; got {v}", READS.join(", "), WRITES.join(", "))),
        None if words.is_empty() => "read".into(),
        None => words.remove(0),
    };
    let writes = WRITES.contains(&action.as_str());
    match (writes, write) {
        (true, Some(false)) => return Err(format!("ink shop {action} writes a file here: call the `ink_write` {}", crate::REFUSED)),
        (false, Some(true)) => return Err(format!("ink shop {action} writes no file here: call the `ink` {}", crate::REFUSED)),
        _ => {}
    }
    let as_json = opts.remove("json").is_some_and(|v| v != json!(false));
    let req = Req { action, words, opts, bench: false };
    validate(&req)?;
    let (v, text) = run(&req, env::current_dir().ok().as_deref())?;
    Ok(if as_json { v.to_string() } else { text })
}

/// The typed memory tools listed beside `ink` and `ink_write`: lean, as every tool listed costs
/// each session its bytes. `ink_write` with command shop takes every option.
pub fn tools() -> Vec<J> {
    let hints = |write: bool| json!({"readOnlyHint": !write, "destructiveHint": write, "idempotentHint": true, "openWorldHint": false});
    let tags = json!({"type": "array", "items": {"type": "string"}});
    vec![
        json!({"name": "shop_profile_read", "title": "Read Shop Profile", "annotations": hints(false),
            "description": "The user's shop (machines, stock, vendors, habits) as Markdown.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}}),
        json!({"name": "shop_profile_remember", "title": "Remember in Shop Profile", "annotations": hints(true),
            "description": "Save a lasting shop fact the user mentions, for future sessions.",
            "inputSchema": {"type": "object", "properties": {
                "note": {"type": "string"}, "section": {"type": "string"},
                "altitude": {"type": "string", "enum": ALTITUDES}, "add_capabilities": tags.clone(), "remove_capabilities": tags,
            }, "additionalProperties": false}}),
    ]
}

/// A typed shop tool's call as the `ink` tool's arguments.
pub fn route(tool: &str, args: &J) -> Option<Result<J, String>> {
    let (action, keys): (&str, &[&str]) = match tool {
        "shop_profile_read" => ("read", &[]),
        "shop_profile_remember" => ("remember", &["note", "section", "altitude", "add_capabilities", "remove_capabilities"]),
        _ => return None,
    };
    let given = match args {
        J::Object(a) => a.clone(),
        J::Null => Map::new(),
        v => return Some(Err(format!("{tool}'s arguments are an object, got {v}"))),
    };
    let mut opts = Map::from_iter([("action".to_owned(), json!(action))]);
    for (k, v) in given {
        if !keys.contains(&k.as_str()) {
            return Some(Err(format!("unknown argument '{k}' for {tool}; it takes {}", keys.join(", "))));
        }
        opts.insert(k.replace("_capabilities", "-capability"), v);
    }
    Some(Ok(json!({"command": "shop", "options": opts})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_tools_route_to_the_shop_command() {
        let r = route("shop_profile_remember", &json!({"note": "has a lathe", "add_capabilities": ["lathe"]})).unwrap().unwrap();
        assert_eq!(r, json!({"command": "shop", "options": {"action": "remember", "note": "has a lathe", "add-capability": ["lathe"]}}));
        assert!(route("shop_profile_read", &json!({"profile": "x"})).unwrap().is_err());
        assert!(route("ink_check", &json!({})).is_none());
    }
}
