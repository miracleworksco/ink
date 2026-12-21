use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::checks::{run_ink, sources_of, time_arg};
use crate::viewer_mcp::{ForceArrowInfo, ForceKind};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Solved {
    pub study: String,
    pub sources: Option<u128>,
    pub solved_at_t: Option<f64>,
    pub arrows: Vec<ForceArrowInfo>,
    pub notes: Vec<String>,
    pub reactions: Reactions,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Reactions {
    #[default]
    Solved,
    Pending,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Setup,
    Solve,
}

const FLOOR_N: f64 = 1e-9;
const NOISE: f64 = 1e-6;

pub async fn run_ink_solve_importing(
    ink_bin: &Path,
    model: &Path,
    study: &str,
    stage: Stage,
    time: Option<f64>,
    dirs: &[PathBuf],
    timeout: Duration,
) -> anyhow::Result<Result<Solved, String>> {
    let mut owned = vec!["solve".to_owned()];
    if stage == Stage::Setup {
        owned.push("--setup".to_owned());
    }
    owned.extend([format!("--study={study}"), "--compact".to_owned()]);
    owned.extend(time_arg(time));
    let args: Vec<&std::ffi::OsStr> = owned.iter().map(std::ffi::OsStr::new).collect();
    let (stdout, stderr, status) = run_ink(ink_bin, &args, model, dirs, timeout).await?;
    Ok(parse_ink_solve_output(&stdout, &stderr, status.success()).and_then(|s| of_study(s, study)))
}

pub fn setup_refused(error: &str) -> bool {
    let e = error.strip_prefix("ink solve: ").unwrap_or(error);
    setup_unknown(error) || e.starts_with("--setup ") || e.starts_with("--setup:")
}

pub fn setup_unknown(error: &str) -> bool {
    let e = error.strip_prefix("ink solve: ").unwrap_or(error);
    let e = e.strip_prefix("error: ").unwrap_or(e);
    ["unknown option --setup", "unexpected argument '--setup'", "unrecognized option '--setup'", "unrecognized option: --setup"].iter().any(|p| e.starts_with(p))
}

fn of_study(solved: Solved, asked: &str) -> Result<Solved, String> {
    if solved.study == asked { Ok(solved) } else { Err(format!("ink solve answered study '{}', not '{asked}' as asked: not drawn", solved.study)) }
}

pub fn parse_ink_solve_output(stdout: &str, stderr: &str, success: bool) -> Result<Solved, String> {
    let doc: Value = match serde_json::from_str(stdout.trim()) {
        Ok(v) => v,
        Err(_) => {
            let said = stderr.trim();
            let said = if said.is_empty() { stdout.trim() } else { said };
            let first = said.lines().next().unwrap_or("").trim();
            return Err(if first.is_empty() { format!("ink solve gave no answer{}", if success { "" } else { " and failed" }) } else { format!("ink solve: {first}") });
        }
    };
    if doc["ok"] == Value::Bool(false) {
        let msg = doc["error"]["message"].as_str().unwrap_or("ink solve failed");
        return Err(match doc["error"]["hint"].as_str() {
            Some(hint) => format!("{msg} ({hint})"),
            None => msg.to_string(),
        });
    }
    if !success {
        let reason = stderr.trim().lines().next().unwrap_or("the process failed");
        return Err(format!("ink solve: {reason}"));
    }
    let Some(study) = doc["study"].as_str().filter(|s| !s.is_empty()) else {
        return Err("ink solve did not identify the study".into());
    };
    if doc["ok"] != true || !doc["loads"].is_array() || (doc["setup_only"] != true && !doc["reactions"].is_array()) {
        return Err(format!("ink solve returned an incomplete force report for study '{study}'"));
    }
    let mut solved =
        Solved { study: study.to_owned(), sources: sources_of(&doc["sources"]), solved_at_t: doc["solved_at_t_s"].as_f64().filter(|t| t.is_finite()), ..Solved::default() };
    // A setup ink answers with its held solve's reactions is that solve's whole force picture.
    let setup_only = doc["setup_only"] == Value::Bool(true) && !doc["reactions"].is_array();
    let loads = doc["loads"].as_array().map(Vec::as_slice).unwrap_or_default();
    let reactions = doc["reactions"].as_array().map(Vec::as_slice).unwrap_or_default();
    let heat_fix = doc["fixes"].as_array().into_iter().flatten().any(|f| f["dofs"].as_array().into_iter().flatten().any(|d| d == "temperature" || d == "convection"));
    if heat_fix || loads.iter().chain(reactions).any(|l| l["total"].is_number()) {
        solved.notes.push(format!("study '{}' is a heat study: its loads are powers (W) and its fixes temperatures, not forces, so no arrows are drawn", solved.study));
        return Ok(solved);
    }
    if let Some(w) = doc["run_with"].as_str() {
        solved.notes.push(format!("ink solve was {w}"));
    }
    let mut largest_force = 0.0f64;
    let mut largest_torque = 0.0f64;
    let mut torques = 0;
    for l in loads {
        let name = l["name"].as_str().unwrap_or("load");
        match l["kind"].as_str() {
            Some("torque") => {
                let m = vec3(&l["moment_about_part_centroid_nmm"]).or_else(|| vec3(&l["moment_nmm"]));
                largest_torque = largest_torque.max(m.map_or(0.0, mag));
                torques += 1;
                solved.notes.push(format!("load '{name}' is a torque{}: it turns the part rather than pushing it, so it is not drawn as an arrow", moment_text(m)));
                continue;
            }
            Some("power") => continue,
            _ => {}
        }
        let total = vec3(&l["total"]);
        largest_force = largest_force.max(total.map_or(0.0, mag));
        match (total, vec3(&l["landed"]["at"])) {
            (Some(f), _) if mag(f) < FLOOR_N => solved.notes.push(format!("load '{name}' carries about 0 N: not drawn")),
            (Some(f), Some(at)) => push(&mut solved, name, ForceKind::Applied, at, f, &l["landed"]),
            (Some(_), None) => solved.notes.push(format!("load '{name}' landed on none of the part: not drawn")),
            _ => solved.notes.push(format!("load '{name}' has no finite total: not drawn")),
        }
    }
    if setup_only {
        for f in doc["fixes"].as_array().into_iter().flatten() {
            if let Some(plane) = f["landed"]["plane"].as_str() {
                solved.notes.push(format!("fix '{}' is a symmetry plane ({plane}): its reaction will not be drawn", f["name"].as_str().unwrap_or("fix")));
            }
        }
        solved.reactions = Reactions::Pending;
        return Ok(solved);
    }
    let failed = doc["results"]["unavailable"].as_str().or_else(|| doc["solver"]["failure"].as_str());
    if let Some(why) = failed {
        solved.reactions = Reactions::Failed(format!("the solve failed ({why})"));
        return Ok(solved);
    }
    if doc["results"]["modes"].is_array() && !reactions.is_empty() {
        solved.notes.push(format!(
            "study '{}' finds natural modes: its supports' reactions are of a mode shape at an arbitrary scale, not forces they carry, so none are drawn",
            solved.study
        ));
        return Ok(solved);
    }
    let noise = FLOOR_N.max(NOISE * largest_force).max(NOISE * largest_torque / size_of_part(&doc).max(1.0));
    let mut noise_reactions = 0;
    for r in reactions {
        let name = r["name"].as_str().unwrap_or("fix");
        if let Some(plane) = r["landed"]["plane"].as_str() {
            solved.notes.push(format!("fix '{name}' is a symmetry plane ({plane}): its reaction is not drawn"));
            continue;
        }
        match (vec3(&r["total"]), vec3(&r["landed"]["at"])) {
            (Some(f), _) if mag(f) < noise => {
                noise_reactions += 1;
                solved.notes.push(format!("fix '{name}' carries about 0 N ({:.1e} N, the solver's rounding): not drawn", mag(f)));
            }
            (Some(f), Some(at)) => push(&mut solved, name, ForceKind::Reaction, at, f, &r["landed"]),
            (Some(_), None) => solved.notes.push(format!("fix '{name}' holds none of the part's surface: not drawn")),
            _ => solved.notes.push(format!("fix '{name}' has no finite reaction: not drawn")),
        }
    }
    if solved.arrows.is_empty() && torques > 0 {
        let held = if noise_reactions > 0 { "; its supports hold it by torques alone (their forces are about 0 N)" } else { "" };
        solved.notes.insert(0, format!("study '{}' applies only torques: a torque is not a push, so there is no force arrow to draw{held}", solved.study));
    }
    Ok(solved)
}

fn mag(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn size_of_part(doc: &Value) -> f64 {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    let places = doc["loads"].as_array().into_iter().chain(doc["reactions"].as_array()).flatten();
    for p in places.flat_map(|l| ["lo", "hi", "at"].map(|k| vec3(&l["landed"][k]))).flatten() {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let diag = (0..3).map(|k| (hi[k] - lo[k]).max(0.0).powi(2)).sum::<f64>().sqrt();
    if diag.is_finite() && diag > 0.0 {
        return diag;
    }
    doc["grid"]["material_volume_mm3"].as_f64().filter(|v| v.is_finite() && *v > 0.0).map_or(0.0, f64::cbrt)
}

fn push(solved: &mut Solved, name: &str, kind: ForceKind, at: [f64; 3], f: [f64; 3], landed: &Value) {
    let landed_box_mm = vec3(&landed["lo"]).zip(vec3(&landed["hi"])).map(|(lo, hi)| [lo, hi]);
    solved.arrows.push(ForceArrowInfo { name: name.to_string(), kind, at_mm: at, force_n: f, magnitude_n: mag(f), landed_box_mm });
}

fn vec3(v: &Value) -> Option<[f64; 3]> {
    let a = v.as_array().filter(|a| a.len() == 3)?;
    let mut out = [0.0; 3];
    for (o, x) in out.iter_mut().zip(a) {
        *o = x.as_f64().filter(|x| x.is_finite())?;
    }
    Some(out)
}

fn moment_text(m: Option<[f64; 3]>) -> String {
    m.map_or_else(String::new, |m| format!(" of {} N·mm", three_figures(mag(m))))
}

fn three_figures(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    if v == 0.0 {
        return "0".into();
    }
    let decimals = (2.0 - v.abs().log10().floor()).max(0.0) as usize;
    let s = format!("{v:.decimals$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    if s == "-0" { "0".into() } else { s.into() }
}

pub fn force_text(newtons: f64) -> String {
    if newtons.abs() >= 1e4 { format!("{} kN", three_figures(newtons / 1e3)) } else { format!("{} N", three_figures(newtons)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEAM: &str = r#"{"ok": true, "study": "press", "sources": "841406b54e5f2e14a0dab47c436d1134",
      "results": {"max_displacement_mm": {"value": 2.9}},
      "loads": [{"name": "hand", "total": [0.0, 0.0, -1000.0], "kind": "force",
                 "landed": {"at": [100.0, 0.0, 0.0], "lo": [99.0, -5.0, -5.0], "hi": [101.0, 5.0, 5.0]}}],
      "reactions": [
        {"name": "pin", "total": [1.98e-07, 9.8e-08, 500.0000002947234], "landed": {"at": [-2.86e-07, 0.000746, -4.942345463880598]}},
        {"name": "roller", "total": [0.0, 0.0, 500.00000026260096], "landed": {"at": [199.99999971391824, 0.000746, -4.942345463880598]}}]}"#;

    #[test]
    fn the_beams_load_and_both_supports_are_arrows_where_they_act() {
        let s = parse_ink_solve_output(BEAM, "", true).unwrap();
        assert_eq!(s.study, "press");
        assert_eq!(s.sources, Some(0x841406b54e5f2e14a0dab47c436d1134));
        assert_eq!(s.solved_at_t, None, "the answer did not say");
        let got: Vec<(&str, ForceKind, [f64; 3])> = s.arrows.iter().map(|a| (a.name.as_str(), a.kind, a.at_mm)).collect();
        assert_eq!(got[0], ("hand", ForceKind::Applied, [100.0, 0.0, 0.0]));
        assert_eq!((got[1].0, got[1].1, got[2].0, got[2].1), ("pin", ForceKind::Reaction, "roller", ForceKind::Reaction));
        assert!((s.arrows[0].magnitude_n - 1000.0).abs() < 1e-9 && (s.arrows[1].magnitude_n - 500.0).abs() < 1e-6);
        assert_eq!(s.arrows[0].landed_box_mm, Some([[99.0, -5.0, -5.0], [101.0, 5.0, 5.0]]));
        assert_eq!(s.arrows[1].landed_box_mm, None, "the answer gave none");
        assert!(s.notes.is_empty(), "{:?}", s.notes);
    }

    #[test]
    fn failed_or_incomplete_runs_cannot_supply_reactions() {
        let error = parse_ink_solve_output(BEAM, "solver aborted\nmore", false).unwrap_err();
        assert!(error.contains("solver aborted"), "{error}");
        for report in [r#"{"study":"press","loads":[],"reactions":[]}"#, r#"{"ok":true,"study":"press","loads":[]}"#] {
            assert!(parse_ink_solve_output(report, "", true).is_err(), "{report}");
        }
    }

    #[test]
    fn the_moment_solved_is_read_from_the_answer() {
        let at = BEAM.replacen(r#""ok": true,"#, r#""ok": true, "solved_at_t_s": 0.25,"#, 1);
        assert_eq!(parse_ink_solve_output(&at, "", true).unwrap().solved_at_t, Some(0.25));
    }

    #[test]
    fn what_is_not_a_force_is_said_not_drawn() {
        let mixed = r#"{"ok": true, "study": "landing",
          "loads": [{"name": "drive", "kind": "torque", "total": [0, 0, 0], "moment_about_part_centroid_nmm": [0, 450.5, 272]},
                    {"name": "lost", "kind": "force", "total": [0, 0, 5]},
                    {"name": "nan", "kind": "force", "total": [0, null, 5], "landed": {"at": [0, 0, 0]}}],
          "reactions": [{"name": "half", "total": [3, 0, 0], "landed": {"plane": "x = 0"}},
                        {"name": "sideways", "total": [1e-9, 0, 0], "landed": {"at": [0, 0, 0]}},
                        {"name": "foot", "total": [0, 0, -5], "landed": {"at": [1, 2, 3]}}]}"#;
        let s = parse_ink_solve_output(mixed, "", true).unwrap();
        assert_eq!(s.arrows.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["foot"]);
        let said = s.notes.join("\n");
        for word in ["'drive' is a torque of 526 N·mm", "'lost' landed on none", "'nan' has no finite total", "'half' is a symmetry plane (x = 0)", "'sideways' carries about 0 N"]
        {
            assert!(said.contains(word), "{word} in {said}");
        }
        let failed = r#"{"ok": true, "study": "s", "results": {"unavailable": "the solver did not reach its tolerance"},
          "loads": [{"name": "push", "kind": "force", "total": [1, 0, 0], "landed": {"at": [0, 0, 0]}}],
          "reactions": [{"name": "wall", "total": [-1, 0, 0], "landed": {"at": [5, 0, 0]}}]}"#;
        let s = parse_ink_solve_output(failed, "", true).unwrap();
        assert_eq!(s.arrows.iter().map(|a| (a.name.as_str(), a.kind)).collect::<Vec<_>>(), [("push", ForceKind::Applied)]);
        assert_eq!(s.reactions, Reactions::Failed("the solve failed (the solver did not reach its tolerance)".into()));
        let heat = r#"{"ok": true, "study": "hot", "loads": [{"name": "chip", "kind": "power", "total": 5.0}], "reactions": []}"#;
        let s = parse_ink_solve_output(heat, "", true).unwrap();
        assert!(s.arrows.is_empty() && s.notes[0].contains("heat study"), "{:?}", s.notes);
    }

    #[test]
    fn a_pure_torque_draws_no_noise_and_says_why() {
        let twist = r#"{"ok": true, "study": "twist", "sources": "0000000000000000000000000000000a",
          "loads": [{"name": "turn", "kind": "torque", "total": [0.0, 0.0, 0.0], "moment_nmm": [500.0, 0.0, 0.0],
                     "moment_about_part_centroid_nmm": [500.0, 0.0, 0.0],
                     "landed": {"at": [100.0, 0.0, 0.0], "lo": [98.0, -5.0, -5.0], "hi": [100.0, 5.0, 5.0]}}],
          "reactions": [{"name": "wall", "total": [4.27e-13, -1.1e-14, 2.0e-14], "moment_nmm": [-500.0, 0.0, 0.0],
                         "landed": {"at": [0.0, 0.0, 0.0], "lo": [0.0, -5.0, -5.0], "hi": [0.0, 5.0, 5.0]}}]}"#;
        let s = parse_ink_solve_output(twist, "", true).unwrap();
        assert!(s.arrows.is_empty(), "noise drawn: {:?}", s.arrows);
        assert!(s.notes[0].contains("applies only torques") && s.notes[0].contains("about 0 N"), "{:?}", s.notes);
        let said = s.notes.join("\n");
        assert!(said.contains("'turn' is a torque of 500 N·mm") && said.contains("fix 'wall' carries about 0 N (4.3e-13 N"), "{said}");
        let real = r#"{"ok": true, "study": "twist", "sources": "4b2021001077a71658d11db3956c293c",
          "loads": [{"name": "turn", "total": [0.0, 0.0, 0.0], "moment_nmm": [499.99999999896943, 4.97e-14, 1.21e-13], "kind": "torque",
                     "landed": {"at": [99.0, 0.0, 0.0], "lo": [98.0, -5.0, -5.0], "hi": [100.0, 5.0, 5.0], "volume_mm3": 200.0},
                     "moment_about_part_centroid_nmm": [499.99999999896943, 4.97e-14, 1.21e-13]}],
          "reactions": [{"name": "wall", "total": [2.0824175717137905e-12, -9.372384257577693e-09, 9.370102305172878e-09],
                         "moment_nmm": [-500.0000000229497, -4.62e-10, -5.46e-10],
                         "landed": {"at": [0.0418, -0.00172, -0.00172], "lo": [0.0, -5.0, -5.0], "hi": [0.335, 5.0, 5.0], "area_mm2": 119.6}}]}"#;
        let s = parse_ink_solve_output(real, "", true).unwrap();
        assert!(s.arrows.is_empty() && s.notes[0].contains("applies only torques"), "{:?} {:?}", s.arrows, s.notes);
        let held = twist.replace("4.27e-13, -1.1e-14, 2.0e-14", "0.0, 0.0, 0.001");
        let s = parse_ink_solve_output(&held, "", true).unwrap();
        assert_eq!(s.arrows.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["wall"]);
    }

    #[test]
    fn a_small_applied_load_beside_a_large_one_is_drawn() {
        let two = r#"{"ok": true, "study": "s",
          "loads": [{"name": "big", "kind": "force", "total": [0, 0, -1000], "landed": {"at": [0, 0, 0]}},
                    {"name": "tiny", "kind": "force", "total": [0, 0.0005, 0], "landed": {"at": [10, 0, 0]}},
                    {"name": "zero", "kind": "force", "total": [0, 0, 1e-12], "landed": {"at": [20, 0, 0]}}],
          "reactions": [{"name": "wall", "total": [0, -0.0005, 1000], "landed": {"at": [-50, 0, 0]}},
                        {"name": "slide", "total": [2e-7, 0, 0], "landed": {"at": [50, 0, 0]}}]}"#;
        let s = parse_ink_solve_output(two, "", true).unwrap();
        assert_eq!(s.arrows.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["big", "tiny", "wall"]);
        assert!((s.arrows[1].magnitude_n - 0.0005).abs() < 1e-15);
        let said = s.notes.join("\n");
        assert!(said.contains("load 'zero' carries about 0 N") && said.contains("fix 'slide' carries about 0 N"), "{said}");
    }

    #[test]
    fn an_answer_of_another_study_is_refused() {
        let s = parse_ink_solve_output(r#"{"ok": true, "study": "true", "loads": [], "reactions": []}"#, "", true).unwrap();
        assert_eq!(of_study(s.clone(), "--res=2").unwrap_err(), "ink solve answered study 'true', not '--res=2' as asked: not drawn");
        assert_eq!(of_study(s, "true").unwrap().study, "true");
    }

    const BEAM_SETUP: &str = r#"{"ok":true,"setup_only":true,"study":"press","res":0.5,"sources":"841406b54e5f2e14a0dab47c436d1134","solved_at_t_s":0.0,"warnings":[],
      "solver":{"setup_ms":4441.408035},
      "loads":[{"name":"hand","total":[0.0,0.0,-1000.0],"moment_nmm":[0.0,100000.0,0.0],"kind":"force","landed":{"at":[100.0,0.0,0.0],"lo":[99.0,-5.0,-5.0],"hi":[101.0,5.0,5.0],"volume_mm3":200.0},"moment_about_part_centroid_nmm":[0.0,0.0,0.0]}],
      "part_centroid_mm":[100.0,0.0,0.0],
      "fixes":[{"name":"pin","dofs":["x","y","z"],"landed":{"at":[-2.86e-7,0.000746,-4.942345463880598],"lo":[-0.976,-5.0,-5.0],"hi":[0.940,5.0,-4.063],"area_mm2":23.126}},
               {"name":"roller","dofs":["z"],"landed":{"at":[199.99999971391824,0.000746,-4.942345463880598],"lo":[199.02,-5.0,-5.0],"hi":[200.94,5.0,-4.063],"area_mm2":23.126}}]}"#;

    #[test]
    fn a_setup_draws_its_loads_and_its_reactions_are_to_come() {
        let s = parse_ink_solve_output(BEAM_SETUP, "", true).unwrap();
        assert_eq!((s.study.as_str(), s.sources, s.solved_at_t), ("press", Some(0x841406b54e5f2e14a0dab47c436d1134), Some(0.0)));
        assert_eq!(s.arrows.iter().map(|a| (a.name.as_str(), a.kind, a.at_mm)).collect::<Vec<_>>(), [("hand", ForceKind::Applied, [100.0, 0.0, 0.0])]);
        assert_eq!(s.arrows[0], parse_ink_solve_output(BEAM, "", true).unwrap().arrows[0]);
        assert_eq!(s.reactions, Reactions::Pending);
        assert!(s.notes.is_empty(), "no reaction is said to be about 0 N: {:?}", s.notes);
        let cut = r#"{"ok":true,"setup_only":true,"study":"half",
          "loads":[{"name":"twist","kind":"torque","total":[0,0,0],"moment_nmm":[0,0,50],"landed":{"at":[0,0,0]}}],
          "fixes":[{"name":"mid","landed":{"plane":"x = 0"}},{"name":"wall","landed":{"at":[1,0,0]}}]}"#;
        let s = parse_ink_solve_output(cut, "", true).unwrap();
        assert!(s.arrows.is_empty() && s.reactions == Reactions::Pending);
        assert_eq!(
            s.notes,
            [
                "load 'twist' is a torque of 50 N·mm: it turns the part rather than pushing it, so it is not drawn as an arrow",
                "fix 'mid' is a symmetry plane (x = 0): its reaction will not be drawn"
            ]
        );
        let heat = r#"{"ok":true,"setup_only":true,"study":"hot","loads":[{"name":"chip","kind":"power","total":5.0}],"fixes":[{"name":"sink","landed":{"at":[0,0,0]}}]}"#;
        let s = parse_ink_solve_output(heat, "", true).unwrap();
        assert!(s.arrows.is_empty() && s.reactions == Reactions::Solved && s.notes[0].contains("heat study"), "{s:?}");
        let bar = r#"{"ok":true,"setup_only":true,"study":"bar","loads":[],
          "fixes":[{"name":"hot","dofs":["temperature"],"holds":"held at 100 C","landed":{"at":[0,0,0]}},
                   {"name":"cold","dofs":["temperature"],"holds":"held at 20 C","landed":{"at":[50,0,0]}}]}"#;
        let s = parse_ink_solve_output(bar, "", true).unwrap();
        assert!(s.arrows.is_empty() && s.reactions == Reactions::Solved && s.notes.len() == 1 && s.notes[0].contains("heat study"), "{s:?}");
        let film = r#"{"ok":true,"setup_only":true,"study":"fin","loads":[],"fixes":[{"name":"air","dofs":["convection"],"landed":{"at":[0,0,0]}}]}"#;
        assert_eq!(parse_ink_solve_output(film, "", true).unwrap().reactions, Reactions::Solved);
        assert_eq!(parse_ink_solve_output(BEAM_SETUP, "", true).unwrap().reactions, Reactions::Pending);
    }

    #[test]
    fn a_setup_answered_with_its_held_solves_reactions_is_whole() {
        let mut doc: Value = serde_json::from_str(BEAM_SETUP).unwrap();
        let whole: Value = serde_json::from_str(BEAM).unwrap();
        doc.as_object_mut().unwrap().remove("fixes");
        doc["reactions"] = whole["reactions"].clone();
        doc["reactions_from"] = "the solve ink already holds for this setup; ink solve gives its results".into();
        let s = parse_ink_solve_output(&doc.to_string(), "", true).unwrap();
        assert_eq!(s.reactions, Reactions::Solved);
        assert_eq!(s.arrows, parse_ink_solve_output(BEAM, "", true).unwrap().arrows, "drawn as the whole solve draws them");
    }

    #[test]
    fn a_setup_refused_is_told_from_a_study_that_fails() {
        let old = r#"{"ok":false,"error":{"message":"unknown option --setup for 'solve'","hint":"'solve' takes --compact --timeout --param --t --nominal --study --res --points --render --size --keys --plain"}}"#;
        let e = parse_ink_solve_output(old, "", false).unwrap_err();
        assert!(setup_refused(&e) && setup_unknown(&e), "{e}");
        let combine = "--setup does not combine with --points: it reads the solved field, and --setup solves nothing";
        assert!(setup_refused(combine) && !setup_unknown(combine));
        for parser in ["ink solve: error: unexpected argument '--setup' found", "ink solve: unrecognized option '--setup'"] {
            assert!(setup_refused(parser) && setup_unknown(parser), "{parser}");
        }
        for study in [
            "study 'vib': fix 'wall' touches no material (its region and the shape do not overlap)",
            "study '--setup': fix 'pin' touches no material (its region and the shape do not overlap)",
            "no study '--setup' (the file's studies are a, b)",
            "ink solve answered study 'a', not '--setup' as asked: not drawn",
            "document has no studies (add (study name ...))",
            "ink solve gave no answer and failed",
        ] {
            assert!(!setup_refused(study) && !setup_unknown(study), "{study}");
        }
    }

    #[test]
    fn a_modal_studys_reactions_are_not_drawn() {
        let modes = r#"{"ok":true,"study":"vib","results":{"modes":[{"mode":1,"frequency_hz":1379.79}],"mass_g":5.832},"loads":[],
          "reactions":[{"name":"wall","total":[3.02e-05,-0.1787,170.13],"landed":{"at":[0.0627,0.00115,0.00115]}}]}"#;
        let s = parse_ink_solve_output(modes, "", true).unwrap();
        assert!(s.arrows.is_empty() && s.reactions == Reactions::Solved, "{s:?}");
        assert!(s.notes[0].contains("finds natural modes") && s.notes[0].contains("none are drawn"), "{:?}", s.notes);
    }

    #[cfg(unix)]
    #[test]
    fn the_runner_passes_the_study_whole_and_the_moment() {
        let dir = tempfile::tempdir().unwrap();
        let script = r#"study="$2"; [ "$study" = --setup ] && study="$3"; study="${study#--study=}"
case "$*" in *wrong*) study=true;; esac
printf '{"ok":true,"study":"%s","run_with":"%s","loads":[],"reactions":[]}' "$study" "$*""#;
        let ink = crate::checks::fake_ink(dir.path(), script);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let s = rt.block_on(run_ink_solve_importing(&ink, Path::new("m.ink"), "--res=2", Stage::Solve, Some(1.5), &[], Duration::from_secs(10))).unwrap().unwrap();
        assert_eq!(s.study, "--res=2");
        assert_eq!(s.notes, ["ink solve was solve --study=--res=2 --compact --t=1.5 -- m.ink"]);
        let s = rt.block_on(run_ink_solve_importing(&ink, Path::new("m.ink"), "press", Stage::Solve, None, &[], Duration::from_secs(10))).unwrap().unwrap();
        assert_eq!(s.notes, ["ink solve was solve --study=press --compact -- m.ink"], "no moment for a model that does not move");
        let e = rt.block_on(run_ink_solve_importing(&ink, Path::new("wrong.ink"), "--res=2", Stage::Solve, None, &[], Duration::from_secs(10))).unwrap().unwrap_err();
        assert!(e.contains("answered study 'true', not '--res=2'"), "{e}");
        let s = rt.block_on(run_ink_solve_importing(&ink, Path::new("m.ink"), "press", Stage::Setup, Some(0.5), &[], Duration::from_secs(10))).unwrap().unwrap();
        assert_eq!(s.notes, ["ink solve was solve --setup --study=press --compact --t=0.5 -- m.ink"]);
    }

    #[test]
    fn sizes_read_as_a_person_writes_them() {
        let got: Vec<String> = [1000.0, 33.1, 500.0000002947, 0.012345, 26.487, 12_500.0, 999.96, -4.2].into_iter().map(force_text).collect();
        assert_eq!(got, ["1000 N", "33.1 N", "500 N", "0.0123 N", "26.5 N", "12.5 kN", "1000 N", "-4.2 N"]);
    }

    #[test]
    fn a_refused_study_or_no_answer_is_an_error_that_says_why() {
        let refused = r#"{"ok": false, "error": {"message": "the document has more than one study (a, b): name one", "hint": "--study NAME picks one"}}"#;
        assert_eq!(parse_ink_solve_output(refused, "", false).unwrap_err(), "the document has more than one study (a, b): name one (--study NAME picks one)");
        assert_eq!(parse_ink_solve_output("", "thread 'main' panicked\nmore", false).unwrap_err(), "ink solve: thread 'main' panicked");
        assert_eq!(parse_ink_solve_output("", "", false).unwrap_err(), "ink solve gave no answer and failed");
    }
}
