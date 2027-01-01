//! Running `ink mass`, and reading what it answers.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use crate::checks::{run_ink, sources_of, time_arg};

#[derive(Clone, Debug, PartialEq)]
pub struct TargetMass {
    pub target: String,
    pub mass_g: Option<f64>,
    pub center_mm: Option<[f64; 3]>,
    pub rough: bool,
    pub unbounded: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MassRun {
    pub targets: Vec<TargetMass>,
    pub sources: Option<u128>,
}

#[derive(Deserialize)]
struct Ended {
    #[serde(default)]
    stopped: bool,
}

pub fn parse_ink_mass_output(stdout: &str, stderr: &str, success: bool) -> anyhow::Result<MassRun> {
    let doc = serde_json::from_str::<Value>(stdout).unwrap_or(Value::Null);
    let targets = doc["targets"].as_array().filter(|_| success && doc["ok"].as_bool() == Some(true));
    let Some(targets) = targets else {
        let message = doc["error"]["message"].as_str().map(str::to_owned).or_else(|| Some(stderr.trim().to_owned()).filter(|s| !s.is_empty()));
        anyhow::bail!(message.unwrap_or_else(|| "ink mass did not return a valid JSON answer".into()));
    };
    let targets = targets
        .iter()
        .filter_map(|t| {
            let target = t["target"].as_str()?.to_owned();
            let empty = t["empty"].as_bool() == Some(true);
            let unbounded = t["unbounded"].as_bool() == Some(true);
            let mass_g = match t["mass"].as_f64() {
                _ if unbounded => None,
                Some(m) if m.is_finite() && m >= 0.0 => Some(m),
                Some(_) => None,
                None => empty.then_some(0.0),
            };
            let center_mm = mass_g.filter(|&m| m > 0.0).and_then(|_| {
                let c = t["center_of_mass"].as_array()?;
                let v: Vec<f64> = c.iter().filter_map(Value::as_f64).filter(|v| v.is_finite()).collect();
                (v.len() == 3).then(|| [v[0], v[1], v[2]])
            });
            let rough = t.get("unsettled").is_some_and(|u| !u.is_null()) || t["sampled"].as_bool() == Some(true);
            Some(TargetMass { target, mass_g, center_mm, rough, unbounded })
        })
        .collect();
    Ok(MassRun { targets, sources: sources_of(&doc["sources"]) })
}

pub async fn run_ink_mass_importing(ink_bin: &Path, model_path: &Path, target: Option<&str>, time: Option<f64>, dirs: &[PathBuf], timeout: Duration) -> anyhow::Result<MassRun> {
    let mut owned = vec!["mass".to_owned(), "--compact".to_owned()];
    // `--target=NAME` prevents names starting with `--` from parsing as flags.
    owned.extend(target.map(|t| format!("--target={t}")));
    owned.extend(time_arg(time));
    let args: Vec<&std::ffi::OsStr> = owned.iter().map(std::ffi::OsStr::new).collect();
    let (stdout, stderr, status) = run_ink(ink_bin, &args, model_path, dirs, timeout).await?;
    // Weights cut short by a deadline are not what these files weigh.
    anyhow::ensure!(!serde_json::from_str::<Ended>(&stdout).is_ok_and(|e| e.stopped), "ink mass ran out of time");
    parse_ink_mass_output(&stdout, &stderr, status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"ok":true,"targets":[
        {"target":"root/xy/fixed/frame/side-1","mass":204.8689564996691,"center_of_mass":[-190.0,0.0,0.0],"mass_bounds":[202.3,207.9],"volume":{"estimate":75877.4},"density":"attr 'density'","res":0.08},
        {"target":"root/xy/beltB","mass":12.25,"center_of_mass":[37.3,58.8,47.0],"volume":{"estimate":9354.0},"density":"attr 'density'","res":0.15,"sampled":true},
        {"target":"root/xy/grubA","mass":0.15,"center_of_mass":[1.0,2.0,3.0],"res":0.02,"unsettled":"it may be 2.00% from its estimate, its bounds no tighter"},
        {"target":"root/sensor","mass":null,"center_of_mass":null,"volume":{"estimate":10.0},"density":null,"res":0.1},
        {"target":"root/gone","empty":true,"volume":{"estimate":0}},
        {"target":"root/floor","volume":{"estimate":null},"unbounded":true},
        {"target":"root/windowed","mass":5.0,"center_of_mass":[0,0,0],"unbounded":true}
    ],"total":{"mass":null,"center_of_mass":null,"without_mass":{"sensor":["root/sensor"]}},"sources":"0123456789abcdef0123456789abcdef","ms":51130.5}"#;

    #[test]
    fn each_target_its_mass_in_grams_and_where_it_is_centred() {
        let run = parse_ink_mass_output(ANSWER, "", true).unwrap();
        let t = |target: &str, mass_g, center_mm, rough, unbounded| TargetMass { target: target.into(), mass_g, center_mm, rough, unbounded };
        assert_eq!(
            run.targets,
            [
                t("root/xy/fixed/frame/side-1", Some(204.8689564996691), Some([-190.0, 0.0, 0.0]), false, false),
                t("root/xy/beltB", Some(12.25), Some([37.3, 58.8, 47.0]), true, false),
                t("root/xy/grubA", Some(0.15), Some([1.0, 2.0, 3.0]), true, false),
                t("root/sensor", None, None, false, false),
                t("root/gone", Some(0.0), None, false, false),
                t("root/floor", None, None, false, true),
                t("root/windowed", None, None, false, true),
            ]
        );
        assert_eq!(run.sources, Some(0x0123456789abcdef0123456789abcdef));
    }

    #[test]
    fn a_refused_model_or_no_answer_is_an_error_that_says_why() {
        let refused = parse_ink_mass_output(r#"{"ok":false,"error":{"message":"document has no bodies"}}"#, "", false).unwrap_err();
        assert_eq!(refused.to_string(), "document has no bodies");
        assert_eq!(parse_ink_mass_output("", "ink: killed", false).unwrap_err().to_string(), "ink: killed");
        assert_eq!(parse_ink_mass_output("not json", "", true).unwrap_err().to_string(), "ink mass did not return a valid JSON answer");
        let bare = parse_ink_mass_output(r#"{"ok":true,"targets":[],"sources":"zz"}"#, "", true).unwrap();
        assert_eq!((bare.targets.len(), bare.sources), (0, None));
    }

    #[cfg(unix)]
    #[test]
    fn the_runner_passes_the_target_and_a_dropped_run_reaps_ink() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let script = format!(
            r#"case "$*" in *slow*) echo $$ > '{}'; exec sleep 60;;
*late*) echo '{{"ok":true,"targets":[{{"target":"a","mass":1.5,"unsettled":"the time limit passed"}}],"stopped":true}}'; exit;; esac
printf '{{"ok":true,"targets":[{{"target":"%s","mass":1.5}}],"sources":"0000000000000000000000000000000a"}}' "$*""#,
            pid_file.display()
        );
        let ink = crate::checks::fake_ink(dir.path(), &script);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let run = rt.block_on(run_ink_mass_importing(&ink, Path::new("m.ink"), Some("--arm"), Some(1.5), &[], Duration::from_secs(10))).unwrap();
        assert_eq!(run.targets[0].target, "mass --compact --target=--arm --t=1.5 -- m.ink");
        assert_eq!((run.targets[0].mass_g, run.sources), (Some(1.5), Some(10)));
        let late = rt.block_on(run_ink_mass_importing(&ink, Path::new("late.ink"), None, None, &[], Duration::from_secs(10)));
        assert_eq!(late.unwrap_err().to_string(), "ink mass ran out of time");
        rt.block_on(async {
            let running = run_ink_mass_importing(&ink, Path::new("slow.ink"), None, None, &[], Duration::from_secs(60));
            tokio::pin!(running);
            let started = async {
                while !pid_file.exists() || std::fs::read_to_string(&pid_file).unwrap_or_default().trim().is_empty() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            tokio::select! {
                _ = &mut running => panic!("a slow run does not finish"),
                _ = tokio::time::timeout(Duration::from_secs(10), started) => {}
            }
        });
        let pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_owned();
        assert_eq!(crate::checks::process_state(&pid), None, "ink {pid} is gone, not left a zombie");
    }
}
