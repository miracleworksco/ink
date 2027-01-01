//! `ink mass` on the open model, and the masses of its parts and products.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::assembly::Assembly;
use crate::mass::{MassRun, run_ink_mass_importing};
use crate::runs::{Job, Running, Runs};

const TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum MassStatus {
    #[default]
    Nothing,
    NoCli,
    Weighing,
    /// Weighed, at this time of the motion (none for a model that does not move).
    Done(Option<f64>),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartMass {
    pub mass_g: f64,
    pub center_mm: Option<[f64; 3]>,
    pub rough: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MassSummary {
    pub parts: usize,
    pub weighed: usize,
    pub weighed_g: f64,
    pub unbounded: usize,
    pub undrawn: usize,
    pub rough: usize,
    pub center_mm: Option<[f64; 3]>,
}

impl MassSummary {
    pub fn total_g(&self) -> Option<f64> {
        (self.parts > 0 && self.weighed == self.parts).then_some(self.weighed_g)
    }
}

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
    Some(MassAsk { model: a.file.clone(), target, time: a.moment(time) })
}

/// Start weighing what the view drew at `time`, if anything can be weighed.
pub fn weigh(m: &mut ModelMass, a: &Assembly, time: f64) -> MassStatus {
    match ask(a, time).map(|ask| m.start(ask)) {
        Some(true) => MassStatus::Weighing,
        Some(false) => MassStatus::NoCli,
        None => MassStatus::Nothing,
    }
}

/// Match repeated paths in drawing order. Count explicit missing masses separately:
/// a run that omitted a drawn part altogether is incomplete.
pub fn part_masses(run: &MassRun, a: &Assembly) -> (HashMap<String, PartMass>, HashSet<String>, usize) {
    let mut by_path: HashMap<&str, std::collections::VecDeque<&str>> = HashMap::new();
    for p in &a.parts {
        by_path.entry(&p.path).or_default().push_back(&p.id);
    }
    let mut out = HashMap::new();
    let mut unbounded = HashSet::new();
    let mut without_mass = 0;
    for t in &run.targets {
        let Some(id) = by_path.get_mut(t.target.as_str()).and_then(|ids| ids.pop_front()) else { continue };
        without_mass += usize::from(t.mass_g.is_none());
        if t.unbounded {
            unbounded.insert(id.to_owned());
        } else if let Some(mass_g) = t.mass_g {
            out.insert(id.to_owned(), PartMass { mass_g, center_mm: t.center_mm, rough: t.rough });
        }
    }
    (out, unbounded, without_mass)
}

/// The focus's own parts and whole products, including any bodies the view could not draw.
pub fn mass_summary(a: &Assembly, focus: Option<&str>, masses: &HashMap<String, PartMass>, unbounded: &HashSet<String>) -> MassSummary {
    let mut products = HashSet::new();
    if let Some(f) = focus {
        for p in &a.parts {
            if p.subsystem == f
                && let Some(pr) = &p.product
            {
                products.insert(pr.id.as_str());
            }
        }
    }
    let counted = |subsystem: &str, product: Option<&str>| focus.is_none_or(|f| f == subsystem) || product.is_some_and(|id| products.contains(id));
    let undrawn = a.undrawn.iter().filter(|u| counted(&u.subsystem, u.product.as_deref())).count();
    let mut sum = MassSummary { parts: undrawn, undrawn, ..MassSummary::default() };
    let mut moment = [0.0; 3];
    let mut centred = true;
    for p in &a.parts {
        if !counted(&p.subsystem, p.product.as_ref().map(|pr| pr.id.as_str())) {
            continue;
        }
        sum.parts += 1;
        let Some(m) = masses.get(&p.id) else {
            if unbounded.contains(&p.id) {
                sum.unbounded += 1;
            }
            continue;
        };
        sum.weighed += 1;
        sum.weighed_g += m.mass_g;
        sum.rough += usize::from(m.rough);
        match m.center_mm {
            Some(c) => (0..3).for_each(|k| moment[k] += m.mass_g * c[k]),
            None => centred &= m.mass_g == 0.0,
        }
    }
    if sum.total_g().is_some_and(|g| g > 0.0) && centred {
        sum.center_mm = Some(moment.map(|v| v / sum.weighed_g));
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembly::{from_labels, test_robot};
    use crate::mass::TargetMass;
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
        let (m, unbounded, without_mass) = part_masses(&run, &a);
        assert_eq!(without_mass, 2);
        let mut got: Vec<(&str, f64)> = m.iter().map(|(k, v)| (k.as_str(), v.mass_g)).collect();
        got.sort_by(|x, y| x.0.cmp(y.0));
        assert_eq!(got, [("root/a", 1.0), ("root/a#2", 2.0)], "b has no density, c is unbounded, and gone is not drawn");
        assert!(unbounded.contains("root/c") && unbounded.len() == 1);
    }

    #[cfg(unix)]
    #[test]
    fn the_real_runner_weighs_what_the_view_drew() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ink-engine-mass-{}", std::process::id()));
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
        let done = crate::runs::wait(&mut m).expect("ran");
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
