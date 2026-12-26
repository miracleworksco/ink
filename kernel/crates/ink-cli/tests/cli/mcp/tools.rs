use super::*;

pub fn files_in(dir: &Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        match p.is_dir() {
            true if !e.file_name().to_string_lossy().starts_with("ink-mcp-") => found.extend(files_in(&p)),
            true => {}
            false => _ = found.insert(p.clone(), std::fs::read(&p).unwrap_or_default()),
        }
    }
    found
}

pub const DESTS: [&str; 6] = ["probe.stl", "probe.3mf", "probe.glb", "probe.dxf", "probe.png", "probe.json"];

pub struct Took {
    pub tool: &'static str,
    pub err: bool,
    pub text: String,
    pub changed: Vec<std::path::PathBuf>,
}

pub fn to_one_tool(dir: &Path, call_on: &mut dyn FnMut(&str, Value) -> (bool, Vec<Value>), args: Value) -> Took {
    for d in DESTS {
        std::fs::write(dir.join(d), "old").unwrap();
    }
    let mut took = Vec::new();
    for tool in ["ink", "ink_write"] {
        let before = files_in(dir);
        let (err, c) = call_on(tool, args.clone());
        let text = c[0]["text"].as_str().unwrap_or("").to_string();
        if err && text.contains("tool with these arguments") {
            continue;
        }
        let changed = files_in(dir).into_iter().filter(|(p, b)| before.get(p) != Some(b)).map(|(p, _)| p).collect();
        took.push(Took { tool, err, text, changed });
    }
    assert!(took.len() == 1, "{args} is one tool's, not {:?}", took.iter().map(|t| t.tool).collect::<Vec<_>>());
    took.pop().unwrap()
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to ink mcp's tools, their hints, or the command table's options")]
fn mcp_every_call_is_one_tools_and_its_hints_say_what_it_does() {
    use ink::lang::command::Writes;
    let s = Scratch::new("mcp-hints");
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[]);
    let tools = srv.rpc(1, "tools/list", json!({}))["result"]["tools"].as_array().cloned().unwrap_or_default();
    let hints = |t: &Value| ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"].map(|h| t["annotations"][h].as_bool());
    for t in &tools {
        assert!(t["title"].is_string() && hints(t).iter().all(Option::is_some), "{} gives a title and all four hints: {}", t["name"], pretty(t));
    }
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names[..2] == ["ink", "ink_write"], "a tool that reads and one that writes, then one per command: {names:?}");
    let hint = |name: &str| hints(tools.iter().find(|t| t["name"] == name).unwrap());
    assert!(hint("ink") == [Some(true), Some(false), Some(true), Some(false)] && hint("ink_write") == [Some(false), Some(true), Some(true), Some(false)], "{tools:?}");
    let writing: Vec<&str> = names[2..].iter().copied().filter(|n| hint(n) == [Some(false), Some(true), Some(true), Some(false)]).collect();
    let reading = names[2..].iter().filter(|n| hint(n) == [Some(true), Some(false), Some(true), Some(false)]).count();
    assert!(
        writing == ["ink_slice", "ink_mesh", "ink_render", "shop_profile_remember"] && reading + writing.len() == names.len() - 2,
        "a declared tool that may write a file says so: {writing:?}"
    );
    let meta = &tools[1]["_meta"]["ink/writes"];
    assert!(
        meta["mesh"] == json!({"always": true, "given": []})
            && meta["slice"] == json!({"always": false, "given": ["out"]})
            && meta["render"] == json!({"always": false, "given": ["out"]})
            && meta.get("check").is_none(),
        "ink_write says which calls write: {meta}"
    );
    let commands: Vec<_> = ink_cli::commands(ink::registry()).into_iter().filter(|c| !matches!(c.0, "mcp" | "plugins")).collect();
    let wrote = par(commands.len(), |i| {
        let (cmd, opts) = commands[i];
        let s = Scratch::new(&format!("mcp-hints-{cmd}"));
        let model = s.model("ball.ink", "(import \"std\")\n(body b (shape (sphere 5)))\n");
        let file = (!ink_cli::NO_FILE.contains(&cmd)).then_some(&model);
        // ink shop writes under HOME: this scratch's, never the user's.
        let home = s.path("home");
        let mut srv = Server::start(&s.to_string_lossy(), &s, &[("HOME", home.as_str())]);
        let mut id = 0;
        let mut call_on = |tool: &str, args: Value| {
            id += 1;
            srv.call_on(id, tool, args)
        };
        let mut wrote = Vec::new();
        let base = to_one_tool(&s, &mut call_on, json!({"command": cmd, "file": file}));
        assert!(base.tool == "ink" || !base.changed.is_empty(), "ink {cmd} on {} changed nothing: {}", base.tool, cut(&base.text));
        for o in opts {
            let mut written = false;
            for d in DESTS {
                let t = to_one_tool(&s, &mut call_on, json!({"command": cmd, "file": file, "options": {o.name: d}}));
                assert!(t.tool == "ink_write" || t.changed.is_empty(), "ink {cmd} {{{}: {d}}} ran on the read-only tool and changed {:?}: {}", o.name, t.changed, cut(&t.text));
                written |= o.writes != Writes::No && !t.err && t.tool == "ink_write" && t.changed.contains(&s.join(d));
            }
            assert!(o.writes == Writes::No || written, "ink {cmd} --{} writes, yet wrote no destination it was given", o.name);
            if written {
                wrote.push(format!("{cmd} {}", o.name));
            }
        }
        wrote
    });
    let wrote: Vec<String> = wrote.into_iter().flatten().collect();
    assert!(wrote == ["slice out", "mesh out", "render out"], "the options that write wrote: {wrote:?}");
}

#[test]
fn mcp_no_encoding_of_an_option_or_word_writes_a_file() {
    let s = Scratch::new("mcp-encodings");
    let model = s.model("ball.ink", "(import \"std\")\n(body b (shape (sphere 5)))\n");
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[]);
    let mut id = 0;
    let mut call_on = |tool: &str, args: Value| {
        id += 1;
        srv.call_on(id, tool, args)
    };
    for opts in [json!({"out=probe.dxf": true}), json!({"out=probe.dxf": "x"}), json!({"OUT": "probe.dxf"}), json!({"out ": "probe.dxf"}), json!({"--out": "probe.dxf"})] {
        for tool in ["ink", "ink_write"] {
            let before = files_in(&s);
            let (err, c) = call_on(tool, json!({"command": "slice", "file": model, "options": opts}));
            assert!(err && text(&c).contains("is no option name") && files_in(&s) == before, "{tool} slice {opts}: {}", cut(text(&c)));
        }
    }
    for args in [
        json!({"command": "slice", "file": model, "options": {"keys": "kind --out=probe.dxf"}}),
        json!({"command": "check", "file": "--out=probe.dxf"}),
        json!({"command": "help", "query": "--out=probe.dxf"}),
    ] {
        let t = to_one_tool(&s, &mut call_on, args.clone());
        assert!(t.tool == "ink" && t.changed.is_empty(), "{args} on {}: {:?} {}", t.tool, t.changed, cut(&t.text));
    }
}

#[test]
fn every_option_example_in_the_declared_tools_runs() {
    let s = Scratch::new("mcp-examples");
    let model = s.model(
        "examples.ink",
        "(import \"std\")\n(param w 40 (tol -1 1))\n(param h 5)\n(def reach (* 2 w))\n(t-span 0 2s)\n(body arm (shape (box w 10 h)) (attr density 1.24g/cm3))\n(body base (shape (move (box 60 60 5) 0 0 -10)))\n(assembly root (instance arm arm) (instance base base))\n(require fit (clearance (shape-of arm) (shape-of base) 1))\n",
    );
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[]);
    let tools = srv.rpc(1, "tools/list", json!({}));
    let mut ran = 0;
    for t in tools["result"]["tools"].as_array().unwrap().iter().filter(|t| t["name"] != "ink" && t["name"] != "ink_write") {
        let tool = t["name"].as_str().unwrap();
        let props = t["inputSchema"]["properties"].as_object().unwrap();
        let mut call = serde_json::Map::new();
        if props.contains_key("file") {
            call.insert("file".into(), json!(model));
        }
        for (k, schema) in props {
            if let Some(ex) = schema.get("examples").and_then(Value::as_array).and_then(|a| a.first()) {
                call.insert(k.clone(), ex.clone());
            }
        }
        if tool == "ink_ray" {
            call.remove("rays");
        }
        if tool == "ink_distance" {
            call.insert("a".into(), json!("root/arm"));
            call.insert("b".into(), json!("root/base"));
        }
        if call.len() <= usize::from(props.contains_key("file")) {
            continue;
        }
        ran += 1;
        let (err, c) = srv.call_on(ran, tool, Value::Object(call.clone()));
        assert!(!err, "{tool} {:?}, as its schema examples give it: {}", call, cut(text(&c)));
    }
    assert!(ran >= 10, "the declared tools' schema examples: {ran} of them in {tools}");
}

#[test]
fn mcp_declares_a_tool_per_command_its_options_typed() {
    let s = Scratch::new("mcp-declared");
    let mut srv = Server::start(ROOT, &s, &[]);
    let tools = srv.rpc(1, "tools/list", json!({}))["result"]["tools"].as_array().cloned().unwrap_or_default();
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    let per_command: Vec<String> = ink_cli::commands(ink::registry())
        .into_iter()
        .map(|c| c.0)
        .filter(|c| !matches!(*c, "mcp" | "help" | "shop" | "plugins"))
        .map(|c| format!("ink_{}", c.replace('-', "_")))
        .chain(["shop_profile_read".into(), "shop_profile_remember".into()])
        .collect();
    assert!(names[..2] == ["ink", "ink_write"] && names[2..] == per_command, "ink and ink_write, a tool per command, then the shop memory tools: {names:?}");
    let tool = |n: &str| tools.iter().find(|t| t["name"] == n).unwrap();
    let props = |n: &str| tool(n)["inputSchema"]["properties"].as_object().cloned().unwrap_or_default();
    for t in &tools[2..tools.len() - 2] {
        let schema = &t["inputSchema"];
        let keys: Vec<&String> = schema["properties"].as_object().map(|p| p.keys().collect()).unwrap_or_default();
        assert!(
            t["title"].is_string()
                && t["description"].as_str().is_some_and(|d| !d.is_empty())
                && schema["type"] == "object"
                && schema["additionalProperties"] == false
                && ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"].iter().all(|h| t["annotations"][h].is_boolean())
                && keys.contains(&&"timeout_s".to_string())
                && !keys.iter().any(|k| ["command", "options", "compact", "timeout"].contains(&k.as_str())),
            "a declared tool takes its options as arguments, typed: {}",
            pretty(t)
        );
    }
    let require = props("ink_require");
    let mut keys: Vec<&str> = require.keys().map(String::as_str).collect();
    keys.sort();
    assert!(
        keys == ["all", "file", "imports", "keys", "name", "nominal", "param", "plain", "require_proven", "res", "t", "t-span", "timeout_s"]
            && tool("ink_require")["inputSchema"]["required"] == json!(["file"])
            && require["param"]["type"] == json!(["string", "array"])
            && require["param"]["items"] == json!({"type": "string"})
            && require["res"]["type"] == json!(["number", "string"])
            && require["imports"]["type"] == "boolean"
            && require["require_proven"]["type"] == "boolean"
            && require["t-span"]["type"] == "string"
            && require["name"]["description"].as_str().is_some_and(|d| d.contains("only this requirement")),
        "ink_require's options, each typed and saying what it does: {}",
        pretty(&json!(require))
    );
    let (eval, render, spec) = (props("ink_eval"), props("ink_render"), tool("ink_spec"));
    assert!(
        eval["points"]["oneOf"].as_array().map(Vec::len) == Some(3) && eval["points"]["examples"] == json!([[[0, 0, 0]]]),
        "points accept a single [x,y,z], a list [[x,y,z],...], or @file.json: {}",
        pretty(&eval["points"])
    );
    assert!(render["view"]["type"] == json!(["string", "array"]) && render["hide"]["type"] == json!(["string", "array"]), "{}", pretty(&json!(render)));
    assert!(
        spec["inputSchema"]["required"] == json!([]) && spec["inputSchema"]["properties"].get("file").is_none() && spec["inputSchema"]["properties"]["section"]["type"] == "string",
        "a command on no file takes none: {}",
        pretty(spec)
    );
    assert!(
        props("ink_interfere").contains_key("nominal") && !props("ink_check").contains_key("nominal") && !props("ink_mesh").contains_key("nominal"),
        "nominal is advertised only on require and interfere"
    );
}

/// Runs the same call on `ink` and on the command's own tool, and says they answer alike.
fn on_both(srv: &mut Server, id: u64, cmd: &str, file: Option<&str>, options: Value) -> (bool, Value) {
    fn untimed(v: &mut Value) {
        match v {
            Value::Object(o) => {
                o.remove("ms");
                o.values_mut().for_each(untimed);
            }
            Value::Array(l) => l.iter_mut().for_each(untimed),
            _ => {}
        }
    }
    let mut flat = options.clone();
    if let Some(f) = file {
        flat["file"] = json!(f);
    }
    let tool = format!("ink_{}", cmd.replace('-', "_"));
    let answers: Vec<(bool, Value)> = [("ink", json!({"command": cmd, "file": file, "options": options})), (tool.as_str(), flat)]
        .into_iter()
        .enumerate()
        .map(|(k, (t, args))| {
            let (err, c) = srv.call_on(id + k as u64, t, args);
            let mut v: Value = serde_json::from_str(text(&c)).unwrap_or_else(|e| panic!("{t} {cmd}: non-JSON ({e}): {}", cut(text(&c))));
            untimed(&mut v);
            (err, v)
        })
        .collect();
    assert!(answers[0] == answers[1], "{tool} answers as ink's {cmd}:\n{}\n{}", pretty(&answers[0].1), pretty(&answers[1].1));
    answers[1].clone()
}

#[test]
fn mcp_a_declared_tool_answers_as_the_ink_tool_does() {
    let s = Scratch::new("mcp-declared-calls");
    let (shelf, sphere) = (fixture("shelf.ink"), fixture("sphere.ink"));
    let plate = s.model("plate.ink", "(import \"std\")\n(param w 40)\n(body plate (shape (box w 20 4)))\n(require wide (value w >= 30))\n");
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_CACHE", "1")]);
    let (err, d) = on_both(&mut srv, 1, "check", Some(&shelf), json!({}));
    assert!(!err && d["ok"] == true && d["assemblies"].as_array().is_some_and(|a| !a.is_empty()), "{}", cut(&d.to_string()));
    let (err, d) = on_both(&mut srv, 3, "require", Some(&plate), json!({}));
    assert!(!err && verdict(&d["requirements"][0]).starts_with("holds"), "{}", pretty(&d));
    let (_, d) = on_both(&mut srv, 5, "require", Some(&plate), json!({"param": ["w=20"], "name": "wide"}));
    assert!(verdict(&d["requirements"][0]).starts_with("fails"), "a param set by the typed list: {}", pretty(&d));
    let (err, d) = on_both(&mut srv, 7, "bounds", Some(&shelf), json!({"target": "root/board"}));
    let min = &d["targets"][0]["min"];
    assert!(!err && (min[0].as_f64().unwrap_or(f64::NAN) + 150.0).abs() < 1.0 && (min[2].as_f64().unwrap_or(f64::NAN) - 45.0).abs() < 1.0, "{}", pretty(&d));
    let (err, d) = on_both(&mut srv, 9, "eval", Some(&shelf), json!({"points": [[0, 0, 0], [1, 2, 3]], "keys": "point"}));
    assert!(!err && d["targets"][0]["results"]["rows"].as_array().map(Vec::len) == Some(2), "{}", pretty(&d));
    let (err, d) = on_both(&mut srv, 100, "eval", Some(&shelf), json!({"points": [0, 0, 0], "keys": "point"}));
    assert!(!err && d["targets"][0]["results"]["rows"].as_array().map(Vec::len) == Some(1), "single-point array: {}", pretty(&d));
    let cli_empty_pts = s.ink(["eval", &shelf, "--points", "[]", "--compact"]).ok();
    let (err, c) = srv.call_on(102, "ink_eval", json!({"file": shelf, "points": []}));
    assert!(!err && serde_json::from_str::<Value>(text(&c)).unwrap()["targets"] == cli_empty_pts["targets"], "empty points matches CLI: {}", cut(text(&c)));
    let cli_empty_rays = s.ink(["ray", &shelf, "--rays", "[]", "--compact"]).ok();
    let (err, c) = srv.call_on(103, "ink_ray", json!({"file": shelf, "rays": []}));
    assert!(!err && serde_json::from_str::<Value>(text(&c)).unwrap()["rays"] == cli_empty_rays["rays"], "empty rays matches CLI: {}", cut(text(&c)));
    let (err, c) = srv.call_on(11, "ink_mass", json!({"file": sphere, "density": "1g/cm3"}));
    let mass = serde_json::from_str::<Value>(text(&c)).map_or(f64::NAN, |d| d["targets"][0]["mass"].as_f64().unwrap_or(f64::NAN));
    let exact = 4.0 / 3.0 * std::f64::consts::PI * 20f64.powi(3) * 1e-3;
    assert!(!err && (mass / exact - 1.0).abs() < 0.02, "a sphere r 20 at 1 g/cm3 weighs {exact:.2} g: {}", cut(text(&c)));
    let before = files_in(&s);
    let (err, c) = srv.call_on(12, "ink_render", json!({"file": sphere, "size": 64}));
    let kinds: Vec<&str> = c.iter().map(|x| x["type"].as_str().unwrap_or("")).collect();
    assert!(!err && kinds == ["text", "image"] && files_in(&s) == before, "render without out shows its picture and writes none: {kinds:?}");
    let (err, c) = srv.call(120, json!({"command": "render", "file": sphere, "options": {"size": 64, "out": []}}));
    assert!(!err && !text(&c).contains("writes a file here") && files_in(&s) == before, "empty list on non-JSON-list option like out is omitted: {}", cut(text(&c)));
    let (err, c) = srv.call_on(13, "ink_mesh", json!({"file": sphere, "out": "ball.stl", "res": 2}));
    assert!(!err && std::fs::metadata(s.join("ball.stl")).is_ok_and(|m| m.len() > 0), "mesh writes the file out names: {}", cut(text(&c)));
    let (err, c) = srv.call_on(14, "ink_spec", json!({"section": "motion"}));
    assert!(!err && text(&c).starts_with("## Motion"), "{}", cut(text(&c)));
    let before_bad_mesh = files_in(&s);
    let (err, c) = srv.call_on(15, "ink_mesh", json!({"file": sphere, "out": false, "res": 2}));
    assert!(err && text(&c).contains("'out' expects string") && files_in(&s) == before_bad_mesh, "invalid out leaves filesystem untouched: {}", cut(text(&c)));
    let wrong = [
        (json!({"file": shelf, "bogus": 1}), "unknown option --bogus"),
        (json!({"file": shelf, "bogus": null}), "unknown option --bogus"),
        (json!({"file": shelf, "bogus": false}), "unknown option --bogus"),
        (json!({"file": shelf, "bogus": []}), "unknown option --bogus"),
        (json!({}), "'check' needs a file"),
        (json!({"file": shelf, "query": "x"}), "'check' takes no query: it reads a file, and its options are arguments beside file"),
        (json!({"file": shelf, "timeout_s": -1}), "timeout_s is a number of seconds above 0"),
    ];
    for (id, (args, says)) in wrong.into_iter().enumerate() {
        let (err, c) = srv.call_on(20 + id as u64, "ink_check", args.clone());
        assert!(err && text(&c).contains(says), "{args} is an error saying {says:?}: {}", cut(text(&c)));
    }
    let st = srv.close();
    assert!(st.code() == Some(0), "{st:?}");
}
