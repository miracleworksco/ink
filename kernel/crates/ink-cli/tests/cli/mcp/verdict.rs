use super::*;

#[test]
fn verdict_matrix() {
    let s = Scratch::new("verdict");
    let mut compact = Server::start_with_args(ROOT, &s, &[], &[]);
    let mut full = Server::start(ROOT, &s, &[]);
    for server in [&mut compact, &mut full] {
        server.rpc(1, "initialize", json!({"protocolVersion":"2025-06-18"}));
    }

    // Proof fails a part nothing holds, so each model says what holds its parts or seats them.
    let pair = r#"(import "std")
(body pin (shape (sphere 1)))
(assembly root (instance a pin) (instance b pin (at (move 10 0 0))) (relate a b (lambda (fa fb sa sb) (relation rail))))"#;
    let with_claim = format!("{pair} (require size (value 1 < 2))");
    let too_close = format!("{pair} (require safe (clearance (shape-of root/a) (shape-of root/b) 9) (accuracy 0.01))");
    let moving = pair.replace("move 10", "move (+ 10 (* t 1mm/s))");
    let estimated = format!(
        r#"{pair}
(require pla (value 30 < (get (material "pla") "yield")))"#
    );
    let unknown = r#"(import "std")
(body bush (shape (subtract (cylinder-z 10 12) (cylinder-z 5 20))))
(body shaft (shape (min (cylinder-z 5.002 12) (move (cylinder-z 8 2) 0 0 7))))
(assembly root (instance b bush) (instance s shaft))"#;
    let clashes = r#"(import "std") (body pin (shape (sphere 1)))
(assembly root (instance a pin) (instance b pin) (instance c pin) (instance d pin))"#;
    let sweep = format!("(t-span 0 2s)\n{moving}");
    let static_many = format!(
        "(import \"std\") (body pin (shape (sphere 1))) (assembly root {})",
        (0..27).map(|i| format!("(instance p{i} pin (at (move {} 0 0)))", i as f64 * 2.5)).collect::<String>()
    );
    for (index, (model, stage, option, expected, reason)) in [
        (clashes, "proof", None, "failed", "failed"),
        (&too_close, "proof", None, "failed", "failed"),
        (&with_claim, "proof", Some(("deadline-ms", "0")), "incomplete", "stopped"),
        (unknown, "proof", None, "incomplete", "unknown"),
        (&estimated, "proof", None, "incomplete", "estimated"),
        (&static_many, "proof", None, "passed", ""),
        // One part that states nothing: it loads, and there is nothing to prove of it.
        ("(import \"std\") (body pin (shape (sphere 1))) (assembly root (instance a pin))", "proof", None, "nothing_to_check", ""),
        (&moving, "proof", None, "incomplete", "undeclared_motion"),
        (&moving, "edit", None, "passed", ""),
        (pair, "edit", Some(("dfm-process", "sheet-metal")), "incomplete", "empty"),
        (&sweep, "proof", None, "passed", ""),
        ("(import \"std\")", "proof", None, "incomplete", "empty"),
        ("(invalid)", "proof", None, "error", "error"),
    ]
    .into_iter()
    .enumerate()
    {
        let file = s.model(&format!("case-{index}.ink"), model);
        let mut args = vec!["check", &file, "--stage", stage, "--require-proven"];
        let mut input = json!({"file":file,"stage":stage,"require_proven":true});
        let flag;
        if let Some((key, value)) = option {
            flag = format!("--{key}");
            args.extend([&flag, value]);
            input[key] = if key == "deadline-ms" { json!(0) } else { json!(value) };
        }
        let run = s.ink(args).run();
        let cli = run.json();
        assert_eq!(cli["verdict"], expected, "case {index}: {cli}");
        assert_eq!(
            run.code,
            Some(match expected {
                "passed" | "nothing_to_check" => 0,
                "error" => 1,
                _ => 3,
            })
        );
        let blockers = cli["blockers"].as_array().unwrap();
        assert_eq!(blockers.is_empty(), reason.is_empty());
        assert!(reason.is_empty() || blockers.iter().any(|b| b["reason"] == reason), "{cli}");
        assert_eq!(cli["release_clear"], false);
        if model == with_claim {
            assert!(blockers.iter().any(|b| b["check"] == "requirements" && b["reason"] == "skipped"));
        }
        if model == clashes {
            assert_eq!(blockers[0]["count"], 6);
            assert_eq!(blockers[0]["subject"].as_array().unwrap().len(), 6);
        }
        if model == too_close {
            assert_eq!(cli["coverage"]["clearance"]["state"], "passed");
            assert!(cli["coverage_line"].as_str().unwrap().starts_with("failed: requirements (safe)"), "{cli}");
            let detail = blockers[0]["detail"].as_str().unwrap();
            assert!(detail.contains("root/a and root/b") && detail.contains("minimum separation ≤") && detail.contains("accuracy 0.01"), "{cli}");
        }
        if model == static_many {
            assert_eq!(cli["checks"]["clearance"]["total_pairs"], 351);
            assert_eq!(cli["applied_scope"]["motion"], "none");
            assert!(!cli["remaining"].as_array().unwrap().contains(&json!("full_motion_clearance")));
            assert_eq!(cli["all_pairs_proven_clear"], true);
        }
        if model == sweep {
            assert_eq!(cli["all_pairs_proven_clear"], true);
        }
        for server in [&mut compact, &mut full] {
            let reply = server.rpc(index as u64 + 2, "tools/call", json!({"name":"ink_check","arguments":input}));
            let result = &reply["result"];
            assert_eq!(result["isError"], expected == "error", "{reply}");
            for key in ["execution_status", "verdict", "requested_checks", "blockers", "coverage", "coverage_line", "all_pairs_proven_clear", "release_clear"] {
                assert_eq!(result["structuredContent"][key], cli[key], "case {index}, {key}: {reply}");
            }
        }
    }
    assert!(compact.close().success() && full.close().success());
}

#[test]
fn evidence_survives_plain_text_and_column_selection() {
    let s = Scratch::new("proof-projection");
    let file = s.model("claim.ink", r#"(import "std") (require pla (value 30 < (get (material "pla") "yield")))"#);
    let run = s.ink(["require", &file, "--keys", "verdict", "--require-proven"]).run();
    let cli = run.json();
    assert_eq!(run.code, Some(3));
    assert_eq!(cli["blockers"][0]["subject"], json!(["pla"]));
    assert_eq!(cli["requirements"][0], json!({"name":"pla","verdict":"yes"}));
    let mut server = Server::start(ROOT, &s, &[]);
    server.rpc(1, "initialize", json!({"protocolVersion":"2025-06-18"}));
    let reply = server.rpc(2, "tools/call", json!({"name":"ink_require","arguments":{"file":file,"plain":true,"require_proven":true}}));
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(reply["result"]["structuredContent"]["blockers"], cli["blockers"], "{reply}");
    assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("YES"));
    assert!(server.close().success());
    let fin = s.model("fin.ink", r#"(import "std") (body fin (shape (min (box 20 20 4) (move (box 0.3 10 10) 0.35 0 5))))"#);
    let run = s.ink(["print-check", &fin, "--res", "1", "--require-proven"]).run();
    let printed = run.json();
    assert_eq!(printed["printable"], true, "{printed}");
    assert_eq!(run.code, Some(3), "{printed}");
    assert_eq!(printed["verdict"], "incomplete");
}

// Exercise the real distribution with a catalog of our own. The public kernel ships without one.
#[test]
fn catalog_verdict_matrix() {
    let Ok(binary) = std::env::var("INK_DOCS_RUNTIME") else { return };
    let s = Scratch::new("catalog-verdict");
    let catalog = s.path("catalog");
    s.model("catalog/parts/cubes/cube.ink", r#"(import "std") (members spec) (def size (get spec "size")) (body part (shape (box size size size)))"#);
    s.model("catalog/parts/cubes/families.json", r#"{"cube":{"members":{"cube-S":{"name":"small cube","size":1}}}}"#);
    let start = |flags: &[&str]| Server::with_binary(&binary, ROOT, &s, flags, &[("INK_PATH", &catalog)], true);
    let mut compact = start(&[]);
    let mut full = start(&["--tools=full"]);
    for server in [&mut compact, &mut full] {
        server.rpc(1, "initialize", json!({"protocolVersion":"2025-06-18"}));
    }
    let good = "parts/cubes/cube-S.ink";
    let bad = "parts/cubes/missing.ink";
    for (id, paths) in [(2, vec![bad]), (3, vec![good, bad]), (4, vec![good])] {
        let result =
            Command::new(&binary).env("INK_PATH", &catalog).env("INK_NO_PLUGINS", "1").args(["parts", "info", "--require-proven"]).arg("--").args(&paths).output().unwrap();
        let cli: Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(result.status.code(), Some(if id == 4 { 0 } else { 3 }), "{cli}");
        assert_eq!(cli["verdict"], if id == 4 { "passed" } else { "incomplete" });
        assert_eq!(cli["blockers"].as_array().unwrap().iter().any(|b| b["reason"] == "empty"), id == 2);
        for (server, name, args) in [
            (&mut compact, "ink_parts_info", json!({"paths":paths,"require_proven":true})),
            (&mut full, "ink", json!({"command":"parts","query":format!("info {}",paths.join(" ")),"options":{"require_proven":true}})),
        ] {
            let reply = server.rpc(id, "tools/call", json!({"name":name,"arguments":args}));
            assert_eq!(reply["result"]["isError"], false, "{reply}");
            for key in ["verdict", "execution_status", "requested_checks", "blockers"] {
                assert_eq!(reply["result"]["structuredContent"][key], cli[key], "{reply}");
            }
        }
    }
    assert!(compact.close().success() && full.close().success());
}

#[test]
fn coverage_distinguishes_no_evidence_from_a_pass() {
    let s = Scratch::new("coverage");
    let file = s.model("solo.ink", r#"(import "std") (body pin (shape (sphere 1)))"#);
    for stage in ["edit", "proof"] {
        let out = s.ink(["check", &file, "--stage", stage]).run().json();
        // It loads, which is what an edit asks. There is nothing in it to prove.
        assert_eq!(out["verdict"], if stage == "edit" { "passed" } else { "nothing_to_check" }, "{out}");
        assert_eq!(out["coverage"].as_object().unwrap().len(), 5);
        assert_eq!(out["coverage_line"], "not run: attachments, manufacturing, sourcing | not applicable: clearance, contacts");
        for pillar in ["attachments", "manufacturing", "sourcing"] {
            assert_eq!(out["coverage"][pillar]["reason"], if stage == "edit" { "edit_stage" } else { "not_requested" });
        }
        assert!(out["checks"].get("attachments").is_none() && out["checks"].get("sourcing").is_none());
    }
    // The kernel alone has no screw check: a proof says so, and so does its help.
    let open = s.ink(["check", &file, "--stage", "proof"]).run().json()["not_checked"].clone();
    let screws = open.as_array().unwrap().iter().find(|q| q["ask"].as_str().unwrap().contains("screws")).unwrap();
    assert!(screws["run"].is_null() && screws["why_not"].as_str().unwrap().contains("verify plugin"), "{open}");
    assert!(s.ink(["--help"]).run().stdout.contains(screws["why_not"].as_str().unwrap()));
    let bad = s.ink(["check", &file, "--stage", "edit", "--readiness"]).run();
    assert_eq!(bad.code, Some(1));
    assert!(bad.json()["error"]["message"].as_str().unwrap().contains("--stage proof"));
    let bare = s.ink(["check", &file, "--stage", "proof", "--readiness"]).run().json();
    assert_eq!(bare["verdict"], "incomplete", "{bare}");
    for pillar in ["attachments", "sourcing"] {
        assert_eq!(bare["coverage"][pillar], json!({"state":"not_run","reason":"not_installed"}));
    }
    let stopped = s.ink(["check", &file, "--stage", "proof", "--readiness", "--deadline-ms", "0"]).run().json();
    assert_eq!(stopped["execution_status"], "stopped");
    assert_eq!(stopped["verdict"], "incomplete");
    assert_eq!(stopped["coverage"]["sourcing"]["reason"], "not_reached");
    assert!(stopped["not_checked"].as_array().unwrap().iter().all(|q| !q["why_not"].as_str().unwrap_or_default().contains("No part says")), "{}", stopped["not_checked"]);
}
