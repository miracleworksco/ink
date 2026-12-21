//! Operations behind the default tools, discovery and the installed capability manifest.
use super::{WRITE, ops, tools};
use crate::{cli::shop, plugin};
use ink::lang::command::Writes;
use serde_json::{Value as J, json};
use std::sync::OnceLock;

const FRONT: [&str; 6] = ["help", "parts", "parts.info", "inspect", "check", "render"];
const RUN: &str = "ink_run";

pub struct Operation {
    pub id: String,
    cmd: &'static str,
    action: Option<&'static str>,
    write: bool,
    network: bool,
    summary: &'static str,
    input: J,
    example: J,
}

fn object(properties: J, required: &[&str]) -> J {
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

fn direct(id: &str) -> String {
    ops::name(&id.replace('.', "_"))
}

impl Operation {
    fn tool(&self) -> String {
        if self.write {
            WRITE.into()
        } else if FRONT.contains(&self.id.as_str()) {
            direct(&self.id)
        } else {
            RUN.into()
        }
    }

    pub fn describe(&self) -> J {
        let flags: Vec<_> = self.input["properties"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| !matches!(k.as_str(), "file" | "query" | "paths" | "timeout_s" | "topic" | "details" | "filter" | "args"))
            // CLI consumers must only see switches their installed parser accepts.
            .map(|k| if k == "require_proven" { "require-proven" } else { k.as_str() })
            .filter(|&k| {
                k == "require-proven"
                    || match self.cmd {
                        "inspect" | "check" | "parts" => supports(self.cmd, k) || crate::MODEL_OPTIONS.contains(&k),
                        _ => true,
                    }
            })
            .collect();
        let mut path = vec![self.cmd];
        path.extend(self.action);
        let result = match self.id.as_str() {
            "parts.info" => json!({"parts":"array","errors":"array"}),
            "check" => {
                json!({"ok":"boolean","coverage":"state and reason per pillar","coverage_line":"string","staged":["revision","stage","applied_scope","execution_status","verdict","requested_checks","blockers","checks","counts","remaining","next_action","ms"]})
            }
            "interfere" => json!({"verification_scope":"object","all_pairs_proven_clear":"boolean"}),
            "require" => json!({"all_yes":"boolean","requirements":"array"}),
            "spec" | "std" | "help" => json!({"content":"text"}),
            "render" => json!({"content":"image","warnings":"array","left_out":"array"}),
            _ => json!({"content":"object"}),
        };
        let example = if matches!(self.tool().as_str(), RUN | WRITE) { json!({"operation":self.id,"input":self.example}) } else { self.example.clone() };
        json!({"id":self.id,"cli_path":path,"mcp_tool":self.tool(),"summary":self.summary,
            "effect":if self.network {"network"} else if self.write {"write"} else {"read"},
            "writes":self.write,"available":true,"flags":flags,"input_schema":self.input,"result":result,"examples":[example]})
    }

    fn call(&self, input: &J) -> Result<J, String> {
        let given = input.as_object().ok_or("input must be an object")?;
        let mut call = ops::normalize(self.cmd, given, &self.input)?;
        let opts = call["options"].as_object_mut().unwrap();
        match self.id.as_str() {
            "parts.info" => {
                let paths = opts.remove("paths").unwrap();
                let paths: Vec<_> = paths.as_array().unwrap().iter().filter_map(J::as_str).collect();
                if paths.iter().any(|p| p.is_empty() || p.contains(char::is_whitespace)) {
                    return Err("Use the parts/FAMILY/NAME.ink import paths from search.".into());
                }
                opts.entry("fields").or_insert(json!("compact"));
                call["query"] = json!(format!("info {}", paths.join(" ")));
            }
            "inspect" if !ops::commands().contains(&"inspect") => {
                if ["world", "targets", "bounds", "frames"].iter().any(|&k| opts.contains_key(k)) {
                    return Err(
                        "This build supports model inventory only. Use check for local definitions or bounds for one target. Placed inspection needs a newer binary.".into()
                    );
                }
                if let Some(t) = opts.remove("pose") {
                    opts.insert("t".into(), t);
                }
                call["command"] = json!("check");
            }
            "check" if !supports("check", "stage") && opts.contains_key("stage") => {
                return Err("Staged checks are unavailable in this build. Omit stage for a model check only. Clearance remains unproved.".into());
            }
            "help" => {
                let topic = opts.remove("topic").unwrap_or(json!("operations"));
                call["query"] = match topic.as_str().and_then(find) {
                    Some(op) => json!(format!("operation.{}", op.id)),
                    None => topic,
                };
            }
            "inspect" => {
                if let Some(J::Array(targets)) = opts.get("targets") {
                    opts.insert("targets".into(), json!(targets.iter().filter_map(J::as_str).collect::<Vec<_>>().join(",")));
                }
            }
            _ if self.cmd == "shop" || plugin::command(self.cmd).is_some() => {
                let mut words: Vec<_> = self.action.into_iter().map(String::from).collect();
                if opts.get("json").is_none() && self.input["properties"]["json"].is_object() {
                    opts.insert("json".into(), json!(true));
                }
                let positional = if self.id == "bench.remember" { "note" } else { "args" };
                if let Some(J::String(extra)) = opts.remove(positional) {
                    if let Some(file) = call.as_object_mut().unwrap().remove("file") {
                        words.push(file.as_str().unwrap().to_owned());
                    }
                    words.push(extra);
                }
                if !words.is_empty() {
                    call["query"] = json!(words.join(" "));
                }
            }
            _ => {}
        }
        Ok(call)
    }
}

pub fn supports(cmd: &str, key: &str) -> bool {
    tools::opts_of(cmd).iter().any(|o| o.name == key)
}

fn native(cmd: &'static str, write: bool) -> Operation {
    let mut input = ops::tool(cmd)["inputSchema"].take();
    let mut id = cmd.to_owned();
    let mut summary = tools::brief(cmd);
    let props = input["properties"].as_object_mut().unwrap();
    let mut example = if props.contains_key("file") { json!({"file":"model.ink"}) } else { json!({}) };
    let opts = tools::opts_of(cmd);
    for opt in &opts {
        if opt.writes == Writes::File {
            if write {
                id.push_str(".export");
                // An always-writing command can have optional companion files.
                if !opts.iter().any(|o| o.writes == Writes::FileOrOwn) {
                    input["required"].as_array_mut().unwrap().push(json!(opt.name));
                }
                example[opt.name] = json!(match cmd {
                    "share" => "model.json",
                    "slice" => "section.dxf",
                    "parts" => "catalog.json",
                    _ => "view.png",
                });
            } else {
                input["properties"].as_object_mut().unwrap().remove(opt.name);
            }
        }
    }
    let props = input["properties"].as_object_mut().unwrap();
    match cmd {
        "check" => {
            summary = "Check a model. Use edit for feedback, proof for requested checks. Add readiness for offline preflight.";
            for key in ["stage", "deadline-ms", "pose", "dfm-process", "min-bend-radius"] {
                props.insert(key.into(), ops::schema(cmd, key));
            }
            if supports(cmd, "stage") {
                example["stage"] = json!("edit");
            } else {
                summary = "Check a model. Staged checks require a newer binary. Omit stage for basic checks.";
            }
        }
        "inspect" => {
            summary = if ops::commands().contains(&"inspect") {
                "Inspect named bodies, instance paths, frames and bounds at a pose."
            } else {
                "Model inventory only in this build. Placed inspection requires a newer binary."
            };
            for key in ["targets", "frames", "bounds", "world", "pose"] {
                props.insert(key.into(), ops::schema(cmd, key));
            }
        }
        "parts" if !write => {
            summary = "Search by keywords, units and fields (bore=5). Use import paths for batch info.";
            for key in ["strict", "family", "limit", "offset"] {
                props.insert(key.into(), ops::schema(cmd, key));
            }
            props.insert("query".into(), json!({"type":"string"}));
            props.retain(|k, _| matches!(k.as_str(), "query" | "require_proven" | "strict" | "family" | "limit" | "offset" | "timeout_s"));
            input["required"] = json!([]);
            example = json!({"query":"608 bearing","strict":true});
        }
        "parts" => {
            summary = "Export catalog records.";
            props.retain(|k, _| matches!(k.as_str(), "query" | "export" | "timeout_s"));
        }
        "render" if !write => summary = "Inline PNG preview. Check omissions and warnings.",
        "mesh" => example["out"] = json!("model.3mf"),
        "share" => example["out"] = json!("model.inkb"),
        "eval" => example["points"] = json!([0, 0, 0]),
        "ray" => {
            example["from"] = json!([0, 0, 50]);
            example["dir"] = json!([0, 0, -1]);
        }
        "distance" => {
            example["a"] = json!("root/arm");
            example["b"] = json!("root/base");
        }
        "spec" => example = json!({"section":"Tour"}),
        "std" => example = json!({"section":"box"}),
        "doctor" => example = json!({"json":true}),
        _ => {}
    }
    Operation { id, cmd, action: None, write, network: false, summary, input, example }
}

fn registry() -> Vec<Operation> {
    let mut all = vec![Operation {
        id: "help".into(),
        cmd: "help",
        action: None,
        write: false,
        network: false,
        summary: "List operations or request an operation ID, syntax, wiring, print, chain, elevator, viewer, verification or export.",
        input: object(json!({"topic":{"type":"string"}}), &[]),
        example: json!({"topic":"syntax"}),
    }];
    let mut commands = ops::commands();
    let external_parts = plugin::command("parts").is_some_and(|(_, c)| c.reads_words && !c.on_tool(true));
    if external_parts {
        commands.push("parts");
    }
    if !commands.contains(&"inspect") {
        commands.push("inspect");
    }
    for cmd in commands {
        let opts = tools::opts_of(cmd);
        if !opts.iter().any(|o| o.writes == Writes::FileOrOwn) {
            all.push(native(cmd, false));
        }
        if opts.iter().any(|o| o.writes != Writes::No) {
            all.push(native(cmd, true));
        }
        if cmd == "parts" {
            all.push(Operation {
                id: "parts.info".into(),
                cmd,
                action: Some("info"),
                write: false,
                network: false,
                summary: "Batch lookup of local mating frames, axes, fields and trust. Check errors per path.",
                input: object(
                    json!({"require_proven":{"type":"boolean"},"paths":{"type":"array","items":{"type":"string"},"minItems":1},"fields":ops::schema(cmd,"fields"),
                    "timeout_s":{"type":"number","exclusiveMinimum":0}}),
                    &["paths"],
                ),
                example: json!({"paths":["parts/fastener/ISO4762-M3x8.ink"]}),
            });
        }
    }
    for action in shop::READS.into_iter().chain(shop::WRITES) {
        all.push(specialist("shop", Some(action), shop::WRITES.contains(&action), tools::brief("shop")));
    }
    for (_, c) in plugin::commands() {
        if c.name == "parts" && external_parts {
            continue;
        }
        if let Some(actions) = c.actions() {
            for action in actions {
                let write = c.writes(&[action.to_owned()]).unwrap();
                all.push(specialist(&c.name, Some(action), write, if write { &c.write_help } else { &c.read_help }));
            }
        } else {
            all.push(specialist(&c.name, None, c.on_tool(true), &c.help));
        }
    }
    all
}

pub fn all() -> &'static [Operation] {
    static OPS: OnceLock<Vec<Operation>> = OnceLock::new();
    OPS.get_or_init(registry)
}

pub fn find(id: &str) -> Option<&'static Operation> {
    all().iter().find(|o| o.id == id)
}

pub fn defaults() -> Vec<J> {
    let mut tools: Vec<_> = FRONT
        .into_iter()
        .filter_map(find)
        .map(|op| {
            let mut schema = op.input.clone();
            for (key, p) in schema["properties"].as_object_mut().unwrap() {
                let obj = p.as_object_mut().unwrap();
                if !matches!(key.as_str(), "strict" | "stage" | "targets" | "world" | "fields") {
                    obj.remove("description");
                }
                obj.remove("examples");
                obj.remove("x-unit");
                obj.remove("default");
            }
            let mut tool = declaration(&op.tool(), op.summary, schema, false, false);
            tool["_meta"] = json!({"ink/operation":op.id});
            tool
        })
        .collect();
    for write in [false, true] {
        let summary = if write {
            "Export files or change state. Get the operation and input schema from ink_help."
        } else {
            "Run a specialist read. Get the operation and input schema from ink_help."
        };
        let ids: Vec<_> = all().iter().filter(|o| o.write == write && (write || !FRONT.contains(&o.id.as_str()))).map(|o| &o.id).collect();
        let schema = object(json!({"operation":{"type":"string","enum":ids},"input":{"type":"object"}}), &["operation", "input"]);
        tools.push(declaration(if write { WRITE } else { RUN }, summary, schema, write, all().iter().any(|o| o.write == write && o.network)));
    }
    tools
}

fn declaration(name: &str, summary: &str, schema: J, write: bool, network: bool) -> J {
    json!({"name":name,"title":name.replace('_'," "),"description":summary,"inputSchema":schema,
        "annotations":{"readOnlyHint":!write,"destructiveHint":write,"idempotentHint":!write,"openWorldHint":network}})
}

pub fn route(name: &str, args: &J) -> Option<Result<(J, Option<bool>), String>> {
    let write = name == WRITE;
    let (op, input) = if name == RUN || write {
        if args.as_object()?.keys().any(|k| !matches!(k.as_str(), "operation" | "input")) {
            return Some(Err("Supply operation and input. Put options inside input.".into()));
        }
        let id = args["operation"].as_str().unwrap_or_default();
        let Some(op) = find(id) else { return Some(Err(format!("Unknown operation '{id}'. Use ink_help for available operations."))) };
        if op.write != write {
            return Some(Err(format!("Use {} for {id}.", op.tool())));
        }
        (op, &args["input"])
    } else {
        (FRONT.iter().find(|id| direct(id) == name).and_then(|id| find(id))?, args)
    };
    Some(op.call(input).map(|a| (a, Some(write))))
}

/// Plugin metadata supplied by distributions which link the action parser.
pub struct ActionSpec {
    pub command: &'static str,
    pub action: &'static str,
    pub summary: &'static str,
    pub flags: Vec<(&'static str, bool)>,
}
static SPECS: OnceLock<Vec<ActionSpec>> = OnceLock::new();
pub fn set_action_specs(specs: Vec<ActionSpec>) {
    let _ = SPECS.set(specs);
}

fn specialist(cmd: &'static str, action: Option<&'static str>, write: bool, mut summary: &'static str) -> Operation {
    let id = action.map_or_else(|| cmd.to_owned(), |a| format!("{cmd}.{a}"));
    let mut props = json!({"timeout_s":{"type":"number","exclusiveMinimum":0}});
    let mut example = json!({});
    let mut required = vec![];
    let a = action.unwrap_or("");
    let spec = SPECS.get().into_iter().flatten().find(|s| s.command == cmd && s.action == a);
    let has_file = match cmd {
        "verify" => !matches!(a, "doctor" | "help"),
        "step" => !matches!(a, "guide" | "help"),
        "print" => matches!(a, "fit" | "slice" | "submit"),
        "drawing" => true,
        "bom" => a != "help",
        "buy" => matches!(a, "plan" | "export"),
        _ => false,
    };
    if has_file {
        required.push("file");
        example["file"] = json!(match id.as_str() {
            "verify.verify" => "manifest.json",
            "step.import" | "step.inspect" => "model.step",
            _ => "model.ink",
        });
        props["file"] = json!({"type":"string"});
    }
    let mut flags = vec![];
    if let Some(s) = spec {
        summary = s.summary;
        // A read never writes: verify's `--report FILE` and `--init-manifest` are left to its write actions,
        // while an export keeps `--report md|html`, the packet it writes beside its other files.
        flags.extend(s.flags.iter().copied().filter(|(k, _)| write || !matches!(*k, "report" | "init-manifest")));
    } else if a != "help" {
        let (values, switches) = match (cmd, a) {
            ("shop" | "bench", "remember") => ("note section altitude add-capability remove-capability name profile", ""),
            ("shop" | "bench", "init") => ("args as name", "force"),
            ("shop" | "bench", "use") => ("args", ""),
            ("shop" | "bench", _) => ("profile", ""),
            ("verify", "report") => ("report target at-time precision", ""),
            ("verify", "init-sequence") => ("args dir travel", ""),
            ("bom", "inspect") => ("target param pcb", "auto-pcb skip-volume"),
            ("bom", "export") => ("target param pcb out vendor-csv format", "auto-pcb skip-volume"),
            ("buy", "plan") => ("target bench", "no-bench auto-pcb skip-volume"),
            ("buy", "export") => ("out target bench", "no-bench auto-pcb skip-volume live live-catalog"),
            ("buy", "vendors") => ("", ""),
            ("buy", "preflight" | "quote") => ("vendor dir manifest sku material dims qty color thickness-mm bends", ""),
            ("print", "fit") => ("machine target", ""),
            ("print", "slice") => ("machine material intent target gcode gcode-3mf plan report preview-html preview-svg preview-layer", "supports adaptive arachne"),
            ("print", "submit") => ("printer", "supports"),
            ("print", "queue" | "status") => ("printer", ""),
            ("print", _) => ("", ""),
            ("drawing", _) => ("target section out sheet scale thread datum gdt profile-z dxf", ""),
            ("step", "export") => ("args target param t threads schema backend tol vol-tol samples", "freeform no-verify allow-unverified"),
            ("step", "import") => ("args solid tol backend vol-tol samples attr", "assembly no-frames no-verify no-keep-step"),
            ("step", "verify") => ("args solid target param t tol vol-tol samples per-face-min res mass-res seed threads backend", "require-analytic freeform allow-untessellated"),
            ("step", "inspect") => ("deflection backend", ""),
            ("step", _) => ("", ""),
            _ => ("file query", ""),
        };
        flags.extend(values.split_whitespace().map(|k| (k, true)));
        flags.extend(switches.split_whitespace().map(|k| (k, false)));
    }
    for (key, value) in flags {
        props[key] = if !value {
            json!({"type":"boolean"})
        } else {
            match key {
                "param" | "part" | "ignore" | "setups" | "add-capability" | "remove-capability" | "sliding" | "ignore-pair" | "keepout-box" | "keepout-cyl" | "group"
                | "prefer" | "thread" | "datum" | "gdt" => json!({"type":["string","array"],"items":{"type":"string"}}),
                "process" if cmd == "verify" => json!({"type":"string","enum":["3d-print","cnc","sheet-metal","molded-plastic"]}),
                "schema" if cmd == "step" => json!({"type":"string","enum":["AP203","AP214IS","AP242DIS"]}),
                "threads" if cmd == "step" => json!({"type":"string","enum":["refuse","tap-drill","nominal"]}),
                "backend" if cmd == "step" => json!({"type":"string","enum":["solidcore","occt"]}),
                "vol-tol" => json!({"type":["number","string"],"x-unit":"%"}),
                "solid" | "seed" | "bends" => json!({"type":"integer","minimum":0}),
                "mass-res" | "res" | "deflection" | "thickness-mm" | "profile-z" | "tol" | "min-clearance" | "max-dist" | "min-wall" | "nozzle" | "min-bend-radius"
                | "thickness" | "travel" | "pitch" | "margin" | "connect-tol" => {
                    json!({"type":["number","string"],"x-unit":"mm"})
                }
                "at-time" | "t" => json!({"type":["number","string"],"x-unit":"s"}),
                "clock" | "drive-phase" | "min-draft" | "max-opening-deg" => json!({"type":["number","string"],"x-unit":"deg"}),
                "per-face-min" | "qty" | "samples" | "steps" | "max-removals" => json!({"type":"integer","minimum":1}),
                "args" => json!({"type":"string","description":"Positional words after the file."}),
                _ => json!({"type":"string"}),
            }
        };
    }
    if matches!(cmd, "shop" | "bench" | "bom" | "verify" | "buy" | "drawing" | "print") && a != "help" {
        props["json"] = json!({"type":"boolean","default":true});
    }
    let needed: &[(&str, &str)] = match (cmd, a) {
        ("verify", "dfm") => &[("process", "3d-print")],
        ("verify", "pair") => &[("args", "root/arm root/base")],
        ("verify", "swept") => &[("part", "root/arm"), ("dir", "z"), ("travel", "10")],
        ("verify", "service-access" | "tool-access" | "free-directions") => &[("part", "root/arm")],
        ("verify", "report") => &[("report", "report.html")],
        ("verify", "sequence" | "init-sequence") => &[("args", "sequence.json")],
        ("shop" | "bench", "init" | "use") => &[("args", "home-maker")],
        ("shop" | "bench", "remember") => &[("note", "Stock M3 hardware")],
        ("bom", "export") => &[("out", "bom.json")],
        ("buy", "export") => &[("out", "orders")],
        ("buy", "quote" | "preflight") => &[("vendor", "wcp")],
        ("step", "verify") => &[("args", "model.step")],
        ("step", "export") => &[("args", "model.step")],
        ("step", "import") => &[("args", "model.ink")],
        ("print", "submit" | "queue" | "status") => &[("printer", "bench")],
        ("drawing", _) => &[("out", "drawings")],
        _ => &[],
    };
    for &(key, value) in needed {
        if props.get(key).is_none() {
            props[key] = json!({"type":"string"});
        }
        if !matches!(id.as_str(), "verify.tool-access" | "verify.service-access" | "bench.remember" | "shop.remember") {
            required.push(key);
        }
        example[key] = json!(value);
    }
    // Inputs the CLI takes in place of one another: exactly one of a model or its BOM; out and/or vendor
    // carts; an output folder, a package folder, or both files named. Each set alone is enough.
    let alternatives: Option<(&str, &[&[&str]])> = match (cmd, a) {
        ("buy", "plan" | "export") if props.get("bom").is_some() => Some(("oneOf", &[&["file"], &["bom"]])),
        ("bom", "export") if props.get("vendor-csv").is_some() => Some(("anyOf", &[&["out"], &["vendor-csv"]])),
        ("drawing", _) if props.get("package").is_some() => Some(("anyOf", &[&["out"], &["package"], &["svg", "dxf"]])),
        _ => None,
    };
    if let Some((_, sets)) = alternatives {
        required.retain(|k| !sets.iter().any(|s| s.contains(k)));
    }
    if id == "verify.poses" && props.get("t-span").is_some() {
        example["t-span"] = json!("0:1");
    }
    if matches!(id.as_str(), "buy.quote" | "buy.preflight") {
        example["sku"] = json!("WCP-0995");
        summary = "Offline vendor check. No files are uploaded.";
    }
    if id == "print.slice" {
        example["gcode"] = json!("model.gcode");
    }
    if id == "step.export" && spec.is_none() {
        summary = "Export certified STEP. Pass freeform=true for twisted ribbons or non-elementary surfaces; threads=nominal|tap-drill for screws.";
    }
    let network = matches!(id.as_str(), "buy.export" | "print.discover" | "print.status");
    let mut input = object(props, &required);
    if let Some((keyword, sets)) = alternatives {
        input[keyword] = sets.iter().map(|s| json!({"required": s})).collect();
    }
    Operation { id, cmd, action, write, network, summary, input, example }
}
