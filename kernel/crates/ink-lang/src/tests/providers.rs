use super::*;

#[test]
fn a_load_time_scalar_runs_only_its_provider_dependencies() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[derive(Clone)]
    struct Counted {
        name: &'static str,
        owns: [usize; 1],
        read: usize,
        calls: Arc<AtomicUsize>,
    }
    impl Form for Counted {
        fn name(&self) -> &str {
            self.name
        }
        fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
            Some(Arc::new(self.clone()))
        }
    }
    impl ParamProvider for Counted {
        fn name(&self) -> &str {
            self.name
        }
        fn owns(&self) -> &[usize] {
            &self.owns
        }
        fn uses_t(&self) -> bool {
            true
        }
        fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, Refused> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            params[self.owns[0]] = 2.0 * params[self.read] + t;
            Ok(None)
        }
    }
    let mut d = Doc::load_str_in(&CORE, "(param p0 3) (param p1 3) (param p2 3) (param p3 3)", "test", Path::new("."), &[]).unwrap();
    let calls: Vec<_> = (0..3).map(|_| Arc::new(AtomicUsize::new(0))).collect();
    for (j, (name, read)) in [("first", 0), ("second", 1), ("unrelated", 0)].into_iter().enumerate() {
        let field = d.g.var(Var::Param(read as u32));
        let form = parse(&format!("(probe {name})")).unwrap().remove(0);
        d.keep_form("probe", "probe", &form, Arc::new(Counted { name, owns: [j + 1], read, calls: calls[j].clone() }), Reads { fields: vec![field], ..Reads::default() }).unwrap();
    }
    calls.iter().for_each(|c| c.store(0, Ordering::Relaxed));
    d.provided.borrow_mut().clear();
    let second = d.g.var(Var::Param(2));
    assert_eq!(d.load_eval(second), 12.0);
    d.overrides = vec![("p0".into(), 5.0.into())];
    assert_eq!(d.load_eval(second), 20.0);
    assert_eq!(d.load_eval(second), 20.0);
    let constant = d.g.constant(7.0);
    assert_eq!(d.load_eval(constant), 7.0);
    for (head, field) in [("bounds", "(max (- (abs x) 1) (- (abs y) 1) (- (abs z) 1))"), ("profile-reach", "(max (- (abs x) 1) (- (abs y) 1))")] {
        let f = parse(&format!("({head} {field})")).unwrap().remove(0);
        d.eval_services(head, &f, &f.list().unwrap()[1..], &mut Vec::new()).unwrap();
    }
    assert_eq!(calls.iter().map(|c| c.load(Ordering::Relaxed)).collect::<Vec<_>>(), [2, 2, 0]);
    d.params[1].default = 8.0;
    assert_eq!(d.load_eval(second), 20.0);
    assert_eq!(calls[0].load(Ordering::Relaxed), 3);
    let at = d.ctx(&[], 1.0).unwrap();
    assert_eq!(at.params[2], 15.0);
    let counts: Vec<_> = calls.iter().map(|c| c.load(Ordering::Relaxed)).collect();
    assert_eq!(d.ctx(&[], 1.0).unwrap().params[2], 15.0);
    assert_eq!(calls.iter().map(|c| c.load(Ordering::Relaxed)).collect::<Vec<_>>(), counts);
    assert_eq!(d.ctx(&[("p0".into(), 7.0.into())], 1.0).unwrap().params[2], 31.0);
}

#[test]
fn a_provider_on_demand_runs_only_where_its_params_are_read() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[derive(Clone)]
    struct Lazy {
        calls: Arc<AtomicUsize>,
    }
    impl Form for Lazy {
        fn name(&self) -> &str {
            "lazy"
        }
        fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
            Some(Arc::new(self.clone()))
        }
    }
    impl ParamProvider for Lazy {
        fn name(&self) -> &str {
            "lazy"
        }
        fn owns(&self) -> &[usize] {
            &[1]
        }
        fn uses_t(&self) -> bool {
            false
        }
        fn on_demand(&self) -> bool {
            true
        }
        fn warm_starts(&self) -> bool {
            false
        }
        fn provide(&self, params: &mut [f64], _: f64) -> Result<Option<String>, Refused> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            params[1] = 4.0;
            Ok(None)
        }
    }
    let mut d = Doc::load_str_in(&CORE, "(param p0 3) (param density 0)", "test", Path::new("."), &[]).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let form = parse("(probe lazy)").unwrap().remove(0);
    d.keep_form("probe", "probe", &form, Arc::new(Lazy { calls: calls.clone() }), Reads::default()).unwrap();
    assert_eq!((d.load_ctx().params[1], d.ctx(&[], 0.0).unwrap().params[1]), (0.0, 0.0));
    assert_eq!(calls.load(Ordering::Relaxed), 0, "provided at load or for a context nothing reading it asks for");
    let density = d.g.var(Var::Param(1));
    d.want(&[density]);
    let at: Vec<f64> = [0.0, 0.5].iter().map(|&t| d.ctx(&[], t).unwrap().params[1]).collect();
    let mut again = d.load_params();
    d.provide_one(0, &mut again, 0.0).unwrap();
    d.provide_one(0, &mut again, 0.0).unwrap();
    assert_eq!((at, again[1]), (vec![4.0, 4.0], 4.0));
    assert_eq!(calls.load(Ordering::Relaxed), 1, "measured more than once");
}

#[test]
fn a_range_claim_bounds_its_region_with_what_an_on_demand_provider_gives() {
    use std::sync::Arc;
    #[derive(Clone)]
    struct Shift(f64);
    impl Form for Shift {
        fn name(&self) -> &str {
            "shift"
        }
        fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
            Some(Arc::new(self.clone()))
        }
    }
    impl ParamProvider for Shift {
        fn name(&self) -> &str {
            "shift"
        }
        fn owns(&self) -> &[usize] {
            &[0]
        }
        fn uses_t(&self) -> bool {
            false
        }
        fn on_demand(&self) -> bool {
            true
        }
        fn warm_starts(&self) -> bool {
            false
        }
        fn provide(&self, params: &mut [f64], _: f64) -> Result<Option<String>, Refused> {
            params[0] = self.0;
            Ok(None)
        }
    }
    // `bad` jumps at tt = 0.5 and is read only for x >= 2; the region sits at x = shift.
    let src = "(param shift 0)\n(import \"std\")\n(t-span 0 1s)\n(def tt (/ t 1s))\n(def bad (diff (floor (+ 0.5 tt)) t))\n\
               (require far (range (select (- x 2mm) 0 bad) -2 2 (move (box 2 2 2) (* shift 1mm) 0 0)))";
    let status = |shift: f64| {
        let mut d = Doc::load_str_in(&CORE, src, "test", Path::new("."), &[]).unwrap();
        assert_eq!(d.params[0].name, "shift");
        let form = parse("(probe shift)").unwrap().remove(0);
        d.keep_form("probe", "probe", &form, Arc::new(Shift(shift)), Reads::default()).unwrap();
        let (ctx, _) = d.ctx_at(&[], 0.0).unwrap();
        assert_eq!(ctx.params[0], 0.0, "an on-demand provider runs only where it is read");
        let mut v = crate::view::ModelView::new(d, ctx);
        v.set_motion(v.doc.t_span).unwrap();
        let claim = v.doc.asserts[0].claim.clone();
        crate::claims::check(&mut v, claim, None, crate::claims::ClaimOptions::default()).unwrap().status
    };
    assert_eq!(status(0.0), crate::claims::Status::Holds, "the region at its default never reads `bad`");
    // Bounded at the default 0, the region would skip `bad`; the provider puts it at x = 4, where it is read.
    assert_eq!(status(4.0), crate::claims::Status::Unknown);
}

#[test]
fn a_provider_that_does_not_read_t_runs_once_over_a_motion() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    #[derive(Clone)]
    struct Counted {
        uses_t: bool,
        owns: [usize; 1],
        calls: Arc<AtomicUsize>,
    }
    impl Form for Counted {
        fn name(&self) -> &str {
            "counted"
        }
        fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
            Some(Arc::new(self.clone()))
        }
    }
    impl ParamProvider for Counted {
        fn name(&self) -> &str {
            "counted"
        }
        fn owns(&self) -> &[usize] {
            &self.owns
        }
        fn uses_t(&self) -> bool {
            self.uses_t
        }
        fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, Refused> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            params[self.owns[0]] = if self.uses_t { t } else { 4.0 };
            Ok(None)
        }
    }
    for uses_t in [false, true] {
        let mut d = Doc::load_str_in(&CORE, "(param p0 3)", "test", Path::new("."), &[]).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let form = parse("(probe counted)").unwrap().remove(0);
        d.keep_form("probe", "probe", &form, Arc::new(Counted { uses_t, owns: [0], calls: calls.clone() }), Reads::default()).unwrap();
        calls.store(0, Ordering::Relaxed);
        d.provided.borrow_mut().clear();
        let at: Vec<f64> = [0.0, 0.25, 0.5].iter().map(|&t| d.ctx(&[], t).unwrap().params[0]).collect();
        assert_eq!(at, if uses_t { [0.0, 0.25, 0.5] } else { [4.0; 3] });
        assert_eq!(calls.load(Ordering::Relaxed), if uses_t { 3 } else { 1 }, "uses_t {uses_t}");
    }
}

#[test]
fn grids_over_package_results_key_by_their_values() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static VERSION: AtomicU32 = AtomicU32::new(1);
    struct Probe;
    struct ProbeForm(String);
    struct Solved(f32);
    impl Package for Probe {
        fn name(&self) -> &'static str {
            "probe"
        }
        fn forms(&self) -> &'static [&'static str] {
            &["probe"]
        }
        fn read(&self, r: &mut Reader, _form: &Sexp, _head: &str, args: &[Sexp]) -> R<std::sync::Arc<dyn Form>> {
            Ok(std::sync::Arc::new(ProbeForm(r.name(&args[0])?)))
        }
    }
    impl Form for ProbeForm {
        fn name(&self) -> &str {
            &self.0
        }
        fn results(&self) -> Vec<ResultSpec> {
            vec![ResultSpec::scalar("v", "")]
        }
        fn run(&self, _doc: &mut Doc, _ctx: &Ctx, _opts: &RunOpts) -> R<Box<dyn Outcome>> {
            Ok(Box::new(Solved(VERSION.load(Ordering::SeqCst) as f32)))
        }
    }
    impl Outcome for Solved {
        fn field(&self, _: &str) -> Option<crate::grid::GridData> {
            Some(sampled_result(vec![self.0; 8], [2, 2, 2], [-5.0; 3], 10.0, 0.0))
        }
    }
    static PROBES: Registry = Registry::new(&[&Probe]);
    let key = |version: u32| {
        VERSION.store(version, Ordering::SeqCst);
        let src = "(probe p)\n(def f (max (- (abs x) 5) (study-field p v)))";
        let d = Doc::load_str_in(&PROBES, src, "test", Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
        let Some(Value::Field(f, _)) = d.def("f") else { panic!("f is not a field") };
        d.grid_key("grid-bake", Some(1.0), None, Some(*f), &[], &d.load_ctx().params, &[])
    };
    let (a, b) = (key(1), key(2));
    assert_ne!(a, b);
    assert_eq!(key(1), a);
}

#[test]
fn independent_masses_keep_the_same_values_and_input_bounds_as_serial_measurement() {
    let src = r#"(import "std") (param width 20)
        (body a (shape (box width 10 10)) (attr mass 10g))
        (body b (shape (box 10 width 30)) (attr mass 12g))
        (body shell (shape (box 30 30 30)))
        (assembly root (attr mass 40g) (instance a a) (instance b b) (instance shell shell))"#;
    let d = Doc::load_str_in(&CORE, src, "mass.ink", Path::new("."), &[]).unwrap();
    let masses: Vec<_> = (0..d.solves.len()).filter(|&i| d.ext[d.solves[i].ext].package == "mass").collect();
    assert_eq!(masses.len(), 3);
    let read = |width: f64| {
        let mut params = d.load_params();
        params[0] = width;
        for &i in &masses[..2] {
            d.provide_one(i, &mut params, 0.0).unwrap();
        }
        let bounds = d.measurement_inputs(masses[2], &params, 0.0).unwrap();
        assert!(!bounds.is_empty());
        (params.into_iter().map(f64::to_bits).collect::<Vec<_>>(), bounds)
    };
    let original = read(20.0);
    let changed = read(28.0);
    assert_ne!(original, changed);
    d.provided.borrow_mut().clear();
    d.measure_wave(&masses[..2], &d.load_params(), 0.0);
    assert_eq!(d.provided.borrow().len(), 2);
    assert_eq!(read(20.0), original);
    assert_eq!(read(28.0), changed);
}

#[test]
fn a_reaction_clock_warns_only_when_its_inputs_move() {
    #[derive(Clone)]
    struct Reaction;
    impl Form for Reaction {
        fn name(&self) -> &str {
            "reaction"
        }
        fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
            Some(Arc::new(self.clone()))
        }
    }
    impl ParamProvider for Reaction {
        fn name(&self) -> &str {
            "reaction"
        }
        fn owns(&self) -> &[usize] {
            &[0]
        }
        fn uses_t(&self) -> bool {
            true
        }
        fn provide(&self, _: &mut [f64], _: f64) -> Result<Option<String>, Refused> {
            Ok(None)
        }
    }
    let src = "(param force 0) (body b (shape -1)) (assembly root (instance part b)) (require safe (value force < 1))";
    for (package, varying_load, warns) in [("dynamics", false, false), ("dynamics", true, true), ("other", false, true)] {
        let mut d = Doc::load_str_in(&CORE, src, "test", Path::new("."), &[]).unwrap();
        let at = parse("(reaction root)").unwrap().remove(0);
        let load = if varying_load { d.g.var(Var::T) } else { d.g.constant(1.0) };
        d.keep_form(package, "reaction", &at, Arc::new(Reaction), Reads { fields: vec![load], ..Reads::default() }).unwrap();
        let ctx = d.load_ctx();
        let mut v = view::ModelView::new(d, ctx);
        v.set_claim_scope(&view::ClaimScope { by_file: true, ..Default::default() }).unwrap();
        let warnings = claims::claims_at_one_moment(&mut v).unwrap();
        assert_eq!(warnings.contains(&"claim safe".to_string()), warns, "{package}, varying load {varying_load}");
    }
}

#[test]
fn on_demand_param_behind_dynamic_reads_survives_set_moment_and_plan_run() {
    #[derive(Clone)]
    struct LazyDensity;
    impl Form for LazyDensity {
        fn name(&self) -> &str {
            "density"
        }
        fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
            Some(Arc::new(self.clone()))
        }
    }
    impl ParamProvider for LazyDensity {
        fn name(&self) -> &str {
            "density"
        }
        fn owns(&self) -> &[usize] {
            &[0]
        }
        fn uses_t(&self) -> bool {
            false
        }
        fn on_demand(&self) -> bool {
            true
        }
        fn warm_starts(&self) -> bool {
            false
        }
        fn provide(&self, params: &mut [f64], _: f64) -> Result<Option<String>, Refused> {
            params[0] = 2.5;
            Ok(None)
        }
    }

    #[derive(Clone)]
    struct DynamicMotion;
    impl Form for DynamicMotion {
        fn name(&self) -> &str {
            "sim"
        }
        fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
            Some(Arc::new(self.clone()))
        }
    }
    impl ParamProvider for DynamicMotion {
        fn name(&self) -> &str {
            "sim"
        }
        fn owns(&self) -> &[usize] {
            &[1]
        }
        fn uses_t(&self) -> bool {
            true
        }
        fn warm_starts(&self) -> bool {
            false
        }
        fn reads(&self) -> Option<Vec<usize>> {
            Some(vec![0])
        }
        fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, Refused> {
            params[1] = 20.0 * t;
            Ok(None)
        }
        fn error(&self, _: &[f64], _: f64) -> Option<Vec<f64>> {
            Some(vec![1e-3])
        }
        fn steps(&self, _: &[f64], (a, b): (f64, f64)) -> Option<Result<Steps, Refused>> {
            Some(Ok(Steps { ends: vec![a, 0.5 * (a + b), b], unchecked: Vec::new(), loose: Vec::new(), strays: Vec::new(), basis: "test steps".into() }))
        }
    }

    let make = || {
        let src = r#"(import "std") (t-span 0 1s)
            (param density 0)
            (param pos 0)
            (body cube (shape (box 4 4 4)))
            (assembly root
              (instance a cube)
              (instance b cube (at (move (+ 8 pos) 0 0))))"#;
        let mut d = Doc::load_str_in(&CORE, src, "test", Path::new("."), &[]).unwrap();
        d.params[0].default = f64::NAN;
        let f_density = parse("(probe density)").unwrap().remove(0);
        let f_sim = parse("(probe sim)").unwrap().remove(0);
        d.keep_form("probe", "density", &f_density, Arc::new(LazyDensity), Reads::default()).unwrap();
        d.keep_form("probe", "sim", &f_sim, Arc::new(DynamicMotion), Reads::default()).unwrap();
        let ctx = d.load_ctx();
        let mut v = view::ModelView::new(d, ctx);
        v.set_motion(Some((0.0, 1.0))).unwrap();
        v
    };

    // 1. ModelView::read (now_wanted) keeps the dynamically-read on-demand param across set_moment.
    let mut v = make();
    let pos = v.doc.g.var(Var::Param(1));
    v.read(&[pos]).unwrap();
    assert_eq!(v.ctx.params[0], 2.5);
    v.set_moment(0.5).unwrap();
    assert_eq!(v.ctx.params[0], 2.5);
    v.set_moment(0.0).unwrap();
    assert_eq!(v.ctx.params[0], 2.5);

    // 2. interfere::plan + Plan::run keeps the same param across motion stepping so Numbers::still holds.
    let mut v = make();
    let items = v.doc.items("root").unwrap();
    let target = v.doc.target("root");
    let plan = crate::interfere::plan(&mut v, items, target.as_ref(), None, None).unwrap();
    let pairs = plan.run(&mut v, None, &|_| None).unwrap();
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].status(), claims::Status::Holds);
    assert_eq!(v.ctx.params[0], 2.5);
}
