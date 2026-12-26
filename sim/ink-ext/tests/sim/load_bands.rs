use super::*;
use ink::lang::{Form, FormMetric, InkError, Measured, Package, ParamProvider, Reader, Refused, Registry, RunOpts, sexp::Sexp};
use ink::view::ModelView;
use ink_ext as ink;
use std::sync::{Arc, LazyLock};

/// `(reading)` reads 0 within 1 at every moment; `(pulse)` likewise, but exactly over
/// t in [0.34, 0.66) (the middle `(phase ...)`).
struct Gauge;
#[derive(Clone)]
struct Reading(usize, bool);

impl Package for Gauge {
    fn name(&self) -> &'static str {
        "gauge"
    }
    fn forms(&self) -> &'static [&'static str] {
        &[]
    }
    fn values(&self) -> &'static [&'static str] {
        &["reading", "pulse"]
    }
    fn read(&self, r: &mut Reader, e: &Sexp, _: &str, _: &[Sexp]) -> Result<Arc<dyn Form>, InkError> {
        Err(r.err(e, "expected a gauge value"))
    }
    fn value(&self, r: &mut Reader, e: &Sexp, name: &str, _: &[Sexp]) -> Result<Value, InkError> {
        let k = r.derived("gauge:p");
        r.solved(k);
        let pulse = name == "pulse";
        r.keep("gauge", if pulse { "pulse" } else { "reading" }, e, Arc::new(Reading(k, pulse)))?;
        Ok(Value::Field(r.graph().var(ink::graph::Var::Param(k as u32)), None))
    }
}
impl Form for Reading {
    fn name(&self) -> &str {
        "reading"
    }
    fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
        Some(Arc::new(self.clone()))
    }
}
impl ParamProvider for Reading {
    fn name(&self) -> &str {
        "reading"
    }
    fn owns(&self) -> &[usize] {
        std::slice::from_ref(&self.0)
    }
    fn uses_t(&self) -> bool {
        self.1
    }
    fn provide(&self, params: &mut [f64], _: f64) -> Result<Option<String>, Refused> {
        params[self.0] = 0.0;
        Ok(None)
    }
    fn error(&self, _: &[f64], t: f64) -> Option<Vec<f64>> {
        Some(vec![if self.1 && (0.34..0.66).contains(&t) { 0.0 } else { 1.0 }])
    }
}

/// `(phase 0)` and `(phase 1)` over t in [0, 1]: only the first, both at half, then only the second.
struct Sweep;
#[derive(Clone)]
struct Phase(usize, usize);

impl Package for Sweep {
    fn name(&self) -> &'static str {
        "sweep"
    }
    fn forms(&self) -> &'static [&'static str] {
        &[]
    }
    fn values(&self) -> &'static [&'static str] {
        &["phase"]
    }
    fn read(&self, r: &mut Reader, e: &Sexp, _: &str, _: &[Sexp]) -> Result<Arc<dyn Form>, InkError> {
        Err(r.err(e, "expected a sweep value"))
    }
    fn value(&self, r: &mut Reader, e: &Sexp, _: &str, args: &[Sexp]) -> Result<Value, InkError> {
        let which = r.number(args.first().ok_or_else(|| r.err(e, "(phase 0) or (phase 1)"))?)? as usize;
        let k = r.derived("sweep:phase");
        r.solved(k);
        r.keep("sweep", "phase", e, Arc::new(Phase(k, which)))?;
        Ok(Value::Field(r.graph().var(ink::graph::Var::Param(k as u32)), None))
    }
}
impl Form for Phase {
    fn name(&self) -> &str {
        "phase"
    }
    fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
        Some(Arc::new(self.clone()))
    }
}
impl ParamProvider for Phase {
    fn name(&self) -> &str {
        "phase"
    }
    fn owns(&self) -> &[usize] {
        std::slice::from_ref(&self.0)
    }
    fn uses_t(&self) -> bool {
        true
    }
    fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, Refused> {
        let both = if t < 0.34 {
            [1.0, 0.0]
        } else if t < 0.66 {
            [0.5, 0.5]
        } else {
            [0.0, 1.0]
        };
        params[self.0] = both[self.1];
        Ok(None)
    }
}

static GAUGE: LazyLock<Registry> = LazyLock::new(|| ink::registry_with(&[&Gauge]));
static GAUGE_AND_SWEEP: LazyLock<Registry> = LazyLock::new(|| ink::registry_with(&[&Gauge, &Sweep]));

#[track_caller]
fn model(reg: &'static Registry, src: &str, name: &str) -> ModelView {
    let d = Doc::load_str_in(reg, src, name, Path::new(ROOT), &[]).unwrap();
    let ctx = d.pose(&[], 0.0).unwrap().each(&d, &[]).0;
    ModelView::new(d, ctx)
}

fn bar(extra: &str, loads: &str) -> ModelView {
    let src = format!(
        "(import \"std\") (def p (reading)) (def tip (- 19 x))
        (study s (shape (move (box 20 4 4) 10 0 0)) (elastic (E 1000MPa) (nu 0.3) (density (select (- x 5) 1200kg/m3 2000kg/m3)))
        (fix wall (- x 1)) {extra} {loads} (res 1)) (require safe (max-displacement s < 10000mm))"
    );
    model(&GAUGE, &src, "band")
}

fn displacement(v: &mut ModelView, h: f64) -> Measured {
    v.measure(&FormMetric { package: "sim", form: "s".into(), metric: "max-displacement", shape: None, of: None }, RunOpts { res: Some(h), ..Default::default() }).unwrap()
}

#[test]
fn swamped_unit_force_on_the_same_region_is_not_solved_as_zero() {
    let mut v = bar(
        "",
        "(load a (force (* 4611686018427387904N p) 0 0) (region tip))
                         (load b (force (* 1N p) 0 0) (region tip))
                         (load c (force (* -4611686018427387904N p) 0 0) (region tip))",
    );
    let m = displacement(&mut v, 1.0);
    let mut unit = bar("", "(load b (force (* 1N p) 0 0) (region tip))");
    let one = displacement(&mut unit, 1.0).band.unwrap().high;
    assert!(one > 0.0);
    assert!(m.value.is_err() || m.band.unwrap().high >= one, "{:?}", m.value);
}

#[test]
fn zero_gravity_rate_keeps_the_density_refinement_and_its_cache_key() {
    let mut v = bar("(gravity 0 0 -9.81m/s2)", "(load tip (force (* 1N p) 0 0) (region tip))");
    let (ctx, _) = v.at_worst(Some("sim"), "s").unwrap().unwrap();
    let (mut setup, _, _) = sim::study_setup(&mut v.doc, &ctx, "s", None, 1e-8).unwrap();
    setup.loads[0].total = [1.0, 0.0, 0.0];
    let gravity = setup.key(&ctx).unwrap().0;
    setup.body.as_mut().unwrap().1 = [0.0; 3];
    let zero = setup.key(&ctx).unwrap().0;
    assert_ne!(gravity, zero);
    let f = v.doc.ext_form(Some("sim"), "s").unwrap().form.clone();
    f.run_with_rates(&mut v.doc, &[(ctx.clone(), RunOpts::default())], &[&[1.0, 0.0, 0.0]]).unwrap();
    setup.both_ways = true;
    assert!(v.doc.solved.contains_key(&zero) || v.doc.solved.contains_key(&setup.key(&ctx).unwrap().0));
}

#[test]
fn a_single_moments_banded_pressure_is_outside_the_force_rate() {
    let mut v = bar("(load face (pressure (* 1MPa p)) (region tip))", "(load tip (force (* 1N p) 0 0) (region tip))");
    let m = displacement(&mut v, 1.0);
    assert!(m.value.is_err(), "{m:?}");
}

#[test]
fn an_unloaded_column_can_buckle_on_the_compressive_side_of_its_band() {
    let mut v = bar("", "(load axial (force (* 10000N p) 0 0) (region tip))");
    let m = displacement(&mut v, 1.0);
    assert_eq!(m.value, Ok(0.0));
    assert!(m.excluded.iter().any(|e| e.key == "buckling" && e.possible), "{m:?}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown);
}

#[test]
fn zero_nominal_displacement_tracks_the_banded_response_across_grids() {
    let mut v = bar("", "(load bend (force 0 (* 1N p) 0) (region tip))");
    let m = [0.5, 1.0, 2.0].map(|h| displacement(&mut v, h));
    assert!(m.iter().all(|m| m.value == Ok(0.0)));
    let hi = m.each_ref().map(|m| m.band.as_ref().unwrap().high);
    let (ctx, _) = v.at_worst(Some("sim"), "s").unwrap().unwrap();
    let f = v.doc.ext_form(Some("sim"), "s").unwrap().form.clone();
    let (_, rates) = f.run_with_rates(&mut v.doc, &[(ctx, RunOpts { res: Some(0.5), ..Default::default() })], &[&[0.0, 1.0, 0.0]]).unwrap();
    let rate = rates[0].metric("max-displacement").unwrap();
    let read = rate.value.unwrap();
    let upper = rate.read_error.unwrap().span(read).1;
    assert!(upper > read && hi[0] >= upper, "band {}, rate {read}, upper read {upper}", hi[0]);
    let e = ink::claims::grids_error(&m.iter().collect::<Vec<_>>(), 2.0).unwrap().0;
    assert!(e >= (hi[0] - hi[1]).abs() && e > 0.0, "{hi:?} grid error {e}");
}

#[test]
fn constant_opposing_loads_swamping_a_banded_load_return_unknown() {
    let src = "(import \"std\") (def p (reading)) (def tip (- 9 x))
        (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
          (fix wall (- x 1))
          (load a (force 1152921504606846976N 0 0) (region tip))
          (load b (force (+ 128N (* 1N p)) 0 0) (region tip))
          (load c (force -1152921504606846976N 0 0) (region tip))
          (res 1))
        (require safe (max-displacement s < 0.5mm))";
    let mut v = model(&GAUGE, src, "band-s2");
    let m = displacement(&mut v, 1.0);
    assert!(m.value.is_err(), "expected Unknown/Err for swamped nodal assembly, got {m:?}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown);
}

#[test]
fn unloaded_sharp_corner_activated_by_banded_load_returns_unknown() {
    let src = "(import \"std\") (def p (reading))
        (def part (min (move (box 24 8 8) 12 0 0) (move (box 8 8 24) 4 0 8)))
        (study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
          (fix root (- 19 z))
          (load tip (force 0 0 (* -50N p)) (region (- 23 x)))
          (res 2))
        (require stress (max-stress s < 1e6MPa))
        (require sf (min-safety-factor s > 1))
        (require stress_ex (max-stress s < 1e6MPa (excluding sharp-corners)))";
    let mut v = model(&GAUGE, src, "band-s5");
    let m = v.measure(&FormMetric { package: "sim", form: "s".into(), metric: "max-stress", shape: None, of: None }, RunOpts { res: Some(2.0), ..Default::default() }).unwrap();
    assert!(m.excluded.iter().any(|e| e.key == "sharp-corners" && e.value.is_infinite()), "{m:?}");
    assert!(m.excluded.iter().any(|e| e.key == "support-margin" && e.value > 0.0), "{m:?}");
    assert!(m.unbounded.is_some(), "{m:?}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    let status = |name: &str| c.asserts.iter().find(|a| a.name == name).unwrap().check.status;
    assert_eq!(status("stress"), ink::claims::Status::Unknown, "{:?}", c.asserts);
    assert_eq!(status("sf"), ink::claims::Status::Unknown, "{:?}", c.asserts);
    assert_eq!(status("stress_ex"), ink::claims::Status::Holds, "{:?}", c.asserts);
}

#[test]
fn huge_prescribed_support_motion_swamping_a_banded_load_returns_unknown() {
    for (name, fixes_and_load) in [
        (
            "two-fix-stretch",
            "(fix wall (- x 1))
             (fix push (- 9 x) (dofs x) (move 1e12mm 0 0))
             (load b (force (* 1N p) 0 0) (region (- 8 x)))",
        ),
        (
            "single-fix-rigid-move",
            "(fix wall (- x 1) (move 1e12mm 0 0))
             (load b (force (* 1N p) 0 0) (region (- x 2)))",
        ),
    ] {
        let src = format!(
            "(import \"std\") (def p (reading))
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              {fixes_and_load}
              (res 1))
            (require safe (max-displacement s < 1e15mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        assert!(m.value.is_err(), "{name}: expected Unknown/Err for swamped moved-fix assembly, got {m:?}");
        let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
        assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{name}: {:?}", c.asserts);
    }
    // Sanity: a small well-conditioned prescribed move with a banded load still succeeds. The band
    // stays off the rows the push holds or couples onto, where it could cancel the support's term.
    let small = "(import \"std\") (def p (reading))
        (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
          (fix wall (- x 1))
          (fix push (- 9 x) (dofs x) (move 0.001mm 0 0))
          (load b (force (* 1N p) 0 0) (region (max (- 4 x) (- x 6))))
          (res 1))
        (require safe (max-displacement s < 1mm (excluding buckling)))";
    let mut v = model(&GAUGE, small, "small-move");
    let m = displacement(&mut v, 1.0);
    assert!(m.value.is_ok(), "small well-conditioned move should pass: {m:?}");
}

#[test]
fn sharp_corner_hidden_by_banded_peak_reduction_returns_unknown() {
    for (name, banded_force) in [("endpoint-zero", "(* -10N (+ 1 p))"), ("interior-zero", "(* -10N (+ 0.5 p))")] {
        let src = format!(
            "(import \"std\") (def p (reading))
            (def l_arm (min (move (box 24 8 8) 12 0 0) (move (box 8 8 24) 4 0 8)))
            (def smooth_bar (move (box 24 8 8) 12 30 0))
            (def part (min l_arm smooth_bar))
            (study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
              (fix root1 (max (- 19 z) (- y 10)))
              (fix root2 (max (- x 1) (- 20 y)))
              (load tiny1 (force 0 0 -1e-10N) (region (max (- 23 x) (- y 10))))
              (load big2 (force 0 0 {banded_force}) (region (max (- 23 x) (- 20 y))))
              (res 2))
            (require stress (max-stress s < 1000MPa))
            (require sf (min-safety-factor s > 1))
            (require stress_ex (max-stress s < 1000MPa (excluding sharp-corners)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = v.measure(&FormMetric { package: "sim", form: "s".into(), metric: "max-stress", shape: None, of: None }, RunOpts { res: Some(2.0), ..Default::default() }).unwrap();
        assert!(m.excluded.iter().any(|e| e.key == "sharp-corners" && e.value.is_infinite()), "{name}: {m:?}");
        assert!(m.unbounded.is_some(), "{name}: {m:?}");
        let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
        let status = |claim: &str| c.asserts.iter().find(|a| a.name == claim).unwrap().check.status;
        assert_eq!(status("stress"), ink::claims::Status::Unknown, "{name}: {:?}", c.asserts);
        assert_eq!(status("sf"), ink::claims::Status::Unknown, "{name}: {:?}", c.asserts);
        assert_eq!(status("stress_ex"), ink::claims::Status::Holds, "{name}: {:?}", c.asserts);
    }
    // 3-member minimax case: neither nominal, nor either endpoint, nor any single-load
    // zero-crossing reduces the global peak enough to expose the corner; only the interior
    // minimax (p = -0.4, reducing peak from 10 N to 6 N) pushes it past LOAD_FLOOR = 1e-9.
    let minimax_src = "(import \"std\") (def p (reading))
        (def l_arm (min (move (box 24 8 8) 12 0 0) (move (box 8 8 24) 4 0 8)))
        (def bar2 (move (box 24 8 8) 12 30 0))
        (def bar3 (move (box 24 8 8) 12 60 0))
        (def part (min l_arm (min bar2 bar3)))
        (study s (shape part) (elastic (E 200000MPa) (nu 0.3) (yield 250MPa))
          (fix root1 (max (- 19 z) (- y 10)))
          (fix root2 (max (- x 1) (- 20 y) (- y 40)))
          (fix root3 (max (- x 1) (- 50 y)))
          (load tiny1 (force 0 0 -3.5e-9N) (region (max (- 23 x) (- y 10))))
          (load big2 (force 0 0 (* -10N (+ 1 p))) (region (max (- 23 x) (- 20 y) (- y 40))))
          (load big3 (force 0 0 (* -15N p)) (region (max (- 23 x) (- 50 y))))
          (res 2))
        (require stress (max-stress s < 1000MPa))
        (require sf (min-safety-factor s > 1))
        (require stress_ex (max-stress s < 1000MPa (excluding sharp-corners)))";
    let mut v = model(&GAUGE, minimax_src, "minimax-interior");
    // Confirm the nominal solve alone does NOT flag sharp-corners (the corner is hidden below 1e-9).
    let (nom_ctx, _) = v.at_worst(Some("sim"), "s").unwrap().unwrap();
    let nom_only = sim::SolvedStudy::run(&mut v.doc, &nom_ctx, "s", &RunOpts { res: Some(2.0), ..Default::default() }).unwrap();
    assert!(nom_only.sol.loaded_corner().is_none(), "nominal should hide the corner below 1e-9");
    let m = v.measure(&FormMetric { package: "sim", form: "s".into(), metric: "max-stress", shape: None, of: None }, RunOpts { res: Some(2.0), ..Default::default() }).unwrap();
    assert!(m.excluded.iter().any(|e| e.key == "sharp-corners" && e.value.is_infinite()), "minimax: {m:?}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    let status = |claim: &str| c.asserts.iter().find(|a| a.name == claim).unwrap().check.status;
    assert_eq!(status("stress"), ink::claims::Status::Unknown, "minimax: {:?}", c.asserts);
    assert_eq!(status("sf"), ink::claims::Status::Unknown, "minimax: {:?}", c.asserts);
    assert_eq!(status("stress_ex"), ink::claims::Status::Holds, "minimax: {:?}", c.asserts);
}

#[test]
fn stiff_stress_peak_and_softer_banded_members_cannot_hide_sharp_corner_strain() {
    // A stiff member carries the highest stress across the study, while two 100x softer members
    // carry the highest strain (proportional to |1 + 2p| and |1 + 4p|). At nominal p = 0,
    // endpoints p = +-1, and both single-load zeros p = -0.5, -0.25, the global peak strain is
    // >= 0.5x nominal, hiding l_arm's corner below LOAD_FLOOR = 1e-9. At the interior minimax
    // p = -1/3, both soft bars drop to 1/3 of nominal strain, pushing l_arm's corner strain
    // above LOAD_FLOOR.
    let src = "(import \"std\") (def p (reading))
        (def l_arm (min (move (box 24 8 8) 12 0 0) (move (box 8 8 24) 4 0 8)))
        (def bar2 (move (box 24 8 8) 12 30 0))
        (def bar3 (move (box 24 8 8) 12 60 0))
        (def stiff_bar (move (box 24 8 8) 12 90 0))
        (def part (min (min l_arm bar2) (min bar3 stiff_bar)))
        (def soft_zone (max (- 20 y) (- y 75)))
        (study s (shape part)
          (elastic (E (select soft_zone 2000MPa 200000MPa)) (nu 0.3) (yield 250MPa))
          (fix root1 (max (- 19 z) (- y 10)))
          (fix root2 (max (- x 1) (- 20 y) (- y 40)))
          (fix root3 (max (- x 1) (- 50 y) (- y 70)))
          (fix root4 (max (- x 1) (- 80 y)))
          (load tiny1 (force 0 0 -3.1e-7N) (region (max (- 23 x) (- y 10))))
          (load soft2 (force 0 0 (* -10N (+ 1 (* 2 p)))) (region (max (- 23 x) (- 20 y) (- y 40))))
          (load soft3 (force 0 0 (* -10N (+ 1 (* 4 p)))) (region (max (- 23 x) (- 50 y) (- y 70))))
          (load stiff4 (force 0 0 -50N) (region (max (- 23 x) (- 80 y))))
          (res 2))
        (require stress (max-stress s < 1000MPa))
        (require sf (min-safety-factor s > 1))
        (require stress_ex (max-stress s < 1000MPa (excluding sharp-corners)))";
    let mut v = model(&GAUGE, src, "stiff-soft-strain");
    let (nom_ctx, _) = v.at_worst(Some("sim"), "s").unwrap().unwrap();
    let at_p = |doc: &mut Doc, val: f64| {
        let mut c = nom_ctx.clone();
        c.params.iter_mut().for_each(|x| *x = val);
        sim::SolvedStudy::run(doc, &c, "s", &RunOpts { res: Some(2.0), ..Default::default() }).unwrap()
    };
    let nom_only = at_p(&mut v.doc, 0.0);
    assert!(nom_only.sol.loaded_corner().is_none(), "nominal should hide the corner below LOAD_FLOOR");
    // Confirm the nominal stress peak actually sits on the stiff bar (y around 90), not the softer bars.
    let peak = nom_only.sol.max_cell_scalar().unwrap();
    assert!(peak.at[1] > 80.0, "expected nominal stress peak on stiff_bar (y > 80), got {:?}", peak.at);
    // Endpoints and single-load zero crossings still hide the corner; only the interior p = -1/3 activates it.
    for p_hide in [-1.0, 1.0, -0.5, -0.25] {
        assert!(at_p(&mut v.doc, p_hide).sol.loaded_corner().is_none(), "p = {p_hide} should still hide the corner");
    }
    assert!(at_p(&mut v.doc, -1.0 / 3.0).sol.loaded_corner().is_some(), "interior point p = -1/3 must activate the sharp corner");
    // Banded measurement must catch the sharp corner and keep unexcluded stress/sf claims Unknown.
    let m = v.measure(&FormMetric { package: "sim", form: "s".into(), metric: "max-stress", shape: None, of: None }, RunOpts { res: Some(2.0), ..Default::default() }).unwrap();
    assert!(m.excluded.iter().any(|e| e.key == "sharp-corners" && e.value.is_infinite()), "stiff-soft: {m:?}");
    assert!(m.unbounded.is_some(), "stiff-soft: {m:?}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    let status = |claim: &str| c.asserts.iter().find(|a| a.name == claim).unwrap().check.status;
    assert_eq!(status("stress"), ink::claims::Status::Unknown, "stiff-soft: {:?}", c.asserts);
    assert_eq!(status("sf"), ink::claims::Status::Unknown, "stiff-soft: {:?}", c.asserts);
    assert_eq!(status("stress_ex"), ink::claims::Status::Holds, "stiff-soft: {:?}", c.asserts);
}

#[test]
fn combined_prescribed_motion_and_external_loads_cancelling_return_unknown() {
    // First establish the exact prescribed-motion RHS on cell [8, 10] with a large enough
    // banded load that the support-swamping guard does NOT fire on its own. The band stays off
    // the push's rows, where it could cancel the support's own lifted term.
    let baseline = "(import \"std\") (def p (reading))
        (study s (shape (move (box 10 2 2) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
          (fix wall (- x 2))
          (fix push (- 8 x) (dofs x y) (move 1e9mm 0 0) (slide 0 1 0) (rigid))
          (load band (force (* 1e10N p) 0 0) (region (max (- 3 x) (- x 5))))
          (res 2))
        (require safe (max-displacement s < 1e20mm (excluding buckling)))";
    let mut v_base = model(&GAUGE, baseline, "moved-baseline");
    let m_base = displacement(&mut v_base, 2.0);
    assert!(m_base.value.is_ok(), "baseline moved-fix + large banded load must pass support-swamping guard: {m_base:?}");
    let (nom_ctx, _) = v_base.at_worst(Some("sim"), "s").unwrap().unwrap();
    let nom_sol = sim::SolvedStudy::run(&mut v_base.doc, &nom_ctx, "s", &RunOpts { res: Some(2.0), ..Default::default() }).unwrap();
    // On x in [8, 10] (8 refined 1 mm cells, total volume 8 mm^3), the corner node (10, 1, 1) has
    // nodal volume 1/8 mm^3 (1/64 of the region) and no cut-boundary spring term, so scaling by -64
    // cancels f_held identically on all nodes at x = 9 and x = 10 (the entire support of `plus`).
    let corner_x10 = (0..nom_sol.sol.node_idx.len())
        .find(|&n| {
            let p = nom_sol.sol.node_pos(n);
            (p[0] - 10.0).abs() < 1e-6 && (p[1] - 1.0).abs() < 1e-6 && (p[2] - 1.0).abs() < 1e-6
        })
        .expect("corner node at (10, 1, 1)");
    let f_corner = nom_sol.sol.rhs()[corner_x10 * 3];
    assert!(f_corner > 1e10, "expected large prescribed-motion x RHS at (10, 1, 1), got {f_corner}");
    let cancel_total = -64.0 * f_corner;

    let src = format!(
        "(import \"std\") (def p (reading))
        (study s (shape (move (box 10 2 2) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
          (fix wall (- x 2))
          (fix push (- 8 x) (dofs x y) (move 1e9mm 0 0) (slide 0 1 0) (rigid))
          (load plus (force 1N 0 0) (region (- 9 x)))
          (load cancel (force {cancel_total:.17e}N 0 0) (region (- 8 x)))
          (load band (force (* 1e10N p) 0 0) (region (max (- 3 x) (- x 5))))
          (res 2))
        (require safe (max-displacement s < 1e20mm (excluding buckling)))",
    );
    let mut v = model(&GAUGE, &src, "moved-cancel");
    let m = displacement(&mut v, 2.0);
    let Err(why) = &m.value else {
        panic!("expected Unknown/Err for combined moved + opposing loads, got {m:?}");
    };
    assert!(!why.contains("prescribed support motion"), "must trigger combined RHS cancellation, not support swamping: {why}");
    assert!(why.contains("nodal RHS"), "unexpected refusal reason: {why}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{:?}", c.asserts);
}

#[test]
fn nominal_and_banded_rate_cancelling_across_band_return_unknown() {
    // Stationary supports: nominal H + 1 (H = 2^54) and rate -H each pass per-solve conditioning,
    // yet f_0 + p * f_1 cancels H against -H to 0 at p = 1 while the exact RHS is 1 N.
    let src = "(import \"std\") (def p (reading)) (def tip (- 9 x))
        (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
          (fix wall (- x 1))
          (load big (force 18014398509481984N 0 0) (region tip))
          (load unit (force 1N 0 0) (region tip))
          (load band (force (* -18014398509481984N p) 0 0) (region tip))
          (res 1))
        (require safe (max-displacement s < 1e20mm (excluding buckling)))";
    let mut v = model(&GAUGE, src, "cross-band-cancel");
    let m = displacement(&mut v, 1.0);
    assert!(m.value.is_err(), "expected Unknown/Err for nominal + rate cancellation across band, got {m:?}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{:?}", c.asserts);
}

#[test]
fn unrelated_load_on_another_axis_cannot_hide_rhs_cancellation() {
    // Constant H = 2^54 on Y alongside cancelling X loads must not hide either cross-band
    // (H + 1 - H*p on X) or within-solve (+H, +1, -H on X) cancellation.
    for (name, loads) in [
        (
            "cross-band-other-axis",
            "(load big_x (force 18014398509481984N 0 0) (region tip))
             (load unit_x (force 1N 0 0) (region tip))
             (load band_x (force (* -18014398509481984N p) 0 0) (region tip))
             (load decoy_y (force 0 18014398509481984N 0) (region tip))",
        ),
        (
            "within-solve-other-axis",
            "(load pos_x (force 18014398509481984N 0 0) (region tip))
             (load unit_x (force 1N 0 0) (region tip))
             (load neg_x (force -18014398509481984N 0 0) (region tip))
             (load band_x (force (* 1N p) 0 0) (region tip))
             (load decoy_y (force 0 18014398509481984N 0) (region tip))",
        ),
    ] {
        let src = format!(
            "(import \"std\") (def p (reading)) (def tip (- 9 x))
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              (fix wall (- x 1))
              {loads}
              (res 1))
            (require safe (max-displacement s < 1e20mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        assert!(m.value.is_err(), "{name}: expected Unknown/Err, got {m:?}");
        let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
        assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{name}: {:?}", c.asserts);
    }
}

#[test]
fn unrelated_load_on_another_region_same_axis_cannot_hide_rhs_cancellation() {
    // Constant H = 2^54 on X at a separate region (`mid`) must not hide either cross-band
    // (H + 1 - H*p on X at `tip`) or within-solve (+H, +1, -H on X at `tip`) cancellation.
    for (name, loads) in [
        (
            "cross-band-same-axis-other-region",
            "(load big_x (force 18014398509481984N 0 0) (region tip))
             (load unit_x (force 1N 0 0) (region tip))
             (load band_x (force (* -18014398509481984N p) 0 0) (region tip))
             (load decoy_x (force 18014398509481984N 0 0) (region mid))",
        ),
        (
            "within-solve-same-axis-other-region",
            "(load pos_x (force 18014398509481984N 0 0) (region tip))
             (load unit_x (force 1N 0 0) (region tip))
             (load neg_x (force -18014398509481984N 0 0) (region tip))
             (load band_x (force (* 1N p) 0 0) (region tip))
             (load decoy_x (force 18014398509481984N 0 0) (region mid))",
        ),
    ] {
        let src = format!(
            "(import \"std\") (def p (reading)) (def tip (- 9 x)) (def mid (max (- 3 x) (- x 4)))
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              (fix wall (- x 1))
              {loads}
              (res 1))
            (require safe (max-displacement s < 1e20mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        assert!(m.value.is_err(), "{name}: expected Unknown/Err, got {m:?}");
        let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
        assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{name}: {:?}", c.asserts);
    }
}

#[test]
fn overlapping_patch_single_solve_cancellation_hidden_by_extension_patches_returns_unknown() {
    // Patch 1: x in [5, 6]; patch 2: [3, 4]; patch 3: [7, 8]; patch 4: [9, 10].
    // Each load overlaps patch 1 and extends onto its own disjoint patch, with a decoy load
    // of scale H on patch 4 so EVERY per-axis and per-source support has net peak ~ H (ratio ~ 2),
    // leaving only per-DOF exact cancellation tracking to catch patch 1 rounding to 0 or noise.
    let patches = "(def p1 (max (- 5 x) (- x 6)))
        (def p2 (max (- 3 x) (- x 4)))
        (def p3 (max (- 7 x) (- x 8)))
        (def p4 (max (- 9 x) (- x 10)))
        (def p12 (min p1 p2))
        (def p13 (min p1 p3))
        (def p14 (min p1 p4))";
    for (name, h_force) in [("rounds-to-zero-2p60", "1152921504606846976N"), ("rounds-to-noise-1e14", "1e14N")] {
        let src = format!(
            "(import \"std\") (def p (reading)) {patches}
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              (fix wall (- x 1))
              (load a (force {h_force} 0 0) (region p12))
              (load c (force 1N 0 0) (region p14))
              (load b (force -{h_force} 0 0) (region p13))
              (load decoy4 (force {h_force} 0 0) (region p4))
              (load band (force (* 1N p) 0 0) (region p4))
              (res 1))
            (require safe (max-displacement s < 1e20mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        let Err(why) = &m.value else {
            panic!("{name}: expected Unknown/Err for overlapping-patch single-solve cancellation, got {m:?}");
        };
        assert!(why.contains("nodal RHS assembly (per-DOF"), "{name}: expected per-DOF nodal RHS refusal, got: {why}");
        let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
        assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{name}: {:?}", c.asserts);
    }

    let run = |name: &str, loads: &str| {
        let src = format!(
            "(import \"std\") (def p (reading)) {patches}
            (def p134 (min p13 p4))
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              (fix wall (- x 1))
              {loads}
              (res 1))
            (require safe (max-displacement s < 10mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        (displacement(&mut v, 1.0), ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap().asserts[0].check.status)
    };

    // An exact zero on the overlap proves nothing once each total was rounded over its own region:
    // 9007199254740994 N over 2 patches and -13510798882111492 N over 3 put -1/3 N on patch 1, yet
    // both round to +-4503599627370497 N per patch and cancel exactly. Equal and opposite loads that
    // truly cancel are refused alike.
    for (name, loads) in [
        (
            "rounded-to-exact-zero",
            "(load two (force 9007199254740994N 0 0) (region p12))
             (load three (force -13510798882111492N 0 0) (region p134))
             (load band (force (* 1N p) 0 0) (region p2))",
        ),
        (
            "equal-and-opposite",
            "(load a (force 100N 0 0) (region p12))
             (load b (force -100N 0 0) (region p13))
             (load band (force (* 1N p) 0 0) (region p4))",
        ),
    ] {
        let (m, status) = run(name, loads);
        let Err(why) = &m.value else {
            panic!("{name}: expected Unknown/Err for an exact-zero overlap, got {m:?}");
        };
        assert!(why.contains("nodal RHS assembly (per-DOF"), "{name}: expected per-DOF nodal RHS refusal, got: {why}");
        assert_eq!(status, ink::claims::Status::Unknown, "{name}");
    }

    // Overlapping loads that add still pass.
    let (m, _) = run(
        "same-direction-overlap",
        "(load a (force 100N 0 0) (region p12))
         (load b (force 100N 0 0) (region p13))
         (load band (force (* 1N p) 0 0) (region p4))",
    );
    assert!(m.value.is_ok(), "same-direction overlap must pass: {m:?}");
}

#[test]
fn overlapping_loads_sharing_one_zero_centred_ramp_are_not_refused() {
    let run = |name: &str, loads: &str| {
        let src = format!(
            "(import \"std\") (def p (reading)) (def q (reading)) (def ramp (* 100N p))
            (def p1 (max (- 5 x) (- x 6)))
            (def p12 (min p1 (max (- 3 x) (- x 4))))
            (def p13 (min p1 (max (- 7 x) (- x 8))))
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              (fix wall (- x 1))
              {loads}
              (res 1))
            (require safe (max-displacement s < 10mm (excluding buckling)))"
        );
        model(&GAUGE, &src, name)
    };

    // Both loads read one ramp and nothing is nominal: through the measurement, one rate solve
    // carries both, and their IEEE evaluation moves both together.
    let mut v = run("shared-ramp", "(load a (force ramp 0 0) (region p12)) (load b (force ramp 0 0) (region p13))");
    let m = displacement(&mut v, 1.0);
    assert!(m.value.is_ok() && m.band.is_some(), "one shared ramp must not be refused: {m:?}");

    // Called with the rates directly: one shared rate passes, two independent ones can cancel on the overlap.
    let (ctx, _) = v.at_worst(Some("sim"), "s").unwrap().unwrap();
    let f = v.doc.ext_form(Some("sim"), "s").unwrap().form.clone();
    let opts = RunOpts { res: Some(1.0), ..Default::default() };
    let (moments, rates) =
        f.run_with_rates(&mut v.doc, &[(ctx, opts)], &[&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], &[1.0, 0.0, 0.0, 0.0, 0.0, 0.0], &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0]]).unwrap();
    let moment = [(1.0, moments[0].as_ref())];
    let band = |active: &[(f64, &dyn ink::lang::Outcome)]| {
        let mut m = moments[0].metric("max-displacement").unwrap();
        assert_eq!(m.value, Ok(0.0));
        f.check_load_band(&moment, active, "max-displacement", &mut m);
        m.value
    };
    assert!(band(&[(100.0, rates[0].as_ref())]).is_ok(), "one shared rate must not be refused");
    let split = band(&[(100.0, rates[1].as_ref()), (100.0, rates[2].as_ref())]);
    assert!(split.as_ref().is_err_and(|why| why.contains("combined nodal RHS")), "independent rates can cancel on the overlap: {split:?}");

    // Ramps that really are independent, or that cancel, are still refused through the measurement.
    for (name, loads) in [
        ("independent-ramps", "(load a (force (* 100N p) 0 0) (region p12)) (load b (force (* 100N q) 0 0) (region p13))"),
        (
            "cancelling-ramps",
            "(load a (force (* 18014398509481984N p) 0 0) (region p12))
             (load b (force (* -18014398509481984N p) 0 0) (region p13))
             (load c (force 1N 0 0) (region p1))",
        ),
    ] {
        let mut v = run(name, loads);
        let m = displacement(&mut v, 1.0);
        assert!(m.value.is_err(), "{name}: expected Unknown/Err, got {m:?}");
        let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
        assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{name}: {:?}", c.asserts);
    }
}

#[test]
fn rounded_overlap_split_across_basis_moments_returns_unknown() {
    // 9007199254740994 N over 2 patches and -13510798882111492 N over 3 put -1/3 N on patch 1,
    // yet each rounds to +-4503599627370497 N per patch. Over the motion one moment carries only
    // the first, one only the second, and the moment between is half of each: summed from the
    // two basis solves, the overlap cancels to exactly 0 though the real load there does not.
    let src = "(import \"std\") (def p (reading)) (def a (phase 0)) (def b (phase 1))
        (def p1 (max (- 5 x) (- x 6)))
        (def p2 (max (- 3 x) (- x 4)))
        (def p3 (max (- 7 x) (- x 8)))
        (def p4 (max (- 9 x) (- x 10)))
        (def p12 (min p1 p2))
        (def p134 (min p1 p3 p4))
        (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
          (fix wall (- x 1))
          (load two (force (* 9007199254740994N a) 0 0) (region p12))
          (load three (force (* -13510798882111492N b) 0 0) (region p134))
          (load band (force (* 1N p) 0 0) (region p2))
          (res 1))
        (require safe (max-displacement s < 1e20mm (excluding buckling)))";
    let mut v = model(&GAUGE_AND_SWEEP, src, "split-rounded-overlap");
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let m = displacement(&mut v, 1.0);
    let Err(why) = &m.value else {
        panic!("expected Unknown/Err for an exact zero summed from distinct basis solves, got {m:?}");
    };
    assert!(why.contains("combined nodal RHS"), "expected a combined nodal RHS refusal, got: {why}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{:?}", c.asserts);
}

#[test]
fn rounded_overlap_split_across_basis_moments_without_a_band_there_returns_unknown() {
    // As above, but the moment summed from the two basis solves has no banded load of its own:
    // with none at all, or with one whose band closes exactly there. Its sum still cancels
    // 9007199254740994 N over 2 patches against -13510798882111492 N over 3 to an exact 0.
    for (name, band) in [("no-band", ""), ("no-band-between", "(load band (force (* 1N (pulse)) 0 0) (region p2))")] {
        let src = format!(
            "(import \"std\") (def a (phase 0)) (def b (phase 1))
            (def p1 (max (- 5 x) (- x 6)))
            (def p2 (max (- 3 x) (- x 4)))
            (def p3 (max (- 7 x) (- x 8)))
            (def p4 (max (- 9 x) (- x 10)))
            (def p12 (min p1 p2))
            (def p134 (min p1 p3 p4))
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              (fix wall (- x 1))
              (load two (force (* 9007199254740994N a) 0 0) (region p12))
              (load three (force (* -13510798882111492N b) 0 0) (region p134))
              {band}
              (res 1))
            (require safe (max-displacement s < 1e20mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE_AND_SWEEP, &src, name);
        v.set_motion(Some((0.0, 1.0))).unwrap();
        let m = displacement(&mut v, 1.0);
        let Err(why) = &m.value else {
            panic!("{name}: expected Unknown/Err for an exact zero summed from distinct basis solves, got {m:?}");
        };
        assert!(why.contains("combined nodal RHS"), "{name}: expected a combined nodal RHS refusal, got: {why}");
        let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
        assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{name}: {:?}", c.asserts);
    }
}

#[test]
fn overlapping_loads_sharing_one_inexact_ramp_measure_a_band() {
    let run = |name: &str, loads: &str| {
        let src = format!(
            "(import \"std\") (def p (reading)) (def q (reading)) (def ramp (/ (* 100N p) 3))
            (def p1 (max (- 5 x) (- x 6)))
            (def p12 (min p1 (max (- 3 x) (- x 4))))
            (def p13 (min p1 (max (- 7 x) (- x 8))))
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              (fix wall (- x 1))
              {loads}
              (res 1))
            (require safe (max-displacement s < 10mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        (m, ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap().asserts[0].check.status)
    };
    // 100/3 lies between two floats: both loads read that one real coefficient, so the remainder
    // moves them together, as the ramp itself does.
    let (m, _) = run("shared-inexact-ramp", "(load a (force ramp 0 0) (region p12)) (load b (force ramp 0 0) (region p13))");
    let band = m.band.as_ref().unwrap_or_else(|| panic!("one shared inexact ramp must measure a band: {m:?}"));
    assert!(m.value.is_ok() && band.low.is_finite() && band.high.is_finite() && band.high > band.low, "{m:?}");

    for (name, loads) in [
        ("independent-inexact-ramps", "(load a (force ramp 0 0) (region p12)) (load b (force (/ (* 100N q) 3) 0 0) (region p13))"),
        (
            "cancelling-ramps",
            "(load a (force (* 18014398509481984N p) 0 0) (region p12))
             (load b (force (* -18014398509481984N p) 0 0) (region p13))
             (load c (force 1N 0 0) (region p1))",
        ),
    ] {
        let (m, status) = run(name, loads);
        assert!(m.value.is_err(), "{name}: expected Unknown/Err, got {m:?}");
        assert_eq!(status, ink::claims::Status::Unknown, "{name}");
    }
}

#[test]
fn overlapping_patch_band_cancellation_hidden_by_extension_patches_returns_unknown() {
    let patches = "(def p1 (max (- 5 x) (- x 6)))
        (def p2 (max (- 3 x) (- x 4)))
        (def p3 (max (- 7 x) (- x 8)))
        (def p4 (max (- 9 x) (- x 10)))
        (def p12 (min p1 p2))
        (def p13 (min p1 p3))";
    for (name, loads) in [
        // Distinct single-source nominal (Load A on p12) + distinct single-source rate (Load B on p13):
        // n_nom_touch == 1 and n_rate_touch == 1 on patch 1 from two different loads.
        (
            "distinct-nom-and-rate-loads",
            "(load a (force 18014398509481984N 0 0) (region p12))
             (load b (force (* -18014398509481984N p) 0 0) (region p13))",
        ),
        // Same with a constant +1 N load on patch 1.
        (
            "with-constant-unit-on-overlap",
            "(load a (force 18014398509481984N 0 0) (region p12))
             (load c (force 1N 0 0) (region p1))
             (load b (force (* -18014398509481984N p) 0 0) (region p13))",
        ),
        // Distinct single-source nominal (Load A on p12) + distinct single-source rate (Load B on p13)
        // + independent banded +1 N * q on patch 1 (passes rate_resolvable; caught by step 3b).
        (
            "with-independent-banded-unit-on-overlap",
            "(load a (force 18014398509481984N 0 0) (region p12))
             (load c (force (* 1N q) 0 0) (region p1))
             (load b (force (* -18014398509481984N p) 0 0) (region p13))",
        ),
    ] {
        let src = format!(
            "(import \"std\") (def p (reading)) (def q (reading)) {patches}
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              (fix wall (- x 1))
              {loads}
              (res 1))
            (require safe (max-displacement s < 1e20mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        let Err(why) = &m.value else {
            panic!("{name}: expected Unknown/Err for overlapping-patch band cancellation, got {m:?}");
        };
        assert!(why.contains("combined nodal RHS"), "{name}: expected combined nodal RHS refusal, got: {why}");
        let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
        assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{name}: {:?}", c.asserts);
    }
}

#[test]
fn lifted_fix_and_external_load_overlapping_with_extensions_return_unknown() {
    // On a 10 x 2 x 2 bar (E = 1000 MPa, nu = 0.25, h = 1), pushing x >= 9.5 partially holds
    // cell [9, 10] so nodes at x = 9 are lifted to u_c = 1e10 mm while f_held stays 0 at x = 8.
    // Lifting produces -(K_fc * u_c) = +3e12 N at free corner (8, 1, 1) and extends onto y <= 0.
    // A load of -9.6e13 N over x in [6, 8], y >= 0 (4 unit cells, disjoint from the clamp at
    // x >= 9) places -3e12 N on (8, 1, 1) while extending onto x in [6, 7], so unlifted assembly
    // has zero cancellation and only lifted assembly (b = f - K * lift) cancels at (8, 1, 1).
    let baseline = "(import \"std\") (def p (reading))
        (study s (shape (move (box 10 2 2) 5 0 0)) (elastic (E 1000MPa) (nu 0.25))
          (fix wall (- x 1))
          (fix push (- 9.5 x) (dofs x) (move 1e10mm 0 0))
          (load plus (force 1N 0 0) (region (max (- 7 x) (- x 8) (- 0 y))))
          (load band (force (* 1e12N p) 0 0) (region (max (- 2 x) (- x 4) (- 0 y))))
          (res 1))
        (require safe (max-displacement s < 1e20mm (excluding buckling)))";
    let mut v_base = model(&GAUGE, baseline, "lifted-overlap-base");
    let m_base = displacement(&mut v_base, 1.0);
    assert!(m_base.value.is_ok(), "baseline moved fix without cancelling load should pass: {m_base:?}");

    let cancelled = "(import \"std\") (def p (reading))
        (study s (shape (move (box 10 2 2) 5 0 0)) (elastic (E 1000MPa) (nu 0.25))
          (fix wall (- x 1))
          (fix push (- 9.5 x) (dofs x) (move 1e10mm 0 0))
          (load cancel (force -9.6e13N 0 0) (region (max (- 6 x) (- x 8) (- 0 y))))
          (load plus (force 1N 0 0) (region (max (- 7 x) (- x 8) (- 0 y))))
          (load band (force (* 1e12N p) 0 0) (region (max (- 2 x) (- x 4) (- 0 y))))
          (res 1))
        (require safe (max-displacement s < 1e20mm (excluding buckling)))";
    let mut v = model(&GAUGE, cancelled, "lifted-overlap-cancel");
    let m = displacement(&mut v, 1.0);
    let Err(why) = &m.value else {
        panic!("expected Unknown/Err for lifted fix + overlapping external load cancellation, got {m:?}");
    };
    assert!(why.contains("lifted nodal RHS assembly (per-DOF"), "expected lifted per-DOF nodal RHS refusal, got: {why}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{:?}", c.asserts);

    // The cancelling force alone as a banded rate: at p = 1 the support coupling (+3e12 N at the
    // free corner, present only in the nominal solve's lifted RHS) cancels it to ~0.03 N, so the
    // cross-basis checks must read the lifted RHS too.
    let banded = "(import \"std\") (def p (reading))
        (study s (shape (move (box 10 2 2) 5 0 0)) (elastic (E 1000MPa) (nu 0.25))
          (fix wall (- x 1))
          (fix push (- 9.5 x) (dofs x) (move 1e10mm 0 0))
          (load cancel (force (* -9.6e13N p) 0 0) (region (max (- 6 x) (- x 8) (- 0 y))))
          (res 1))
        (require safe (max-displacement s < 1e20mm (excluding buckling)))";
    let mut v = model(&GAUGE, banded, "lifted-overlap-banded");
    let m = displacement(&mut v, 1.0);
    let Err(why) = &m.value else {
        panic!("expected Unknown/Err for a moved support cancelling a banded load, got {m:?}");
    };
    assert!(why.contains("combined") && why.contains("lifted"), "expected combined lifted nodal RHS refusal, got: {why}");
    let c = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap();
    assert_eq!(c.asserts[0].check.status, ink::claims::Status::Unknown, "{:?}", c.asserts);
}

#[test]
fn banded_load_cancelling_support_coupling_on_a_lifted_row_returns_unknown() {
    // Pushing x >= 9.5 holds the x rows of the nodes at x = 9 and x = 10 (lifted to 1e10 mm), and
    // PCG still solves those rows with the support's term `f_held - K * lift` on them: at x = 9 the
    // coupling to the unmoved nodes, at x = 10 rounding alone (those nodes move together). A banded
    // load on x in [9, 9.5] lands on those nodes alone (no free row carrying coupling), large
    // enough to cancel the coupling at x = 9 only on rows a held-row mask would drop. The same
    // band away from the push has nothing to cancel against.
    let measure = |name: &str, region: &str| {
        let src = format!(
            "(import \"std\") (def p (reading))
            (study s (shape (move (box 10 2 2) 5 0 0)) (elastic (E 1000MPa) (nu 0.25))
              (fix wall (- x 1))
              (fix push (- 9.5 x) (dofs x) (move 1e10mm 0 0))
              (load band (force (* 1e14N p) 0 0) (region {region}))
              (res 1))
            (require safe (max-displacement s < 1e20mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        let status = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap().asserts[0].check.status;
        (m, status)
    };
    let (m, _) = measure("band-away-from-push", "(max (- 4 x) (- x 4.5))");
    assert!(m.value.is_ok(), "a band away from the push has nothing to cancel: {m:?}");
    let (m, status) = measure("band-on-held-rows", "(max (- 9 x) (- x 9.5))");
    let Err(why) = &m.value else {
        panic!("expected Unknown/Err for a band reaching the support's term on held rows, got {m:?}");
    };
    assert!(why.contains("combined lifted nodal RHS"), "expected a combined lifted nodal RHS refusal, got: {why}");
    assert_eq!(status, ink::claims::Status::Unknown);
}

#[test]
fn unit_load_beside_a_huge_support_move_returns_unknown() {
    // Pushing x >= 9.5 by 1e12 mm puts a penalty term near 1e15 N on the x rows of the nodes at
    // x = 9 and x = 10, which `K * lift` cancels to rounding at x = 10 (those nodes move together).
    // A constant 1 N on x in [9, 9.5] shares those rows: there its share lies within that
    // term's rounding, so no solve carries it, whatever band lies elsewhere.
    let measure = |name: &str, region: &str, mm: &str| {
        let src = format!(
            "(import \"std\") (def p (reading))
            (study s (shape (move (box 10 2 2) 5 0 0)) (elastic (E 1000MPa) (nu 0.25))
              (fix wall (- x 1))
              (fix push (- 9.5 x) (dofs x) (move {mm} 0 0))
              (load one (force 1N 0 0) (region {region}))
              (load band (force (* 1e14N p) 0 0) (region (max (- 4 x) (- x 4.5))))
              (res 1))
            (require safe (max-displacement s < 1e20mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        let status = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap().asserts[0].check.status;
        (m, status)
    };
    let (m, _) = measure("unit-load-away-from-push", "(max (- 6 x) (- x 6.5))", "1e12mm");
    assert!(m.value.is_ok(), "a unit load away from the push shares no row with its term: {m:?}");
    let (m, status) = measure("unit-load-beside-push", "(max (- 9 x) (- x 9.5))", "1e12mm");
    let Err(why) = &m.value else {
        panic!("expected Unknown/Err for a unit load within a moved support's rounding, got {m:?}");
    };
    assert!(why.contains("lifted nodal RHS assembly (per-DOF"), "expected a lifted per-DOF nodal RHS refusal, got: {why}");
    assert_eq!(status, ink::claims::Status::Unknown);
    // A 1 mm move rounds its term there to about 1e-13 N, far below the load's share.
    let (m, _) = measure("unit-load-beside-a-small-push", "(max (- 9 x) (- x 9.5))", "1mm");
    assert!(m.value.is_ok(), "a unit load beside a 1 mm push stays far above its rounding: {m:?}");
}

#[test]
fn zero_nominal_band_beside_a_huge_support_move_returns_unknown() {
    // As above, but the load on the pushed rows is zero at nominal and rides the band. Two loads
    // read one banded ramp, so one rate solve carries both: one on a single cell, its nodes
    // taking an eighth of it each, one spread down the bar to the push, its corner nodes there
    // taking about a thousandth. That solve holds the push still, so no one solve carries both
    // the push's lifted term and the rate's share on the pushed rows, where `K * lift` cancels
    // that term to rounding at the end nodes. The rate's peak passes the check against the
    // term's peak; only a row-by-row check sees the share drown in the term's rounding.
    let measure = |name: &str, mm: &str| {
        let src = format!(
            "(import \"std\") (def p (reading)) (def ramp (* 1000N p))
            (study s (shape (move (box 40 2 2) 20 0 0)) (elastic (E 1000MPa) (nu 0.25))
              (fix wall (- x 1))
              (fix push (- 39.5 x) (dofs x) (move {mm} 0 0))
              (load cell (force ramp 0 0) (region (max (max (- 3 x) (- x 4)) (max (max (- 0 y) (- y 1)) (max (- 0 z) (- z 1))))))
              (load spread (force ramp 0 0) (region (- 5 x)))
              (res 1))
            (require safe (max-displacement s < 1e20mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        let status = ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap().asserts[0].check.status;
        (m, status)
    };
    let (m, status) = measure("band-share-beside-push", "2e5mm");
    let Err(why) = &m.value else {
        panic!("expected Unknown/Err for a banded share within a moved support's rounding, got {m:?}");
    };
    assert!(why.contains("prescribed support motion RHS on a row"), "expected a per-row support refusal, got: {why}");
    assert_eq!(status, ink::claims::Status::Unknown);
    // A 1 mm move rounds its term there far below the same share.
    let (m, _) = measure("band-share-beside-a-small-push", "1mm");
    assert!(m.value.is_ok(), "a banded share beside a 1 mm push stays far above its rounding: {m:?}");
}

#[test]
fn loads_sharing_one_banded_direction_measure_a_band() {
    let run = |name: &str, ramp: &str, loads: &str| {
        let src = format!(
            "(import \"std\") (def p (reading)) (def q (reading)) (def ramp {ramp})
            (def p1 (max (- 5 x) (- x 6)))
            (def p12 (min p1 (max (- 3 x) (- x 4))))
            (def p13 (min p1 (max (- 7 x) (- x 8))))
            (study s (shape (move (box 10 1 1) 5 0 0)) (elastic (E 1000MPa) (nu 0.3))
              (fix wall (- x 1))
              {loads}
              (res 1))
            (require safe (max-displacement s < 10mm (excluding buckling)))"
        );
        let mut v = model(&GAUGE, &src, name);
        let m = displacement(&mut v, 1.0);
        (m, ink::claims::run_asserts(&mut v, None, false, Default::default()).unwrap().asserts[0].check.status)
    };
    let shared = "(load a (force ramp 0 0) (region p12)) (load b (force ramp 0 0) (region p13))";
    // Both patches read one expression: every solve's loads are one pattern times a number, so
    // a band through zero only scales that pattern through zero. Two parameters driving one
    // solved rate are one rate of their summed width, not two that could cancel each other.
    for (name, ramp) in [("shared-ramp-through-zero", "(+ 1N (/ (* 100N p) 3))"), ("two-parameters-one-rate", "(/ (* 100N (+ p q)) 3)")] {
        let (m, _) = run(name, ramp, shared);
        let band = m.band.as_ref().unwrap_or_else(|| panic!("{name}: one shared load direction must measure a band: {m:?}"));
        assert!(m.value.is_ok() && band.low.is_finite() && band.high.is_finite() && band.high > band.low, "{name}: {m:?}");
    }

    // Loads moving apart, or against each other, still cancel on the overlap.
    for (name, loads) in [
        ("opposite-ramps", "(load a (force (* 18014398509481984N p) 0 0) (region p12)) (load b (force (* -18014398509481984N p) 0 0) (region p13))"),
        ("opposite-through-zero", "(load a (force (+ 1N (* 100N p)) 0 0) (region p12)) (load b (force (- -1N (* 100N p)) 0 0) (region p13))"),
        ("diverging-ramps", "(load a (force (+ 1N (* 100N p)) 0 0) (region p12)) (load b (force (- 1N (* 100N p)) 0 0) (region p13))"),
    ] {
        let (m, status) = run(name, "0N", loads);
        assert!(m.value.is_err(), "{name}: expected Unknown/Err, got {m:?}");
        assert_eq!(status, ink::claims::Status::Unknown, "{name}");
    }
}
