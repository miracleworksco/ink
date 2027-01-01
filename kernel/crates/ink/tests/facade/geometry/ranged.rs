use super::*;

fn def_field(v: &ink::view::ModelView, name: &str) -> u32 {
    let Value::Field(f, _) = v.doc.def(name).unwrap_or_else(|| panic!("no def {name}")).clone() else { panic!("{name} is not a field") };
    f
}

fn witness_of(v: &ink::view::ModelView, c: &ink::claims::Check) -> ([f64; 3], Vec<(String, f64)>) {
    use ink::claims::Evidence;
    use ink::query::Verdict;
    let (w, ps) = match &c.evidence {
        Evidence::Empty(p) | Evidence::Overlaps(p, _) => match &p.verdict {
            Verdict::Disproven { witness, params, .. } => (*witness, params.clone()),
            o => panic!("{o:?}"),
        },
        Evidence::ClearanceSearch { verdict: Verdict::Disproven { witness, params, .. }, .. } => (*witness, params.clone()),
        e => panic!("{e:?}"),
    };
    (w, ps.into_iter().map(|(k, x)| (v.doc.params[k as usize].name.clone(), x)).collect())
}

fn value_at(v: &ink::view::ModelView, f: u32, p: [f64; 3], params: &[(String, f64)]) -> f64 {
    let mut ctx = Ctx::new(v.ctx.t, v.ctx.params.clone());
    for (n, x) in params {
        ctx.params[v.doc.param_index(n).unwrap()] = *x;
    }
    eval_point(&Tape::new(&v.doc.g, f), &ctx, p)
}

fn check(v: &mut ink::view::ModelView, c: ink::lang::Claim) -> ink::claims::Check {
    ink::claims::check(v, c, None, ink::claims::ClaimOptions { accuracy: Some(0.0), ..Default::default() }).unwrap()
}

const FIT: &str = "(param shaft-d 8) (param bore-d 8.2)
(def shaft (cylinder-z (/ shaft-d 2) 10))
(def sleeve (subtract (cylinder-z 6 14) (cylinder-z (/ bore-d 2) 16)))";

#[test]
fn a_fit_is_proven_over_its_tolerances_or_fails_inside_them() {
    use ink::claims::Status;
    use ink::lang::Claim;
    let mut v = ranged_view(FIT, &[("shaft-d", 7.95, 8.05), ("bore-d", 8.15, 8.25)]);
    let (shaft, sleeve) = (def_field(&v, "shaft"), def_field(&v, "sleeve"));
    assert_eq!(check(&mut v, Claim::Clearance(shaft, sleeve, 0.04)).status, Status::Holds);
    let both = v.doc.g.max(shaft, sleeve);
    assert_eq!(check(&mut v, Claim::Empty(both)).status, Status::Holds);
    let mut v = ranged_view(FIT, &[("shaft-d", 7.95, 8.05), ("bore-d", 8.0, 8.1)]);
    let both = v.doc.g.max(shaft, sleeve);
    let c = check(&mut v, Claim::Empty(both));
    assert_eq!(c.status, Status::Fails, "{c:?}");
    let (w, ps) = witness_of(&v, &c);
    let get = |n: &str| ps.iter().find(|p| p.0 == n).unwrap().1;
    assert!((7.95..=8.05).contains(&get("shaft-d")) && (8.0..=8.1).contains(&get("bore-d")), "{ps:?}");
    assert!(value_at(&v, shaft, w, &ps) < 0.0 && value_at(&v, sleeve, w, &ps) < 0.0, "{w:?} {ps:?}");
    let c = check(&mut v, Claim::Clearance(shaft, sleeve, 0.01));
    assert_eq!(c.status, Status::Fails, "{c:?}");
    let mut nominal = ranged_view(FIT, &[]);
    let both = nominal.doc.g.max(shaft, sleeve);
    assert_eq!(check(&mut nominal, Claim::Empty(both)).status, Status::Holds);
    let both = v.doc.g.max(shaft, sleeve);
    let to = |v: &mut ink::view::ModelView, t: f64| {
        ink::claims::check(v, Claim::Disjoint(shaft, sleeve), None, ink::claims::ClaimOptions { accuracy: Some(t), ..Default::default() }).unwrap()
    };
    assert_eq!(to(&mut v, 0.05).status, Status::Holds);
    let c = to(&mut v, 0.01);
    assert_eq!(c.status, Status::Fails, "{c:?}");
    let (w, ps) = witness_of(&v, &c);
    let mut at = v.ctx.clone();
    for (n, x) in &ps {
        at.params[v.doc.param_index(n).unwrap()] = *x;
    }
    let cube: [ink::interval::I; 3] = std::array::from_fn(|k| ink::interval::I::new(w[k] - 0.01, w[k] + 0.01));
    assert!(ink::eval::eval_interval(&Tape::new(&v.doc.g, both), &at.point(), cube, None).hi < 0.0, "{w:?} {ps:?}");
}

#[test]
fn ranged_values_fail_inside_their_ranges_not_only_at_corners() {
    use ink::lang::Cmp;
    use ink::ranged::{Status, value_span};
    let v = ranged_view("(param p 0) (def sq (square p)) (def lifted (+ (square p) 0.3)) (def pp (* p p))", &[("p", -1.0, 1.0)]);
    let opts = v.proof_options(None, 0.0);
    let tape = |n: &str| Tape::new(&v.doc.g, def_field(&v, n));
    let r = value_span(&tape("sq"), &v.ctx, [0.0; 3], ink::ranged::Comparison::exact(Cmp::Ge, 0.25), &opts);
    assert!(r.status == Status::Disproven && r.witness.as_ref().is_some_and(|(at, x)| at.params[0].1.abs() < 0.5 && *x < 0.25), "{r:?}");
    assert_eq!(value_span(&tape("lifted"), &v.ctx, [0.0; 3], ink::ranged::Comparison::exact(Cmp::Ge, 0.25), &opts).status, Status::Proven);
    let w = ranged_view("(param p 2) (def pp (* p p))", &[("p", 1.0, 3.0)]);
    let r = value_span(&Tape::new(&w.doc.g, def_field(&w, "pp")), &w.ctx, [0.0; 3], ink::ranged::Comparison::exact(Cmp::Lt, 4.0), &opts);
    assert_eq!(r.status, Status::Disproven, "{r:?}");
    let w = ranged_view("(param p 0) (def zero (- (* 2 p) (+ p p)))", &[("p", 0.0, 1.0)]);
    let shallow = ink::ranged::ProofOptions { depth: 2, ..opts };
    let r = value_span(&Tape::new(&w.doc.g, def_field(&w, "zero")), &w.ctx, [0.0; 3], ink::ranged::Comparison::exact(Cmp::Lt, 1e-9), &shallow);
    assert!(r.status == Status::Proven && r.range.1 < 1e-12, "{r:?}");
}

#[test]
fn a_ranged_value_meeting_its_bound_along_a_curve_ends_at_its_first_undecided_piece() {
    use ink::lang::Cmp;
    use ink::ranged::{Comparison, Status, value_span};
    let v = ranged_view("(param a 0) (param b 0) (def sq (+ (* a a) (* -2 a b) (* b b))) (def low (- sq 0.0001))", &[("a", -1.0, 1.0), ("b", -1.0, 1.0)]);
    let opts = v.proof_options(None, 0.0);
    let tape = |n: &str| Tape::new(&v.doc.g, def_field(&v, n));
    let r = value_span(&tape("sq"), &v.ctx, [0.0; 3], Comparison::exact(Cmp::Ge, 0.0), &opts);
    assert!(r.status == Status::Unknown && r.pieces < 100_000, "{r:?}");
    let r = value_span(&tape("sq"), &v.ctx, [0.0; 3], Comparison { cmp: Cmp::Ge, bound: 0.0, tol: 0.001 }, &opts);
    assert_eq!(r.status, Status::Proven, "{r:?}");
    let r = value_span(&tape("low"), &v.ctx, [0.0; 3], Comparison::exact(Cmp::Ge, 0.0), &opts);
    assert!(r.status == Status::Disproven && r.witness.as_ref().is_some_and(|(_, x)| *x < 0.0), "{r:?}");
    let w = ranged_view("(param a 0) (param b 0) (param c 0) (def sq (+ (* a a) (* -2 a b) (* b b)))", &[("a", -1.0, 1.0), ("b", -1.0, 1.0), ("c", 0.0, 1.0)]);
    let sq = Tape::new(&w.doc.g, def_field(&w, "sq"));
    let k = w.doc.param_index("c").unwrap() as u32;
    let exact = Comparison::exact(Cmp::Ge, 0.0);
    let (r, at) = (value_span(&sq, &w.ctx, [0.0; 3], exact, &opts), value_span(&sq, &w.ctx.with_param(k, (0.5, 0.5)), [0.0; 3], exact, &opts));
    assert!(r.status == Status::Unknown && at.status == Status::Unknown && at.pieces == r.pieces, "{r:?} {at:?}");
}

const TRAP: &str = "(param p 1)
(def trap (- (- (* p p) (- (* 2 p) 1)) 2.7755575615628914e-17))
(def cube (max (box 2 2 2) trap))";

fn trap_view() -> ink::view::ModelView {
    let c = 1.0 + 2f64.powi(-27);
    ranged_view(TRAP, &[("p", c - 2f64.powi(-30), c + 2f64.powi(-30))])
}

#[test]
fn a_value_witness_means_what_its_proof_means() {
    use ink::ranged::{Status, value_span};
    let v = trap_view();
    let opts = ink::ranged::ProofOptions { depth: 2, ..v.proof_options(None, 0.0) };
    let r = value_span(&Tape::new(&v.doc.g, def_field(&v, "trap")), &v.ctx, [0.0; 3], ink::ranged::Comparison::exact(ink::lang::Cmp::Gt, 0.0), &opts);
    assert!(r.status != Status::Disproven && r.witness.is_none(), "{r:?}");
}

#[test]
fn a_witness_point_means_what_its_proof_means() {
    use ink::claims::Status;
    let mut v = trap_view();
    let cube = def_field(&v, "cube");
    let c = ink::claims::check(&mut v, ink::lang::Claim::Empty(cube), None, ink::claims::ClaimOptions { res: Some(0.5), ..Default::default() }).unwrap();
    assert!(c.status != Status::Fails, "{c:?}");
}

#[test]
fn a_part_moved_by_a_ranged_param_is_found_wherever_it_goes() {
    use ink::claims::Status;
    let mut v = ranged_view("(param p 0) (def ball (move (sphere 1) p 0 0)) (def far (move (sphere 1) 500 0 0))", &[("p", 0.0, 1000.0)]);
    let (ball, far) = (def_field(&v, "ball"), def_field(&v, "far"));
    let r = v.reach(ball);
    assert!(r.whole && r.hi[0] >= 1001.0 && r.lo[0] <= -1.0, "{r:?}");
    let both = v.doc.g.max(ball, far);
    let c = check(&mut v, ink::lang::Claim::Empty(both));
    assert_eq!(c.status, Status::Fails, "{c:?}");
    let (w, ps) = witness_of(&v, &c);
    assert!((ps[0].1 - 500.0).abs() < 2.0 && (w[0] - 500.0).abs() < 1.0, "{w:?} {ps:?}");
}

#[test]
fn overlaps_over_ranged_params_are_not_proven_at_one_value() {
    use ink::claims::Status;
    let src = "(param p 0) (def a (sphere 1)) (def b (move (sphere 1) p 0 0))";
    for ((lo, hi), want) in [((0.0, 3.0), Status::Unknown), ((0.0, 2.0), Status::Unknown), ((0.0, 1.0), Status::Holds), ((3.0, 4.0), Status::Fails)] {
        let mut v = ranged_view(src, &[("p", lo, hi)]);
        let (a, b) = (def_field(&v, "a"), def_field(&v, "b"));
        let c = check(&mut v, ink::lang::Claim::Overlaps(a, b));
        assert_eq!(c.status, want, "{lo}..{hi}: {c:?}");
    }
}

#[test]
fn ranged_overlap_can_change_sides_but_cannot_skip_a_gap() {
    use ink::claims::Status::*;
    // Opposed tabs. The right one leaves as the left one enters. At exactly 2
    // both just touch at the handoff, above 2 there is a narrow open gap.
    for (reach, want) in [("1.875", Holds), ("2", Unknown), ("2.000000001", Unknown)] {
        let src = format!(
            "(param shift 0) (def u (- shift 0.1234567)) (def a (box 2 2 2))
            (def b (min (move a (- u {reach}) 0 0) (move a (+ u {reach}) 0 0)))"
        );
        let mut v = ranged_view(&src, &[("shift", -1.0, 1.0)]);
        let claim = ink::lang::Claim::Overlaps(def_field(&v, "a"), def_field(&v, "b"));
        let c = check(&mut v, claim);
        assert_eq!(c.status, want, "{reach}: {c:?}");
    }
}

#[test]
fn ranged_overlap_follows_a_shared_pose_across_a_size_band_within_budget() {
    use ink::claims::{ClaimOptions, Status};
    let src = "(def p (ranged -3 3)) (param w 1) (def a (move (box w 2 2) p 0 0)) (def b (move (box 1 2 2) (+ p 0.5) 0 0))";
    let mut v = ranged_view(src, &[("w", 0.875, 1.125)]);
    let claim = ink::lang::Claim::Overlaps(def_field(&v, "a"), def_field(&v, "b"));
    for (budget, want) in [(1, Status::Unknown), (v.search_boxes, Status::Holds)] {
        v.search_boxes = budget;
        let c = ink::claims::check(&mut v, claim.clone(), None, ClaimOptions { accuracy: Some(0.05), ..Default::default() }).unwrap();
        assert_eq!(c.status, want, "{budget}: {c:?}");
        assert_eq!(c.holds_guaranteed(), want == Status::Holds);
        assert_eq!(c.ranged.len(), 2);
    }
}

#[test]
fn a_stopped_cover_cannot_certify_a_moving_overlap() {
    let mut v = ranged_view("(param p 0) (def a (move (box 1 2 2) p 0 0))", &[("p", -3.0, 3.0)]);
    let f = def_field(&v, "a");
    let tape = v.clipped(f);
    let r = v.reach(f);
    let cover = |stop: &dyn Fn() -> bool| ink::query::overlaps_everywhere(&tape, &v.ctx, r.lo, r.hi, [0.0; 3], &v.proof_options(None, 0.05), stop);
    assert!(cover(&|| false));
    let calls = std::cell::Cell::new(0);
    assert!(!cover(&|| {
        calls.set(calls.get() + 1);
        calls.get() >= 4
    }));
    assert!(calls.get() >= 4);
}

#[test]
fn ranged_overlap_needs_the_accuracy_cube_at_every_size() {
    // The seed stays inside even when the part narrows below the 0.6 cube.
    let mut v = ranged_view("(param w 2) (def a (box w 2 2)) (def b (box 4 4 4))", &[("w", 0.58, 2.0)]);
    let claim = ink::lang::Claim::Overlaps(def_field(&v, "a"), def_field(&v, "b"));
    let c = ink::claims::check(&mut v, claim, None, ink::claims::ClaimOptions { accuracy: Some(0.3), ..Default::default() }).unwrap();
    assert_eq!(c.status, ink::claims::Status::Unknown, "{c:?}");
    assert!(c.note.is_some_and(|n| n.contains("full parameter range")));
}

#[test]
fn promises_bound_slopes_in_space_not_over_params() {
    use ink::claims::Status;
    use ink::lang::Claim;
    let mut v = ranged_view("(param p 0) (def half (lipschitz 1 (- x (* 1000 p)))) (def block (move (box 1 1 1) 5.5 0 0))", &[("p", 0.0, 1.0)]);
    let (half, block) = (def_field(&v, "half"), def_field(&v, "block"));
    assert_eq!(check(&mut v, Claim::Clearance(half, block, 0.5)).status, Status::Fails);
    let both = v.doc.g.max(half, block);
    assert_eq!(check(&mut v, Claim::Empty(both)).status, Status::Fails);
    let mut v = ranged_view("(param p 0) (def half (lipschitz 1 (- x (* 1000 p)))) (def block (move (box 1 1 1) 1.1 0 0))", &[("p", 0.0, 0.001)]);
    let (half, block) = (def_field(&v, "half"), def_field(&v, "block"));
    let c = check(&mut v, Claim::Clearance(half, block, 0.05));
    assert_eq!(c.status, Status::Fails, "{c:?}");
    let both = v.doc.g.max(half, block);
    let c = check(&mut v, Claim::Empty(both));
    assert_eq!(c.status, Status::Fails, "{c:?}");
    let (w, ps) = witness_of(&v, &c);
    assert!(ps[0].1 > 0.0006 && w[0] > 0.6 && w[0] < 1000.0 * ps[0].1, "{w:?} {ps:?}");
}

#[test]
fn a_part_that_jumps_with_a_param_is_found_past_the_jump() {
    use ink::claims::Status;
    use ink::lang::Claim;
    use ink::ranged::value_span;
    for at in ["(select (- p 1) 0 3)", "(* 3 (floor p))"] {
        let mut v = ranged_view(&format!("(param p 0) (def x0 {at}) (def a (move (box 1 1 1) x0 0 0)) (def b (move (box 1 1 1) 3 0 0))"), &[("p", 0.0, 1.5)]);
        let (a, b) = (def_field(&v, "a"), def_field(&v, "b"));
        let both = v.doc.g.max(a, b);
        for c in [Claim::Empty(both), Claim::Clearance(a, b, 0.5)] {
            let c = check(&mut v, c);
            assert_eq!(c.status, Status::Fails, "{at}: {c:?}");
            let (_, ps) = witness_of(&v, &c);
            assert!(ps[0].1 >= 1.0, "{at}: {ps:?}");
        }
        let r = value_span(&Tape::new(&v.doc.g, def_field(&v, "x0")), &v.ctx, [0.0; 3], ink::ranged::Comparison::exact(ink::lang::Cmp::Lt, 1.0), &v.proof_options(None, 0.0));
        assert!(r.status == ink::ranged::Status::Disproven && r.witness.as_ref().is_some_and(|(at, x)| at.params[0].1 >= 1.0 && *x == 3.0), "{at}: {r:?}");
    }
}

#[test]
fn one_param_read_twice_is_proven_tight() {
    use ink::claims::Status;
    use ink::lang::Claim;
    let src = "(param d 8) (def shaft (cylinder-z (/ d 2) 4)) (def sleeve (subtract (cylinder-z 6 5) (cylinder-z (+ (/ d 2) 0.05) 8)))";
    let mut v = ranged_view(src, &[("d", 7.0, 9.0)]);
    let (shaft, sleeve) = (def_field(&v, "shaft"), def_field(&v, "sleeve"));
    let opts = ink::claims::ClaimOptions { res: Some(0.2), accuracy: Some(0.0), ..Default::default() };
    assert_eq!(ink::claims::check(&mut v, Claim::Clearance(shaft, sleeve, 0.02), None, opts).unwrap().status, Status::Holds);
    let both = v.doc.g.max(shaft, sleeve);
    assert_eq!(ink::claims::check(&mut v, Claim::Empty(both), None, opts).unwrap().status, Status::Holds);
    let blocks = |gap: f64| format!("(param a 10) (def pa (move (box a 10 10) (/ a 2) 0 0)) (def pb (move (box 10 10 10) (+ a {gap} 5) 0 0)) (def ab (max pa pb))");
    let mut v = ranged_view(&blocks(0.01), &[("a", 9.9, 10.1)]);
    let ab = def_field(&v, "ab");
    let opts = ink::claims::ClaimOptions { res: Some(0.05), ..opts };
    assert_eq!(ink::claims::check(&mut v, Claim::Empty(ab), None, opts).unwrap().status, Status::Holds);
    let mut v = ranged_view(&blocks(0.0), &[("a", 9.9, 10.1)]);
    let (pa, pb) = (def_field(&v, "pa"), def_field(&v, "pb"));
    let c = ink::claims::check(&mut v, Claim::Disjoint(pa, pb), None, ink::claims::ClaimOptions { accuracy: Some(0.1), ..opts }).unwrap();
    let ink::claims::Evidence::Empty(p) = &c.evidence else { panic!("{c:?}") };
    assert!(p.verdict == ink::query::Verdict::Proven && !p.exact && p.tol == 0.1, "{c:?}");
}

#[test]
fn time_and_params_compose() {
    use ink::claims::Status;
    let src = "(param p 0) (def cube (move (box 1 1 1) (+ (* 10 (/ t 1s)) p) 0 0))
(def near (max cube (move (box 2 4 4) 11.8 0 0)))
(def far (max cube (move (box 2 4 4) 12.2 0 0)))";
    let mut v = ranged_view(src, &[("p", -0.5, 0.5)]);
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let (near, far) = (def_field(&v, "near"), def_field(&v, "far"));
    let c = check(&mut v, ink::lang::Claim::Empty(near));
    assert_eq!(c.status, Status::Fails, "{c:?}");
    let ink::claims::Evidence::Empty(p) = &c.evidence else { panic!() };
    let ink::query::Verdict::Disproven { witness: w, params, .. } = &p.verdict else { panic!("{p:?}") };
    let t = c.motion.as_ref().and_then(|m| m.motion.t).unwrap();
    assert!(10.0 * t + params[0].1 + 0.5 > 10.8 && w[0] > 10.8 && (0.0..=1.0).contains(&t), "{t} {params:?} {w:?}");
    let c = check(&mut v, ink::lang::Claim::Empty(far));
    assert!(c.status == Status::Holds && c.accuracy.is_some(), "{c:?}");
}

#[test]
fn tolerance_bands_hold_their_real_ends() {
    let d =
        ink::load_str("(param a 8 (tol 0 0.022)) (param b 8 (tol -0.5 0.25)) (param c 1 (tol 0 8.673617379884035e-19)) (param e 8 (tol -0.022 0))", "t", Path::new(ROOT)).unwrap();
    let band = |n: &str| d.params[d.param_index(n).unwrap()].band(d.params[d.param_index(n).unwrap()].default).unwrap();
    let (lo, hi) = band("a");
    assert!(lo == 8.0 && hi - 8.0 >= 0.022 && hi.next_down() - 8.0 < 0.022, "{hi}");
    let (lo, hi) = band("e");
    assert!(hi == 8.0 && 8.0 - lo >= 0.022 && 8.0 - lo.next_up() < 0.022, "{lo}");
    assert_eq!(band("b"), (7.5, 8.25));
    assert_eq!(band("c"), (1.0, 1f64.next_up()));
    for bad in ["(param a 8 (tol 1 0))", "(param a 8 (tol 0))", "(param a 8 (tolerance 0 1))"] {
        assert!(ink::load_str(bad, "t", Path::new(ROOT)).is_err(), "{bad}");
    }
}

#[test]
fn a_param_whose_value_is_used_at_load_time_is_not_ranged() {
    let src = "(param n 3 (tol 0 1)) (param w 2 (tol 0 0.5)) (param b 1 (tol 0 1))
(def plate (if (> n 2) (box 10 10 1) (box 5 5 1)))
(def bar (box w 1 1))
(require small (value w < b))";
    let e = toleranced(src).err().expect("refused");
    assert!(e.message.contains("'n'") && e.message.contains("test:3 (def plate"), "{e:?}");
    let d = doc(src);
    assert!(d.materialized(d.param_index("n").unwrap()).is_some());
    assert!(d.materialized(d.param_index("w").unwrap()).is_none() && d.materialized(d.param_index("b").unwrap()).is_none());
}

#[test]
fn a_bound_that_varies_is_part_of_the_value_and_refused_elsewhere() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let mut v = toleranced("(param p 2 (tol -2 0)) (require above (value 1 < p)) (require below (value p <= 2))").unwrap();
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    assert_eq!(r.asserts.iter().map(|a| a.check.status).collect::<Vec<_>>(), vec![Status::Fails, Status::Holds], "{r:?}");
    assert!(r.asserts[0].check.note.is_some() && r.asserts[0].check.ranged.len() == 1);
    let mut v = toleranced("(param d 1 (tol 0 1)) (require gap (clearance (sphere 1) (move (sphere 1) 5 0 0) d))").unwrap();
    let e = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap_err();
    assert!(e.message.contains("requirement 'gap'") && e.message.contains("d"), "{e:?}");
}

#[test]
fn within_corners_read_params_over_their_bands() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let src = "(param a 2 (tol 0 0.5)) (param w 1.6 (tol -0.3 0))
(body s (shape (sphere 1.5)))
(require roomy (within (shape-of s) ((- 0 a) -2 -2) (a 2 2)))
(require tight (within (shape-of s) ((- 0 a) -2 -2) (w 2 2)))";
    let mut v = toleranced(src).unwrap();
    for k in ["a", "w"] {
        assert!(v.doc.materialized(v.doc.param_index(k).unwrap()).is_none(), "{k}");
    }
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let (roomy, tight) = (&r.asserts[0].check, &r.asserts[1].check);
    assert!(roomy.status == Status::Holds && roomy.ranged.iter().any(|(k, _)| v.doc.params[*k as usize].name == "a"), "{roomy:?}");
    assert_eq!(tight.status, Status::Fails, "{tight:?}");
    match &tight.evidence {
        ink::claims::Evidence::Empty(p) => match &p.verdict {
            ink::query::Verdict::Disproven { witness, params, .. } => {
                let k = v.doc.param_index("w").unwrap() as u32;
                let w = params.iter().find(|q| q.0 == k).map(|q| q.1).expect("w in the witness");
                assert!(w < witness[0] && witness[0] < 1.5, "{w} {witness:?}");
            }
            o => panic!("{o:?}"),
        },
        e => panic!("{e:?}"),
    }
    let mut v = view(&format!("(import \"std\")\n{src}"));
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    assert!(!r.asserts.is_empty() && r.asserts.iter().all(|a| a.check.holds_guaranteed()), "{r:?}");
    let e = ink::load_str("(import \"std\") (require c (within (sphere 1) (-2 -2 -2) (x 2 2)))", "t", Path::new(ROOT)).err().expect("refused");
    assert!(e.message.contains("corner"), "{e:?}");
}

#[test]
fn an_assert_is_checked_at_its_own_res_or_the_runs_if_finer() {
    use ink::claims::{ClaimOptions, ResBy, Status, run_asserts};
    let src = "(import \"std\")
(def hex (extrude-z (polygon (regular-polygon-points 6 4.9975)) -2 2))
(require tight (subset hex (cylinder-z 5 6)) (res 0.01))
(require plain (subset hex (cylinder-z 5 6)))";
    let mut v = view(src);
    let mut run = |res: Option<f64>| {
        run_asserts(&mut v, None, false, ClaimOptions { res, ..ClaimOptions::default() }).unwrap().asserts.into_iter().map(|a| (a.check.status, a.res)).collect::<Vec<_>>()
    };
    assert_eq!(run(Some(0.02)), vec![(Status::Holds, Some((0.01, ResBy::Claim))), (Status::Holds, Some((0.02, ResBy::Run)))]);
    assert_eq!(run(Some(0.005)), vec![(Status::Holds, Some((0.005, ResBy::Run))), (Status::Holds, Some((0.005, ResBy::Run)))]);
    assert_eq!(run(None)[0], (Status::Holds, Some((0.01, ResBy::Claim))));
    assert_eq!(run(None)[1].1, None);
    for (bad, says) in [
        ("(res 0)", "above 0"),
        ("(res -0.1)", "above 0"),
        ("(res (exp 1000))", "above 0"),
        ("(res x)", "constant"),
        ("(res 0.1) (res 0.2)", "more than one"),
        ("(scope 1)", "unknown requirement option"),
        ("(accuracy 0)", "above 0"),
        ("(accuracy p)", "constant"),
        ("(accuracy 0.1) (accuracy 0.2)", "more than one"),
        ("(tol 0.1)", "A claim states its accuracy"),
    ] {
        let e = ink::load_str(&format!("(import \"std\") (param p 1) (require c (empty (sphere 1)) {bad})"), "t", Path::new(ROOT)).err().expect(bad);
        assert!(e.message.contains(says), "{bad}: {e:?}");
    }
    let e = ink::load_str("(param p 1) (require c (value p < 2) (res p))", "t", Path::new(ROOT)).err().expect("a param res");
    assert!(e.message.contains("constant"), "{e:?}");
    for claim in ["(range x -1 1 (sphere 1))", "(subset (probe 0 0 0) (sphere 1))"] {
        let e = ink::load_str(&format!("(import \"std\") (require c {claim} (accuracy 0.1))"), "t", Path::new(ROOT)).err().expect(claim);
        assert!(e.message.contains("decided exactly"), "{claim}: {e:?}");
    }
    let d = ink::load_str("(require c (value 1 < 2) (accuracy 0.1))", "t", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(d.asserts[0].accuracy, Some(0.1));
}

#[test]
fn a_density_derived_from_a_ranged_mass_keeps_its_fixed_inputs() {
    use ink::ranged::{Cmp, Comparison, Status, value_span};
    let mut v = default_view(doc("(param scale-factor 2) (param m 4g (tol -1g 1g))
         (body b (shape (box 10 10 10)) (attr mass (* scale-factor m)))
         (def rho (attr-of b density))"));
    let rho = def_field(&v, "rho");
    v.want(&[rho]).unwrap();
    v.set_param_spans(&v.declared_spans().unwrap()).unwrap();
    let tape = Tape::new(&v.doc.g, rho);
    let mut opts = v.proof_options(None, 0.0);
    opts.boxes = 1;
    let r = value_span(&tape, &v.ctx, [0.; 3], Comparison::exact(Cmp::Lt, 0.007), &opts);
    assert!(r.status == Status::Disproven && r.witness_bounds.is_some_and(|b| b.contains(0.008)), "{r:?}");
    assert_eq!(ink::scope::read_params(&tape, &v.ctx), [v.doc.param_index("m").unwrap() as u32]);
}

#[test]
fn a_loose_root_does_not_make_a_finite_direction_unbounded() {
    use ink::ranged::{Cmp, Comparison, Status, value_span};
    // h = (p - 0.3)^2 + 0.001. Its interval crosses zero until p is subdivided.
    let v = toleranced(
        "(def p (ranged 0 1))
         (def xx (- p 0.9))
         (def h (+ (- (* p p) (* 0.6 p)) 0.091))
         (def yy (/ 0.0001 h))
         (def f (+ (square xx) (square yy)))
         (def dir (unit (vec xx yy)))
         (require len (value (nth dir 0) < 2))",
    )
    .unwrap();
    let tape = Tape::new(&v.doc.g, def_field(&v, "f"));
    let r = value_span(&tape, &v.ctx, [0.0; 3], Comparison::exact(Cmp::Gt, 0.0), &v.proof_options(None, 0.0));
    assert!(r.status == Status::Proven && r.range.0 > 0.0 && r.range.1.is_finite(), "{r:?}");
}

#[test]
fn a_value_with_tangent_poles_reaches_an_undecided_piece() {
    use ink::lang::Cmp;
    use ink::ranged::{Comparison, Status, value_span};
    let mut v = view("(t-span 0 10s) (def u (/ t 1s)) (def wild (abs (- (+ (tan u) (tan u)) (* 2 (tan u)))))");
    v.ctx.t_span = Some((0.0, 10.0));
    let tape = Tape::new(&v.doc.g, def_field(&v, "wild"));
    let r = value_span(&tape, &v.ctx, [0.0; 3], Comparison::exact(Cmp::Lt, 1e-9), &v.proof_options(None, 0.0));
    assert!(r.status == Status::Unknown && r.ended == Some(ink::query::Ended::Finest) && r.pieces < 100_000, "{r:?}");
}

#[test]
fn value_span_1d_proves_periodic_bound_and_catches_narrow_dip_for_t_and_param() {
    use ink::lang::Cmp;
    use ink::ranged::{Comparison, Status, value_span};

    // Positive control on 1D `t_span` and 1D `p_span`: periodic identity stays within 1e-6.
    let src_t = "(t-span 0 12s) (def th (* 1.5 (/ t 1s))) (def slip (* (/ 2 pi) (sin (* 10 (- (atan2 (sin th) (cos th)) th))))) (def margin (- 1e-6 (abs slip)))";
    let mut vt = view(src_t);
    vt.ctx.t_span = Some((0.0, 12.0));
    let r_t = value_span(&Tape::new(&vt.doc.g, def_field(&vt, "margin")), &vt.ctx, [0.0; 3], Comparison::exact(Cmp::Ge, 0.0), &vt.proof_options(None, 0.0));
    assert_eq!(r_t.status, Status::Proven, "periodic 1D t_span identity must prove: {r_t:?}");

    let vp =
        ranged_view("(param p 0) (def th (* 1.5 p)) (def slip (* (/ 2 pi) (sin (* 10 (- (atan2 (sin th) (cos th)) th))))) (def margin (- 1e-6 (abs slip)))", &[("p", 0.0, 12.0)]);
    let r_p = value_span(&Tape::new(&vp.doc.g, def_field(&vp, "margin")), &vp.ctx, [0.0; 3], Comparison::exact(Cmp::Ge, 0.0), &vp.proof_options(None, 0.0));
    assert_eq!(r_p.status, Status::Proven, "periodic 1D p_span identity must prove: {r_p:?}");

    // Negative control: positive everywhere except a narrow 0.01-wide dip around 5.37
    // (strictly between endpoints and midpoint). Both t_span and p_span MUST disprove it!
    let mut vt_dip = view("(t-span 0 12s) (def u (/ t 1s)) (def f (- 0.001 (* 0.003 (exp (neg (square (/ (- u 5.37) 0.005)))))))");
    vt_dip.ctx.t_span = Some((0.0, 12.0));
    let r_td = value_span(&Tape::new(&vt_dip.doc.g, def_field(&vt_dip, "f")), &vt_dip.ctx, [0.0; 3], Comparison::exact(Cmp::Ge, 0.0), &vt_dip.proof_options(None, 0.0));
    assert_eq!(r_td.status, Status::Disproven, "narrow dip in 1D t_span must disprove: {r_td:?}");
    let (at_t, val_t) = r_td.witness.as_ref().expect("witness");
    assert!((at_t.t - 5.37).abs() < 0.02 && *val_t < 0.0, "witness must localize dip: {r_td:?}");

    let vp_dip = ranged_view("(param p 0) (def f (- 0.001 (* 0.003 (exp (neg (square (/ (- p 5.37) 0.005)))))))", &[("p", 0.0, 12.0)]);
    let r_pd = value_span(&Tape::new(&vp_dip.doc.g, def_field(&vp_dip, "f")), &vp_dip.ctx, [0.0; 3], Comparison::exact(Cmp::Ge, 0.0), &vp_dip.proof_options(None, 0.0));
    assert_eq!(r_pd.status, Status::Disproven, "narrow dip in 1D p_span must disprove: {r_pd:?}");
    let (at_p, val_p) = r_pd.witness.as_ref().expect("witness");
    assert!((at_p.params[0].1 - 5.37).abs() < 0.02 && *val_p < 0.0, "witness must localize dip: {r_pd:?}");
}

#[test]
fn value_span_1d_reports_the_first_chunks_witness_however_threads_race() {
    use ink::lang::Cmp;
    use ink::ranged::{Comparison, Status, value_span};

    // Broken past t = 0.8, where a chunk finds its witness at its first piece, and at a dip 2e-14 wide
    // around t = 0.1, which takes its chunk some 80 pieces to reach. A chunk cut short by a later one's
    // witness would report t > 0.8 on some runs and t = 0.1 on others; the first chunk's is reported.
    let mut v = view("(t-span 0 1s) (def u (/ t 1s)) (def f (min (- 0.8 u) (- (* 1000 (abs (- u 0.1))) 1e-11)))");
    v.ctx.t_span = Some((0.0, 1.0));
    let tape = Tape::new(&v.doc.g, def_field(&v, "f"));
    let first = value_span(&tape, &v.ctx, [0.0; 3], Comparison::exact(Cmp::Ge, 0.0), &v.proof_options(None, 0.0));
    let (at, value) = first.witness.clone().expect("a witness");
    assert!(first.status == Status::Disproven && (at.t - 0.1).abs() < 1e-13 && value < 0.0, "{first:?}");
    for _ in 0..16 {
        let again = value_span(&tape, &v.ctx, [0.0; 3], Comparison::exact(Cmp::Ge, 0.0), &v.proof_options(None, 0.0));
        assert_eq!((&again.witness, again.pieces), (&first.witness, first.pieces), "{again:?}");
    }
}
