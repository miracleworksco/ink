use std::time::Duration;

use ink_agent::checks::{CheckOutcome, CheckTarget, parse_ink_check_output, run_ink_check, run_ink_check_importing};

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
fn missing_or_malformed_output_does_not_pass() {
    for stdout in ["", "{", r#"{"ok":true}"#, r#"{"ok":true,"warnings":[false]}"#] {
        let run = parse_ink_check_output(stdout, "", true);
        assert_eq!((run.passed, run.failed), (0, 1), "{stdout:?}");
    }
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
    let err = run_ink_check(&dir.path().join("missing-ink"), &dir.path().join("part.ink"), Duration::from_secs(2)).await.unwrap_err();
    assert!(format!("{err:#}").contains("launching ink check"));
    assert!(format!("{err:#}").contains("missing-ink"));
}

#[cfg(unix)]
// Write via child so parallel test forks cannot inherit an open write fd (ETXTBSY).
fn fake_ink(dir: &std::path::Path, script: &str) -> std::path::PathBuf {
    use std::io::Write;
    let bin = dir.join("ink");
    let mut sh = std::process::Command::new("/bin/sh").args(["-c", "cat > \"$0\" && chmod 700 \"$0\""]).arg(&bin).stdin(std::process::Stdio::piped()).spawn().unwrap();
    sh.stdin.take().unwrap().write_all(format!("#!/bin/sh\n{script}\n").as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());
    bin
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
    let run = run_ink_check(&bin, &model, Duration::from_secs(5)).await.unwrap();
    assert_eq!((run.passed, run.failed), (0, 1));
    assert_eq!(run.raw_output, format!("{REJECTED}\ndiagnostic {}\n", model.display()));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn timeout_kills_and_reaps_the_check_process() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ink(dir.path(), r#"printf '%s\n' "$$" > "$3"; exec sleep 60"#);
    let pid_file = dir.path().join("check.pid");
    let err = run_ink_check(&bin, &pid_file, Duration::from_secs(1)).await.unwrap_err();
    assert!(format!("{err:#}").contains("ink check timed out"));
    let pid = std::fs::read_to_string(&pid_file).unwrap();
    assert!(!std::path::Path::new("/proc").join(pid.trim()).exists(), "check process {pid} was not reaped");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancelling_the_runner_also_kills_and_reaps_the_check_process() {
    let dir = tempfile::tempdir().unwrap();
    let bin = fake_ink(dir.path(), r#"printf '%s\n' "$$" > "$3"; exec sleep 60"#);
    let pid_file = dir.path().join("check.pid");
    let model = pid_file.clone();
    let check = tokio::spawn(async move { run_ink_check(&bin, &model, Duration::from_secs(60)).await });
    let pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = text.trim().parse::<u32>()
            {
                break std::path::Path::new("/proc").join(pid.to_string());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(pid.exists());
    check.abort();
    assert!(matches!(check.await, Err(e) if e.is_cancelled()));
    assert!(!pid.exists(), "check process {} was not reaped", pid.display());
}

#[cfg(unix)]
#[tokio::test]
async fn the_check_process_finds_imports_in_the_folders_given_first() {
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("ink_path.txt");
    let bin = fake_ink(dir.path(), &format!("printf '%s' \"$INK_PATH\" > '{}'\necho '{{\"ok\": true, \"warnings\": []}}'", seen.display()));
    let catalog = dir.path().join("catalog");
    let run = run_ink_check_importing(&bin, &dir.path().join("m.ink"), std::slice::from_ref(&catalog), Duration::from_secs(5)).await.unwrap();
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
