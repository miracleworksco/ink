use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ink_agent::mass::{MassRun, run_ink_mass_importing};

use crate::assembly::Assembly;
use crate::runs::{Job, Running, Runs};
use crate::state::{MassStatus, PartMass};

pub const TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug, PartialEq)]
pub struct MassAsk {
    pub model: PathBuf,
    pub target: Option<String>,
    pub time: Option<f64>,
}

pub type ModelMass = Runs<MassAsk, MassRun>;

impl ModelMass {
    pub fn new(ink: Option<PathBuf>) -> ModelMass {
        Runs::with_job(
            "ink-mass",
            ink.map(|ink| -> Job<MassAsk, MassRun> {
                Arc::new(move |ask: MassAsk| -> Running<MassRun> {
                    let ink = ink.clone();
                    Box::pin(async move {
                        let dirs = ink_viewport::ink_open::cli_import_dirs(&ask.model);
                        run_ink_mass_importing(&ink, &ask.model, ask.target.as_deref(), ask.time, &dirs, TIMEOUT).await
                    })
                })
            }),
        )
    }
}

pub fn ask(a: &Assembly, time: f64) -> Option<MassAsk> {
    if a.parts.is_empty() || a.file.as_os_str().is_empty() {
        return None;
    }
    let target = match a.what.as_str() {
        "root" => Some("root".to_owned()),
        "every body" => None,
        w => Some(w.strip_prefix("assembly ")?.to_owned()),
    };
    let (lo, hi) = a.time_span;
    let time = (lo.is_finite() && hi.is_finite() && hi > lo).then(|| if time.is_finite() { time.clamp(lo, hi) } else { lo });
    Some(MassAsk { model: a.file.clone(), target, time })
}

/// Start weighing what the view drew at `time`, if anything can be weighed.
pub fn weigh(m: &mut ModelMass, a: &Assembly, time: f64) -> MassStatus {
    match ask(a, time).map(|ask| m.start(ask)) {
        Some(true) => MassStatus::Weighing,
        Some(false) => MassStatus::NoCli,
        None => MassStatus::Nothing,
    }
}

pub fn part_masses(run: &MassRun, a: &Assembly) -> (HashMap<String, PartMass>, HashSet<String>) {
    let mut by_path: HashMap<&str, std::collections::VecDeque<&str>> = HashMap::new();
    for p in &a.parts {
        by_path.entry(p.path.as_str()).or_default().push_back(p.id.as_str());
    }
    let mut out = HashMap::new();
    let mut unbounded = HashSet::new();
    for t in &run.targets {
        let Some(id) = by_path.get_mut(t.target.as_str()).and_then(|ids| ids.pop_front()) else { continue };
        if t.unbounded {
            unbounded.insert(id.to_owned());
        } else if let Some(mass_g) = t.mass_g {
            out.insert(id.to_owned(), PartMass { mass_g, center_mm: t.center_mm, rough: t.rough });
        }
    }
    (out, unbounded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::{from_labels, test_robot};
    use crate::runs::wait;
    use ink_agent::mass::TargetMass;
    use std::path::Path;

    fn target(label: &str, mass_g: Option<f64>) -> TargetMass {
        TargetMass { target: label.into(), mass_g, center_mm: mass_g.map(|_| [1.0, 2.0, 3.0]), rough: false, unbounded: false }
    }

    #[test]
    fn what_the_view_drew_is_what_is_weighed() {
        let mut a = test_robot();
        assert_eq!(ask(&a, 0.5), Some(MassAsk { model: "ridgeback.ink".into(), target: Some("root".into()), time: Some(0.5) }));
        a.time_span = (1.0, 2.0);
        assert_eq!(ask(&a, 0.0), Some(MassAsk { model: "ridgeback.ink".into(), target: Some("root".into()), time: Some(1.0) }));
        a.time_span = (0.0, 0.0);
        a.what = "assembly --printer".into();
        assert_eq!(ask(&a, 0.0), Some(MassAsk { model: "ridgeback.ink".into(), target: Some("--printer".into()), time: None }));
        a.what = "every body".into();
        assert_eq!(ask(&a, 0.0).unwrap().target, None);
        a.what = "definition lattice".into();
        assert_eq!(ask(&a, 0.0), None, "a definition has no density");
        assert_eq!(ask(&from_labels(Path::new("e.ink"), &[], None), 0.0), None, "no parts: nothing");
    }

    #[test]
    fn each_target_weighs_the_part_of_its_label_repeats_in_order() {
        let labels: Vec<String> = ["root/a", "root/b", "root/a", "root/c"].map(String::from).to_vec();
        let a = from_labels(Path::new("m.ink"), &labels, None);
        assert_eq!(a.parts.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["root/a", "root/b", "root/a#2", "root/c"]);
        let unbounded_c = TargetMass { target: "root/c".into(), mass_g: None, center_mm: None, rough: false, unbounded: true };
        let run =
            MassRun { targets: vec![target("root/a", Some(1.0)), target("root/b", None), target("root/a", Some(2.0)), unbounded_c, target("root/gone", Some(9.0))], sources: None };
        let (m, unbounded) = part_masses(&run, &a);
        let mut got: Vec<(&str, f64)> = m.iter().map(|(k, v)| (k.as_str(), v.mass_g)).collect();
        got.sort_by(|x, y| x.0.cmp(y.0));
        assert_eq!(got, [("root/a", 1.0), ("root/a#2", 2.0)], "b has no density, c is unbounded, and gone is not drawn");
        assert!(unbounded.contains("root/c") && unbounded.len() == 1);
    }

    #[cfg(unix)]
    #[test]
    fn the_real_runner_weighs_what_the_view_drew() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ink-app-core-mass-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("parts")).unwrap();
        std::fs::create_dir_all(dir.join("assemblies")).unwrap();
        let model = dir.join("assemblies/m.ink");
        std::fs::write(&model, "").unwrap();
        let ink = dir.join("ink");
        let mut sh = std::process::Command::new("/bin/sh").args(["-c", "cat > \"$0\" && chmod 755 \"$0\""]).arg(&ink).stdin(std::process::Stdio::piped()).spawn().unwrap();
        let script = r#"#!/bin/sh
[ "$3 $4" = "--target=--printer --t=1.25" ] || { echo "{\"ok\":false,\"error\":{\"message\":\"args $*\"}}"; exit 1; }
printf '{"ok":true,"targets":[{"target":"%s","mass":2.5,"center_of_mass":[0,0,1]}]}' "${INK_PATH%%:*}"
"#;
        sh.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        assert!(sh.wait().unwrap().success());
        let mut m = ModelMass::new(Some(ink));
        assert!(m.start(MassAsk { model: model.clone(), target: Some("--printer".into()), time: Some(1.25) }));
        let done = wait(&mut m).expect("ran");
        let run = done.result.unwrap();
        assert_eq!(run.targets[0].target, dir.canonicalize().unwrap().display().to_string());
        assert_eq!(done.asked.model, model);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_ink_nothing_weighed() {
        let mut m = ModelMass::new(None);
        assert!(!m.enabled() && !m.start(MassAsk { model: "a.ink".into(), target: None, time: None }));
        assert!(m.poll().is_none());
    }
}
