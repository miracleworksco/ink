use super::*;

fn mk_temp_root(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ink-doctor-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn doctor_reports_healthy_simulated_windows_install_with_spaces_and_a_manifest_plugin() {
    let root = mk_temp_root("win-healthy");
    let install = root.join("Program Files").join("Ink Portable");
    let plugins_dir = install.join("plugins");
    let catalog_dir = install.join("catalog").join("parts").join("fasteners");
    let cache_dir = root.join("Local AppData").join("ink").join("cache");
    let temp_dir = root.join("Temp Dir");
    let home_dir = root.join("Users").join("Will Smith");
    std::fs::create_dir_all(plugins_dir.join("verify").join("bin")).unwrap();
    std::fs::create_dir_all(&catalog_dir).unwrap();
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::create_dir_all(&home_dir).unwrap();

    let ink_exe = install.join("ink.exe");
    let engine_exe = install.join("ink-engine.exe");
    std::fs::write(&ink_exe, "").unwrap();
    std::fs::write(&engine_exe, "").unwrap();
    std::fs::write(plugins_dir.join("verify").join("bin").join("ink-verify.exe"), "").unwrap();
    std::fs::write(
        plugins_dir.join("ink-verify.ink-plugin.json"),
        json!({
            "name": "verify",
            "executable": r"verify\bin\ink-verify",
            "commands": [{"name": "verify", "help": "verify model"}]
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(catalog_dir.join("m3_bolt.ink"), "(body bolt (shape (box 3 3 10)))\n").unwrap();
    std::fs::write(install.join("SKILL.md"), "# Ink Skill\n").unwrap();

    let env = DoctorEnv {
        ink_version: "ink 0.5.0".into(),
        current_exe: Some(ink_exe),
        cwd: root.clone(),
        home_dir: Some(home_dir),
        temp_dir,
        cache_dir,
        ink_bin: None,
        ink_engine_bin: None,
        ink_path: Some(install.join("catalog").into_os_string()),
        catalog_server: None,
        ink_plugins: None,
        ink_no_plugins: false,
        ink_skill_path: None,
        path_env: None,
        os: "windows".into(),
        arch: "x86_64".into(),
        is_windows: true,
        probe_engine_version: false,
        simulate_motw: false,
        builtin_caps: Vec::new(),
        builtin_engine: false,
        bundled: false,
    };

    let report = run_doctor(&env);
    assert_eq!(report.overall_status(), CheckStatus::Pass, "{}", report.format_human());
    assert_eq!(report.exit_code(), 0);
    let j = report.to_json();
    assert_eq!(j["ok"], json!(true));
    assert_eq!(j["summary"]["fail"], json!(0));
    assert!(j["windows_hints"]["smartscreen"].is_string());
    assert!(j["windows_hints"]["defender"].is_string());
    // A viewport's hint is a distribution's that bundles one.
    assert!(j["windows_hints"].get("webgpu").is_none());
    assert_eq!(j["windows_hints"]["exe_has_spaces"], json!(true));

    let plugins = j["checks"].as_array().unwrap().iter().find(|c| c["id"] == "plugins").unwrap();
    assert_eq!(plugins["status"], json!("pass"));
    let avail: Vec<&str> = plugins["details"]["available"].as_array().unwrap().iter().filter_map(J::as_str).collect();
    assert_eq!(avail, ["verify"]);

    let catalog = j["checks"].as_array().unwrap().iter().find(|c| c["id"] == "catalog").unwrap();
    assert_eq!(catalog["details"]["part_count"], json!(1));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn doctor_flags_broken_plugin_motw_and_unwritable_cache() {
    let root = mk_temp_root("win-broken");
    let plugins_dir = root.join("plugins");
    let temp_dir = root.join("temp");
    let cache_file = root.join("cache-is-a-file");
    std::fs::create_dir_all(&plugins_dir).unwrap();
    std::fs::create_dir_all(&temp_dir).unwrap();
    std::fs::write(&cache_file, "not a dir").unwrap();
    std::fs::write(plugins_dir.join("broken.ink-plugin.json"), "{ invalid json").unwrap();

    let env = DoctorEnv {
        ink_version: "ink 0.5.0".into(),
        current_exe: Some(root.join("ink.exe")),
        cwd: root.clone(),
        home_dir: Some(root.join("empty-home")),
        temp_dir,
        cache_dir: cache_file,
        ink_bin: None,
        ink_engine_bin: None,
        ink_path: None,
        catalog_server: None,
        ink_plugins: Some(plugins_dir.into_os_string()),
        ink_no_plugins: false,
        ink_skill_path: None,
        path_env: None,
        os: "windows".into(),
        arch: "x86_64".into(),
        is_windows: true,
        probe_engine_version: false,
        simulate_motw: true,
        builtin_caps: Vec::new(),
        builtin_engine: false,
        bundled: false,
    };

    let report = run_doctor(&env);
    assert_eq!(report.overall_status(), CheckStatus::Fail);
    assert_eq!(report.exit_code(), 1);
    let j = report.to_json();
    let by_id = |id: &str| j["checks"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap().clone();
    assert_eq!(by_id("plugins")["status"], json!("fail"));
    assert!(by_id("plugins")["fix"].is_string());
    assert_eq!(by_id("writable_dirs")["status"], json!("fail"));
    assert!(by_id("writable_dirs")["fix"].is_string());
    assert_eq!(by_id("platform")["status"], json!("warn"));
    assert_eq!(j["windows_hints"]["motw_detected"], json!(true));
    let human = report.format_human();
    assert!(human.contains("[FAIL] plugins") && human.contains("[FAIL] cache & temp") && human.contains("Unblock-File"), "{human}");

    let _ = std::fs::remove_dir_all(&root);
}

fn linux_env(root: &Path, exe: PathBuf) -> DoctorEnv {
    let temp_dir = root.join("temp");
    std::fs::create_dir_all(&temp_dir).unwrap();
    DoctorEnv {
        ink_version: "dist 1.0.0 (kernel ink 0.5.0)".into(),
        current_exe: Some(exe),
        cwd: root.to_path_buf(),
        home_dir: Some(root.join("home")),
        cache_dir: root.join("cache"),
        temp_dir,
        ink_bin: None,
        ink_engine_bin: None,
        ink_path: None,
        catalog_server: None,
        ink_plugins: None,
        ink_no_plugins: false,
        ink_skill_path: None,
        path_env: None,
        os: "linux".into(),
        arch: "x86_64".into(),
        is_windows: false,
        probe_engine_version: false,
        simulate_motw: false,
        builtin_caps: Vec::new(),
        builtin_engine: false,
        bundled: false,
    }
}

fn check<'a>(j: &'a J, id: &str) -> &'a J {
    j["checks"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap()
}

fn names(v: &J) -> Vec<&str> {
    v.as_array().unwrap().iter().filter_map(J::as_str).collect()
}

#[test]
fn doctor_reports_built_in_capabilities_and_engine_even_with_plugins_off() {
    let root = mk_temp_root("builtin");
    let exe = root.join("bin").join("ink");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    // A stale standalone engine beside it is not what runs: the binary is the engine.
    std::fs::write(root.join("bin").join("ink-engine"), "").unwrap();
    let mut env = linux_env(&root, exe.clone());
    env.builtin_caps = ["bom", "buy", "drawing", "parts", "step", "verify"].map(String::from).to_vec();
    env.builtin_engine = true;
    env.bundled = true;
    env.ink_no_plugins = true;
    let j = run_doctor(&env).to_json();

    let engine = check(&j, "ink_engine");
    assert_eq!(engine["status"], json!("pass"), "{engine}");
    assert_eq!(engine["details"]["builtin"], json!(true));
    assert_eq!(engine["details"]["path"], json!(exe.display().to_string()));
    assert!(engine["summary"].as_str().unwrap().contains("built-in engine, dist 1.0.0"), "{engine}");

    let plugins = check(&j, "plugins");
    assert_eq!(plugins["status"], json!("pass"), "{plugins}");
    let available = names(&plugins["details"]["available"]);
    for cap in ["verify", "bom", "buy", "drawing", "parts", "step"] {
        assert!(available.contains(&cap), "{cap} not in {available:?}");
    }
    assert_eq!(names(&plugins["details"]["builtin"]), ["bom", "buy", "drawing", "parts", "step", "verify"]);
    assert!(plugins["summary"].as_str().unwrap().starts_with("built in: bom, buy, drawing, parts, step, verify;"), "{plugins}");

    // INK_ENGINE_BIN still names the engine when given.
    env.ink_engine_bin = Some(root.join("bin").join("ink-engine").into_os_string());
    let j = run_doctor(&env).to_json();
    assert_eq!(check(&j, "ink_engine")["details"].get("builtin"), None);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_kernels_own_build_passes_with_nothing_installed_and_a_bundled_one_warns() {
    let root = mk_temp_root("bare");
    let exe = root.join("bin").join("ink");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    let mut env = linux_env(&root, exe);
    // An engine, a catalog, the skill and plugins are none of them the command line's.
    let report = run_doctor(&env);
    assert_eq!(report.overall_status(), CheckStatus::Pass, "{}", report.format_human());
    let j = report.to_json();
    let human = report.format_human();
    assert!(!human.contains("ink-engine") && human.contains(&format!("Summary: {} passed", report.counts().0 - 1)), "{human}");
    assert_eq!(check(&j, "ink_engine")["details"]["found"], json!(false));
    let plugins = check(&j, "plugins");
    assert!(names(&plugins["details"]["available"]).is_empty() && plugins["summary"].as_str().unwrap().starts_with("none installed"), "{plugins}");
    assert!(j["checks"].as_array().unwrap().iter().all(|c| c.get("fix").is_none()), "{j}");

    // A manifest's commands are what it adds.
    let plugins_dir = root.join("home").join(".ink").join("plugins");
    std::fs::create_dir_all(plugins_dir.join("bin")).unwrap();
    std::fs::write(plugins_dir.join("bin").join("tool"), "").unwrap();
    std::fs::write(plugins_dir.join("cnc.ink-plugin.json"), json!({"name": "cnc", "executable": "bin/tool", "commands": [{"name": "cnc", "help": "h"}]}).to_string()).unwrap();
    let j = run_doctor(&env).to_json();
    let plugins = check(&j, "plugins");
    assert_eq!((names(&plugins["details"]["available"]), plugins["summary"].as_str().unwrap()), (vec!["cnc"], "external: cnc (1 manifest)"));

    // Switched off, with nothing built in, there is nothing to run.
    env.ink_no_plugins = true;
    assert_eq!(check(&run_doctor(&env).to_json(), "plugins")["status"], json!("warn"));

    // A distribution that bundles them names each that is missing.
    env.ink_no_plugins = false;
    env.bundled = true;
    let j = run_doctor(&env).to_json();
    assert!(run_doctor(&env).format_human().contains("ink-engine"));
    for id in ["ink_engine", "catalog", "skill"] {
        assert_eq!(check(&j, id)["status"], json!("warn"), "{id}: {j}");
        assert!(check(&j, id)["fix"].is_string(), "{id}: {j}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn doctor_catalog_count_includes_virtual_family_members_and_excludes_held() {
    let root = mk_temp_root("catalog-virtual");
    let cat = root.join("catalog");
    let parts = cat.join("parts");
    let fam = parts.join("widget");
    std::fs::create_dir_all(&fam).unwrap();
    std::fs::write(parts.join("held.json"), json!({"held": [{"terms": "https://example.invalid/nc"}]}).to_string()).unwrap();
    std::fs::write(fam.join("W1.ink"), "(body b (shape (box 1 1 1)))\n").unwrap();
    std::fs::write(fam.join("W1.json"), json!({"name": "widget 1"}).to_string()).unwrap();
    std::fs::write(fam.join("HELD.ink"), "(body b (shape (box 1 1 1)))\n").unwrap();
    std::fs::write(fam.join("HELD.json"), json!({"name": "held widget", "source": {"terms": "https://example.invalid/nc"}}).to_string()).unwrap();
    std::fs::write(fam.join("tmpl.ink"), "(body b (shape (box 1 1 1)))\n").unwrap();
    std::fs::write(
        fam.join("families.json"),
        json!({
            "tmpl": {
                "record": {"family": "widget"},
                "members": {
                    "V1": {"name": "virtual 1"},
                    "V2": {"name": "virtual 2"},
                    "W1": {"name": "duplicate of standalone"}
                }
            }
        })
        .to_string(),
    )
    .unwrap();

    let exe = root.join("bin").join("ink");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    let mut env = linux_env(&root, exe);
    env.ink_path = Some(cat.into_os_string());

    let j = run_doctor(&env).to_json();
    let c = check(&j, "catalog");
    assert_eq!(c["details"]["part_count"], json!(3), "{c}");
    assert_eq!(c["details"]["parts_standalone"], json!(1), "{c}");
    assert_eq!(c["details"]["parts_virtual"], json!(2), "{c}");
    let _ = std::fs::remove_dir_all(&root);
}

/// A catalog at `root/catalog` holding one part, and an environment with nothing else to find.
fn catalog_env(label: &str) -> (PathBuf, PathBuf, DoctorEnv) {
    let root = mk_temp_root(label);
    let cat = root.join("catalog");
    std::fs::create_dir_all(cat.join("parts").join("rail")).unwrap();
    std::fs::write(cat.join("parts").join("rail").join("MGN12H.ink"), "(body carriage (shape (box 27 45 13)))\n").unwrap();
    std::fs::write(cat.join("parts").join("rail").join("MGN12H.json"), json!({"name": "MGN12H"}).to_string()).unwrap();
    // Nowhere the binary's default catalog would be (`app/bin/catalog` or `app/catalog`).
    let exe = root.join("app").join("bin").join("ink");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    let mut env = linux_env(&root, exe);
    env.cwd = root.join("work");
    std::fs::create_dir_all(&env.cwd).unwrap();
    (root, cat, env)
}

#[test]
fn ink_path_at_the_catalogs_parts_dir_fails_with_the_export_that_fixes_it() {
    let (root, cat, mut env) = catalog_env("catalog-parts-child");
    for at in [cat.join("parts"), cat.join("parts").join("rail")] {
        env.ink_path = Some(at.clone().into_os_string());
        let c = check(&run_doctor(&env).to_json(), "catalog").clone();
        assert_eq!(c["status"], json!("fail"), "{c}");
        assert_eq!(c["fix"], json!(format!("export INK_PATH={}", cat.display())), "{c}");
        assert!(c["summary"].as_str().unwrap().contains("inside the catalog's parts/"), "{c}");
    }
    // Beside a directory that does hold the catalog, the stray entry still warns, and is replaced in place.
    let other = root.join("own");
    std::fs::create_dir_all(other.join("parts").join("x")).unwrap();
    std::fs::write(other.join("parts").join("x").join("p.ink"), "(body p (shape (box 1 1 1)))\n").unwrap();
    env.ink_path = Some(std::env::join_paths([other.clone(), cat.join("parts")]).unwrap());
    let c = check(&run_doctor(&env).to_json(), "catalog").clone();
    assert_eq!(c["status"], json!("warn"), "{c}");
    let fixed = std::env::join_paths([other, cat]).unwrap();
    assert_eq!(c["fix"], json!(format!("export INK_PATH={}", fixed.to_string_lossy())), "{c}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ink_path_at_the_directory_holding_parts_passes() {
    let (root, cat, mut env) = catalog_env("catalog-parent");
    env.ink_path = Some(cat.clone().into_os_string());
    let c = check(&run_doctor(&env).to_json(), "catalog").clone();
    assert_eq!((&c["status"], &c["details"]["part_count"], &c["details"]["path"]), (&json!("pass"), &json!(1), &json!(cat.display().to_string())), "{c}");
    assert!(c.get("fix").is_none(), "{c}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_unset_ink_path_never_passes_a_catalog_imports_do_not_read() {
    // ~/.ink/catalog and a catalog in or above the working directory: on disk, but on no import path.
    for (label, place) in [("home", &["home", ".ink"][..]), ("cwd", &["work"]), ("above", &[]), ("repo", &["ink"])] {
        let (root, cat, mut env) = catalog_env(&format!("catalog-unset-{label}"));
        let at = place.iter().fold(root.clone(), |p, d| p.join(d)).join("catalog");
        if at != cat {
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::rename(&cat, &at).unwrap();
        }
        let c = check(&run_doctor(&env).to_json(), "catalog").clone();
        assert_eq!(c["status"], json!("warn"), "{label}: {c}");
        assert_eq!(c["fix"], json!(format!("export INK_PATH={}", at.display())), "{label}: {c}");
        assert!(c["summary"].as_str().unwrap().contains("`ink parts` cannot search it"), "{label}: {c}");
        assert_eq!(c["details"]["path"], json!(null), "{label}: {c}");

        // What the resolver does read when INK_PATH is unset passes: the parts plugin's catalog-dir.
        let marker = env.home_dir.clone().unwrap().join(".ink").join("plugins").join("parts").join("catalog-dir");
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, format!("{}\n", at.display())).unwrap();
        let c = check(&run_doctor(&env).to_json(), "catalog").clone();
        assert_eq!((&c["status"], &c["details"]["part_count"]), (&json!("pass"), &json!(1)), "{label}: {c}");
        // ...unless plugins are off, as they are for imports.
        env.ink_no_plugins = true;
        assert_eq!(check(&run_doctor(&env).to_json(), "catalog")["status"], json!("warn"), "{label}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
fn a_catalog_beside_the_binary_is_on_the_import_path() {
    let (root, cat, env) = catalog_env("catalog-exe");
    for beside in ["app/catalog", "app/bin/catalog"] {
        let at = root.join(beside);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::rename(&cat, &at).unwrap();
        let c = check(&run_doctor(&env).to_json(), "catalog").clone();
        assert_eq!((&c["status"], &c["details"]["part_count"]), (&json!("pass"), &json!(1)), "{beside}: {c}");
        std::fs::rename(&at, &cat).unwrap();
    }
    assert_eq!(check(&run_doctor(&env).to_json(), "catalog")["status"], json!("warn"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn doctor_validates_skill_integrity_and_flags_empty_malformed_or_oversized() {
    let root = mk_temp_root("skill-integrity");
    let exe = root.join("bin").join("ink");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, "").unwrap();
    let skill = root.join("SKILL.md");
    let mut env = linux_env(&root, exe);
    env.ink_skill_path = Some(skill.clone().into_os_string());

    // Valid frontmatter skill passes and records integrity metadata.
    std::fs::write(&skill, "---\nname: ink\ndescription: CAD\n---\nUse ink check.\n").unwrap();
    let c = check(&run_doctor(&env).to_json(), "skill").clone();
    assert_eq!((&c["status"], &c["details"]["valid"], &c["details"]["has_frontmatter"]), (&json!("pass"), &json!(true), &json!(true)), "{c}");
    assert!(c.get("fix").is_none(), "{c}");

    // Empty, unclosed frontmatter, wrong name, and oversized skills warn with actionable fixes.
    for (body, expected) in [
        ("   \n", "empty file"),
        ("---\nname: ink\nno closing fence\n", "unclosed YAML frontmatter"),
        ("---\nname: other\n---\nbody\n", "frontmatter missing name: ink"),
        (&"x".repeat(5000), "oversized"),
    ] {
        std::fs::write(&skill, body).unwrap();
        let c = check(&run_doctor(&env).to_json(), "skill").clone();
        assert_eq!((&c["status"], &c["details"]["valid"]), (&json!("warn"), &json!(false)), "{expected}: {c}");
        assert!(c["summary"].as_str().unwrap().contains(expected), "{expected}: {c}");
        assert!(c["fix"].is_string(), "{expected}: {c}");
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn with_no_catalog_installed_its_server_is_the_catalog_and_kept_parts_are_not() {
    let root = mk_temp_root("catalog-server");
    let exe = root.join("bin").join("ink");
    let kept = root.join("kept");
    std::fs::create_dir_all(kept.join("parts").join("m")).unwrap();
    std::fs::write(kept.join("parts/m/a.ink"), "(body a (shape 1))").unwrap();
    std::fs::write(kept.join("on-demand.json"), "{}").unwrap();
    let mut env = linux_env(&root, exe);
    env.bundled = true;
    env.ink_path = Some(kept.into_os_string());
    let c = check(&run_doctor(&env).to_json(), "catalog").clone();
    assert_eq!((&c["status"], &c["details"]["part_count"]), (&json!("warn"), &json!(0)), "{c}");
    env.catalog_server = Some("https://parts.example".into());
    let c = check(&run_doctor(&env).to_json(), "catalog").clone();
    assert_eq!((&c["status"], &c["details"]["server"]), (&json!("pass"), &json!("https://parts.example")), "{c}");
    assert!(c["summary"].as_str().unwrap().contains("https://parts.example (catalog v2)") && c.get("fix").is_none(), "{c}");
    let _ = std::fs::remove_dir_all(&root);
}
