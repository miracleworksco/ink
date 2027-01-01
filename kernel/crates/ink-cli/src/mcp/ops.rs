//! A declared tool per command (`ink_check`, `ink_require`, `ink_render`, ...): the command's
//! options typed as arguments beside `file`, each with what it does. A call is turned into the
//! `ink` tool's arguments and run as that call runs, so the two never answer differently.

use serde_json::{Map, Value as J, json};

use super::tools::{brief, opts_of};
use super::{READ, WRITE};
use ink::lang::command::Writes;

/// A command's options a declared tool leaves out: CLI aliases of an option it has (`--diagnostics`, of
/// `show-unresolved`), each schema kept small.
const ALIASES: [&str; 1] = ["diagnostics"];

/// The arguments a declared tool takes besides its command's options.
const OWN: [&str; 3] = ["file", "query", "timeout_s"];

/// The commands with a tool of their own: ink's and its packages', but `mcp` and `help` (a
/// tool's schema says what each option does). A plugin's run on `ink` and `ink_write` only:
/// its first word picks what it does, so no one schema can declare it.
pub fn commands() -> Vec<&'static str> {
    let all = crate::commands(crate::registry()).into_iter().map(|c| c.0);
    all.filter(|c| !matches!(*c, "help" | "mcp" | "shop" | "plugins") && ![READ, WRITE].contains(&name(c).as_str())).collect()
}

/// A command's tool: `ink_` and its name, `-` written `_` (`ink_print_check`).
pub fn name(cmd: &str) -> String {
    format!("ink_{}", cmd.replace('-', "_"))
}

/// The command a declared tool runs.
pub fn command(tool: &str) -> Option<&'static str> {
    commands().into_iter().find(|c| name(c) == tool)
}

/// CLI owns option spelling and prose. Types are explicit, never inferred from prose or examples.
/// Only share metadata across commands when the option actually has the same semantics.
pub(super) fn schema(cmd: &str, k: &str) -> J {
    let list = || json!({"type":["string","array"],"items":{"type":"string"}});
    let vector = json!({"type":"array","items":{"type":"number"},"minItems":3,"maxItems":3});
    // Only the kernel's own commands share its option help. A distribution's
    // command may reuse e.g. strict, name or plain with a different meaning.
    let (ex, help) = if crate::COMMANDS.iter().any(|c| c.0 == cmd) || matches!(k, "param" | "t" | "keys" | "points" | "target" | "res" | "max-res" | "size" | "t-span") {
        crate::option(cmd, k)
    } else {
        ("", "")
    };
    let (mut s, description) = match (cmd, k) {
        ("parts", "strict") => (json!({"type":"boolean","default":false}), "Match every search term. Exclude partial matches."),
        ("parts", "limit") => (json!({"type":["integer","string"],"minimum":1,"default":10}), "Maximum matches."),
        ("parts", "offset") => (json!({"type":["integer","string"],"minimum":0,"default":0}), "Skip this many matches."),
        ("parts", "family") => (json!({"type":"string"}), "Restrict to this catalog family."),
        ("parts", "with") => (json!({"type":"string","enum":["port","hold"]}), "Require a wire port or a wire hold."),
        ("parts", "export") => (json!({"type":"string"}), "Write the catalog to this file."),
        ("parts", "help") => (json!({"type":"boolean"}), "Show catalog help."),
        ("parts", "fields") => (json!({"type":"string","enum":["compact","full"],"default":"compact"}), "Part detail level."),
        ("check", "readiness") => (json!({"type":"boolean"}), help),
        ("check", "stage") => (json!({"type":"string","enum":["edit","proof"]}), "Omit for the original model check."),
        ("check", "deadline-ms") => (json!({"type":"integer","minimum":0,"x-unit":"ms"}), "Stage time budget."),
        ("check", "dfm-process") => (json!({"type":"string","enum":ink::lang::fabrication::Process::names().collect::<Vec<_>>()}), "Manufacturing process."),
        ("check", "min-bend-radius") => (json!({"type":["number","string"],"x-unit":"mm"}), "Minimum inside bend radius."),
        ("inspect", "targets") => (list(), "Instance paths or named bodies."),
        ("inspect", "frames" | "ports" | "bounds" | "world" | "construction" | "fingerprint") => (
            json!({"type":"boolean"}),
            match k {
                "world" => "Use placed coordinates.",
                "bounds" => "Include bounds.",
                "ports" => "Include where each pin is and what it does.",
                "construction" => "Include structured shape construction IR.",
                "fingerprint" => "Include one number for each part's shape and place.",
                _ => "Include frames.",
            },
        ),
        ("check" | "inspect", "pose") => (json!({"type":["number","string"],"x-unit":"s"}), "Pose time."),
        ("flow", "placements") => (json!({"type":"integer","minimum":1,"default":4}), "Lattice placements."),
        ("flow", "name") => (json!({"type":"string"}), "Flow name."),
        ("topology", "name") => (json!({"type":"string"}), "Topology name."),
        ("effort", "t-span") => (json!({"type":"string"}), "Time interval for peak and RMS effort."),
        ("interfere", "t-span") => (json!({"type":"string"}), "Motion interval for collision checks."),
        ("solve", "size") => (json!({"type":["integer","string"],"x-unit":"px"}), "Side length of the solution image."),
        ("effort", "series") => (json!({"type":["integer","string"],"minimum":2}), "Samples over the t-span, for a graph."),
        ("effort", "out") => (json!({"type":"string"}), "Write the series to a .csv file."),
        ("effort", "modes") => (json!({"type":"boolean"}), "Natural frequencies at this pose."),
        ("solve", "setup") => (json!({"type":"boolean"}), "Report setup without solving."),
        ("solve", "study") => (json!({"type":"string"}), "Study name."),
        ("solve", "render") => (json!({"type":"string"}), "Write a picture of the solution."),
        ("solve", "plain") => (json!({"type":"boolean"}), "Summarize the solution as text."),
        ("require", "name") => (list(), "Check only this requirement (repeatable)."),
        ("check", "name") => (list(), "Return only this definition (repeatable)."),
        ("require", "imports") => (json!({"type":"boolean"}), "Check imported requirements."),
        ("check", "imports") => (json!({"type":"boolean"}), "Show full import details."),
        ("mesh", "out") => (json!({"type":["string","array"],"items":{"type":"string"},"minItems":1,"maxItems":2}), "STL, 3MF, GLB or [STL, 3MF] paths."),
        ("render", "out") => (json!({"type":"string"}), "Write a PNG instead of an inline preview."),
        ("slice", "out") => (json!({"type":"string"}), "Output DXF path."),
        ("share", "out") => (json!({"type":"string"}), "Output native .inkb scene bundle."),
        ("share", "meta") => (json!({"type":"string"}), "Write share metadata to a .json file."),
        ("share", "verify") => (json!({"type":"string"}), "Read the verification badge from a JSON report."),
        ("share", "grid") => (json!({"type":["number","string"],"exclusiveMinimum":0}), "Grid cells across the longest scene dimension."),
        ("share", "no-fit") => (json!({"type":"boolean"}), "Disable fitting for the shared scene."),
        ("interfere", "accuracy") => (json!({"type":["number","string"]}), help),
        ("ray", "accuracy") => (json!({"type":["number","string"]}), "Material a ray is in for less than this may be passed over, mm (default 1e-9 of its length)."),
        ("distance", "accuracy") => (json!({"type":["number","string"]}), "How closely the two bounds meet, mm."),
        (_, "accuracy") => (json!({"type":["number","string"]}), "Max simplification error, mm (0 = uniform)."),
        (_, "points") => (json!({"oneOf":[{"type":"string"}, vector, {"type":"array","items":vector}]}), help),
        ("ray", "rays") => (json!({"type":["array","string"],"items":{"type":"array","items":vector,"minItems":2,"maxItems":2}}), help),
        ("ray", "from" | "dir") | ("render", "view") => {
            let mut v = vector;
            v["type"] = json!(["string", "array"]);
            (v, help)
        }
        (_, "param" | "keys" | "hide" | "only" | "keepout-box" | "keepout-cyl") => (list(), help),
        (
            _,
            "t" | "res" | "min-clearance" | "density" | "at" | "max-res" | "die-opening" | "cable-clearance" | "polygon-level" | "at-time" | "max-overhang" | "max-bridge"
            | "layer-height" | "bead-width",
        ) => (json!({"type":["number","string"]}), help),
        (_, "size") => (json!({"type":["integer","string"]}), help),
        (
            _,
            "nominal"
            | "cut-only"
            | "all-params"
            | "load"
            | "verbose"
            | "clean"
            | "load-pose"
            | "picture-only"
            | "no-labels"
            | "no-note"
            | "no-contact-zones"
            | "show-unresolved"
            | "highlight-overhangs"
            | "print-check"
            | "contents"
            | "all"
            | "json",
        )
        | ("describe", "contacts")
        | ("mesh", "strict")
        | ("require", "plain") => (json!({"type":"boolean"}), help),
        _ => (json!({"type":"string"}), help),
    };
    if !description.is_empty() {
        s["description"] = json!(description);
    }
    if let Some((unit, default)) = match (cmd, k) {
        (_, "t" | "at-time") => Some(("s", json!(0))),
        (_, "t-span") => Some(("s", J::Null)),
        (_, "res" | "min-clearance" | "max-res" | "at" | "die-opening" | "cable-clearance" | "polygon-level" | "accuracy") => Some(("mm", J::Null)),
        (_, "max-overhang") => Some(("deg", json!(45))),
        (_, "layer-height") => Some(("mm", json!(0.2))),
        (_, "bead-width") => Some(("mm", json!(0.4))),
        (_, "max-bridge") => Some(("mm", json!(15))),
        ("render", "size") => Some(("px", json!(1024))),
        _ => None,
    } {
        s["x-unit"] = json!(unit);
        if !default.is_null() {
            s["default"] = default;
        }
    }
    if matches!(k, "points" | "rays" | "from" | "dir" | "param" | "cut" | "t-span" | "view" | "keepout-box" | "keepout-cyl")
        && let Ok(x) = serde_json::from_str::<J>(ex)
    {
        s["examples"] = json!([x]);
    }
    s
}

pub fn tool(cmd: &'static str) -> J {
    let reg = crate::registry();
    let opts = opts_of(cmd);
    let on_file = !crate::no_file(reg, cmd);
    let mut props = Map::new();
    if on_file {
        props.insert("file".into(), json!({"type": "string"}));
    }
    if crate::words(reg, cmd).is_some() {
        props.insert("query".into(), json!({"type": "string", "description": "The words it reads."}));
    }
    let shared = crate::MODEL_OPTIONS.iter().filter(|&&k| on_file && (k != "nominal" || matches!(cmd, "require" | "interfere")));
    for k in opts.iter().map(|o| o.name).filter(|k| !ALIASES.contains(k) && (cmd, *k) != ("effort", "least-time")).chain(shared.copied()) {
        props.insert(k.into(), schema(cmd, k));
    }
    if matches!(cmd, "check" | "interfere" | "require" | "print-check" | "parts" | "inspect") {
        props.insert("require_proven".into(), json!({"type":"boolean","description":"Require proof of the requested checks."}));
    }
    if cmd == "interfere" {
        props.insert("details".into(), json!({"type": "boolean", "description": "All pair rows, not the grouped summary."}));
        props.insert("filter".into(), json!({"type": "string", "description": "Only pairs whose path contains this."}));
    }
    // Seconds, as on `ink` (whose description gives the default): said once, not per tool.
    props.insert("timeout_s".into(), json!({"type": "number", "exclusiveMinimum": 0}));
    // A call writes only the file an option names (render's picture, without `out`, is the
    // tool's own and comes back as an image): one that may overwrite a file is destructive.
    let writes = opts.iter().any(|o| o.writes != Writes::No);
    let title = format!("ink {cmd}");
    json!({
        "name": name(cmd),
        "title": title,
        "description": brief(cmd),
        "annotations": {"readOnlyHint": !writes, "destructiveHint": writes, "idempotentHint": true, "openWorldHint": false},
        "inputSchema": {"type": "object", "properties": props, "required": if on_file { vec!["file"] } else { vec![] }, "additionalProperties": false},
    })
}

/// Keep long explanations on demand via operation help.
pub fn full_tool(cmd: &'static str) -> J {
    let mut t = tool(cmd);
    if cmd == "parts" {
        // Export remains available through the legacy generic writer.
        t["inputSchema"]["properties"].as_object_mut().unwrap().remove("export");
        t["annotations"]["readOnlyHint"] = json!(true);
        t["annotations"]["destructiveHint"] = json!(false);
        t["description"] = json!("Search the catalog. Use the write tool for export.");
    }
    // The server instructions explain shared options once for the whole list.
    for (key, p) in t["inputSchema"]["properties"].as_object_mut().unwrap() {
        p.as_object_mut().unwrap().remove("x-unit");
        p.as_object_mut().unwrap().remove("default");
        if matches!(key.as_str(), "t" | "require_proven") || p["description"].as_str().is_some_and(|d| d.len() > 48) {
            p.as_object_mut().unwrap().remove("description");
        }
    }
    t
}

/// Validates `v` against a property schema we emitted in `tool()`.
fn check_value(k: &str, v: &J, s: &J) -> Result<J, String> {
    if let Some(alts) = s.get("oneOf").and_then(J::as_array) {
        for alt in alts {
            if let Ok(norm) = check_value(k, v, alt) {
                return Ok(norm);
            }
        }
        return Err(format!("'{k}' does not match its expected shape, got {v}"));
    }
    let types: Vec<&str> = match s.get("type") {
        Some(J::String(t)) => vec![t.as_str()],
        Some(J::Array(l)) => l.iter().filter_map(J::as_str).collect(),
        _ => return Ok(v.clone()),
    };
    if let Some(choices) = s["enum"].as_array()
        && !choices.contains(v)
    {
        return Err(format!("'{k}' must be one of {}, got {v}", s["enum"]));
    }
    let mut bad_range = None;
    for t in &types {
        match (*t, v) {
            ("boolean", J::Bool(_)) | ("string", J::String(_)) => return Ok(v.clone()),
            ("integer", J::Number(n)) => {
                if let Some(i) = n.as_i64() {
                    if let Some(min) = s.get("minimum").and_then(J::as_i64)
                        && i < min
                    {
                        bad_range = Some(format!("'{k}' must be an integer >= {min}, got {v}"));
                        continue;
                    }
                    return Ok(v.clone());
                }
                if n.as_u64().is_some() {
                    return Ok(v.clone());
                }
            }
            ("number", J::Number(n)) if n.as_f64().is_some_and(f64::is_finite) => {
                let f = n.as_f64().unwrap();
                if let Some(min) = s.get("exclusiveMinimum").and_then(J::as_f64)
                    && f <= min
                {
                    bad_range = Some(if k == "timeout_s" { format!("timeout_s is a number of seconds above 0, got {v}") } else { format!("'{k}' must be > {min}, got {v}") });
                    continue;
                }
                if let Some(min) = s.get("minimum").and_then(J::as_f64)
                    && f < min
                {
                    bad_range = Some(format!("'{k}' must be >= {min}, got {v}"));
                    continue;
                }
                return Ok(v.clone());
            }
            ("array", J::Array(arr)) => {
                if let Some(min) = s.get("minItems").and_then(J::as_u64)
                    && (arr.len() as u64) < min
                {
                    bad_range = Some(format!("'{k}' expects at least {min} items, got {v}"));
                    continue;
                }
                if let Some(max) = s.get("maxItems").and_then(J::as_u64)
                    && (arr.len() as u64) > max
                {
                    bad_range = Some(format!("'{k}' expects at most {max} items, got {v}"));
                    continue;
                }
                if let Some(item_schema) = s.get("items") {
                    let mut out = Vec::with_capacity(arr.len());
                    for item in arr {
                        out.push(check_value(k, item, item_schema)?);
                    }
                    return Ok(J::Array(out));
                }
                return Ok(v.clone());
            }
            _ => {}
        }
    }
    Err(bad_range.unwrap_or_else(|| format!("'{k}' expects {}, got {v}", types.join(" or "))))
}

/// A declared tool's call validated against its schema and turned into the `ink` tool's arguments.
pub fn as_ink(cmd: &'static str, args: &J) -> Result<J, String> {
    let given = match args {
        J::Object(a) => a,
        J::Null => return as_ink(cmd, &json!({})),
        v => return Err(format!("{}'s arguments are an object, {{\"file\": \"part.ink\"}} and options beside it, got {v}", name(cmd))),
    };
    normalize(cmd, given, &full_tool(cmd)["inputSchema"])
}

pub(super) fn normalize(cmd: &str, given: &Map<String, J>, schema: &J) -> Result<J, String> {
    let props = schema["properties"].as_object().unwrap();
    let mut call = json!({"command": cmd, "options": {}});
    for (k, v) in given {
        // A JSON-minded `all_params` is `all-params`, as `ink help` names it.
        let k = &if props.contains_key(k) { k.clone() } else { k.replace('_', "-") };
        let k = &crate::spelling::option(k, |k| props.contains_key(k)).to_owned();
        let Some(prop_schema) = props.get(k) else {
            if k == "query" {
                let what = if crate::no_file(crate::registry(), cmd) {
                    "what it is asked are its options, each an argument"
                } else {
                    "it reads a file, and its options are arguments beside file"
                };
                return Err(format!("'{cmd}' takes no query: {what}"));
            }
            let near = ink::lang::closest(k, props.keys().map(String::as_str)).map_or(String::new(), |m| format!(": {m}"));
            return Err(format!("unknown option --{k} for {}{near}", name(cmd)));
        };
        let norm = check_value(k, v, prop_schema)?;
        // An option may share a name with the call's own `command` (hw sim's `--command`).
        let slot = if OWN.contains(&k.as_str()) { call.as_object_mut().unwrap() } else { call["options"].as_object_mut().unwrap() };
        if slot.insert(k.clone(), norm).is_some() {
            return Err(format!("duplicate argument '{k}'"));
        }
    }
    let has = |k: &str| call.get(k).is_some() || call["options"].get(k).is_some();
    for req in schema["required"].as_array().into_iter().flatten().filter_map(J::as_str) {
        if !has(req) {
            return Err(if req == "file" { format!("'{cmd}' needs a file") } else { format!("'{cmd}' needs {req}") });
        }
    }
    // Alternatives (`oneOf` exactly one, `anyOf` at least one), each a set of arguments given together.
    for (keyword, exactly) in [("oneOf", true), ("anyOf", false)] {
        let Some(alts) = schema[keyword].as_array() else { continue };
        let sets: Vec<Vec<&str>> = alts.iter().map(|alt| alt["required"].as_array().into_iter().flatten().filter_map(J::as_str).collect()).collect();
        let named = sets.iter().map(|s| s.join(" and ")).collect::<Vec<_>>().join(" or ");
        match sets.iter().filter(|s| s.iter().all(|&k| has(k))).count() {
            0 => return Err(format!("'{cmd}' needs {named}")),
            n if exactly && n > 1 => return Err(format!("'{cmd}' takes {named}, not both")),
            _ => {}
        }
    }
    Ok(call)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_option_is_named_as_a_tools_own_argument() {
        let named: Vec<_> = crate::commands(crate::registry()).into_iter().flat_map(|(c, o)| o.iter().filter(|o| OWN.contains(&o.name)).map(move |o| (c, o.name))).collect();
        assert!(named.is_empty() && !crate::MODEL_OPTIONS.iter().any(|k| OWN.contains(k)), "{named:?}");
    }

    #[test]
    fn each_tool_is_named_once_and_runs_its_command() {
        let names: Vec<String> = commands().iter().map(|c| name(c)).collect();
        let valid = |n: &str| (1..=128).contains(&n.len()) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        assert!(names.iter().all(|n| valid(n)) && names.iter().collect::<std::collections::BTreeSet<_>>().len() == names.len(), "{names:?}");
        assert!(commands().iter().all(|c| command(&name(c)) == Some(c)) && command("ink_print_check") == Some("print-check") && command("ink_help").is_none());
    }

    #[test]
    fn reused_option_names_have_their_own_meaning() {
        for (flag, cases) in [
            ("name", &["require", "check", "topology", "flow"][..]),
            ("strict", &["mesh", "parts"]),
            ("imports", &["require", "check"]),
            ("plain", &["solve", "require"]),
            ("out", &["render", "mesh", "slice", "share"]),
            ("t-span", &["effort", "interfere", "require"]),
            ("accuracy", &["mesh", "interfere", "distance"]),
        ] {
            let descriptions = cases.iter().map(|cmd| schema(cmd, flag)["description"].as_str().unwrap().to_owned()).collect::<std::collections::BTreeSet<_>>();
            assert_eq!(descriptions.len(), cases.len(), "{flag}: {descriptions:?}");
        }
        assert!(schema("new-package", "strict").get("description").is_none());
    }

    #[test]
    fn every_example_is_its_options_type() {
        for cmd in commands() {
            let t = tool(cmd);
            for (k, s) in t["inputSchema"]["properties"].as_object().unwrap() {
                let examples = s["examples"].as_array().cloned().unwrap_or_default();
                assert!(examples.iter().all(|x| check_value(k, x, s).is_ok()), "{cmd} {k}: {s}");
                assert!(
                    k == "file" || k == "query" || k == "timeout_s" || s["description"].is_string() || crate::registry().command(cmd).is_some(),
                    "{cmd} {k} says what it does: {s}"
                );
            }
        }
    }

    #[test]
    fn a_call_is_the_ink_tools_with_its_options_aside() {
        let call = as_ink("require", &json!({"file": "a.ink", "name": "fit", "param": ["w=3"], "timeout_s": 5})).unwrap();
        assert_eq!(call, json!({"command": "require", "file": "a.ink", "timeout_s": 5, "options": {"name": "fit", "param": ["w=3"]}}));
        assert_eq!(as_ink("spec", &J::Null).unwrap(), json!({"command": "spec", "options": {}}));
        assert!(as_ink("check", &json!(["a.ink"])).is_err_and(|e| e.contains("ink_check's arguments are an object")));
        assert!(as_ink("mesh", &json!({"file": "a.ink", "out": false})).is_err_and(|e| e.contains("'out' expects string")));
        assert!(as_ink("check", &json!({"file": "a.ink", "bogus": null})).is_err_and(|e| e.contains("unknown option --bogus")));
        assert!(as_ink("check", &json!({"file": "a.ink", "bogus": false})).is_err_and(|e| e.contains("unknown option --bogus")));
        assert!(as_ink("check", &json!({"file": "a.ink", "bogus": []})).is_err_and(|e| e.contains("unknown option --bogus")));
        let all = as_ink("eval", &json!({"file": "a.ink", "points": [0, 0, 0], "all_params": true, "timeout_s": 5})).unwrap();
        assert_eq!(all["options"], json!({"points": [0, 0, 0], "all-params": true}), "a JSON-minded all_params is all-params: {all}");
        assert!(as_ink("eval", &json!({"file": "a.ink", "pionts": [0, 0, 0]})).is_err_and(|e| e.ends_with("did you mean 'points'?")));
        assert_eq!(as_ink("eval", &json!({"file": "a.ink", "at": [0, 0, 0]})).unwrap()["options"], json!({"points": [0, 0, 0]}), "at, elsewhere's name for it");
        assert!(as_ink("eval", &json!({"file": "a.ink", "points": [1, 2, 3]})).is_ok());
        assert!(as_ink("eval", &json!({"file": "a.ink", "points": []})).is_ok());
        assert!(as_ink("eval", &json!({"file": "a.ink", "points": [1, 2]})).is_err());
        assert_eq!(check_value("limit", &json!(10), &json!({"type": ["integer", "string"], "minimum": 1})).unwrap(), json!(10));
        assert!(check_value("limit", &json!(10.0), &json!({"type": ["integer", "string"], "minimum": 1})).is_err());
        assert!(check_value("limit", &json!(1.5), &json!({"type": ["integer", "string"], "minimum": 1})).is_err());
        assert!(check_value("limit", &json!(0), &json!({"type": ["integer", "string"], "minimum": 1})).is_err());
        assert_eq!(check_value("offset", &json!(0), &json!({"type": ["integer", "string"], "minimum": 0})).unwrap(), json!(0));
        assert!(check_value("offset", &serde_json::from_str::<J>("0.99999999999999999").unwrap(), &json!({"type": ["integer", "string"], "minimum": 0})).is_err());
    }
}
