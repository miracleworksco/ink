use crate::common::*;
use crate::{ALONE, QUICK_AT_LEAST, SHAPED_BY_A_STUDY, SLOW};
use std::path::Path;

fn models(slow: bool) -> Vec<String> {
    if let Ok(list) = std::env::var("INK_MODELS") {
        return list.split_whitespace().map(|f| if Path::new(f).is_absolute() { f.to_string() } else { root(f) }).collect();
    }
    let mut out = vec![];
    for dir in ["examples", "benchmarks"] {
        let Ok(entries) = std::fs::read_dir(root(dir)) else { continue };
        for e in entries {
            let p = e.unwrap().path();
            let rel = format!("{dir}/{}", p.file_name().unwrap().to_string_lossy());
            if p.extension().is_some_and(|x| x == "ink") && !ALONE.contains(&rel.as_str()) && SLOW.iter().any(|s| rel.starts_with(s)) == slow {
                out.push(p.to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    out
}

#[test]
fn every_model_passes_the_model_rule() {
    check(models(false), QUICK_AT_LEAST, 4, true);
}

#[test]
fn every_slow_model_gives_only_the_warnings_it_declares() {
    let mut slow: Vec<String> = models(true).into_iter().filter(|f| !SHAPED_BY_A_STUDY.iter().any(|s| f.starts_with(&root(s)))).collect();
    slow.extend(ALONE.iter().map(|a| root(a)));
    check(slow, SLOW.len() + ALONE.len() - SHAPED_BY_A_STUDY.len(), 4, false);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn slow_models_pass_the_model_rule() {
    // One at a time: a grid is solved only within 0.3 of the memory free as it starts, so beside another model on a 32 GB
    // box the pressure vessel's finer grid was refused and its claim read `not settled`.
    check(models(true), SLOW.len(), std::thread::available_parallelism().map_or(4, |n| n.get()), true);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn the_snap_fit_passes_the_model_rule_alone() {
    check(ALONE.iter().map(|a| root(a)).collect(), ALONE.len(), 4, true);
}

pub(super) fn check(files: Vec<String>, at_least: usize, share: usize, claims: bool) {
    assert!(files.len() >= at_least || std::env::var_os("INK_MODELS").is_some(), "found only {} models", files.len());
    check_models(files, share, claims, "an optional input absent, or a package this build lacks", |f| model_problems(f, ModelRule::Simulation, claims));
}
