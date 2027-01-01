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
fn a_pair_leaves_no_compiled_intersection_behind() {
    let mut v = view("(import \"std\") (body a (shape (box 4 4 4))) (body b (shape (move (box 2 2 2) 1 0 0)))");
    let a = v.doc.body("a").unwrap().shape;
    let b = v.doc.body("b").unwrap().shape;
    let both = v.doc.g.max(a, b);
    let result = crate::claims::check(&mut v, Claim::Disjoint(a, b), None, Default::default()).unwrap();
    assert_eq!(result.status, crate::claims::Status::Fails);
    assert!(!v.answers.tapes.keys().any(|k| k.0 == both));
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
fn a_clearance_from_a_whole_machine_is_not_asked_how_far_the_machine_goes() {
    use crate::claims::Status::{Fails, Holds};
    let posts: String = (0..1600).map(|i| format!("(move (cylinder-z 1 {}) {} {} 0)", 9 + i, 6 * (i % 4), 6 * (i / 4))).collect::<Vec<_>>().join(" ");
    // (A post's side is 1 mm from its axis, at x 6, and the pin's is half a mm from its own.)
    for (at, gap, status) in [("7.6 0 0", 0.09, Holds), ("7.6 0 0", 0.11, Fails), ("7.4 0 0", 0.01, Fails), ("60 0 0", 1.0, Holds), ("9 3 0", 1.7, Holds)] {
        for swapped in [false, true] {
            let (pin, all) = (format!("(move (cylinder-z 0.5 4) {at})"), format!("(min {posts})"));
            let (a, b) = if swapped { (&all, &pin) } else { (&pin, &all) };
            let mut v = view(&format!("(import \"std\") (require clear (clearance {a} {b} {gap}))"));
            let claim = v.doc.asserts[0].claim.clone();
            let Claim::Clearance(a, b, _) = claim else { panic!("a clearance") };
            assert_eq!(crate::claims::check(&mut v, claim, None, Default::default()).unwrap().status, status, "{at}, {gap}, {swapped}");
            let all = if swapped { a } else { b };
            assert!(!v.answers.reaches.keys().any(|k| k.0 == all), "it was asked how far all of it goes");
        }
    }
}

#[test]
fn how_far_a_moving_part_shares_a_still_one_is_not_asked_of_the_moving_part() {
    let doc = "(import \"std\") (t-span 0 1s) (require apart (disjoint (min (move (box 2 2 2) (* 10 (/ t 1s)) 0 0) (box 2 (+ 2 (/ t 1s)) 2)) (move (box 2 2 2) 6 3 0)))";
    let mut v = view(doc);
    v.ctx.t_span = Some((0.0, 1.0));
    let Claim::Disjoint(arm, guard) = v.doc.asserts[0].claim else { panic!("a disjoint") };
    let far = v.reach(guard);
    for (a, b) in [(arm, guard), (guard, arm)] {
        let shared = v.doc.g.max(a, b);
        v.answers.reaches.clear();
        assert_eq!(v.validity_reach(shared, true), (far, true));
        assert!(!v.answers.reaches.keys().any(|k| v.doc.g.depends_on_t(k.0)), "it was asked how far the moving parts go");
    }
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
fn a_check_on_a_solved_placement_follows_its_inputs_and_span() {
    let mut v = view(
        r#"(import "std") (param edge 0.5)
        (def offset (estimate-when 1 1 "offset"))
        (body b (shape (box 1 1 1)))
        (assembly root (instance part b (at (move (+ offset (sqrt (- edge (/ t 1s)))) 0 0))))"#,
    );
    let root = Rests::At("root".into());
    let mut c = v.ctx.clone();
    c.t_span = Some((0., 0.25));
    assert_eq!(v.no_result(&root, &c), None);
    assert!(!v.rests[&root].solved.roots.is_empty());
    c.t_span = Some((0., 1.));
    assert!(v.no_result(&root, &c).unwrap().contains("sqrt"));
    c.params[v.doc.param_index("edge").unwrap()] = 2.;
    assert_eq!(v.no_result(&root, &c), None);
}

#[test]
fn a_shape_open_for_only_part_of_the_motion_still_finds_a_short_gap() {
    let v = view(
        r#"(def s (/ t 1s))
        (def gap (max 0 (- (abs (- s 0.5)) 0.0005)))
        (def bad (+ z (/ 1 gap)))
        (def early (select (- s 0.001) (+ x y) bad))
        (def late (select (- s 0.999) bad (+ x y)))
        (def positive (+ (+ (abs x) (abs y)) (/ 1 gap)))"#,
    );
    // Spreading the same probes over the whole span misses the gap.
    for name in ["early", "late", "positive"] {
        let Some(Value::Field(f, _)) = v.doc.def(name) else { panic!() };
        let result = crate::validity::no_result_for_a_while(&v.doc, &v.ctx, (0., 1.), &[*f]);
        assert!(matches!(&result, Err(why) if why.contains("division by zero")), "{name}: {result:?}");
    }
}

#[test]
fn an_undefined_crossing_is_checked_at_the_instant() {
    // Adding the offset rounds several adjacent moments to the same value.
    // Neither an isolated switch nor an isolated zero divisor lasts for a span.
    let switch = "(select (neg (abs d)) 1 (/ 1 zero))";
    let shifted = "(- (+ (/ t 1s) offset) (+ 0.5 offset))";
    for (d, x) in [("(- (/ t 1s) 0.5)", switch), (shifted, switch), (shifted, "(/ d d)")] {
        let mut v = view(&format!(
            r#"(import "std") (param zero 0) (param offset 10)
            (body b (shape (box 1 1 1)))
            (def d {d})
            (assembly root (instance part b (at (move {x} 0 0))))"#
        ));
        let root = Rests::At("root".into());
        let mut c = v.ctx.clone();
        c.t_span = Some((0., 1.));
        assert_eq!(v.no_result(&root, &c), None);
        c.t_span = None;
        c.t = 0.5;
        assert!(v.no_result(&root, &c).unwrap().contains("division by zero"));
    }
}

#[test]
fn a_zero_plateau_or_two_invalid_arms_leave_no_result_over_a_motion() {
    let v = view(
        r#"(import "std") (param edge 0.9) (param zero 0)
        (def s (/ t 1s))
        (def d (- (max edge s) edge))
        (def bad (sqrt (- zero 1)))
        (def ratio (/ (square d) d))
        (def plateau (select (neg d) d bad))
        (def unclear (- (+ (square (sin s)) (square (cos s))) 1))
        (def neither (select unclear (+ 1 bad) (sqrt (- zero 2))))
        (def safe (select d neither 1))"#,
    );
    let check = |name| {
        let Some(Value::Field(root, _)) = v.doc.def(name) else { panic!() };
        crate::validity::no_result_for_a_while(&v.doc, &v.ctx, (0., 1.), &[*root])
    };
    assert!(check("ratio").unwrap_err().contains("division by zero"));
    for name in ["plateau", "neither"] {
        assert!(check(name).unwrap_err().contains("sqrt"), "{name}");
    }
    assert!(check("safe").is_ok());
}

#[test]
fn a_varying_decay_can_change_a_choice_angle_or_floor() {
    let v = view(
        r#"(import "std") (param zero 0)
        (def s (/ t 1s))
        (def tiny (exp (- s 800)))
        (def branch (select (neg tiny) 50 1))
        (def angle (atan2 tiny tiny))
        (def down (floor (neg tiny)))
        (def gap (sqrt (- (abs (- s 0.61123)) 1e-10)))
        (def mixed (+ (select (neg tiny) (* zero s) 0) gap))"#,
    );
    for (name, why) in [("branch", "underflow"), ("angle", "underflow"), ("down", "underflow"), ("mixed", "sqrt")] {
        let Some(Value::Field(root, _)) = v.doc.def(name) else { panic!() };
        let err = crate::validity::no_result_for_a_while(&v.doc, &v.ctx, (0., 1.), &[*root]).unwrap_err();
        assert!(err.contains(why), "{name}: {err}");
    }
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

#[test]
fn claims_asked_side_by_side_are_told_as_one_after_another_and_in_order() {
    let bodies: String = (0..19).map(|k| format!("(body b{k} (shape (move (box {}mm 2 2) {k} 0 0)))\n", k + 1)).collect();
    let mut v = view(&format!("(import \"std\")\n(t-span 0 1s)\n{bodies}"));
    let ask = |v: &mut ModelView, k: &usize| {
        std::thread::sleep(std::time::Duration::from_millis(30));
        let shape = v.doc.body(&format!("b{k}")).unwrap().shape;
        let (lo, hi, _) = v.bounds(shape).unwrap();
        ((*k, lo, hi), std::thread::current().id())
    };
    let asks: Vec<usize> = (0..19).cycle().take(40).collect();
    let told = v.side_by_side(&asks, ask);
    assert_eq!(told.len(), asks.len());
    for (k, t) in asks.iter().zip(&told) {
        assert_eq!(t.0, ask(&mut v, k).0);
    }
    let by = |told: &[(_, std::thread::ThreadId)]| told.iter().map(|t| t.1).collect::<std::collections::HashSet<_>>().len();
    assert!(by(&told) > 1 || rayon::current_num_threads() < 2, "every one was asked by the first");
    // Questions over a motion share out the time left, one limit for all of them: never two at once.
    v.set_motion(v.doc.t_span).unwrap();
    assert_eq!(by(&v.side_by_side(&asks, ask)), 1);
}

#[test]
fn stated_print_turn_keeps_a_mirrored_instance_mirrored() {
    let mut v = view(
        r#"(import "std")
        (body tab (shape (move (box 1 2 3) 4 5 6)) (attr orient "rot-x 90"))
        (assembly root
            (instance left tab (at (mirror-y) (rot-z 38)))
            (instance right tab (at (mirror-x) (mirror-y) (rot-z 38))))"#,
    );
    for (name, x) in [("root/left", -4.), ("root/right", 4.)] {
        let mut item = v.doc.items(name).unwrap().remove(0);
        let plan = crate::print_plan::PrintPlan::read(&v.doc, &item).unwrap();
        plan.place(&mut v, &mut item).unwrap();
        let node = v.doc.placed_field(&item);
        let tape = ink_core::tape::Tape::new(&v.doc.g, node);
        let at = |x| ink_core::eval::eval_point(&tape, &v.ctx, [x, -6., 5.]);
        assert!(at(x) < 0. && at(-x) > 0., "{name}");
    }
}
