use super::*;
use crate::{Claim, Value};

fn view(src: &str) -> ModelView {
    static CORE: crate::Registry = crate::Registry::new(&[]);
    let doc = crate::Doc::load_str_in(&CORE, src, "t", std::path::Path::new("."), &[]).unwrap();
    let (ctx, _) = doc.ctx_at(&[], 0.0).unwrap();
    ModelView::new(doc, ctx)
}

#[test]
fn restoring_a_view_keeps_the_time_slot_added_during_a_check() {
    let mut v = view("(import \"std\")\n(t-span 0 1s)\n(body part (shape (box 2 2 2)))");
    let before = v.held();
    v.set_moment(0.5).unwrap();
    let k = v.t_param();
    v.put_back(before);
    assert_eq!(v.t_param(), k);
    assert_eq!(v.ctx.params.len(), v.doc.params.len());
    assert_eq!(v.ctx.params[k as usize], 0.0);
}

#[test]
fn a_stopped_reach_found_ahead_is_not_reused() {
    let mut v = view("(import \"std\")\n(body part (shape (move (box 2 2 2) 2000 0 0)))");
    let shape = v.doc.body("part").unwrap().shape;
    let at = v.ctx.clone();
    let key = v.reach_ahead(&at, shape).unwrap();
    let (lo, hi) = v.doc.domain();
    v.found_ahead(key, Reach { lo, hi, whole: false, stopped: true });
    let found = v.reach(shape);
    assert!(found.whole && !found.stopped && found.lo[0] > hi[0], "{found:?}");
}

#[test]
fn a_subset_searches_no_reach_of_its_own_field() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(body pin (shape (box 1 1 1)))\n(body ring (shape (cylinder-z 10 2)))\n\
               (assembly root (instance p pin (at (move 5 0 1) (rot-z (* 360 (/ t 1s))))) (instance r ring (at)))\n\
               (require inside (subset (shape-of root/p) (shape-of root/r)))";
    let mut v = view(src);
    v.set_motion(v.doc.t_span).unwrap();
    let r = crate::claims::run_asserts(&mut v, None, false, crate::claims::ClaimOptions::default()).unwrap();
    assert_eq!(r.asserts.len(), 1);
    let Claim::Subset(a, b) = v.doc.asserts[0].claim else { panic!("a subset") };
    let f = crate::claims::subset_field(&mut v.doc.g, a, b);
    assert!(v.answers.tapes.keys().any(|k| k.0 == a), "a's own field is clipped to its reach");
    assert!(!v.answers.tapes.keys().any(|k| k.0 == f), "the subset's field was clipped to a reach of its own");
}

#[test]
fn a_moments_proof_found_ahead_is_the_one_found_there() {
    let src = "(import \"std\")\n(t-span 0 1s)\n(param w 2 (tol -.05 .05))\n(body cube (shape (box w w w)))\n\
               (assembly root (instance a cube) (instance b cube (at (move (- 10 (* 9mm/s t)) 0 0))))";
    let at = |t: f64| {
        let mut v = view(src);
        v.set_motion(v.doc.t_span).unwrap();
        v.scope_question().unwrap();
        let items = v.doc.items("root").unwrap();
        let (a, b) = (v.doc.placed_field(&items[0]), v.doc.placed_field(&items[1]));
        let f = v.doc.g.max(a, b);
        v.set_moment(t).unwrap();
        (v, f)
    };
    let moments = crate::claims::samples((0.0, 1.0));
    let (mut v, f) = at(moments[0]);
    let opts = v.proof_options(None, 0.05);
    v.prove_ahead(f, &opts, &moments[1..]);
    let begun = |v: &ModelView| v.finding.as_ref().map_or(0, |w| w.at.len());
    assert_eq!(begun(&v), moments.len() - 1);
    let mut fails = 0;
    for &t in &moments[1..] {
        v.set_moment(t).unwrap();
        let ahead = v.prove_with(f, &opts);
        let (mut w, g) = at(t);
        assert_eq!(format!("{ahead:?}"), format!("{:?}", w.prove_with(g, &opts)), "at t = {t}");
        fails += usize::from(ahead.0.disproven());
    }
    assert!(begun(&v) == 0 && fails == 2, "{fails} moments fail");
    let t = moments[3];
    v.prove_ahead(f, &opts, &[t]);
    v.set_moment(t).unwrap();
    let finer = v.proof_options(None, 0.01);
    let (mut w, g) = at(t);
    assert_eq!(format!("{:?}", v.prove_with(f, &finer)), format!("{:?}", w.prove_with(g, &finer)));
}

#[test]
fn a_proof_found_ahead_that_panics_is_raised_by_the_view() {
    let mut v = view("(def n 1)");
    let w = v.finding.insert(Finding::new());
    w.send(0, || panic!("a search's bug"));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| v.receive())).is_err());
}

#[test]
fn a_fact_reading_a_solved_param_is_refused() {
    let v = view("(def e (estimate-when 2 (> 1 0) \"why\"))\n(def n (+ 2 3))");
    let of = |name: &str| {
        let Some(Value::Field(value, _)) = v.doc.def(name).cloned() else { panic!("{name} is no field") };
        crate::Stated { what: name.into(), under: vec![], frame: None, value, unit: None, file: "t".into(), line: 1 }
    };
    assert_eq!(v.stated(&of("n")), Ok((5.0, None)));
    let refused = v.stated(&of("e")).expect_err("e reads the estimate's guard");
    assert!(refused.contains("which ink works out at a run"), "{refused}");
}

#[test]
fn repeating_a_nominal_scope_keeps_geometry_until_a_range_is_set() {
    let mut v = view("(import \"std\")\n(param w 20 (tol -10 10))\n(body part (shape (box w 2 2)))");
    let shape = v.doc.body("part").unwrap().shape;
    v.bounds_all(&[shape, shape]);
    let tape = v.clipped(shape);
    let nominal = v.bounds(shape).unwrap();
    v.set_param_spans(&[]).unwrap();
    assert_eq!((v.answers.reaches.len(), v.answers.boxes.len()), (1, 1));
    assert!(Arc::ptr_eq(&tape, &v.clipped(shape)));
    v.set_param_spans(&v.declared_spans().unwrap()).unwrap();
    assert!(nominal.1[0] < 15.0 && v.bounds(shape).unwrap().1[0] >= 15.0);
    assert!(!Arc::ptr_eq(&tape, &v.clipped(shape)));
    v.set_param_spans(&[]).unwrap();
    assert_eq!(v.bounds(shape), Some(nominal));
}

#[test]
fn placement_entries_follow_the_view_and_share_one_rotation() {
    let mut v = view(
        r#"(import "std")
        (param angle 23 (tol -1 1)) (param dx 5)
        (body pin (shape (box 2 2 2)))
        (assembly root
            (instance a pin (at (rot-z angle) (move (+ dx (* 2mm/s t)) 0 0)))
            (instance b pin (at (rot-z angle) (move dx 3 0))))"#,
    );
    let items = v.doc.items("root").unwrap();
    let a = items[0].instance.as_ref().unwrap().1;
    let b = items[1].instance.as_ref().unwrap().1;
    let initial = v.local(&items[0]).unwrap().at;
    assert_eq!(initial.t[0], 5.);
    let turns = |v: &ModelView| v.answers.found.keys().filter(|k| k.0.0 == "placement-turn").count();
    assert_eq!(v.local(&items[1]).unwrap().at.r, initial.r);
    assert_eq!(turns(&v), 1);
    v.set_moment(1.).unwrap();
    assert_eq!(v.local(&items[0]).unwrap().at.t[0], 7.);
    assert_eq!(v.local(&items[1]).unwrap().at.t[0], 5.);
    let k = v.doc.param_index("angle").unwrap();
    v.ctx.params[k] = 47.;
    assert_ne!(v.local(&items[0]).unwrap().at.r, initial.r);
    assert_eq!(v.placement_numbers(&a), v.numbers(&a));
    assert_eq!(turns(&v), 2);
    v.set_param_spans(&v.declared_spans().unwrap()).unwrap();
    assert!(v.local(&items[0]).is_none() && v.numbers(&b).is_none());
    v.set_param_spans(&[]).unwrap();
    v.ctx.params[k] = 23.;
    v.set_moment(0.).unwrap();
    assert_eq!(v.local(&items[0]).unwrap().at, initial);
}
