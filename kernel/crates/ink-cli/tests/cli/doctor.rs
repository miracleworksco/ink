use crate::common::*;
use serde_json::{Value, json};
use std::time::Instant;

#[test]
fn doctor_cli_human_and_json_run_fast_and_report_checks() {
    let s = Scratch::new("doctor-cli");
    s.model("catalog/parts/bolt.ink", "(body bolt (shape (box 2 2 8)))\n");
    s.model("catalog/parts/nut.ink", "(body nut (shape (box 4 4 3)))\n");
    s.model("SKILL.md", "# Ink Skill\n");
    s.model("home/.keep", "");
    s.model("cache/.keep", "");

    let catalog = s.path("catalog");
    let skill = s.path("SKILL.md");
    let home = s.path("home");
    let cache = s.path("cache");

    let t0 = Instant::now();
    let json_run = s
        .ink(["doctor", "--json"])
        .env("INK_NO_PLUGINS", "0")
        .env("INK_PATH", &catalog)
        .env("INK_SKILL_PATH", &skill)
        .env("HOME", &home)
        .env("INK_CACHE_DIR", &cache)
        .env("INK_PLUGINS", "")
        .run();
    let elapsed = t0.elapsed();
    assert!(elapsed.as_secs_f64() < 2.0, "ink doctor --json took {elapsed:?}, expected <2s");
    assert_eq!(json_run.code, Some(0), "{json_run:?}");

    let v: Value = serde_json::from_str(&json_run.stdout).unwrap_or_else(|e| panic!("invalid JSON ({e}): {}", json_run.stdout));
    assert_eq!(v["ok"], json!(true), "{v}");
    let checks = v["checks"].as_array().expect("checks array");
    let find = |id: &str| checks.iter().find(|c| c["id"] == id).unwrap_or_else(|| panic!("missing check {id} in {v}"));
    assert_eq!(find("ink_binary")["status"], json!("pass"));
    assert_eq!(find("catalog")["status"], json!("pass"));
    assert_eq!(find("catalog")["details"]["part_count"], json!(2));
    assert_eq!(find("skill")["status"], json!("pass"));
    assert_eq!(find("writable_dirs")["status"], json!("pass"));
    assert_eq!(find("platform")["status"], json!("pass"));

    let human = s
        .ink(["doctor"])
        .env("INK_NO_PLUGINS", "0")
        .env("INK_PATH", &catalog)
        .env("INK_SKILL_PATH", &skill)
        .env("HOME", &home)
        .env("INK_CACHE_DIR", &cache)
        .env("INK_PLUGINS", "")
        .run();
    assert_eq!(human.code, Some(0), "{human:?}");
    assert!(
        human.stdout.contains("ink doctor") && human.stdout.contains("[PASS] ink binary") && human.stdout.contains("[PASS] catalog") && human.stdout.contains("Summary:"),
        "{}",
        human.stdout
    );

    let help = s.ink(["help", "doctor"]).run();
    assert_eq!(help.code, Some(0));
    assert!(help.stdout.contains("--json"), "{}", help.stdout);
}

#[test]
fn doctor_cli_fails_with_actionable_fix_on_broken_plugin_manifest() {
    let s = Scratch::new("doctor-broken");
    s.model("plugins/bad.ink-plugin.json", "{ not json");
    s.model("home/.keep", "");
    s.model("cache/.keep", "");

    let run = s.ink(["doctor", "--json"]).env("INK_NO_PLUGINS", "0").env("INK_PLUGINS", s.path("plugins")).env("HOME", s.path("home")).env("INK_CACHE_DIR", s.path("cache")).run();
    assert_eq!(run.code, Some(1), "broken plugin manifest must exit 1: {run:?}");
    let v: Value = serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("invalid JSON ({e}): {}", run.stdout));
    assert_eq!(v["ok"], json!(false));
    assert_eq!(v["status"], json!("fail"));
    let plugins = v["checks"].as_array().unwrap().iter().find(|c| c["id"] == "plugins").unwrap();
    assert_eq!(plugins["status"], json!("fail"));
    assert!(plugins["fix"].as_str().is_some_and(|f| f.contains("bad.ink-plugin.json")), "{plugins}");
}

#[test]
fn doctor_cli_passes_a_bare_install_with_no_engine_catalog_skill_or_plugin() {
    let s = Scratch::new("doctor-bare");
    s.model("home/.keep", "");
    s.model("cache/.keep", "");
    // Run from outside this repository: from inside it, its own catalog is there to find.
    let away = std::env::temp_dir().join(format!("ink-doctor-bare-cwd-{}", std::process::id()));
    std::fs::create_dir_all(&away).unwrap();
    let run = s
        .ink(["doctor", "--json"])
        .cwd(&away)
        .env("INK_NO_PLUGINS", "0")
        .env("INK_PLUGINS", "")
        .env("HOME", s.path("home"))
        .env("INK_CACHE_DIR", s.path("cache"))
        .env("PATH", "")
        .run();
    _ = std::fs::remove_dir_all(&away);
    assert_eq!(run.code, Some(0), "{run:?}");
    let v: Value = serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("invalid JSON ({e}): {}", run.stdout));
    assert_eq!(v["status"], json!("pass"), "{v}");
    assert_eq!(v["summary"]["warn"], json!(0), "{v}");
    let plugins = v["checks"].as_array().unwrap().iter().find(|c| c["id"] == "plugins").unwrap();
    assert_eq!(plugins["details"]["builtin"], json!([]), "{plugins}");
}

#[test]
fn doctor_passes_the_catalog_exactly_when_imports_read_it() {
    let s = Scratch::new("doctor-ink-path");
    s.model("lib/parts/m/block.ink", "(import \"std\")\n(body block (shape (box 3 1 1)))\n");
    let model = s.model("away/a.ink", "(import \"parts/m/block.ink\" as b)\n(assembly root (instance x b.block))\n");
    s.model("home/.keep", "");
    s.model("cache/.keep", "");
    let run = |ink_path: &str, args: &[&str]| s.ink(args).env("INK_PATH", ink_path).env("HOME", s.path("home")).env("INK_CACHE_DIR", s.path("cache")).env("INK_PLUGINS", "").run();
    let catalog = |ink_path: &str| {
        let v: Value = serde_json::from_str(&run(ink_path, &["doctor", "--json"]).stdout).unwrap();
        v["checks"].as_array().unwrap().iter().find(|c| c["id"] == "catalog").unwrap().clone()
    };

    // INK_PATH at the catalog's parts/ itself: `parts/...` imports fail, and doctor says so with the line that fixes it.
    let parts = s.path("lib/parts");
    let check = run(&parts, &["check", &model]);
    assert_ne!(check.code, Some(0), "an import of parts/... is not read from inside parts/: {check:?}");
    let c = catalog(&parts);
    assert_eq!(c["status"], json!("fail"), "{c}");
    assert_eq!(c["fix"], json!(format!("export INK_PATH={}", s.path("lib"))), "{c}");

    // INK_PATH at the directory holding parts/: both read it.
    let lib = s.path("lib");
    let check = run(&lib, &["check", &model]);
    assert_eq!(check.code, Some(0), "{check:?}");
    let c = catalog(&lib);
    assert_eq!((&c["status"], &c["details"]["part_count"]), (&json!("pass"), &json!(1)), "{c}");
}
