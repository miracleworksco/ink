use ink::eval::{Ctx, eval_points};
use ink::lang::{Doc, Value};
use ink::sim;
use ink::tape::Tape;
use ink_ext as ink;
use std::path::Path;

#[path = "../cli/roots.rs"]
mod roots;
use roots::ROOT;

mod buckling;
mod clamps_and_hold_edges;
mod classics;
mod gaps;
mod hold_claims;
mod holds_and_lips;
mod load_bands;
mod margins_and_corners;
mod materials;
mod missed_material;
mod skins;
mod slivers;
mod studies;
mod topology;
mod yield_and_split_cells;

fn load(src: &str) -> Result<Doc, ink::InkError> {
    let full = if src.trim_start().starts_with("(import \"std\")") { src.to_string() } else { format!("(import \"std\")\n{src}") };
    ink::load_str(&full, "test", Path::new(ROOT))
}

fn doc(src: &str) -> Doc {
    load(src).unwrap_or_else(|e| panic!("{e:?}"))
}

fn tape(d: &Doc, name: &str) -> Tape {
    let Value::Field(f, _) = d.def(name).unwrap_or_else(|| panic!("no def {name}")).clone() else { panic!("{name} is not a field") };
    Tape::new(&d.g, f)
}

fn doc_ctx(src: &str) -> (Doc, Ctx) {
    let d = doc(src);
    let ctx = d.ctx(&[], 0.0).unwrap();
    (d, ctx)
}

fn try_solve(src: &str, study: &str, res: Option<f64>) -> Result<sim::Solution, ink::InkError> {
    let (mut d, ctx) = doc_ctx(src);
    sim::run_study(&mut d, &ctx, study, res, 1e-9).map(|(sol, _, _)| sol)
}

fn solve_err(src: &str, res: Option<f64>) -> String {
    try_solve(src, "s", res).err().map(|e| format!("{e:?}")).unwrap_or_default()
}

fn solve(src: &str, study: &str, res: f64) -> sim::Solution {
    let sol = try_solve(src, study, Some(res)).unwrap();
    assert!(sol.report.converged, "solver did not converge: {:?}", sol.report);
    sol
}

fn rel_imbalance(vecs: impl Iterator<Item = [f64; 3]>) -> f64 {
    let (mut sum, mut scale) = ([0.0; 3], 0.0f64);
    for v in vecs {
        for d in 0..3 {
            sum[d] += v[d];
            scale = scale.max(v[d].abs());
        }
    }
    sum.iter().map(|v| v.abs()).fold(0.0, f64::max) / scale
}

fn imbalance(s: &sim::Solution) -> f64 {
    rel_imbalance(s.report.applied.iter().chain(&s.report.reactions).map(|(_, v)| *v))
}

const BAR: &str = "(body bar (shape (box 100 10 10)))
(study pull (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0))
  (fix wall (+ x 49.5)) (load pull (force 1000N 0 0) (region (- 49 x))))";

fn turned_cantilever(modes: bool) -> String {
    let u = "(+ (* x 0.8660254037844387) (* y 0.5))";
    let rest = if modes { "(modes 2)".to_string() } else { format!("(load tip (force 0 0 -10N) (region (- 19.5 {u})))") };
    format!(
        "(body b (shape (rotate-z (move (box 20 2 2) 10 0 0) 30)))
(study s (shape (shape-of b)) (elastic (E 68900MPa) (nu 0.33) (density 2700kg/m3))
  (fix wall (- {u} 0.5)) {rest})"
    )
}

fn held_bar(wall: &str) -> String {
    format!(
        "(study s (shape (move (box 20 2 2) 10 0 0)) (elastic (E 68900MPa) (nu 0.33))
  (fix wall {wall}) (load tip (force 0 0 -10N) (region (- 19.5 x))))"
    )
}

const SLIVER_END: &str = "(def bar (move (box 10.014 2 2) 5.007 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix base (- x 0.1)) (fix top (- 10.004 x) (dofs x) (move 0.001 0 0)))";

fn moment_imbalance(s: &sim::Solution) -> f64 {
    rel_imbalance(s.report.applied_moments.iter().chain(&s.report.reaction_moments).copied())
}

fn claim_band(c: &ink::claims::Check) -> Result<(f64, f64, f64), String> {
    match &c.evidence {
        ink::claims::Evidence::Metric { measured, grid_error, .. } => {
            let v = measured.value.clone()?;
            let g = grid_error.ok_or("no grid error")?.0;
            let (lo, hi) = measured.read_error.as_ref().map_or((v, v), |r| r.span(v));
            Ok((v, lo - g, hi + g))
        }
        e => Err(format!("{e:?}")),
    }
}

fn hz(s: &sim::Solution) -> Vec<f64> {
    s.report.modes.iter().map(|m| m.0).collect()
}

fn study_error(src: &str) -> String {
    try_solve(src, "s", None).err().expect("the study solved").message
}

fn toleranced(src: &str, overrides: &[(String, ink::lang::Given)]) -> Result<ink::view::ModelView, ink::InkError> {
    let d = doc(src);
    let ctx = d.ctx(overrides, 0.0).unwrap();
    let mut v = ink::view::ModelView::new(d, ctx);
    let spans = v.declared_spans()?;
    v.set_param_spans(&spans)?;
    Ok(v)
}

fn checks(src: &str) -> Vec<(String, ink::claims::Check)> {
    use ink::claims::{ClaimOptions, run_asserts};
    let mut v = toleranced(src, &[]).unwrap();
    run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts.into_iter().map(|a| (a.name, a.check)).collect()
}

fn words(s: &str) -> Vec<&str> {
    s.split(|c: char| !(c.is_alphanumeric() || "-_./".contains(c))).filter(|w| !w.is_empty()).collect()
}

fn grid_error(c: &ink::claims::Check) -> Option<f64> {
    match &c.evidence {
        ink::claims::Evidence::Metric { grid_error, .. } => grid_error.map(|g| g.0),
        e => panic!("not a metric: {e:?}"),
    }
}

fn measured(c: &ink::claims::Check) -> Result<f64, String> {
    metric_evidence(c).0.value.clone()
}

fn metric_evidence(c: &ink::claims::Check) -> (&ink::lang::Measured, Option<&(String, String)>) {
    let ink::claims::Evidence::Metric { measured, undecided, .. } = &c.evidence else { panic!("{c:?}") };
    (measured, undecided.as_ref())
}

fn undecided(c: &ink::claims::Check) -> String {
    metric_evidence(c).1.map_or(String::new(), |u| u.0.clone())
}

fn excluded_value(c: &ink::claims::Check, key: &str) -> Option<f64> {
    metric_evidence(c).0.excluded.iter().find(|e| e.key == key).map(|e| e.value)
}
