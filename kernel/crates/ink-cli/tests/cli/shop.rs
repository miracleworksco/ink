//! `ink shop` and its MCP memory tools, each in a scratch HOME: the user's profiles are never read.

use crate::common::*;
use crate::mcp::Server;
use serde_json::{Value, json};
use std::path::Path;

fn shop(s: &Scratch, cwd: &str, args: &[&str]) -> Run {
    s.ink(std::iter::once("shop").chain(args.iter().copied())).cwd(cwd).env("HOME", s.path("home")).env_remove("INK_BENCH").env_remove("INK_SHOP_PROFILE").run()
}

fn read(s: &Scratch, rel: &str) -> String {
    std::fs::read_to_string(Path::new(&s.path("home/.ink")).join(rel)).unwrap_or_default()
}

const LEGACY: &str = r#"{"schema_version":"1.0.0","builder_altitude":"guided","items":[
    {"id":"m3","name":"M3 SHCS Kit","category":"fasteners","spec":{"thread":"M3","lengths_mm":[6,10,20],"includes":["nuts"]}},
    {"id":"x1c","name":"Bambu Lab X1C","category":"printer"}]}"#;

#[test]
fn ink_shop_starts_from_a_preset_and_remembers() {
    let s = Scratch::new("shop-cli");
    let here = s.to_string_lossy().into_owned();
    let fresh = shop(&s, &here, &["read", "--json"]).json();
    assert!(fresh["ok"] == true && fresh["exists"] == false && fresh["profile"]["name"] == "My Shop" && fresh["profile"]["altitude"] == "adaptive", "{fresh}");
    assert!(!Path::new(&s.path("home/.ink")).exists(), "reading writes nothing");
    let presets = shop(&s, &here, &["presets", "--json"]).json();
    let ids: Vec<&str> = presets["presets"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
    assert_eq!(ids, ["home-maker", "makerspace", "frc-team", "machine-shop"]);

    let init = shop(&s, &here, &["init", "frc-team", "--as", "Robotics", "--json"]).json();
    assert!(init["ok"] == true && init["profile"] == "robotics", "{init}");
    let preset = include_str!("../../shop-presets/frc-team.md");
    assert_eq!((read(&s, "profiles/robotics.md"), read(&s, "active-profile")), (preset.to_string(), "robotics\n".to_string()), "init writes the preset byte for byte");
    let again = shop(&s, &here, &["init", "frc-team", "--as=robotics"]);
    assert!(again.code == Some(1) && again.stderr.contains("--force"), "{again:?}");

    let said = shop(&s, &here, &["remember", "Has", "a", "4th-axis", "rotary", "--section", "Machines & Capabilities", "--add-capability", "cnc-mill", "--altitude", "guided"]);
    assert!(said.code == Some(0) && said.stdout.contains("future sessions"), "{said:?}");
    let md = read(&s, "profiles/robotics.md");
    assert!(
        md.starts_with("---\nname: FRC Robotics Team\naltitude: guided\ncapabilities: [3d-printer, cnc-router, hand-tools, cnc-mill]\n---\n")
            && md.contains("- Bambu/Prusa FDM printers (PETG/TPU/PA-CF)\n- Has a 4th-axis rotary\n\n## On-Hand"),
        "{md}"
    );
    shop(&s, &here, &["init", "home-maker"]);
    assert!(shop(&s, &here, &["list"]).stdout.contains("* home-maker"));
    assert_eq!(shop(&s, &here, &["use", "robotics", "--json"]).json()["profile"], "robotics");
    assert!(shop(&s, &here, &["read"]).stdout.starts_with("---\nname: FRC Robotics Team\n"));
    for (args, says) in [
        (vec!["use", "nope"], "no saved profile"),
        (vec!["remember"], "nothing to remember"),
        (vec!["frobnicate"], "unknown action"),
        (vec!["read", "--bogus", "1"], "unknown option --bogus"),
        (vec!["remember", "-x"], "unknown option -x"),
        (vec!["read", "--section", "Notes"], "takes no --section"),
        (vec!["list", "--json=no"], "takes no value"),
    ] {
        let r = shop(&s, &here, &args);
        assert!(r.code == Some(1) && r.stderr.contains(says), "{args:?}: {r:?}");
    }
    assert!(s.ink(["help", "shop"]).run().stdout.contains("remember NOTE..."));
}

#[test]
fn ink_shop_migrates_a_legacy_bench_once_and_a_project_overrides_it() {
    let s = Scratch::new("shop-migrate");
    let here = s.to_string_lossy().into_owned();
    std::fs::create_dir_all(s.path("home/.ink")).unwrap();
    std::fs::write(s.path("home/.ink/bench.json"), LEGACY).unwrap();
    let migrated = shop(&s, &here, &["read", "--json"]).json();
    assert!(migrated["profile"]["altitude"] == "guided" && migrated["profile"]["capabilities"] == json!(["3d-printer"]), "{migrated}");
    assert_eq!(
        read(&s, "profiles/default.md"),
        "---\nname: My Shop\naltitude: guided\ncapabilities: [3d-printer]\n---\n\n## Machines & Capabilities\n- Bambu Lab X1C\n\n## On-Hand Stock & Hardware\n- M3 SHCS Kit (6–20 mm) with nuts\n",
        "the same Markdown ink-bench migrates to"
    );
    assert_eq!((read(&s, "active-profile").as_str(), read(&s, "bench.json").as_str()), ("default\n", LEGACY), "bench.json stays as a backup");

    let project = s.path("robot/cad");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(s.path("robot/.ink")).unwrap();
    std::fs::write(s.path("robot/.ink/shop.md"), "---\nname: Robot Lab\n---\n").unwrap();
    let over = shop(&s, &project, &["read", "--json"]).json();
    assert!(over["profile"]["name"] == "Robot Lab" && over["profile"]["is_project_override"] == true, "{over}");
    shop(&s, &project, &["remember", "anodize black"]);
    assert_eq!(std::fs::read_to_string(s.path("robot/.ink/shop.md")).unwrap(), "---\nname: Robot Lab\naltitude: adaptive\ncapabilities: []\n---\n\n## Notes\n- anodize black\n");
    assert!(!read(&s, "profiles/default.md").contains("anodize"));
}

#[test]
fn mcp_shop_profile_tools_read_and_remember_in_both_modes() {
    let s = Scratch::new("shop-mcp");
    let home = s.path("home");
    std::fs::create_dir_all(s.path("home/.ink")).unwrap();
    std::fs::write(s.path("home/.ink/bench.json"), LEGACY).unwrap();
    let mut srv = Server::start(&s.to_string_lossy(), &s, &[("HOME", home.as_str())]);
    let tools = srv.rpc(1, "tools/list", json!({}))["result"]["tools"].as_array().cloned().unwrap_or_default();
    let names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.ends_with(&["shop_profile_read", "shop_profile_remember"]) && !names.contains(&"ink_shop"), "{names:?}");
    let meta = &tools[1]["_meta"]["ink/writes"]["shop"];
    assert!(meta["actions"] == json!(["remember", "init", "use"]) && meta["read_actions"] == json!(["read", "list", "presets"]), "{meta}");

    let text = |c: &[Value]| c[0]["text"].as_str().unwrap_or("").to_string();
    let (err, c) = srv.call_on(2, "shop_profile_read", json!({}));
    assert!(!err && text(&c).contains("## On-Hand Stock & Hardware\n- M3 SHCS Kit (6–20 mm) with nuts"), "migrated on first read: {}", text(&c));
    let (err, c) = srv.call_on(3, "shop_profile_remember", json!({"note": "Prefers PETG for brackets", "section": "Make / Buy Notes", "add_capabilities": ["laser"]}));
    let said = text(&c);
    assert!(!err && said.contains("future sessions") && said.contains("context is unchanged") && !said.contains("PETG"), "a short confirmation, not the profile: {said}");
    let md = read(&s, "profiles/default.md");
    assert!(md.contains("capabilities: [3d-printer, laser]") && md.ends_with("## Make / Buy Notes\n- Prefers PETG for brackets\n"), "{md}");
    let (err, c) = srv.call_on(4, "shop_profile_remember", json!({"bogus": 1}));
    assert!(err && text(&c).contains("unknown argument 'bogus'"), "{}", text(&c));

    let (err, c) = srv.call(5, json!({"command": "shop", "options": {"json": true}}));
    assert!(!err && serde_json::from_str::<Value>(&text(&c)).unwrap()["profile"]["capabilities"] == json!(["3d-printer", "laser"]), "{}", text(&c));
    let (err, c) = srv.call(6, json!({"command": "shop", "options": {"action": "remember", "note": "x"}}));
    assert!(err && text(&c).contains("call the `ink_write`"), "{}", text(&c));
    let (err, c) = srv.call_on(7, "ink_write", json!({"command": "shop", "options": {"action": "read"}}));
    assert!(err && text(&c).contains("call the `ink`"), "{}", text(&c));
    let (err, _) = srv.call_on(8, "ink_write", json!({"command": "shop", "options": {"action": "remember", "note": "Has a drill press", "section": "Machines & Capabilities"}}));
    assert!(!err && read(&s, "profiles/default.md").contains("- Bambu Lab X1C\n- Has a drill press\n"));
    srv.close();

    let mut min = Server::start_with_args(&s.to_string_lossy(), &s, &["--tools=minimal"], &[("HOME", home.as_str())]);
    let listed: Vec<String> = min.rpc(1, "tools/list", json!({}))["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(str::to_owned)).collect();
    assert_eq!(listed, ["ink", "ink_write"]);
    let (err, c) = min.call_on(2, "shop_profile_read", json!({}));
    assert!(!err && text(&c).contains("Has a drill press"), "minimal mode still routes the shop tools: {}", text(&c));
    min.close();
}
