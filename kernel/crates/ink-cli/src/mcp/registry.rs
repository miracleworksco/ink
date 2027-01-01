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
    /// The command that answers this now, for a name kept only for whoever still calls it.
    now: Option<&'static str>,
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
    // The manifest describes files. For these actions only the normalized options settle
    // which tool may run a call (call::goes_live).
    fn on_tool(&self, write: bool) -> bool {
        self.write == write || (write && matches!(self.id.as_str(), "pcb.check" | "pcb.search"))
    }

    fn tool(&self) -> String {
        // With no sources, pcb.search includes JLCPCB.
        if self.write || self.id == "pcb.search" {
            WRITE.into()
        } else if FRONT.contains(&self.id.as_str()) {
            direct(&self.id)
        } else {
            RUN.into()
        }
    }

    pub fn summary(&self) -> &'static str {
        self.summary
    }

    pub fn describe(&self) -> J {
        let flags: Vec<_> = self.input["properties"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| !matches!(k.as_str(), "file" | "query" | "paths" | "timeout_s" | "topic" | "details" | "filter" | "args"))
            // A report's check is its first word, not a flag.
            .filter(|k| !(self.id == "verify.report" && *k == "check"))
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
                json!({"ok":"boolean","headline":"the verdict in words, with what was not looked at","coverage":"state and reason per pillar","coverage_line":"string","not_checked":"what proof left to ask","staged":["revision","stage","applied_scope","execution_status","verdict","requested_checks","blockers","checks","counts","remaining","next_action","ms"]})
            }
            "interfere" => json!({"verification_scope":"object","all_pairs_proven_clear":"boolean"}),
            "require" => json!({"all_yes":"boolean","requirements":"array"}),
            "describe" => json!({"bbox":"enclosure and slack in mm","volume":"sum of body volumes in mm³","bodies":"placed feature hints and sampled topology",
                "unresolved_regions":"unresolved mesh regions across placements","require":"file claims with evidence and warnings",
                "contacts":"optional pairwise distances and overlap evidence"}),
            "spec" | "std" | "help" => json!({"content":"text"}),
            "render" => json!({"content":"image","warnings":"array","left_out":"array","not_checked":"checks omitted in picture-only mode"}),
            "drawing" => json!({
                "passed":"Check even when files exist. A sheet can omit hole callouts.",
                "files":"For one sheet open files.pdf and, with dpi, files.png. Check projection and size_mm against the revision.",
                "title_block_not_stated":"Missing sheet fields. Confirm tolerances and fits separately.",
                "uncalled_holes":"Missing callouts. Also review uncalled_cutouts and interrupted_bores."
            }),
            _ => json!({"content":"object"}),
        };
        let example = if matches!(self.tool().as_str(), RUN | WRITE) { json!({"operation":self.id,"input":self.example}) } else { self.example.clone() };
        let mut description = json!({"id":self.id,"cli_path":path,"mcp_tool":self.tool(),"summary":self.summary,
            "effect":if self.network {"network"} else if self.write {"write"} else {"read"},
            "writes":self.write,"available":true,"flags":flags,"input_schema":self.input,"result":result,"examples":[example]});
        if let Some(formats) = OUTPUT_FORMATS.get().and_then(|formats| formats(&self.id)) {
            description["output_formats"] = formats;
        }
        description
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
                if let Some(J::String(check)) = opts.remove("check").filter(|_| self.id == "verify.report") {
                    words.push(check);
                }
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
                    // A STEP action takes paths, each already one argument.
                    // Keep their spaces intact all the way to the exporter.
                    call["query"] = if self.cmd == "step" { json!(words) } else { json!(words.join(" ")) };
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
                    "effort" => "loads.csv",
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
            summary = "Is the design sound? proof answers what it can and lists the rest in not_checked. edit is a fast look at one pose. readiness adds offline preflight.";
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
            for key in ["targets", "frames", "ports", "bounds", "world", "pose"] {
                props.insert(key.into(), ops::schema(cmd, key));
            }
        }
        "parts" if !write => {
            summary = "Search by keywords, units and fields (bore=5). Use import paths for batch info.";
            // Native search inherits its read options. Older external catalogs have no option table.
            if opts.is_empty() {
                props.retain(|k, _| matches!(k.as_str(), "require_proven" | "timeout_s"));
                for key in ["strict", "family", "limit", "offset", "with"] {
                    props.insert(key.into(), ops::schema(cmd, key));
                }
            }
            props.insert("query".into(), json!({"type":"string"}));
            props.remove("help");
            props.remove("fields");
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
    Operation { id, cmd, action: None, write, network: false, summary, now: crate::help::old_name(cmd), input, example }
}

fn registry() -> Vec<Operation> {
    let mut all = vec![Operation {
        id: "help".into(),
        cmd: "help",
        action: None,
        write: false,
        network: false,
        now: None,
        summary: "List operations or request an operation ID, syntax, wiring, chain-drive, print, viewer, verification or export.",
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
                now: None,
                summary: "Batch lookup of local mating frames, axes, fields and trust. Check errors per path.",
                input: object(
                    json!({"require_proven":{"type":"boolean"},"paths":{"type":"array","items":{"type":"string"},"minItems":1},"fields":ops::schema(cmd,"fields"),
                    "timeout_s":{"type":"number","exclusiveMinimum":0}}),
                    &["paths"],
                ),
                example: json!({"paths":["parts/FAMILY/NAME.ink"]}),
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
                let op = specialist(&c.name, Some(action), write, if write { &c.write_help } else { &c.read_help });
                all.push(Operation { now: op.now.or(c.now.as_deref()), ..op });
            }
        } else {
            all.push(specialist(&c.name, None, c.on_tool(true), &c.help));
        }
    }
    all
}

/// The operations on offer, then the old names of some of them.
fn every() -> &'static (Vec<Operation>, Vec<Operation>) {
    static OPS: OnceLock<(Vec<Operation>, Vec<Operation>)> = OnceLock::new();
    OPS.get_or_init(|| registry().into_iter().partition(|o| o.now.is_none()))
}

/// Every operation on offer: one for each question.
pub fn all() -> &'static [Operation] {
    &every().0
}

/// Old names that still answer, each with the command that is now the way to ask. No list of operations has them.
pub fn old_names() -> impl Iterator<Item = (&'static str, &'static str)> {
    every().1.iter().filter_map(|o| Some((o.id.as_str(), o.now?)))
}

/// The operation called `id`, by a name on offer or an old one.
pub fn find(id: &str) -> Option<&'static Operation> {
    all().iter().chain(&every().1).find(|o| o.id == id)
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
            "Export files or change state. Get explicit approval before contacting suppliers. Get the operation and input schema from ink_help."
        } else {
            "Run a specialist read. Get the operation and input schema from ink_help."
        };
        let ids: Vec<_> = all().iter().filter(|o| o.on_tool(write) && (write || !FRONT.contains(&o.id.as_str()))).map(|o| &o.id).collect();
        let schema = object(json!({"operation":{"type":"string","enum":ids},"input":{"type":"object"}}), &["operation", "input"]);
        tools.push(declaration(if write { WRITE } else { RUN }, summary, schema, write, all().iter().any(|o| o.on_tool(write) && o.network)));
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
        if !op.on_tool(write) {
            return Some(Err(format!("Use {} for {id}.", op.tool())));
        }
        (op, &args["input"])
    } else {
        (FRONT.iter().find(|id| direct(id) == name).and_then(|id| find(id))?, args)
    };
    Some(op.call(input).map(|a| (a, Some(write))))
}

/// File formats from the linked exporters, computed only when describing the operation.
static OUTPUT_FORMATS: OnceLock<fn(&str) -> Option<J>> = OnceLock::new();
pub fn set_output_formats(formats: fn(&str) -> Option<J>) {
    let _ = OUTPUT_FORMATS.set(formats);
}

/// Plugin metadata supplied by distributions which link the action parser.
pub struct ActionSpec {
    pub command: &'static str,
    pub action: &'static str,
    pub summary: &'static str,
    /// The command that answers this now: the action still runs, and is listed nowhere.
    pub now: Option<&'static str>,
    pub flags: Vec<(&'static str, bool)>,
}
static SPECS: OnceLock<Vec<ActionSpec>> = OnceLock::new();
pub fn set_action_specs(specs: Vec<ActionSpec>) {
    let _ = SPECS.set(specs);
}

/// The options `cmd` takes for the action its `words` start with, where the distribution says.
pub fn option_names(cmd: &str, words: &[String]) -> Option<Vec<&'static str>> {
    let of = |action: &str| SPECS.get()?.iter().find(|s| s.command == cmd && s.action == action);
    let spec = words.iter().find(|w| !w.starts_with('-')).and_then(|w| of(w)).or_else(|| of(""))?;
    Some(spec.flags.iter().map(|f| f.0).collect())
}

fn specialist(cmd: &'static str, action: Option<&'static str>, write: bool, summary: &'static str) -> Operation {
    specialist_from(SPECS.get().map_or(&[], Vec::as_slice), cmd, action, write, summary)
}

/// The checks `verify report` writes a page of, where one is named, rather than of what `ink interfere` answers.
const REPORTED: [&str; 2] = ["wall", "verify"];

fn specialist_from(specs: &[ActionSpec], cmd: &'static str, action: Option<&'static str>, write: bool, mut summary: &'static str) -> Operation {
    let id = action.map_or_else(|| cmd.to_owned(), |a| format!("{cmd}.{a}"));
    let mut props = json!({"timeout_s":{"type":"number","exclusiveMinimum":0}});
    let mut example = json!({});
    let mut required = vec![];
    let a = action.unwrap_or("");
    let spec = specs.iter().find(|s| s.command == cmd && s.action == a);
    // `init-sequence` runs `sequence`, and `report` the check named, if one is. Each takes
    // that check's flags, but not the `--init-manifest` init-sequence sets itself.
    let through: &[&str] = match (cmd, a) {
        ("verify", "report") => &REPORTED,
        ("verify", "init-sequence") => &["sequence"],
        _ => &[],
    };
    let checked: Vec<_> = specs.iter().filter(|s| s.command == cmd && through.contains(&s.action)).collect();
    let has_file = match cmd {
        "verify" => !matches!(a, "doctor" | "help"),
        "step" => !matches!(a, "guide" | "help"),
        "print" => matches!(a, "fit" | "slice" | "nest" | "submit"),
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
    }
    if !checked.is_empty() {
        for f in checked.iter().flat_map(|s| s.flags.iter().copied()) {
            if f.0 != "init-manifest" && (a == "report" || f.0 != "report") && !flags.iter().any(|&(k, _)| k == f.0) {
                flags.push(f);
            }
        }
    } else if spec.is_none() && a != "help" {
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
            ("pcb", "search") => ("args sources limit", "verbose"),
            ("pcb", "import") => ("args dir out root", "tscircuit"),
            ("pcb", "check" | "build" | "export") => ("file args contract root", "parts-engine no-parts-engine"),
            ("print", "fit") => ("machine target param", ""),
            ("print", "slice") => ("machine material intent target gcode gcode-3mf plan report preview-html preview-svg preview-layer", "supports adaptive arachne"),
            ("print", "submit") => ("printer", "supports"),
            ("print", "queue" | "status") => ("printer", ""),
            ("print", _) => ("", ""),
            ("drawing", _) => ("target section out sheet scale projection png dpi thread datum gdt profile-z dxf", ""),
            ("step", "export") => ("args out target param t threads schema backend tol vol-tol samples", "freeform no-verify allow-unverified"),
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
                "note" | "fit" | "revision" if cmd == "drawing" => json!({"type":["string","array"],"items":{"type":"string"}}),
                // A firmware command's words, and each command, init message or switch event a sim schedules.
                "firmware" | "command" | "init" | "switch" if cmd == "hw" => json!({"type":["string","array"],"items":{"type":"string"}}),
                "process" if cmd == "verify" => json!({"type":"string","enum":ink::lang::fabrication::Process::names().collect::<Vec<_>>()}),
                "schema" if cmd == "step" => json!({"type":"string","enum":["AP203","AP214IS","AP242DIS"]}),
                "threads" if cmd == "step" => json!({"type":"string","enum":["refuse","tap-drill","nominal"]}),
                "backend" if cmd == "step" => json!({"type":"string","enum":["solidcore"]}),
                "vol-tol" => json!({"type":["number","string"],"x-unit":"%"}),
                "solid" | "seed" | "bends" => json!({"type":"integer","minimum":0}),
                "mass-res" | "res" | "deflection" | "thickness-mm" | "profile-z" | "tol" | "min-clearance" | "max-dist" | "min-wall" | "nozzle" | "min-bend-radius"
                | "thickness" | "travel" | "pitch" | "margin" | "accuracy" | "lift" => {
                    json!({"type":["number","string"],"x-unit":"mm"})
                }
                "at-time" | "t" => json!({"type":["number","string"],"x-unit":"s"}),
                "clock" | "drive-phase" | "min-draft" | "max-opening-deg" => json!({"type":["number","string"],"x-unit":"deg"}),
                "per-face-min" | "qty" | "samples" | "steps" | "max-removals" => json!({"type":"integer","minimum":1}),
                "dpi" if cmd == "drawing" => json!({"type":["number","string"],"description":"Add a PNG of the PDF sheet at 72 to 1200 dots per inch."}),
                "projection" if cmd == "drawing" => json!({"type":"string","description":"Use first for the top view below the front or third (default) for above."}),
                "decimal" if cmd == "drawing" => json!({"type":"string","description":"Use comma for ISO 129-1 or point (default)."}),
                "dpi" => json!({"type":["number","string"]}),
                "args" if cmd == "step" => json!({"type":"string","description":"One path after the input file."}),
                "args" => json!({"type":"string","description":"Positional words after the file."}),
                _ => json!({"type":"string"}),
            }
        };
    }
    if id == "verify.report" {
        props["check"] = json!({"type":"string","enum":REPORTED,"default":REPORTED[0]});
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
        ("step", "export") => &[("out", "model.step")],
        ("step", "import") => &[("args", "model.ink")],
        ("print", "submit" | "queue" | "status") => &[("printer", "bench")],
        ("drawing", _) => &[("out", "drawings")],
        _ => &[],
    };
    for &(key, value) in needed {
        if props.get(key).is_none() {
            props[key] = json!({"type":"string"});
        }
        if !matches!(id.as_str(), "verify.dfm" | "verify.tool-access" | "verify.service-access" | "bench.remember" | "shop.remember") {
            required.push(key);
        }
        example[key] = json!(value);
    }
    // Inputs the CLI takes in place of one another: exactly one of a model or its BOM; out and/or vendor
    // carts; an output folder, a package folder, every part's package, or a named DXF (all a cut
    // profile writes). Each set alone is enough.
    let alternatives: Option<(&str, &[&[&str]])> = match (cmd, a) {
        ("step", "export") => Some(("oneOf", &[&["out"], &["args"]])),
        ("buy", "plan" | "export") if props.get("bom").is_some() => Some(("oneOf", &[&["file"], &["bom"]])),
        ("bom", "export") if props.get("vendor-csv").is_some() => Some(("anyOf", &[&["out"], &["vendor-csv"]])),
        ("drawing", _) if props.get("package").is_some() => Some(("anyOf", &[&["out"], &["package"], &["all-parts"], &["dxf"]])),
        _ => None,
    };
    if let Some((_, sets)) = alternatives {
        required.retain(|k| !sets.iter().any(|s| s.contains(k)));
    }
    if matches!(id.as_str(), "buy.quote" | "buy.preflight") {
        example["sku"] = json!("WCP-0995");
        summary = match a {
            "quote" => "Check available pricing for a part or SKU without contacting the vendor. A live quote may still be needed.",
            _ => "Check a part against known vendor limits without contacting the vendor. The vendor may require a live check.",
        };
    }
    if id == "print.slice" {
        example["gcode"] = json!("model.gcode");
    }
    if id == "drawing" && props.get("dpi").is_some() && props.get("projection").is_some() {
        example["dpi"] = json!(300);
        example["projection"] = json!("first");
    }
    if id == "step.export" && spec.is_none() {
        summary = "Export certified STEP. Pass freeform=true for twisted ribbons or non-elementary surfaces; threads=nominal|tap-drill for screws.";
    }
    if cmd == "pcb" {
        match a {
            "search" => {
                props["sources"]["description"] = json!("Comma-separated. Use ink_run for tscircuit, kicad or datasheets alone. Otherwise get approval and use ink_write.");
                example["args"] = json!("USB-C");
            }
            "check" | "build" | "export" => {
                props["parts-engine"]["description"] = json!("Off by default. Get approval and use ink_write to send part details to JLCPCB through your Ink account.");
                example["file"] = json!("board.tsx");
            }
            "import" => example["args"] = json!("registry:package"),
            _ => {}
        }
    }
    let network = matches!(id.as_str(), "buy.export" | "print.discover" | "print.status" | "pcb.search" | "pcb.check" | "pcb.build" | "pcb.export" | "pcb.import");
    let mut input = object(props, &required);
    if let Some((keyword, sets)) = alternatives {
        input[keyword] = sets.iter().map(|s| json!({"required": s})).collect();
    }
    Operation { id, cmd, action, write, network, summary, now: spec.and_then(|s| s.now), input, example }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(command: &'static str, action: &'static str, flags: &[(&'static str, bool)]) -> ActionSpec {
        ActionSpec { command, action, summary: "", now: None, flags: flags.to_vec() }
    }

    fn accepts(op: &Operation, input: J) -> Result<J, String> {
        ops::normalize(op.cmd, input.as_object().unwrap(), &op.input)
    }

    #[test]
    fn a_report_or_init_sequence_takes_its_checks_flags() {
        let specs = [
            spec("verify", "report", &[("min-clearance", true), ("report", true), ("target", true)]),
            spec("verify", "wall", &[("min-wall", true), ("report", true)]),
            spec("verify", "sequence", &[("init-manifest", false), ("dir", true), ("travel", true), ("min-clearance", true), ("report", true)]),
            spec("verify", "pair", &[("pair-only", false)]),
        ];
        let report = specialist_from(&specs, "verify", Some("report"), true, "");
        let given = accepts(&report, json!({"file":"arm.ink","check":"wall","min-wall":0.9,"min-clearance":0.2,"report":"out.html"})).unwrap();
        assert_eq!(given["options"]["min-clearance"], json!(0.2));
        assert!(accepts(&report, json!({"file":"arm.ink","report":"out.html","pair-only":true})).is_err(), "pair is no reported check");
        assert!(accepts(&report, json!({"file":"arm.ink","report":"out.html","check":"pair"})).is_err());
        assert!(accepts(&report, json!({"file":"arm.ink","check":"wall"})).is_err(), "a report needs --report");
        let flags = report.describe()["flags"].clone();
        assert!(flags.as_array().unwrap().contains(&json!("min-clearance")) && !flags.as_array().unwrap().contains(&json!("check")), "{flags}");

        let init = specialist_from(&specs, "verify", Some("init-sequence"), true, "");
        let props = init.input["properties"].as_object().unwrap();
        assert!(props.contains_key("min-clearance") && props.contains_key("dir") && props.contains_key("args"), "{props:?}");
        assert!(!props.contains_key("init-manifest") && !props.contains_key("report"), "init-sequence sets its own write");
    }

    #[test]
    fn a_sim_schedules_each_of_several_commands_and_firmware_words() {
        let specs = [spec("hw", "sim", &[("firmware", true), ("command", true), ("init", true), ("switch", true), ("dt", true)])];
        let sim = specialist_from(&specs, "hw", Some("sim"), false, "");
        let input = json!({"firmware":["python3","fw.py"],"command":["0:open","50:close"],"init":["a=1"],"switch":["home:10:on"]});
        let given = accepts(&sim, input).unwrap();
        assert_eq!(given["options"]["firmware"], json!(["python3", "fw.py"]));
        assert!(accepts(&sim, json!({"firmware":"python3 fw.py","command":"open"})).is_ok());
        assert!(accepts(&sim, json!({"dt":["1","2"]})).is_err(), "a single value stays single");
    }

    #[test]
    fn a_drawing_names_any_one_of_its_outputs() {
        let flags = [("out", true), ("package", true), ("all-parts", false), ("svg", true), ("dxf", true), ("profile-z", true)];
        let drawing = specialist_from(&[spec("drawing", "", &flags)], "drawing", None, true, "");
        for alone in
            [json!({"out":"drawings"}), json!({"package":"pkg"}), json!({"all-parts":true}), json!({"dxf":"panel.dxf","profile-z":1}), json!({"svg":"a.svg","dxf":"a.dxf"})]
        {
            let mut input = alone.clone();
            input["file"] = json!("panel.ink");
            assert!(accepts(&drawing, input).is_ok(), "{alone}");
        }
        assert!(accepts(&drawing, json!({"file":"panel.ink","profile-z":1})).is_err(), "a drawing says where it goes");
    }
}
