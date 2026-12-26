//! `ink shop`: the user's Shop Profile, plain Markdown memory under a three-key frontmatter
//! (`name`, `altitude`, `capabilities`). `~/.ink/profiles/<id>.md` holds one profile each,
//! `~/.ink/active-profile` names the active one, a project's `.ink/shop.md` overrides it, and a
//! legacy `~/.ink/bench.json` migrates once into `profiles/default.md` (and stays as a backup).
//! `ink bench` is an old name of it (`bench`).

mod bench;
pub mod store;

pub use bench::run_bench;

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
    action: String,
    words: Vec<String>,
    opts: Map<String, J>,
}

impl Req {
    fn get(&self, k: &str) -> Option<String> {
        self.opts.get(k).and_then(|v| v.as_str().map(str::to_owned).or_else(|| v.is_number().then(|| v.to_string())))
    }
    fn list(&self, k: &str) -> Vec<String> {
        let all: Vec<String> = match self.opts.get(k) {
            Some(J::Array(l)) => l.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
            _ => self.get(k).into_iter().collect(),
        };
        all.iter().flat_map(|v| v.split(',')).map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned).collect()
    }
}

/// What a call answers: its document, the same in words, and the profile it saved, if it saved one.
struct Answer {
    doc: J,
    text: String,
    saved: Option<ShopProfile>,
}

const OPTIONS: [&str; 10] = ["profile", "section", "name", "altitude", "add-capability", "remove-capability", "as", "force", "json", "note"];

/// Those that say what to remember.
const REMEMBERED: [&str; 5] = ["note", "section", "altitude", "add-capability", "remove-capability"];

/// Checked before the store is touched.
fn validate(r: &Req) -> Result<(), String> {
    if let Some(k) = r.opts.keys().find(|k| !OPTIONS.contains(&k.as_str())) {
        return Err(format!("unknown option --{k} for 'shop'; it takes --{}", OPTIONS.join(" --")));
    }
    let n = r.words.len();
    let arity = match r.action.as_str() {
        "read" => n <= 1,
        "list" | "presets" => n == 0,
        "init" | "use" => n == 1,
        "remember" => true,
        other => return Err(format!("unknown action '{other}' for 'shop'; one of: {}, {}", READS.join(", "), WRITES.join(", "))),
    };
    if !arity {
        return Err(format!("ink shop {} takes {}, given {:?}", r.action, if n == 0 { "one id" } else { "fewer words" }, r.words));
    }
    if let Some(k) = REMEMBERED.iter().find(|k| r.action != "remember" && r.opts.contains_key(**k)) {
        return Err(format!("ink shop {} takes no --{k}: it goes with remember", r.action));
    }
    Ok(())
}

/// Execute one validated command, for the CLI and MCP.
fn run(r: &Req, cwd: Option<&Path>) -> Result<Answer, String> {
    let saved = |p: ShopProfile, verb: &str| {
        let path = p.path.as_ref().map_or_else(String::new, |x| x.display().to_string());
        let text = format!("{verb} shop profile '{}' ({path}). The file is updated for future sessions; this session's context is unchanged.", p.id);
        Answer { doc: json!({"action": r.action, "profile": p.id, "path": path, "saved": true}), text, saved: Some(p) }
    };
    let read = |doc: J, text: String| Answer { doc, text, saved: None };
    let explicit = r.words.first().filter(|_| r.action == "read").cloned().or(r.get("profile"));
    match r.action.as_str() {
        "read" => {
            let p = store::load_active_shop_profile(explicit.as_deref(), cwd)?;
            let text = match p.is_empty() {
                true => format!("No shop profile yet ('{}'). Start one: ink shop presets, then ink shop init <preset>; or ink shop remember <note>.", p.id),
                false => store::render_shop_markdown(&p).trim_end().to_owned(),
            };
            Ok(read(json!({"action": "read", "exists": p.path.as_ref().is_some_and(|x| x.exists()), "profile": p.to_json()}), text))
        }
        "list" => {
            let (all, active) = (store::list_shop_profiles()?, store::active_profile_id());
            let rows: Vec<String> = all
                .iter()
                .map(|p| format!("{} {:<14} {} · {} · [{}]", if Some(&p.id) == active.as_ref() { "*" } else { " " }, p.id, p.name, p.altitude, p.capabilities.join(", ")))
                .collect();
            let text = if rows.is_empty() { "No saved profiles yet: ink shop init <preset>, or ink shop remember <note>.".to_string() } else { rows.join("\n") };
            let profiles: Vec<J> = all.iter().map(|p| json!({"id": p.id, "name": p.name, "altitude": p.altitude, "capabilities": p.capabilities, "path": p.path})).collect();
            Ok(read(json!({"action": "list", "active": active, "count": profiles.len(), "profiles": profiles}), text))
        }
        "presets" => {
            let all: Vec<ShopProfile> = SHOP_PRESETS.iter().map(|p| p.profile()).collect();
            let rows: Vec<String> = all.iter().map(|p| format!("{:<13} {} · {} · [{}]", p.id, p.name, p.altitude, p.capabilities.join(", "))).collect();
            Ok(read(
                json!({"action": "presets", "presets": all.iter().map(ShopProfile::to_json).collect::<Vec<_>>()}),
                format!("{}\n\nStart one: ink shop init <preset> [--as <id>]", rows.join("\n")),
            ))
        }
        "init" => {
            let force = r.opts.get("force").is_some_and(|f| f != &json!(false));
            Ok(saved(store::init_profile_from_preset(&r.words[0], r.get("as").as_deref(), r.get("name").as_deref(), force)?, "Saved and activated"))
        }
        "use" => Ok(saved(store::set_active_profile(&r.words[0])?, "Activated")),
        "remember" => {
            let note = Some(r.words.join(" ")).filter(|n| !n.trim().is_empty()).or(r.get("note"));
            let (section, name, altitude) = (r.get("section"), r.get("name"), r.get("altitude"));
            let m = Remember { note, section, name, altitude, add_capabilities: r.list("add-capability"), remove_capabilities: r.list("remove-capability") };
            Ok(saved(store::remember_in_profile(explicit.as_deref(), cwd, &m)?, "Remembered in"))
        }
        _ => unreachable!("validated action"),
    }
}

/// A command line as a call and whether it wants JSON. None: it asks for help.
fn parsed(args: &[String]) -> Result<Option<(Req, bool)>, String> {
    let mut r = Req::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if matches!(a.as_str(), "-h" | "--help") || (a == "help" && r.action.is_empty()) {
            return Ok(None);
        }
        match a.strip_prefix("--").map(|f| f.split_once('=').map_or((f, None), |(k, v)| (k, Some(v)))) {
            Some((k @ ("force" | "json"), None)) => _ = r.opts.insert(k.into(), json!(true)),
            Some((k @ ("force" | "json"), Some(_))) => return Err(format!("--{k} takes no value, given {a}")),
            Some(("note", _)) => return Err("a note is the words after remember, with no --note".into()),
            Some((k, inline)) => {
                let Some(v) = inline.or_else(|| it.next().map(String::as_str)) else { return Err(format!("--{k} needs a value")) };
                match r.opts.get_mut(k) {
                    Some(J::Array(l)) => l.push(json!(v)),
                    Some(prev) => *prev = json!([prev.clone(), v]),
                    None => _ = r.opts.insert(k.into(), json!(v)),
                }
            }
            None if a.strip_prefix('-').is_some_and(|w| w.starts_with(char::is_alphabetic) && !w.contains(' ')) => return Err(format!("unknown option {a} for 'shop'")),
            None if r.action.is_empty() => r.action = a.clone(),
            None => r.words.push(a.clone()),
        }
    }
    if r.action.is_empty() {
        return Ok(None);
    }
    let as_json = r.opts.remove("json").is_some();
    if let Some(k) = ["profile", "section", "name", "altitude", "as"].iter().find(|k| r.opts.get(**k).is_some_and(J::is_array)) {
        return Err(format!("--{k} takes one value"));
    }
    validate(&r)?;
    Ok(Some((r, as_json)))
}

/// `ink shop ...` on the command line.
pub fn main(args: &[String]) -> i32 {
    let without_spaces = crate::spelling::compact(args, true);
    let compact = without_spaces.is_some();
    let args = without_spaces.as_deref().unwrap_or(args);
    let answered = parsed(args).and_then(|call| match call {
        None => Ok((USAGE.to_owned(), None)),
        Some((r, as_json)) => run(&r, env::current_dir().ok().as_deref()).map(|a| (format!("{}\n", a.text), as_json.then_some(a.doc))),
    });
    match answered {
        Ok((text, None)) => crate::out(&text),
        Ok((_, Some(mut doc))) => {
            let mut out = json!({"ok": true});
            out.as_object_mut().unwrap().append(doc.as_object_mut().unwrap());
            crate::out(&if compact { format!("{out}\n") } else { format!("{out:#}\n") });
        }
        Err(e) => {
            match args.iter().any(|a| a == "--json") {
                true => crate::out(&format!("{}\n", json!({"ok": false, "error": {"message": e}}))),
                false => eprintln!("ink shop: {e}"),
            }
            return 1;
        }
    }
    0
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
    let req = Req { action, words, opts };
    validate(&req)?;
    let a = run(&req, env::current_dir().ok().as_deref())?;
    Ok(if as_json { a.doc.to_string() } else { a.text })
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
