//! `ink check` and `ink require` on the open model, as rows of the Checks card.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ink_viewport::viewer::watch;

use crate::assembly::Assembly;
use crate::checks::{CheckOutcome, CheckRun as InkCheckRun, CheckTarget, Checked, PendingSearch, run_ink_check_importing, run_ink_require};
use crate::runs::{Job, Running, Runs};

pub const TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    #[default]
    Running,
}

/// A row of the Checks card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckRun {
    pub id: Option<String>,
    pub name: String,
    pub subsystem: Option<String>,
    pub status: CheckStatus,
    pub detail: String,
    pub part: Option<String>,
    pub target: CheckTarget,
}

const CHANGED: &str = "the files changed during analysis";
const NO_FINGERPRINT: &str = "the ink CLI did not report a source fingerprint";

pub type ModelChecks = Runs<PathBuf, Checked>;

impl ModelChecks {
    pub fn new(ink: Option<PathBuf>) -> ModelChecks {
        Runs::with_job(
            "ink-check",
            ink.map(|ink| -> Job<PathBuf, Checked> {
                Arc::new(move |model: PathBuf| -> Running<Checked> {
                    let ink = ink.clone();
                    Box::pin(async move {
                        let dirs = ink_viewport::ink_open::cli_import_dirs(&model);
                        run_ink_check_importing(&ink, &model, &dirs, TIMEOUT).await
                    })
                })
            }),
        )
    }
}

// The check and the search have separate publication and cancellation points.
type Request = (PathBuf, Vec<String>);
type Answers = (InkCheckRun, Vec<watch::Entry>);
pub type Requirements = Runs<Request, Answers>;

fn answers(mut run: InkCheckRun) -> Answers {
    let files = run.case_sources.drain(..).map(|f| watch::as_read(f, run.case_load_failed)).collect();
    (run, files)
}

impl Requirements {
    pub fn new(ink: Option<PathBuf>) -> Self {
        Runs::with_job(
            "ink-require",
            ink.map(|ink| -> Job<Request, Answers> {
                Arc::new(move |(model, names)| {
                    let ink = ink.clone();
                    Box::pin(async move {
                        let dirs = ink_viewport::ink_open::cli_import_dirs(&model);
                        Ok(answers(run_ink_require(&ink, &model, &names, &dirs, TIMEOUT).await?))
                    })
                })
            }),
        )
    }

    pub(crate) fn start_for(&mut self, run: &InkCheckRun, a: &Assembly, process: Option<PendingSearch>, watched: Arc<Vec<watch::Entry>>) -> bool {
        if run.stopped || run.sources.is_none() || run.sources != a.sources {
            return false;
        }
        let names: Vec<_> = run.declared_requirements.iter().filter(|r| r.quick()).map(|r| r.name.clone()).collect();
        if names.is_empty() {
            return false;
        }
        let asked = (a.file.clone(), names.clone());
        let Some(process) = process else { return self.start(asked) };
        self.start_with(
            asked,
            Some(Box::pin(async move {
                let run = process.requirements(&names).await?;
                // The session's fingerprint cannot change. Check the inputs again
                // in case the editor saved before the watcher noticed.
                anyhow::ensure!(crate::load::all_unchanged(&watched), CHANGED);
                Ok(answers(run))
            })),
        )
    }

    pub fn poll_for(&mut self, a: &Assembly) -> Option<(Result<InkCheckRun, String>, Vec<watch::Entry>)> {
        let done = self.poll()?;
        (done.asked.0 == a.file).then(|| match done.result {
            Ok((run, files)) => {
                let result =
                    if files.iter().any(|(_, loaded, _)| *loaded == watch::Loaded::Stale) { Err(CHANGED.into()) } else { verify_sources(run.sources, a.sources).map(|_| run) };
                (result, files)
            }
            Err(error) if error == CHANGED => (Err(error), vec![]),
            // A failed search has no answers to publish. Keep the
            // diagnostics from the matching, successful model check.
            Err(error) => {
                eprintln!("[ink-require] {error}");
                (Ok(crate::checks::unfinished_requirements(&done.asked.1, error.contains("timed out"))), vec![])
            }
        })
    }
}

pub fn verify_sources(actual: Option<u128>, expected: Option<u128>) -> Result<(), String> {
    match actual {
        Some(sources) if Some(sources) == expected => Ok(()),
        Some(_) => Err(CHANGED.into()),
        None => Err(NO_FINGERPRINT.into()),
    }
}

/// Every report with verdicts must match the open model. Ink's own error
/// fingerprints nothing and passes nothing: show its reason, not "update Ink".
pub fn verify(run: InkCheckRun, expected: Option<u128>) -> Result<InkCheckRun, String> {
    if run.reported_error && matches!(run.results.as_slice(), [row] if row.status == CheckOutcome::Fail) {
        return Ok(run);
    }
    verify_sources(run.sources, expected).map(|_| run)
}

pub fn results(result: &Result<InkCheckRun, String>, a: &Assembly) -> Vec<CheckRun> {
    let run = match result {
        Ok(run) => run,
        Err(e) => {
            eprintln!("[ink-check] {e}");
            let detail = if e.contains("timed out") {
                "Ink ran out of time while checking the model. Try again."
            } else if e == NO_FINGERPRINT {
                "Update Ink to verify that the checks match the open model."
            } else if e == CHANGED {
                "The model changed during the check. Run it again on the latest version."
            } else {
                "Ink could not check this model. Check the installation and try again."
            };
            return vec![CheckRun {
                id: e.contains("timed out").then(|| "check-timeout".into()),
                name: "Model check".into(),
                status: CheckStatus::Warn,
                detail: detail.into(),
                ..Default::default()
            }];
        }
    };
    let nothing = run.results.len() == 1 && run.results[0].id == "ink-check" && run.results[0].status == CheckOutcome::Pass;
    if nothing {
        return Vec::new();
    }
    run.results
        .iter()
        .map(|r| CheckRun {
            id: Some(r.id.clone()),
            name: r.name.clone(),
            subsystem: r.part.as_deref().and_then(|p| subsystem_of(a, p, &r.target)),
            status: match r.status {
                CheckOutcome::Pass => CheckStatus::Pass,
                CheckOutcome::Warn => CheckStatus::Warn,
                CheckOutcome::Fail => CheckStatus::Fail,
            },
            detail: r.detail.clone(),
            part: r.part.clone(),
            target: match &r.target {
                CheckTarget::Witness { t: Some(t), .. } if !a.playback_span().is_some_and(|[lo, hi]| (lo..=hi).contains(t)) => CheckTarget::default(),
                target => target.clone(),
            },
        })
        .collect()
}

fn subsystem_of(a: &Assembly, name: &str, target: &CheckTarget) -> Option<String> {
    let found = match target {
        CheckTarget::Body if a.parts.iter().any(|p| p.body_name.is_some()) => a.find_body(name)?,
        CheckTarget::Body | CheckTarget::PathOrName => a.find(name)?,
        CheckTarget::Prefixes(prefixes) => a.find_prefixes(prefixes)?,
        CheckTarget::Witness { .. } => return None,
    };
    let mut subs = found.iter().filter_map(|id| a.part(id)).map(|p| &p.subsystem);
    let first = subs.next()?;
    subs.all(|s| s == first).then(|| first.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::test_robot;
    use crate::checks::{CheckResult, parse_ink_check_output};

    fn result(id: &str, status: CheckOutcome, part: Option<&str>) -> CheckResult {
        CheckResult { id: id.into(), name: format!("check {id}"), status, detail: format!("detail {id}"), part: part.map(Into::into), target: CheckTarget::PathOrName }
    }

    fn run(results: Vec<CheckResult>) -> InkCheckRun {
        InkCheckRun { results, ..Default::default() }
    }

    #[test]
    fn only_a_diagnostic_can_skip_the_fingerprint_check() {
        for status in [CheckOutcome::Pass, CheckOutcome::Warn] {
            let mut mixed = parse_ink_check_output(r#"{"ok":false,"error":{"message":"syntax error"}}"#, "", false);
            mixed.results.push(result("mass:arm", status, None));
            assert!(verify(mixed, Some(1)).is_err());
        }
    }

    #[test]
    fn outcomes_map_and_parts_find_their_subsystem() {
        let a = test_robot();
        let checks = results(
            &Ok(run(vec![
                result("mass:arm", CheckOutcome::Pass, Some("arm")),
                result("warning:0", CheckOutcome::Warn, Some("roller-1")),
                result("mass:root", CheckOutcome::Fail, Some("root")),
                result("stopped", CheckOutcome::Warn, None),
                result("w", CheckOutcome::Warn, Some("root/elevator/carriage")),
            ])),
            &a,
        );
        let got: Vec<(CheckStatus, Option<&str>, Option<&str>)> = checks.iter().map(|c| (c.status, c.subsystem.as_deref(), c.part.as_deref())).collect();
        assert_eq!(
            got,
            [
                (CheckStatus::Pass, Some("arm"), Some("arm")),
                (CheckStatus::Warn, Some("intake"), Some("roller-1")),
                (CheckStatus::Fail, None, Some("root")),
                (CheckStatus::Warn, None, None),
                (CheckStatus::Warn, Some("elevator"), Some("root/elevator/carriage")),
            ],
            "the whole machine's parts span every subsystem: none"
        );
        assert_eq!(checks[0].detail, "detail mass:arm");
    }

    #[test]
    fn a_model_with_nothing_to_say_has_no_checks() {
        let clean = parse_ink_check_output(r#"{"ok": true, "warnings": []}"#, "ink: plugin /opt/test/bench left out", true);
        assert_eq!(clean.results.len(), 1, "the report says one pass");
        assert!(results(&Ok(clean), &test_robot()).is_empty());
        let rejected = parse_ink_check_output(r#"{"ok": false, "error": {"message": "unknown form"}}"#, "", false);
        let checks = results(&Ok(rejected), &test_robot());
        assert_eq!(checks.iter().map(|c| (c.status, c.detail.as_str())).collect::<Vec<_>>(), [(CheckStatus::Fail, "unknown form")]);
        let failed = results(&Err("ink check timed out after 120s for /opt/test/plate.ink".into()), &test_robot());
        assert_eq!((failed[0].status, failed[0].detail.as_str()), (CheckStatus::Warn, "Ink ran out of time while checking the model. Try again."));
    }

    #[test]
    fn no_ink_no_checks() {
        let mut c = ModelChecks::new(None);
        assert!(!c.enabled() && !c.start("a.ink".into()));
        assert!(c.poll().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn the_real_runner_runs_the_cli_with_the_catalogs_imports() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ink-engine-check-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("parts")).unwrap();
        std::fs::create_dir_all(dir.join("assemblies")).unwrap();
        let model = dir.join("assemblies/m.ink");
        std::fs::write(&model, "").unwrap();
        let ink = dir.join("ink");
        // Write via child so parallel test forks cannot inherit an open write fd (ETXTBSY).
        let mut sh = std::process::Command::new("/bin/sh").args(["-c", "cat > \"$0\" && chmod 755 \"$0\""]).arg(&ink).stdin(std::process::Stdio::piped()).spawn().unwrap();
        let script = r#"#!/bin/sh
first=${INK_PATH%%:*}
printf '{"ok": true, "imports": [{"file": "%s/parts/arm.ink"}], "warnings": ["body %sarm%s has an issue in %s/parts/arm.ink"]}\n' "$first" "'" "'" "$first"
printf 'imports from %s' "$first" >&2
"#;
        sh.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        assert!(sh.wait().unwrap().success());
        let mut c = ModelChecks::new(Some(ink));
        c.start(model.clone());
        let done = crate::runs::wait(&mut c).expect("ran");
        let result = done.result.map(|(run, _)| run);
        let checks = results(&result, &test_robot());
        assert_eq!(checks.iter().map(|c| (c.status, c.part.as_deref(), c.subsystem.as_deref())).collect::<Vec<_>>(), [(CheckStatus::Warn, Some("arm"), Some("arm"))]);
        let root = dir.canonicalize().unwrap();
        assert!(result.unwrap().raw_output.ends_with(&format!("imports from {}", root.display())));
        assert_eq!(checks[0].detail, "body 'arm' has an issue in arm.ink");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_targets_resolve_exact_body_names_and_assembly_prefixes() {
        use crate::assembly::{PlacedPart, from_placed_parts};

        let same_file = std::path::Path::new("checks.ink");

        let renamed_asm = from_placed_parts(
            same_file,
            vec![
                PlacedPart {
                    path: "root/left/renamed".into(),
                    body: 1,
                    body_name: Some("suspect'variant".into()),
                    lo: [0.0; 3],
                    hi: [10.0, 10.0, 10.0],
                    color: [0.5; 3],
                    ..Default::default()
                },
                PlacedPart {
                    path: "root/right/suspect".into(),
                    body: 2,
                    body_name: Some("suspect".into()),
                    lo: [20.0, 0.0, 0.0],
                    hi: [30.0, 10.0, 10.0],
                    color: [0.5; 3],
                    ..Default::default()
                },
            ],
            None,
        );
        let parsed = parse_ink_check_output(
            r#"{"ok": true, "bodies": [{"name": "suspect"}, {"name": "suspect'variant"}], "warnings": ["body 'suspect'variant' is not proven bounded"]}"#,
            "",
            true,
        );
        assert_eq!(parsed.results[0].part.as_deref(), Some("suspect'variant"));
        assert_eq!(parsed.results[0].target, CheckTarget::Body);
        let mapped = results(&Ok(parsed), &renamed_asm);
        assert_eq!(mapped[0].subsystem.as_deref(), Some("left"), "body warning must map to the body's subsystem, not an unrelated path ending");
        assert_eq!(renamed_asm.find_body("suspect'variant").unwrap(), ["root/left/renamed"]);

        let mass_asm = from_placed_parts(
            same_file,
            vec![
                PlacedPart { path: "root/i/s".into(), body: 1, body_name: Some("s".into()), lo: [0.0; 3], hi: [10.0; 3], color: [0.5; 3], ..Default::default() },
                PlacedPart {
                    path: "root/inner".into(),
                    body: 2,
                    body_name: Some("other".into()),
                    lo: [20.0, 0.0, 0.0],
                    hi: [30.0, 10.0, 10.0],
                    color: [0.5; 3],
                    ..Default::default()
                },
                PlacedPart {
                    path: "root/i#other".into(),
                    body: 3,
                    body_name: Some("other".into()),
                    lo: [40.0, 0.0, 0.0],
                    hi: [50.0, 10.0, 10.0],
                    color: [0.5; 3],
                    ..Default::default()
                },
            ],
            None,
        );
        let mass_json = r#"{
            "ok": true,
            "warnings": [],
            "bodies": [{"name": "s"}, {"name": "other"}],
            "assemblies": [
                {"name": "root", "instances": [
                    {"name": "i", "child": "inner", "kind": "assembly"},
                    {"name": "inner", "child": "other", "kind": "body"},
                    {"name": "i#other", "child": "other", "kind": "body"}
                ]},
                {"name": "inner", "instances": [
                    {"name": "s", "child": "s", "kind": "body"}
                ], "mass": {"published": 10.0, "met": true}}
            ]
        }"#;
        let mass_parsed = parse_ink_check_output(mass_json, "", true);
        assert_eq!(mass_parsed.results[0].target, CheckTarget::Prefixes(vec!["root/i".into()]));
        let mass_mapped = results(&Ok(mass_parsed), &mass_asm);
        assert_eq!(mass_mapped[0].subsystem.as_deref(), Some("i"));
        assert_eq!(
            mass_asm.find_prefixes(&["root/i".into()]).unwrap(),
            ["root/i/s"],
            "published-mass check for 'inner' placed as 'root/i' must match only 'root/i/s', never 'root/inner' or 'root/i#other'"
        );

        let dot_asm = from_placed_parts(
            same_file,
            vec![
                PlacedPart { path: "root/rail.left/s".into(), body: 1, body_name: Some("s".into()), lo: [0.0; 3], hi: [10.0; 3], color: [0.5; 3], ..Default::default() },
                PlacedPart {
                    path: "root/rail.right/s".into(),
                    body: 1,
                    body_name: Some("s".into()),
                    lo: [20.0, 0.0, 0.0],
                    hi: [30.0, 10.0, 10.0],
                    color: [0.5; 3],
                    ..Default::default()
                },
                PlacedPart {
                    path: "root/rail".into(),
                    body: 2,
                    body_name: Some("other".into()),
                    lo: [40.0, 0.0, 0.0],
                    hi: [50.0, 10.0, 10.0],
                    color: [0.5; 3],
                    ..Default::default()
                },
            ],
            None,
        );
        let rails = dot_asm.find_prefixes(&["root/rail.left".into(), "root/rail.right".into()]).unwrap();
        assert_eq!(rails, ["root/rail.left/s", "root/rail.right/s"], "never the unrelated `root/rail`");
    }
}
