use super::*;

const CLEAN: &str = r#"{
  "ok": true,
  "file": "empty-large-offset.ink",
  "requirements": [{"name": "not-empty", "claim": "(empty bead)", "source": "empty-large-offset.ink:10", "own": true}],
  "warnings": [],
  "ms": 6.086457
}"#;

const WARNING: &str = r#"{
  "ok": true,
  "file": "/dev/stdin",
  "bodies": [{"name": "sheet", "attrs": {}}],
  "warnings": [
    "body 'sheet' is not proven bounded. Either it is unbounded, or interval arithmetic cannot bound it (products or selects of signs, far-reaching extrusions). ink examines it only in the 1 m cube at the origin, so results needing all of it are unknown. Intersect it with a shape containing it, e.g. (max f (box ...))"
  ],
  "ms": 18.393934
}"#;
const REJECTED: &str = r#"{
  "ok": false,
  "error": {
    "message": "unknown top-level form 'typo'",
    "at": {"file": "/dev/stdin", "line": 1, "col": 2},
    "hint": "top-level forms: import, param, members, def, fn, body, assembly, require, t-span, gravity, load, command, supports, springs, study, flow, topology"
  }
}"#;

#[test]
fn clean_report_counts_the_model_check_but_not_the_requirements_inventory() {
    let stderr = "ink: plugin /opt/test/ink-bench.ink-plugin.json left out: missing executable\n";
    let run = parse_ink_check_output(CLEAN, stderr, true);
    assert_eq!(run.results, parse_ink_check_output(CLEAN, "", true).results);
    assert_eq!((run.passed, run.failed), (1, 0));
    assert_eq!(run.results.len(), 1);
    assert_eq!(run.results[0].id, "ink-check");
    assert_eq!(run.results[0].status, CheckOutcome::Pass);
    assert_eq!(run.raw_output, format!("{CLEAN}\n{stderr}"));
    assert_eq!(run.declared_requirements.len(), 1);
    let requirement = &run.declared_requirements[0];
    assert_eq!(requirement.name, "not-empty");
    assert_eq!(requirement.claim, "(empty bead)");
    assert_eq!(requirement.source.as_deref(), Some("empty-large-offset.ink:10"));
    assert!(requirement.own);
}

#[test]
fn warnings_preserve_the_body_and_raw_output() {
    let run = parse_ink_check_output(WARNING, "runtime diagnostic\n", true);
    assert_eq!((run.passed, run.failed), (0, 0));
    assert_eq!(run.results.len(), 1);
    let warning = &run.results[0];
    assert_eq!(warning.status, CheckOutcome::Warn);
    assert_eq!(warning.part.as_deref(), Some("sheet"));
    assert_eq!(warning.target, CheckTarget::Body);
    assert!(warning.detail.contains("1 m") && !warning.detail.contains("(max"), "{}", warning.detail);
    assert_eq!(run.results, parse_ink_check_output(WARNING, "", true).results);
    assert_eq!(run.raw_output, format!("{WARNING}\nruntime diagnostic\n"));
}

#[test]
fn the_exit_code_and_cli_error_both_prevent_a_pass() {
    for success in [false, true] {
        let run = parse_ink_check_output(REJECTED, "", success);
        assert_eq!((run.passed, run.failed), (0, 1));
        assert_eq!(run.results[0].status, CheckOutcome::Fail);
        assert_eq!(run.results[0].detail, "Line 1, column 2. Ink does not recognize ‘typo’ here.");
        assert_eq!(run.raw_output, REJECTED);
    }
    let run = parse_ink_check_output(CLEAN, "Ink crashed\n", false);
    assert_eq!((run.passed, run.failed), (0, 1));
    assert!(!run.results[0].detail.contains("Ink crashed") && !run.results[0].detail.contains("empty-large-offset"));
    assert_eq!(run.raw_output, format!("{CLEAN}\nInk crashed\n"));
    assert!(run.declared_requirements.is_empty());
}

#[test]
fn an_error_overrides_partial_verdicts_even_on_a_successful_exit() {
    let report = r#"{"ok":true,"warnings":["partial"],"assemblies":[{"name":"arm","mass":{"met":true}}],"error":{"message":"unknown case"}}"#;
    let run = parse_ink_check_output(report, "", true);
    assert!(run.reported_error);
    assert_eq!((run.passed, run.failed, run.results.len()), (0, 1, 1));
    assert_eq!(run.results[0].detail, "unknown case");
}

#[test]
fn malformed_declarations_cannot_turn_into_a_clean_check() {
    for requirements in [r#"[{"name":"gap","own":true}]"#, "false"] {
        let stdout = format!(r#"{{"ok":true,"warnings":[],"requirements":{requirements},"sources":"0123456789abcdef0123456789abcdef"}}"#);
        let run = parse_ink_check_output(&stdout, "", true);
        assert_eq!((run.passed, run.failed, run.sources), (0, 1, None));
        assert!(run.results[0].detail.contains("unreadable"));
        assert_eq!(run.raw_output, stdout);
    }
}

#[test]
fn missing_or_malformed_output_does_not_pass() {
    for stdout in ["", "{", r#"{"ok":true}"#, r#"{"ok":true,"warnings":[false]}"#, r#"{"ok":false,"error":{"message":" "}}"#] {
        let run = parse_ink_check_output(stdout, "", true);
        assert_eq!((run.passed, run.failed), (0, 1), "{stdout:?}");
        assert!(run.reported_error && run.results[0].detail.contains("unreadable"));
    }
    let truncated = parse_ink_check_output(r#"{"ok":false,"error":{"#, "", false);
    assert!(truncated.reported_error && truncated.results[0].detail.contains("unreadable"));
    let run = parse_ink_check_output("", "killed by signal", false);
    assert_eq!(run.results[0].status, CheckOutcome::Fail);
    assert_eq!(run.raw_output, "killed by signal");
    assert!(!run.results[0].detail.contains("killed by signal"));
    let run = parse_ink_check_output("", "", false);
    assert_eq!(run.results[0].status, CheckOutcome::Fail);
    assert!(!run.results[0].detail.is_empty());
}

#[test]
fn locations_keep_the_useful_part_and_leave_local_paths_in_the_report() {
    let json = r#"{"ok":true,"warnings":["/srv/me/My parts/plate.ink:12: body 'arm': material 'alloy' is not in std/materials.ink: give (data ...)"]}"#;
    let run = parse_ink_check_output(json, "", true);
    assert_eq!(run.results[0].part.as_deref(), Some("arm"));
    assert_eq!(run.results[0].detail, "plate.ink, line 12. Ink does not recognize material 'alloy'. Choose a listed material or supply its properties.");
    assert_eq!(run.raw_output, json);
    let json = r#"{"ok":false,"error":{"message":"Cannot open the file","at":{"file":"C:\\Users\\Me\\My Parts\\link.ink","line":4,"col":8},"hint":"Check the import."}}"#;
    let run = parse_ink_check_output(json, "", false);
    assert_eq!(run.results[0].detail, "link.ink, line 4, column 8. Cannot open the file\nCheck the import.");
    assert_eq!(run.raw_output, json);
    let json = r#"{"ok":false,"error":{"message":"cannot read /srv/Me/My Parts/pin.ink: no such file","hint":"an import is read beside its file, else from INK_PATH's directories (/opt/ink/catalog)"}}"#;
    let run = parse_ink_check_output(json, "", false);
    assert_eq!(run.results[0].detail, "Ink could not read pin.ink. Check the file name and make sure Ink can open it.");
    assert_eq!(run.raw_output, json);
}

#[test]
fn incomplete_reports_and_published_mass_outcomes_stay_distinct() {
    let stdout = r#"{"ok":true,"warnings":[],"stopped":true,"t_span":[-1,2.5],"not_checked":["reach"],"not_checked_note":"out of scope","assemblies":[
        {"name":"root","mass":{"published":20.0,"met":false,"why":"root.mass-density: its bodies with a density of their own weigh 61.8850 g, more than its published 20 g"}},
        {"name":"arm","mass":{"met":true,"density":"arm.mass-density"}},
        {"name":"wrist","mass":{"met":true,"density":"wrist.mass-density","unsettled":{"wrist.mass-density":"missed requested accuracy"}}},
        {"name":"base","mass":{"met":null,"why":"gives no body a density"}}
    ]}"#;
    let run = parse_ink_check_output(stdout, "", true);
    assert!(run.stopped);
    assert_eq!(run.not_checked, ["reach"]);
    assert_eq!(run.not_checked_note.as_deref(), Some("out of scope"));
    assert_eq!(run.t_span, Some([-1.0, 2.5]));
    assert_eq!((run.passed, run.failed), (1, 1));
    assert_eq!(
        run.results.iter().map(|r| (r.id.as_str(), r.status, r.part.as_deref())).collect::<Vec<_>>(),
        [
            ("mass:root", CheckOutcome::Fail, Some("root")),
            ("mass:arm", CheckOutcome::Pass, Some("arm")),
            ("mass:wrist", CheckOutcome::Warn, Some("wrist")),
            ("mass:base", CheckOutcome::Warn, Some("base")),
            ("stopped", CheckOutcome::Warn, None),
            ("not-checked", CheckOutcome::Warn, None),
        ]
    );
    assert!(run.results[2].detail.contains("missed requested accuracy"), "{}", run.results[2].detail);
    assert_eq!(run.results[5].detail, "reach. out of scope");
}

#[tokio::test]
async fn a_missing_executable_reports_a_launch_error() {
    let dir = tempfile::tempdir().unwrap();
    let err = run_ink_check_importing(&dir.path().join("missing-ink"), &dir.path().join("part.ink"), &[], Duration::from_secs(2)).await.unwrap_err();
    assert!(format!("{err:#}").contains("launching ink check"));
    assert!(format!("{err:#}").contains("missing-ink"));
}

#[cfg(unix)]
#[tokio::test]
async fn runner_uses_a_literal_model_argument_and_collects_both_streams_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ink(
        dir.path(),
        &format!(
            r#"test "$#" = 3 && test "$1" = check && test "$2" = -- || exit 90
test "${{3##*/}}" = 'model with spaces.ink' || exit 91
cat <<'RESULT'
{REJECTED}
RESULT
printf 'diagnostic %s\n' "$3" >&2
exit 1"#
        ),
    );
    let model = dir.path().join("model with spaces.ink");
    let (run, _) = run_ink_check_importing(&bin, &model, &[], Duration::from_secs(5)).await.unwrap();
    assert_eq!((run.passed, run.failed), (0, 1));
    assert_eq!(run.raw_output, format!("{REJECTED}\ndiagnostic {}\n", model.display()));
}

#[cfg(unix)]
#[tokio::test]
async fn timeout_kills_and_reaps_the_check_process() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ink(dir.path(), r#"printf '%s\n' "$$" > "$3"; exec sleep 60"#);
    let pid_file = dir.path().join("check.pid");
    let err = run_ink_check_importing(&bin, &pid_file, &[], Duration::from_secs(1)).await.unwrap_err();
    assert!(format!("{err:#}").contains("ink check timed out"));
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    assert_eq!(process_state(pid.trim()), None, "check process {pid} was not reaped");
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_the_runner_reaps_the_check_and_kills_its_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ink(dir.path(), "sleep 60 &\necho $$ $! > \"$3\"\nwait");
    let pid_file = dir.path().join("check.pid");
    let model = pid_file.clone();
    let check = tokio::spawn(async move { run_ink_check_importing(&bin, &model, &[], Duration::from_secs(60)).await });
    let (pid, plugin) = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && let Some((pid, plugin)) = text.trim().split_once(' ')
            {
                break (pid.to_owned(), plugin.to_owned());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(process_state(&pid).is_some());
    assert!(plugin_alive(&plugin));
    check.abort();
    assert!(matches!(check.await, Err(e) if e.is_cancelled()));
    assert_eq!(process_state(&pid), None, "check process {pid} was not reaped");
    assert_plugin_stopped(&plugin).await;
}

#[cfg(unix)]
#[tokio::test]
async fn queued_search_and_plugin_are_reaped_on_timeout_or_stop_without_polling() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ink(
        dir.path(),
        r#"sleep 60 &
echo $$ $! > "$3"
echo '{"ok":true,"warnings":["first"]}' > "$INK_CHECK_SESSION/writing"
mv "$INK_CHECK_SESSION/writing" "$INK_CHECK_SESSION/checked"
wait"#,
    );
    let pid_file = dir.path().join("worker.pid");
    for stop in [true, false] {
        let mut checks = crate::model_checks::ModelChecks::new(Some(bin.clone()));
        let pending = if stop {
            assert!(checks.start(pid_file.clone()));
            assert!(checks.wait_sent(Duration::from_secs(5)));
            None
        } else {
            let (run, pending) = run_ink_check_importing(&bin, &pid_file, &[], Duration::from_secs(1)).await.unwrap();
            assert_eq!(run.results[0].detail, "first");
            pending
        };
        let ids = std::fs::read_to_string(&pid_file).unwrap();
        let (pid, plugin) = ids.trim().split_once(' ').unwrap();
        assert!(process_state(pid).is_some());
        assert!(plugin_alive(plugin));
        if stop {
            checks.stop();
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            while process_state(pid).is_some() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("check reaped without polling the first answer");
        assert_plugin_stopped(plugin).await;
        if let Some(pending) = pending {
            let result = pending.requirements(&["gap".into()]).await;
            assert!(result.unwrap_err().to_string().contains("timed out"));
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_finished_check_kills_the_plugin_it_left_running() {
    for (exit, expected) in [("exit 0", (1, 0)), ("exit 7", (0, 1)), ("kill -TERM $$", (0, 1))] {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_ink(dir.path(), &format!("sleep 60 &\necho $$ $! > \"$3\"\necho '{{\"ok\": true, \"warnings\": []}}'\n{exit}"));
        let pid_file = dir.path().join("check.pid");
        let (run, _) = run_ink_check_importing(&bin, &pid_file, &[], Duration::from_secs(5)).await.unwrap();
        let ids = std::fs::read_to_string(&pid_file).unwrap();
        let (pid, plugin) = ids.trim().split_once(' ').unwrap();
        assert_plugin_stopped(plugin).await;
        assert_eq!(process_state(pid), None, "check process {pid} was not reaped");
        assert_eq!((run.passed, run.failed), expected, "ink's own answer survives the cleanup after {exit}");
    }
}

// An orphan may remain a zombie until init (launchd) reaps it.
#[cfg(unix)]
fn plugin_alive(plugin: &str) -> bool {
    process_state(plugin).is_some_and(|s| s != 'Z')
}

#[cfg(unix)]
async fn assert_plugin_stopped(plugin: &str) {
    let stopped = tokio::time::timeout(Duration::from_secs(1), async {
        while plugin_alive(plugin) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    if stopped.is_err() {
        let _ = std::process::Command::new("kill").args(["-KILL", plugin]).status();
        panic!("plugin {plugin} outlived the check");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn the_check_process_finds_imports_in_the_folders_given_first() {
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("ink_path.txt");
    let bin = fake_ink(dir.path(), &format!("printf '%s' \"$INK_PATH\" > '{}'\necho '{{\"ok\": true, \"warnings\": []}}'", seen.display()));
    let catalog = dir.path().join("catalog");
    let (run, _) = run_ink_check_importing(&bin, &dir.path().join("m.ink"), std::slice::from_ref(&catalog), Duration::from_secs(5)).await.unwrap();
    assert_eq!(run.failed, 0);
    let got = std::fs::read_to_string(&seen).unwrap();
    let first = std::env::split_paths(&got).next().unwrap();
    assert_eq!(first, catalog, "the catalog's root first: {got}");
    if let Some(own) = std::env::var_os("INK_PATH") {
        assert!(got.ends_with(own.to_str().unwrap()), "INK_PATH's folders after: {got}");
    }
}

#[test]
fn sources_fingerprint_parses_strict_32_hex_digits_only_on_valid_reports() {
    let ok = parse_ink_check_output(r#"{"ok": true, "sources": "0123456789abcdefABCDEF0123456789", "warnings": []}"#, "", true);
    assert_eq!(ok.sources, Some(0x0123_4567_89ab_cdef_abcd_ef01_2345_6789_u128));

    let absent = parse_ink_check_output(r#"{"ok": true, "warnings": []}"#, "", true);
    assert_eq!(absent.sources, None);

    let zero = parse_ink_check_output(r#"{"ok": true, "sources": "00000000000000000000000000000000", "warnings": []}"#, "", true);
    assert_eq!(zero.sources, None);

    let short = parse_ink_check_output(r#"{"ok": true, "sources": "deadbeef", "warnings": []}"#, "", true);
    assert_eq!(short.sources, None);

    let non_hex = parse_ink_check_output(r#"{"ok": true, "sources": "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", "warnings": []}"#, "", true);
    assert_eq!(non_hex.sources, None);

    let failed_exit = parse_ink_check_output(r#"{"ok": true, "sources": "0123456789abcdef0123456789abcdef", "warnings": []}"#, "", false);
    assert_eq!(failed_exit.sources, None);
}

#[test]
fn requirement_answers_preserve_uncertainty_and_only_seek_the_shown_inputs() {
    let report = r#"{"ok":true,"stopped":true,"requirements":[
        {"name":"tracking","verdict":"no","detail":"Value 2 at 0.453125 s","claim":"(value lift <= 0.15)","t":0.453125,"params":{"t":0.453125},
         "witness_on_inputs":true,"at_values_result":{"status":"fails"},"cases":[{"case":{"pitch":4}}]},
        {"name":"other","verdict":"no","strength":"estimated","at_values_result":{"status":"holds"},"cases":[{"case":{"pitch":4}}],"t":0.1},
        {"name":"tolerance","verdict":"no","witness_on_inputs":false,"params":{"pitch":4,"t":0.8},"t":0.8},
        {"name":"absent","verdict":"no","at_values":false,"t":0.2},
        {"name":"gap","verdict":"yes","strength":"proven to its accuracy","accuracy":0.05},
        {"name":"rough","verdict":"yes","strength":"estimated"},
        {"name":"fits","verdict":"yes","strength":"proven","left_out":["one text case was not allowed"]},
        {"name":"unfinished","verdict":"stopped","t":0.2},
        {"name":"static","verdict":"no","witness_on_inputs":true,"at_witness":[["root/post"],["root/tip"]]}
    ]}"#;
    let names = ["tracking", "other", "tolerance", "absent", "gap", "rough", "fits", "unfinished", "missing", "static"].map(String::from);
    let run = parse_require(report, &names).unwrap();
    assert_eq!((run.passed, run.failed, run.stopped), (1, 5, true));
    assert_eq!(run.unfinished_requirements, Some(2));
    assert!(run.results.iter().all(|r| r.name != "unfinished"), "a claim the time ran out on is still to run, not a warning");
    let (stationary, others) = run.results.split_last().unwrap();
    assert_eq!(stationary.target, CheckTarget::Witness { t: None, pair: Some(["root/post".into(), "root/tip".into()]) });
    assert_eq!(run.results[0].target, CheckTarget::Witness { t: Some(0.453125), pair: None });
    assert_eq!(run.results[0].detail, "Value 2 at 0.453125 s\n(value lift <= 0.15)");
    assert!(run.results[1].detail.starts_with("Estimate only"));
    assert!(others[1..].iter().all(|r| r.target == CheckTarget::default()));
    assert_eq!(run.results[4].detail, "Proven to 0.05");
    assert_eq!(run.results[6].detail, "one text case was not allowed");
    assert!(others[5..].iter().all(|r| r.status == CheckOutcome::Warn));
}

#[test]
fn a_wiring_fault_no_one_named_is_a_failure_and_the_rest_of_its_search_no_row() {
    let report = r#"{"ok":true,"requirements":[
        {"name":"wiring:signal/root/a/CANH","verdict":"no","strength":"proven","searched_for_faults":true,"left_out":["a case was not allowed"],
         "notes":["root/b/CANL is can-l, and root/a/CANH is can-h","change: bring root/b/CANL to root/a/CANL"]},
        {"name":"off","verdict":"no","strength":"proven","searched_for_faults":true,"notes":["it stays lit"]},
        {"name":"small","verdict":"no","strength":"proven","searched_for_faults":true,"notes":["bare metal"]},
        {"name":"wiring:power/root/a/in","verdict":"not settled","searched_for_faults":true,"why":"no fault found"},
        {"name":"small","verdict":"yes","strength":"proven"},
        {"name":"other","verdict":"no"}
    ]}"#;
    let run = parse_require(report, &["small".into()]).unwrap();
    let said: Vec<_> = run.results.iter().map(|r| (r.id.as_str(), r.status, r.detail.as_str())).collect();
    assert_eq!(
        said,
        [
            ("require:small", CheckOutcome::Pass, "proven"),
            ("require:wiring:signal/root/a/CANH", CheckOutcome::Fail, "root/b/CANL is can-l, and root/a/CANH is can-h\nchange: bring root/b/CANL to root/a/CANL"),
            ("require:off", CheckOutcome::Fail, "it stays lit"),
            ("require:small#found", CheckOutcome::Fail, "bare metal"),
        ]
    );
    assert_eq!((run.passed, run.failed, run.unfinished_requirements), (1, 3, None));
}

#[test]
fn a_failed_bend_says_which_part_and_why() {
    let report = r#"{"ok":true,"warnings":[],"coverage_line":"failed: manufacturing","press_brake":{"parts":{
        "cover":{"rules":"generic air bending","issues":["Bend 1 has inside radius 0.991 mm, under the 1.600 mm least for 1.6002 mm stock (1 T)"]},
        "open":{"rules":"generic air bending","issues":["Unverified: more than 63 bends"]},
        "flat":{"rules":"generic air bending","issues":[]}}}}"#;
    let run = parse_ink_check_output(report, "", true);
    let row = |r: &CheckResult| (r.part.clone().unwrap(), r.status, r.target.clone());
    assert_eq!(run.results.iter().map(row).collect::<Vec<_>>(), [("cover".into(), CheckOutcome::Fail, CheckTarget::Body), ("open".into(), CheckOutcome::Warn, CheckTarget::Body)]);
    assert!(run.results[0].detail.starts_with("Bend 1 has inside radius 0.991 mm"), "{}", run.results[0].detail);
    assert_eq!((run.passed, run.failed), (0, 1));
}

#[test]
fn the_catalog_root_comes_before_ink_paths_own() {
    let joined = |v: &[&str]| std::env::join_paths(v).unwrap();
    assert_eq!(ink_path_with(&[], Some(joined(&["/a"]))), None, "nothing added: INK_PATH as it is");
    assert_eq!(ink_path_with(&["/cat".into()], None), Some(joined(&["/cat"])));
    assert_eq!(ink_path_with(&["/cat".into()], Some(joined(&["/a", "/b"]))), Some(joined(&["/cat", "/a", "/b"])));
    assert_eq!(ink_path_with(&["/cat".into()], Some(OsString::new())), Some(joined(&["/cat"])), "an empty INK_PATH adds no folder");
}

#[test]
fn an_empty_stop_without_sources_is_a_timeout() {
    let raw = r#"{"ok":true,"stopped":true,"requirements":[]}"#;
    assert!(parse_require(raw, &["gap".into()]).unwrap_err().to_string().contains("timed out"));
}

#[test]
fn a_killed_search_keeps_only_whole_answers_from_one_revision() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("answers");
    let names = ["bad".into(), "limited".into(), "unfinished".into()];
    let first = r#"{"scope":{"sources":"00000000000000000000000000000001"}}
{"row":{"name":"bad","verdict":"no"}}
{"case_sources":{"extra.ink":"00000000000000000000000000000002"}}
{"row":{"name":"limited","strength":"proven","verdict":"yes"},"one_value":true}
"#;
    let last = r#"{"scope":{"sources":"00000000000000000000000000000003"},"row":{"name":"unfinished","verdict":"yes"}}"#;
    std::fs::write(&file, format!("{first}{last}")).unwrap();
    let run = interrupted(dir.path(), &names).unwrap();
    assert_eq!(run.sources, Some(1));
    assert_eq!(run.case_sources, vec![(PathBuf::from("extra.ink"), Some(2))]);
    assert_eq!(run.results.iter().map(|r| &r.status).collect::<Vec<_>>(), [&CheckOutcome::Fail, &CheckOutcome::Warn]);
    assert!(run.stopped && run.unfinished_requirements == Some(1));
    std::fs::write(&file, format!("{first}{last}\n")).unwrap();
    assert!(interrupted(dir.path(), &names).is_err());
}
