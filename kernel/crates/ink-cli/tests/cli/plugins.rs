//! A plugin found by its manifest (src/plugin.rs) is one of ink's commands: on the command line,
//! in help and spec, and on the two MCP tools. The mock here prints its words, its environment
//! and a picture's path as JSON.
use crate::common::*;
use crate::mcp::{Server, until};
use serde_json::{Value, json};

const GUIDE: &str = "# Mock guide\n\nIntro.\n\n## Boards\n\nBoard words.\n\n## Fab\n\nFab words.\n";

/// A plugin dir in the scratch: `plugin/mock.ink-plugin.json`, its `bin/mock`, its `pic.png`, and `GUIDE.md` above.
fn mock(s: &Scratch) -> String {
    s.model("GUIDE.md", GUIDE);
    s.model("plugin/pic.png", "PNG!");
    s.model("home/.keep", "");
    let script = "#!/bin/sh\n[ \"$1\" = hang ] && { sleep 300 & echo $! > \"$INK_PLUGIN_DIR/../sleeper.pid\"; wait; }\nargs=\"\"\nfor a in \"$@\"; do args=\"$args${args:+,}\\\"$a\\\"\"; done\n\
        printf '{\"ok\":true,\"args\":[%s],\"dir\":\"%s\",\"root\":\"%s\",\"command\":\"%s\",\"files\":{\"3d.png\":\"%s/pic.png\"}}\\n' \"$args\" \"$INK_PLUGIN_DIR\" \"$INK_PLUGIN_ROOT\" \"$INK_PLUGIN_COMMAND\" \"$INK_PLUGIN_DIR\"\n\
        [ \"$1\" = fail ] && exit 4\nexit 0\n";
    let exe = s.model("plugin/bin/mock", script);
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let manifest = json!({
        "name": "mock",
        "supplier_protocol": "ink-account-v1",
        "summary": "A mock plugin.",
        "spec_section": "Mockery",
        "spec_file": "../GUIDE.md",
        "executable": "bin/mock",
        "commands": [
            {"name": "pcb", "help": "Mock boards: look, make.", "read_help": "Mock boards: look.", "write_help": "Mock boards: make.",
             "writes": "by_action", "writes_when_action": ["make"], "reads_words": true, "image_fields": ["files.3d.png"]},
            {"name": "check", "help": "Never ink's check."},
            {"name": "mill", "help": "Mock mill.", "writes": "yes"},
        ],
    });
    s.model("plugin/mock.ink-plugin.json", &manifest.to_string());
    s.model("plugin/broken.ink-plugin.json", "{ not json");
    s.path("plugin")
}

fn with(s: &Scratch, plugins: &str, args: &[&str]) -> Run {
    s.ink(args).env("INK_NO_PLUGINS", "0").env("HOME", s.path("home")).env("INK_PLUGINS", plugins).run()
}

#[test]
fn old_electronics_warns_once_beside_the_answer() {
    let s = Scratch::new("plugins-electronics");
    mock(&s);
    let home = s.path("home");
    let exe = "electronics/bin/ink-electronics";
    let dir = "home/.ink/plugins";
    std::fs::create_dir_all(s.join(dir).join("electronics/bin")).unwrap();
    std::fs::copy(s.join("plugin/bin/mock"), s.join(dir).join(exe)).unwrap();
    let mut m = json!({"name":"electronics", "executable":exe, "commands":[{"name":"pcb", "help":"Boards", "reads_words":true}]});
    let file = s.model(&format!("{dir}/ink-electronics.ink-plugin.json"), &m.to_string());
    let check = || with(&s, "", &["pcb", "check"]);
    let old = check();
    assert_eq!(old.code, Some(0));
    assert_eq!(old.stderr.lines().count(), 1);
    assert!(old.stderr.contains("wrong pads") && old.stderr.contains("ink plugins install") && old.stderr.contains("build the board again"));

    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", ""), ("HOME", &home)]);
    for id in 1..=2 {
        let (err, blocks) = srv.call(id, json!({"command":"pcb", "query":"check"}));
        assert!(!err);
        assert_eq!(blocks[0]["text"].as_str().unwrap().trim(), old.stdout.trim());
        assert_eq!(blocks.len(), if id == 1 { 2 } else { 1 });
        if id == 1 {
            assert_eq!(blocks[1]["text"], old.stderr.trim());
        }
    }
    srv.close();
    for version in ["0.3.9", "0.3.10", "0.4.0", "unknown"] {
        m["version"] = json!(version);
        std::fs::write(&file, m.to_string()).unwrap();
        let ran = check();
        assert_eq!(ran.stdout, old.stdout);
        assert_eq!(ran.stderr.is_empty(), version != "0.3.9", "{ran:?}");
    }
}

#[test]
fn pcb_never_sends_supplier_work_to_a_legacy_plugin_even_with_the_same_version() {
    let s = Scratch::new("pcb-upgrade");
    let home = s.path("home");
    let dir = "home/.ink/plugins";
    let exe = "electronics/bin/ink-electronics";
    let ran = s.join("ran");
    let script = s.model(&format!("{dir}/{exe}"), "#!/bin/sh\ntouch \"$INK_PLUGIN_DIR/../../../ran\"\necho '{\"ok\":true}'\n");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut current: Value = serde_json::from_str(include_str!("../../../../../electronics/bin/ink-electronics.ink-plugin.json")).unwrap();
    current["executable"] = json!(exe);
    let mut old = current.clone();
    old.as_object_mut().unwrap().remove("supplier_protocol");
    let file = s.model(&format!("{dir}/ink-electronics.ink-plugin.json"), &old.to_string());
    for args in [
        &["search", "LED", "--sources=jlcpcb"][..],
        &["import", "C123"],
        &["build", "b.tsx"],
        &["export", "b.tsx", "--no-parts-engine", "--parts-engine"],
        &["--root", "here", "check", "b.tsx", "--parts-engine=true"],
        &["mcp"],
        &["tsci", "search", "LED"],
    ] {
        let out = s.ink(["pcb"].iter().chain(args)).env("INK_NO_PLUGINS", "0").env("INK_PLUGINS", "").env("HOME", &home).env("INK_OFFLINE", "1").run();
        assert!(out.code == Some(1) && out.stdout.contains("ink plugins install") && !ran.exists(), "{args:?}: {out:?}");
    }
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", ""), ("HOME", &home), ("INK_PRIVATE_WORKSPACE", "1")]);
    for (id, args) in [
        (1, json!({"command":"pcb","query":"search LED","options":{"sources":"jlcpcb"}})),
        (2, json!({"operation":"pcb.build","input":{"file":"b.tsx","parts_engine":true,"no_parts_engine":true}})),
        (3, json!({"command":"pcb","query":"export b.tsx"})),
    ] {
        let (err, blocks) = srv.call_on(id, "ink_write", args);
        assert!(err && blocks[0]["text"].as_str().unwrap().contains("ink plugins install") && !ran.exists(), "{blocks:?}");
    }
    let (err, _) = srv.call(4, json!({"command":"pcb","query":"check b.tsx"}));
    assert!(!err && ran.exists(), "an ordinary check never needed the parts engine");
    srv.close();
    std::fs::write(&file, current.to_string()).unwrap();
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", ""), ("HOME", &home)]);
    let build = json!({"command":"pcb","query":"build b.tsx"});
    assert!(!srv.call_on(1, "ink_write", build.clone()).0);
    // A running MCP server outlives a replacement of a plugin on disk.
    std::fs::remove_file(&ran).unwrap();
    std::fs::write(file, old.to_string()).unwrap();
    assert!(srv.call_on(2, "ink_write", build).0 && !ran.exists());
    srv.close();
}

#[test]
fn only_diagnostics_report_a_missing_plugin_that_ink_replaces_entirely() {
    let s = Scratch::new("plugins-shadowed");
    let model = s.model("plate.ink", "(import \"std\") (body plate (shape (box 2 2 1)))");
    let manifest = |names: &[&str]| {
        let commands: Vec<_> = names.iter().map(|name| json!({"name": name, "help": "unused"})).collect();
        s.model("stale.ink-plugin.json", &json!({"name": "stale", "executable": "missing", "commands": commands}).to_string())
    };
    let file = manifest(&["check", "mass"]);
    let check = || with(&s, &file, &["check", &model]);
    let clean = check();
    assert!(clean.code == Some(0) && clean.stderr.is_empty(), "{clean:?}");
    let doctor: Value = serde_json::from_str(&with(&s, &file, &["doctor", "--json"]).stdout).unwrap();
    let plugins = doctor["checks"].as_array().unwrap().iter().find(|c| c["id"] == "plugins").unwrap();
    assert!(plugins["details"]["broken"][0]["error"].as_str().unwrap().contains("missing"), "{plugins}");
    manifest(&["check", "extra"]);
    assert!(check().stderr.contains("stale.ink-plugin.json left out"));
}

#[test]
fn a_plugin_is_one_of_inks_commands() {
    let s = Scratch::new("plugins-cli");
    let dir = mock(&s);
    let (none, empty) = (|a: &[&str]| with(&s, "", a).stdout, s.path("home"));
    let some = |a: &[&str]| with(&s, &dir, a);
    let plugins = "\nplugins (ink help COMMAND: where each comes from):\n  pcb         Mock boards: look, make.\n  mill        Mock mill.\n";
    let help = some(&["--help"]);
    assert!(help.stdout.contains(plugins) && help.stderr.contains("broken.ink-plugin.json left out: not JSON"), "{}\n{}", help.stdout, help.stderr);
    assert_eq!(help.stdout.replace(plugins, ""), none(&["--help"]), "a plugin adds its section to --help and nothing else");
    assert_eq!(with(&s, &empty, &["--help"]).stdout, Ink::new(["--help"]).text(), "a directory of no plugins is none");
    let exe = std::path::Path::new(&dir).canonicalize().unwrap().join("bin/mock");
    assert_eq!(
        some(&["help", "pcb"]).stdout,
        format!("ink pcb: Mock boards: look, make.\nFrom plugin mock ({}): A mock plugin.\nFull guide: ink spec --section Mockery\n", exe.display())
    );
    assert_eq!(some(&["help", "check"]).stdout, none(&["help", "check"]), "ink's own commands are never a plugin's");
    let contents = some(&["spec", "--contents"]).stdout;
    assert_eq!(contents, none(&["spec", "--contents"]) + "## Mockery\n### Mockery/Boards\n### Mockery/Fab\n");
    assert_eq!(some(&["spec", "--section", "mockery"]).stdout, GUIDE);
    assert_eq!(some(&["spec", "--section", "Mockery/Fab"]).stdout, "## Fab\n\nFab words.\n");
    assert_eq!(some(&["spec", "--section", "Tour"]).stdout, none(&["spec", "--section", "Tour"]));
    let ran = s
        .ink(["pcb", "--", "look", "board.tsx", "--views", "3d"])
        .env("INK_NO_PLUGINS", "0")
        .env("HOME", s.path("home"))
        .env("INK_PLUGINS", &dir)
        .env("INK_PLUGIN_ROOT", "/tmp/project-root")
        .run();
    let out: Value = serde_json::from_str(&ran.stdout).unwrap_or_else(|e| panic!("{e}: {ran:?}"));
    assert!(ran.code == Some(0) && out["args"] == json!(["look", "board.tsx", "--views", "3d"]) && out["command"] == "pcb", "{ran:?}");
    assert_eq!(out["dir"].as_str().map(std::path::PathBuf::from), Some(exe.parent().unwrap().parent().unwrap().to_path_buf()));
    assert_eq!(out["root"].as_str(), Some("/tmp/project-root"), "caller's INK_PLUGIN_ROOT project scope is preserved");
    assert_eq!(some(&["pcb", "fail"]).code, Some(4), "ink exits with the plugin's code");
    assert_eq!(with(&s, &dir, &["mill"]).code, Some(0));
    let off = s.ink(["pcb"]).env("INK_NO_PLUGINS", "1").env("INK_PLUGINS", &dir).run();
    assert!(off.code == Some(1) && off.stdout.contains("unknown command 'pcb'"), "INK_NO_PLUGINS=1 loads none: {off:?}");
}

/// A first-party plugin's command missing from an ink that has the plugin is no
/// call to install it: an installed drawings answers `drawing`, not `draw`.
#[test]
fn an_installed_plugin_is_not_said_to_be_lacking() {
    let s = Scratch::new("plugins-installed");
    let dir = mock(&s);
    s.model("plugin/drawings.ink-plugin.json", &json!({"name": "drawings", "executable": "bin/mock", "commands": [{"name": "drawing", "help": "Drawings."}]}).to_string());
    let out: Value = serde_json::from_str(&with(&s, &dir, &["draw"]).stdout).unwrap();
    let hint = out["error"]["hint"].as_str().unwrap_or("");
    assert!(out["error"]["message"] == "unknown command 'draw'" && !hint.contains("lacks"), "{}", pretty(&out));
}

#[test]
fn a_plugin_is_on_the_mcp_tools_that_read_and_write() {
    let s = Scratch::new("plugins-mcp");
    let dir = mock(&s);
    let home = s.path("home");
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", &dir), ("HOME", &home)]);
    let tools = srv.rpc(1, "tools/list", json!({}))["result"]["tools"].clone();
    let (read, write) = (&tools[0], &tools[1]);
    let names = |t: &Value| t["inputSchema"]["properties"]["command"]["enum"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
    let listed: Vec<&str> = tools.as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(
        listed[..2] == ["ink", "ink_write"] && !listed.contains(&"ink_pcb") && !listed.contains(&"ink_mill") && read["inputSchema"]["properties"]["query"].is_object(),
        "a plugin's commands are on ink and ink_write, with no tool of their own: {}",
        pretty(&tools)
    );
    assert!(names(read).contains(&"pcb".into()) && !names(read).contains(&"mill".into()) && names(write).ends_with(&["pcb".into(), "mill".into()]));
    let (rd, wd) = (read["description"].as_str().unwrap(), write["description"].as_str().unwrap());
    assert!(
        rd.contains("\npcb: Mock boards: look.\nhelp: ") && !rd.contains("mill:") && rd.contains("pcb make") && wd.ends_with("\npcb: Mock boards: make.\nmill: Mock mill."),
        "{rd}\n{wd}"
    );
    let meta = &write["_meta"]["ink/writes"];
    assert!(meta["pcb"] == json!({"always": false, "given": [], "actions": ["make"]}) && meta["mill"] == json!({"always": true, "given": []}), "{meta}");

    let (err, c) = srv.call(2, json!({"command": "pcb", "query": "look", "file": "board.tsx"}));
    let out: Value = serde_json::from_str(c[0]["text"].as_str().unwrap()).unwrap();
    assert!(!err && out["args"] == json!(["look", "board.tsx"]) && out["command"] == "pcb", "query words come before the file, with no --compact: {out}");
    assert_eq!(c.get(1), Some(&json!({"type": "image", "data": "UE5HIQ==", "mimeType": "image/png"})), "the picture at files.3d.png is shown");
    let (_, c) = srv.call(3, json!({"command": "pcb", "query": "look board.tsx"}));
    assert_eq!(serde_json::from_str::<Value>(c[0]["text"].as_str().unwrap()).unwrap()["args"], json!(["look", "board.tsx"]));
    for (id, tool, args, other) in [
        (4, "ink", json!({"command": "pcb", "query": "make board.tsx"}), "ink_write"),
        (5, "ink_write", json!({"command": "pcb", "query": "look"}), "ink"),
        (6, "ink", json!({"command": "mill"}), "ink_write"),
    ] {
        let (err, c) = srv.call_on(id, tool, args.clone());
        let text = c[0]["text"].as_str().unwrap();
        assert!(err && text.contains(&format!("call the `{other}` {}", ink_cli::REFUSED)), "{args} on {tool}: {text}");
    }
    let (err, c) = srv.call_on(7, "ink_write", json!({"command": "pcb", "query": "make", "file": "board.tsx", "options": {"out": "fab", "no-routing": true}}));
    let out: Value = serde_json::from_str(c[0]["text"].as_str().unwrap()).unwrap();
    assert!(!err && out["args"] == json!(["make", "board.tsx", "--out=fab", "--no-routing"]), "{out}");
    let (err, c) = srv.call(8, json!({"command": "pcb", "query": "fail"}));
    assert!(err && c.len() == 1, "a failed call shows no picture: {c:?}");
    let (err, c) = srv.call(9, json!({"command": "pcb", "query": "look", "file": "board.tsx", "options": {"views": []}}));
    let out: Value = serde_json::from_str(c[0]["text"].as_str().unwrap()).unwrap();
    assert!(!err && out["args"] == json!(["look", "board.tsx"]), "empty plugin list omits the flag: {out}");
    srv.close();
}

#[test]
fn pcb_supplier_calls_need_approval_before_the_plugin_gets_account_access() {
    let s = Scratch::new("pcb-approval");
    let dir = mock(&s);
    // Observe only whether the variable is passed. No key, Bun or network.
    s.model("plugin/bin/mock", "#!/bin/sh\nif [ \"${INK_CLOUD_API_KEY+x}\" ]; then echo '{\"account\":true}'; else echo '{\"account\":false}'; fi\n");
    let manifest = json!({"name":"mock", "executable":"bin/mock", "supplier_protocol":"ink-account-v1", "commands":[{"name":"pcb","help":"Boards","reads_words":true,
        "writes":"by_action", "reads_when_action":["check","search"], "writes_when_action":["import","build","export"]}]});
    s.model("plugin/mock.ink-plugin.json", &manifest.to_string());
    let home = s.path("home");
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", &dir), ("HOME", &home), ("INK_CLOUD_API_KEY", "")]);
    let mut id = 0;
    let mut check = |args: Value, writes: bool, supplier: bool| {
        let read = if args.get("operation").is_some() { "ink_run" } else { "ink" };
        for name in [read, "ink_write"] {
            id += 1;
            let (err, c) = srv.call_on(id, name, args.clone());
            let text = c[0]["text"].as_str().unwrap();
            if (writes || supplier) == (name == "ink_write") {
                assert!(!err && serde_json::from_str::<Value>(text).unwrap()["account"] == supplier, "{name} {args}: {text}");
            } else {
                assert!(err && text.contains(if name == read { "ink_write" } else { read }), "{name} {args}: {text}");
            }
        }
    };
    check(json!({"operation":"pcb.check","input":{"file":"b.tsx"}}), false, false);
    check(json!({"operation":"pcb.check","input":{"file":"b.tsx","parts_engine":true}}), false, true);
    check(json!({"operation":"pcb.search","input":{"args":"USB-C"}}), false, true);
    check(json!({"operation":"pcb.search","input":{"args":"USB-C","sources":"kicad, tscircuit,datasheets"}}), false, false);
    check(json!({"command":"pcb","query":"search","options":{"help":true}}), false, false);
    for (sources, live) in
        [(json!([]), true), (json!(", ,"), true), (json!(["tscircuit", "digikey", "kicad"]), true), (json!("mouser,ti"), true), (json!(["kicad", "datasheets"]), false)]
    {
        check(json!({"command":"pcb","query":"search USB-C","options":{"sources":sources}}), false, live);
    }
    for action in ["check", "build", "export"] {
        for (options, live) in [(json!({"parts-engine":true}), true), (json!({"parts_engine":"false"}), false), (json!({"parts-engine":true,"no-parts-engine":true}), false)] {
            check(json!({"command":"pcb","query":action,"file":"b.tsx","options":options}), action != "check", live);
        }
    }
    for (part, registry, live) in [("C123", false, true), ("LCSC:C123", true, true), ("registry:pkg", false, false), ("C123", true, false)] {
        check(json!({"command":"pcb","query":format!("import {part}"),"options":{"tscircuit":registry}}), true, live);
    }
    srv.close();
}

/// Beside the mock, in `extra/`: a plugin whose `board` lists the actions it reads, one whose
/// spec section is ink's own Tour, and two whose `writes` is no way to write it.
fn extra(s: &Scratch) -> String {
    let board = json!({"name": "board", "help": "Strict boards.", "writes": "by_action", "writes_when_action": ["make"], "reads_when_action": ["look"], "reads_words": true});
    let strict = json!({"name": "strict", "executable": "../plugin/bin/mock", "spec_section": "Tour", "spec_file": "../GUIDE.md", "commands": [board]});
    s.model("extra/strict.ink-plugin.json", &strict.to_string());
    let bad = |name: &str, c: Value| s.model(&format!("extra/{name}.ink-plugin.json"), &json!({"name": name, "executable": "../plugin/bin/mock", "commands": [c]}).to_string());
    bad("truthy", json!({"name": "truthy", "help": "h", "writes": true}));
    bad("empty", json!({"name": "empty", "help": "h", "writes": "by_action", "writes_when_action": []}));
    s.path("extra")
}

#[test]
fn a_plugin_reaches_no_further_than_its_manifest_says() {
    let s = Scratch::new("plugins-strict");
    let (dir, extra) = (mock(&s), extra(&s));
    let both = format!("{dir}:{extra}");
    let help = with(&s, &both, &["--help"]);
    for left in ["truthy.ink-plugin.json left out: truthy's writes", "empty.ink-plugin.json left out: empty's writes_when_action"] {
        assert!(help.stderr.contains(left), "{left}: {}", help.stderr);
    }
    assert!(help.stdout.contains("  board ") && !help.stdout.contains("truthy") && !help.stdout.contains("  empty "), "{}", help.stdout);
    let none = |a: &[&str]| with(&s, "", a).stdout;
    assert_eq!(with(&s, &both, &["spec", "--section", "Tour"]).stdout, none(&["spec", "--section", "Tour"]), "a plugin's section never stands in for ink's Tour");
    assert_eq!(with(&s, &both, &["spec", "--contents"]).stdout, with(&s, &dir, &["spec", "--contents"]).stdout, "nor is listed beside it");
    let typo = with(&s, &dir, &["pbc"]);
    assert!(typo.code == Some(1) && typo.stdout.contains("pcb"), "a misspelt plugin command is suggested: {typo:?}");

    let home = s.path("home");
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", &both), ("HOME", &home)]);
    let refused = |srv: &mut Server, id, tool: &str, args: Value, says: &str| {
        let (err, c) = srv.call_on(id, tool, args.clone());
        let text = c[0]["text"].as_str().unwrap().to_string();
        assert!(err && text.contains(says), "{args} on {tool}: {text}");
    };
    for (id, args) in [
        (1, json!({"command": "pcb", "query": "-- make", "file": "board.tsx"})),
        (2, json!({"command": "pcb", "query": "--x make"})),
        (3, json!({"command": "pcb", "query": "look", "file": "--out=x"})),
        (4, json!({"command": "pcb", "file": "-make"})),
    ] {
        refused(&mut srv, id, "ink", args, "a plugin's flags go in options");
    }
    refused(&mut srv, 5, "ink", json!({"command": "mill", "query": "make"}), "'mill' takes no query");
    for (id, tool) in [(6, "ink"), (7, "ink_write")] {
        refused(&mut srv, id, tool, json!({"command": "board", "query": "tsci dev"}), "runs only one of its actions, first in query: make, look; neither tool runs 'tsci'");
        refused(&mut srv, id + 10, tool, json!({"command": "board", "query": "sneaky"}), "neither tool runs 'sneaky'");
        refused(&mut srv, id + 20, tool, json!({"command": "board"}), "neither tool runs no action");
    }
    refused(&mut srv, 8, "ink", json!({"command": "board", "query": "make"}), "call the `ink_write`");
    refused(&mut srv, 9, "ink_write", json!({"command": "board", "query": "look"}), "call the `ink`");
    let (err, c) = srv.call(10, json!({"command": "board", "query": "look", "file": "board.tsx"}));
    let out: Value = serde_json::from_str(c[0]["text"].as_str().unwrap()).unwrap();
    assert!(!err && out["args"] == json!(["look", "board.tsx"]) && out["command"] == "board", "a listed read runs: {c:?}");
    srv.close();
}

#[test]
fn a_plugin_shows_pictures_only_within_its_root() {
    let s = Scratch::new("plugins-root");
    let (dir, home) = (mock(&s), s.path("home"));
    for (root, shown) in [(&home, false), (&dir, true)] {
        let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", &dir), ("HOME", &home), ("INK_PLUGIN_ROOT", root)]);
        let (err, c) = srv.call(1, json!({"command": "pcb", "query": "look"}));
        assert!(!err && (c.len() == 2) == shown, "INK_PLUGIN_ROOT {root}: {c:?}");
        srv.close();
    }
}

#[test]
fn a_plugin_stopped_takes_what_it_started_with_it() {
    let s = Scratch::new("plugins-group");
    let (dir, home) = (mock(&s), s.path("home"));
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", &dir), ("HOME", &home)]);
    let (err, c) = srv.call(1, json!({"command": "pcb", "query": "hang", "timeout_s": 1}));
    assert!(err && c[0]["text"].as_str().unwrap().contains(ink_cli::STOPPED), "{c:?}");
    let pid = std::fs::read_to_string(s.path("sleeper.pid")).unwrap().trim().to_string();
    #[cfg(not(target_os = "linux"))]
    let gone = until(|| {
        let probe = std::process::Command::new("kill").args(["-0", &pid]).output().unwrap();
        (!probe.status.success()).then_some(())
    });
    #[cfg(target_os = "linux")]
    let gone = until(|| std::fs::read_to_string(format!("/proc/{pid}/stat")).map_or(true, |st| st.contains(") Z ")).then_some(()));
    assert!(gone.is_some(), "the plugin's own child {pid} outlived it");
    srv.close();
}

/// `ink plugins ...` with `s/home` the home folder, plugins found only there, and `more` env.
fn plugins_cmd(s: &Scratch, args: &[&str], more: &[(&str, &str)]) -> Run {
    let mut ink = s
        .ink(std::iter::once("plugins").chain(args.iter().copied()))
        .env("INK_NO_PLUGINS", "0")
        .env("HOME", s.path("home"))
        .env("INK_PLUGINS", "")
        .env_remove("INK_PLUGINS_SOURCE_DIR");
    for (k, v) in more {
        ink = ink.env(k, v);
    }
    ink.run()
}

/// A plugin's source folder at `s/rel`: `bin/NAME` echoing its words, a guide, and a manifest at `manifest_at`.
fn source(s: &Scratch, rel: &str, name: &str, manifest_at: &str, exe: &str, guide: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let script = "#!/bin/sh\nargs=\"\"\nfor a in \"$@\"; do args=\"$args${args:+,}\\\"$a\\\"\"; done\nprintf '{\"ok\":true,\"args\":[%s]}\\n' \"$args\"\n";
    let bin = s.model(&format!("{rel}/bin/{name}"), script);
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    s.model(&format!("{rel}/GUIDE.md"), &format!("# {name}\n\nIts guide.\n"));
    let m = json!({"name": name, "version": "1.2.0", "summary": "A test plugin.", "spec_section": name.to_uppercase(), "spec_file": guide, "executable": exe,
        "commands": [{"name": name, "help": format!("{name} things.")}, {"name": "check", "help": "never ink's"}]});
    s.model(&format!("{rel}/{manifest_at}"), &m.to_string())
}

#[test]
fn a_plugin_installs_lists_runs_and_uninstalls() {
    let s = Scratch::new("plugins-install");
    s.model("home/.keep", "");
    let manifest = source(&s, "src/cam", "cam", "cam.ink-plugin.json", "bin/cam", "GUIDE.md");
    s.model("src/cam/node_modules/junk/index.js", "x");
    s.model("src/cam/.git/HEAD", "x");
    let installed = s.path("home/.ink/plugins");
    // What an older installer left under another manifest file: replaced, never found twice.
    s.model("home/.ink/plugins/cam/bin/old", "");
    s.model("home/.ink/plugins/ink-cam.ink-plugin.json", &json!({"name": "cam", "executable": "cam/bin/old", "commands": [{"name": "cam", "help": "old"}]}).to_string());

    let run = plugins_cmd(&s, &["install", &s.path("src/cam"), "--json"], &[]);
    assert_eq!(run.code, Some(0), "{run:?}");
    let v = run.json();
    let dir = format!("{installed}/cam");
    assert!(v["ok"] == true && v["dir"] == dir.as_str() && v["commands"] == json!(["cam"]) && v["shadowed"] == json!(["check"]) && v["replaced"] == true, "{v}");
    assert!(!std::path::Path::new(&format!("{dir}/bin/old")).exists() && !std::path::Path::new(&format!("{installed}/ink-cam.ink-plugin.json")).exists());
    let m: Value = serde_json::from_str(&std::fs::read_to_string(format!("{installed}/cam.ink-plugin.json")).unwrap()).unwrap();
    assert_eq!((m["executable"].as_str(), m["spec_file"].as_str(), m["version"].as_str()), (Some("cam/bin/cam"), Some("cam/GUIDE.md"), Some("1.2.0")));
    for (left_out, why) in [("node_modules", "packages are installed afresh"), (".git", "hidden folders stay behind")] {
        assert!(!std::path::Path::new(&format!("{dir}/{left_out}")).exists(), "{why}");
    }
    assert!(std::fs::read_dir(&installed).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with('.')), "no stage or backup is left");

    let ran = s.ink(["cam", "hello"]).env("INK_NO_PLUGINS", "0").env("HOME", s.path("home")).env("INK_PLUGINS", "").run();
    assert!(ran.code == Some(0) && ran.json()["args"] == json!(["hello"]), "ink cam runs the installed copy: {ran:?}");
    let spec = s.ink(["spec", "--section", "CAM"]).env("INK_NO_PLUGINS", "0").env("HOME", s.path("home")).env("INK_PLUGINS", "").run();
    assert_eq!(spec.stdout, "# cam\n\nIts guide.\n", "its guide came with it");

    let listed = plugins_cmd(&s, &["list", "--json"], &[]).json();
    let cam = listed["plugins"].as_array().unwrap().iter().find(|p| p["name"] == "cam").unwrap_or_else(|| panic!("{listed}"));
    assert_eq!(
        (&cam["health"], &cam["source"], &cam["version"], &cam["commands"], &cam["shadowed"]),
        (&json!("ok"), &json!("installed"), &json!("1.2.0"), &json!(["cam"]), &json!(["check"]))
    );
    assert_eq!(cam["manifest"].as_str(), Some(format!("{installed}/cam.ink-plugin.json").as_str()));
    assert!(listed["builtin"] == json!([]) && listed["broken"] == json!([]), "the kernel's ink has no built-in tools: {listed}");
    let text = plugins_cmd(&s, &["list"], &[]).stdout;
    assert!(text.starts_with("plugins:\n  cam ") && text.contains(" ok ") && text.contains("1.2.0 (installed)"), "{text}");

    let again = plugins_cmd(&s, &["install", &manifest, "--json"], &[]).json();
    assert!(again["replaced"] == true && again["dir"] == dir.as_str(), "a manifest's path reinstalls it: {again}");

    let gone = plugins_cmd(&s, &["uninstall", "cam", "--json"], &[]);
    assert_eq!(gone.code, Some(0), "{gone:?}");
    assert_eq!(gone.json()["removed"], json!([format!("{installed}/cam.ink-plugin.json"), dir]));
    assert!(!std::path::Path::new(&dir).exists() && !std::path::Path::new(&format!("{installed}/cam.ink-plugin.json")).exists());
    let after = s.ink(["cam"]).env("INK_NO_PLUGINS", "0").env("HOME", s.path("home")).env("INK_PLUGINS", "").run();
    assert!(after.code == Some(1) && after.stdout.contains("unknown command 'cam'"), "{after:?}");
    let twice = plugins_cmd(&s, &["uninstall", "cam"], &[]);
    assert!(twice.code == Some(1) && twice.stderr.contains("no plugin 'cam' is installed in"), "{twice:?}");
    assert!(plugins_cmd(&s, &["list"], &[]).stdout.starts_with("plugins: none found (ink plugins install PATH|NAME adds one)"));
    s.model("home/.ink/plugins/cam.ink-plugin.json", &json!({"name": "other", "executable": "other/run", "commands": []}).to_string());
    let taken = plugins_cmd(&s, &["install", &s.path("src/cam")], &[]);
    assert!(taken.code == Some(1) && taken.stderr.contains("cam.ink-plugin.json is other's manifest, not cam's"), "{taken:?}");
}

#[test]
fn a_plugin_installs_by_name_with_its_bun_packages_or_says_how() {
    let s = Scratch::new("plugins-bun");
    s.model("home/.keep", "");
    // Laid out as a Bun plugin often is: its manifest beside its launcher in bin/, its guide above.
    source(&s, "sources/boards", "boards", "bin/boards.ink-plugin.json", "boards", "../GUIDE.md");
    s.model("sources/boards/package.json", "{}");
    s.model("sources/boards/bun.lock", "{}");
    let sources = s.path("sources");
    let no_bun = plugins_cmd(&s, &["install", "boards"], &[("INK_PLUGINS_SOURCE_DIR", &sources), ("PATH", "")]);
    assert!(
        no_bun.code == Some(1)
            && no_bun.stderr.contains("boards is a Bun plugin")
            && no_bun.stderr.contains("curl -fsSL https://bun.sh/install | bash")
            && no_bun.stderr.contains("ink plugins install boards"),
        "{no_bun:?}"
    );
    assert!(std::fs::read_dir(s.path("home/.ink/plugins")).unwrap().next().is_none(), "nothing is half-installed");

    use std::os::unix::fs::PermissionsExt;
    let bun = s.model("fakebin/bun", "#!/bin/sh\nmkdir -p node_modules && echo \"$@\" > node_modules/args\n");
    std::fs::set_permissions(&bun, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:/usr/bin:/bin", s.path("fakebin"));
    let run = plugins_cmd(&s, &["install", "boards", "--json"], &[("INK_PLUGINS_SOURCE_DIR", &sources), ("PATH", &path), ("INK_OFFLINE", "0")]);
    assert_eq!(run.code, Some(0), "{run:?}");
    let v = run.json();
    let dir = s.path("home/.ink/plugins/boards");
    assert!(v["dependencies"] == "bun install --production --frozen-lockfile" && v["source"] == s.path("sources/boards").as_str(), "{v}");
    assert_eq!(std::fs::read_to_string(format!("{dir}/node_modules/args")).unwrap(), "install --production --frozen-lockfile\n");
    assert!(std::path::Path::new(&format!("{dir}/node_modules/.bun-installed")).is_file());
    let m: Value = serde_json::from_str(&std::fs::read_to_string(s.path("home/.ink/plugins/boards.ink-plugin.json")).unwrap()).unwrap();
    assert_eq!((m["executable"].as_str(), m["spec_file"].as_str()), (Some("boards/bin/boards"), Some("boards/GUIDE.md")));
    let listed = plugins_cmd(&s, &["list", "--json"], &[("PATH", &path)]).json();
    assert_eq!(listed["plugins"][0]["health"], "ok", "{listed}");
    let listed = plugins_cmd(&s, &["list", "--json"], &[("PATH", "")]).json();
    assert_eq!(listed["plugins"][0]["health"], "needs bun", "{listed}");
    let offline = plugins_cmd(&s, &["install", "boards"], &[("INK_PLUGINS_SOURCE_DIR", &sources), ("PATH", &path), ("INK_OFFLINE", "1")]);
    assert_eq!(offline.code, Some(0), "{offline:?}");
    assert_eq!(std::fs::read_to_string(format!("{dir}/node_modules/args")).unwrap(), "install --production --frozen-lockfile --offline\n");
    let removed = plugins_cmd(&s, &["uninstall", "boards"], &[]);
    assert!(removed.code == Some(0) && !std::path::Path::new(&dir).exists(), "{removed:?}");
}

#[test]
fn ink_plugins_refuses_what_it_cannot_install_and_says_why() {
    let s = Scratch::new("plugins-refuse");
    s.model("home/.keep", "");
    s.model("empty/README.md", "no manifest");
    let refused = |args: &[&str], code: i32, says: &str| {
        let run = plugins_cmd(&s, args, &[]);
        assert!(run.code == Some(code) && run.stderr.contains(says) && !run.stderr.contains("unknown command"), "{args:?}: {run:?}");
    };
    refused(&["install", "./nope"], 1, "no such file or folder: ./nope");
    refused(&["install", &s.path("empty")], 1, "holds no plugin manifest");
    refused(&["install", &s.path("empty/README.md")], 1, "is no plugin manifest");
    refused(&["install", "https://example.com/cam.tar.gz"], 1, "installs from a folder on this machine");
    refused(&["install", "no-such-plugin"], 1, "no plugin named 'no-such-plugin' found");
    refused(&["install", "no-such-plugin"], 1, "ink plugins install ./path/to/plugin");
    refused(&["uninstall", "check"], 1, "'check' is built into this ink");
    refused(&["install", "check"], 1, "'check' is built into this ink");
    refused(&["frob"], 2, "unknown action 'frob'");
    refused(&["install"], 2, "ink plugins install takes folder, manifest or name");
    refused(&["list", "--bogus"], 2, "unknown option --bogus");

    source(&s, "own", "check", "check.ink-plugin.json", "bin/check", "GUIDE.md");
    refused(&["install", &s.path("own")], 1, "'check' is built into this ink");
    let bad = source(&s, "bad", "bad", "bad.ink-plugin.json", "bin/bad", "GUIDE.md");
    let mut m: Value = serde_json::from_str(&std::fs::read_to_string(&bad).unwrap()).unwrap();
    m["commands"][0]["writes"] = json!(true);
    std::fs::write(&bad, m.to_string()).unwrap();
    refused(&["install", &s.path("bad")], 1, "bad's writes is \"no\", \"yes\" or \"by_action\"");
    source(&s, "out/x", "x", "x.ink-plugin.json", "../../own/bin/check", "GUIDE.md");
    refused(&["install", &s.path("out/x")], 1, "lies outside its folder");
    let plugins_dir = std::path::Path::new(&s.path("home/.ink/plugins")).to_path_buf();
    assert!(!plugins_dir.exists() || std::fs::read_dir(&plugins_dir).unwrap().next().is_none(), "nothing refused was installed");

    let as_json = plugins_cmd(&s, &["install", "no-such-plugin", "--json"], &[]);
    let v = as_json.json();
    assert!(as_json.code == Some(1) && v["ok"] == false && v["error"]["message"].as_str().unwrap().contains("INK_PLUGINS_SOURCE_DIR"), "{v}");
    let help = s.ink(["help", "plugins"]).run();
    assert!(help.code == Some(0) && help.stdout.starts_with("usage: ink plugins [list|install|uninstall]"), "{help:?}");
    assert!(Ink::new(["--help"]).text().contains("\n  plugins     External plugins:"), "ink --help lists ink plugins");
}

/// `verify`'s commands are named, in the MCP instructions and in check's note on a floating part, only
/// where a plugin (or built-in tool) runs `ink verify`: the kernel's own `ink` has none.
#[test]
fn verify_is_named_only_where_it_runs() {
    let s = Scratch::new("plugins-verify");
    s.model("home/.keep", "");
    let exe = s.model("plugin/bin/verify", "#!/bin/sh\necho '{\"ok\":true}'\n");
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    let manifest = json!({"name": "verify", "summary": "A mock verify.", "executable": "bin/verify", "commands": [{"name": "verify", "help": "Mock verify."}]});
    s.model("plugin/verify.ink-plugin.json", &manifest.to_string());
    let (dir, home) = (s.path("plugin"), s.path("home"));
    let floating = s.model("floating.ink", "(import \"std\")\n(body a (shape (box 10 10 10)))\n(assembly root (instance p1 a) (instance p2 a (at (move 40 0 0))))\n");
    for verify in [false, true] {
        let plugins = if verify { dir.as_str() } else { home.as_str() };
        let note = with(&s, plugins, &["check", &floating]).json()["disconnected_parts"]["note"].as_str().unwrap_or_default().to_string();
        assert_eq!(note.contains("ink verify draft-sequence"), verify, "{note}");
        assert!(note.contains("Run `ink interfere`"), "{note}");
        let mut srv = Server::start(&s.to_string_lossy(), &s, &[("INK_NO_PLUGINS", "0"), ("INK_PLUGINS", plugins), ("HOME", &home)]);
        let init = srv.rpc(1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "cli-test", "version": "0"}}));
        let instr = init["result"]["instructions"].as_str().unwrap_or_default();
        assert!(instr.contains("verify draft-sequence") == verify && !instr.contains("viewer_snapshot") && instr.len() < 1000, "{instr}");
    }
}
