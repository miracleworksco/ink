use super::*;

#[test]
fn a_proven_clearance_guarantees_its_distance() {
    use ink::claims::Status;
    let gaps = [0.04, 0.06, 0.095, 0.2];
    let src: String = gaps.iter().enumerate().map(|(k, g)| format!("(require gap{k} (clearance (box 10 10 10) (move (box 10 10 10) (+ 10 {g}) 0 0) 0.09))\n")).collect();
    let c = run_claims(&format!(
        "{src}(fn quad (r) (polygon (vec (vec (neg r) (neg r)) (vec r (neg r)) (vec r r) (vec (neg r) r))))
         (def a (extrude-z (quad 1) -1 1))
         (def b (move (extrude-z (quad 0.5) -0.5 0.5) 1.51 0 0))
         (require clear (clearance a b 0.005) (accuracy 0.001))
         (require vague (clearance a b 0.005))"
    ));
    let got: Vec<Status> = c.iter().map(|(_, c)| c.status).collect();
    assert!(got[0] == Status::Fails && got[1] == Status::Fails, "{c:?}");
    assert!(matches!(got[2], Status::Holds | Status::Unknown) && got[3] == Status::Holds, "{c:?}");
    assert!(got[4] == Status::Holds && c[4].1.accuracy == Some(0.001), "{c:?}");
    assert!(got[5] == Status::Holds && c[5].1.accuracy == Some(0.05) && c[5].1.note.is_none(), "{c:?}");
}

#[test]
fn drafted_faces_close_together_clear_by_their_planes() {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    let src = "(import \"std\")
        (def boss (max (polygon (vec (vec -5 -5) (vec 5 -5) (vec 5 5) (vec -5 5)) 2 0 10) (slab-z 0 10)))
        (def pocket (max (polygon (vec (vec -5.05 -5.05) (vec 5.05 -5.05) (vec 5.05 5.05) (vec -5.05 5.05)) 2 0 10) (slab-z -0.1 11)))
        (def cup (subtract (max (polygon (vec (vec -10 -10) (vec 10 -10) (vec 10 10) (vec -10 10))) (slab-z -2 10)) pocket))
        (def block (max (neg (polygon (vec (vec -5.05 -5.05) (vec 5.05 -5.05) (vec 5.05 5.05) (vec -5.05 5.05)) 2 0 10)) (- 3 x) (- x 9) (- (abs y) 3) (slab-z 0.5 9.5)))
        (body b (shape boss))
        (body c (shape cup))
        (body d (shape block))
        (require pocket (clearance boss cup 0.04) (accuracy 0.002))
        (require face (clearance boss block 0.04) (accuracy 0.002))";
    let mut v = view(src);
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let res = |a: &ink::claims::AssertResult| match &a.check.evidence {
        Evidence::ClearanceSearch { res, .. } => *res,
        e => panic!("{}: {e:?}", a.name),
    };
    assert!(r.asserts.iter().all(|a| a.check.status == Status::Holds), "{:?}", r.asserts.iter().map(|a| (&a.name, a.check.status)).collect::<Vec<_>>());
    assert!(res(&r.asserts[1]) >= 0.1, "the one face at cells of {}", res(&r.asserts[1]));
}

#[test]
fn an_overlap_within_the_accuracy_is_not_disproven() {
    use ink::claims::Status;
    let c = run_claims(
        "(def a (box 10 10 10))
         (require shallow (overlaps a (move (box 10 10 10) 9.96 0 0)))
         (require face (overlaps a (move (box 10 10 10) 10 0 0)))
         (require deep (overlaps a (move (box 10 10 10) 9.8 0 0)))
         (require apart (overlaps a (move (box 10 10 10) 10.2 0 0)))",
    );
    let got: Vec<Status> = c.iter().map(|(_, c)| c.status).collect();
    assert_eq!(got, [Status::Unknown, Status::Fails, Status::Holds, Status::Fails], "{c:?}");
}

#[test]
fn a_round_clash_can_hold_the_accuracy_ball_without_holding_its_cube() {
    use ink::claims::{Evidence, Status};
    use ink::query::Verdict;
    // The pin admits a radius 0.05 ball, but the corners of the overlap
    // cube would need a radius of at least sqrt(2) * 0.05.
    let c = run_claims(
        "(def pin (cylinder-z 0.065 0.4))
         (def stock (box 1 1 1))
         (require apart (disjoint pin stock) (accuracy 0.05))
         (require joined (overlaps pin stock) (accuracy 0.05))
         (require thin (disjoint (cylinder-z 0.049 0.4) stock) (accuracy 0.05))",
    );
    assert_eq!(c[0].1.status, Status::Fails, "{c:?}");
    let Evidence::Empty(p) = &c[0].1.evidence else { panic!("{c:?}") };
    let Verdict::Disproven { witness: [x, y, z], .. } = p.verdict else { panic!("{p:?}") };
    assert!(x.hypot(y) + 0.05 < 0.065 && z.abs() + 0.05 < 0.2, "{p:?}");
    assert_eq!(c[1].1.status, Status::Unknown, "{c:?}");
    assert_ne!(c[2].1.status, Status::Fails, "{c:?}");
}

#[test]
fn a_round_clash_between_samples_has_a_checked_centre() {
    use ink::claims::{Evidence, Status};
    use ink::query::Verdict;
    // The centre of the bounds lies in the gap. Within either pin
    // the ball's centre must be less than 0.005 mm from the axis.
    let c = run_claims(
        "(fn pins (r) (min (move (cylinder-z r 0.4) -0.25 0 0) (move (cylinder-z r 0.4) 0.25 0 0)))
         (def stock (box 2 2 2))
         (require apart (disjoint (pins 0.055) stock) (accuracy 0.05))
         (require thin (disjoint (pins 0.049) stock) (accuracy 0.05))",
    );
    assert_eq!(c[0].1.status, Status::Fails, "{c:?}");
    let Evidence::Empty(p) = &c[0].1.evidence else { panic!("{c:?}") };
    let Verdict::Disproven { witness: [x, y, z], .. } = p.verdict else { panic!("{p:?}") };
    assert!((x.abs() - 0.25).hypot(y) + 0.05 < 0.055 && z.abs() + 0.05 < 0.2, "{p:?}");
    assert_ne!(c[1].1.status, Status::Fails, "{c:?}");
}

#[test]
fn a_clash_must_retain_its_depth_across_the_shape_allowance() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let mut v = view(
        "(import \"std\") (param r 0.057)
         (require apart (disjoint (cylinder-z r 0.4) (box 1 1 1)) (accuracy 0.05))",
    );
    // The centre stays inside for the whole band, but the radius ranges
    // from 0.049 to 0.065. Only the larger pin holds the accuracy ball.
    let k = v.doc.param_index("r").unwrap();
    v.doc.allowances.push((k, 0.008));
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    assert_eq!(r.asserts[0].check.status, Status::Unknown, "{r:?}");
}

#[test]
fn a_clearance_of_nothing_is_disjointness() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let src = "(import \"std\")
(def a (box 20 20 4))
(require touching (clearance a (move (box 20 20 4) 0 0 4) 0))
(require overlapping (clearance a (move (box 20 20 4) 0 0 3.7) 0))";
    let mut v = view(src);
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    assert_eq!(r.asserts[0].check.status, Status::Holds, "{r:?}");
    assert_eq!(r.asserts[0].check.accuracy, Some(0.05), "{r:?}");
    assert_eq!(r.asserts[1].check.status, Status::Fails, "{r:?}");
}

#[test]
fn a_clearance_refines_the_way_round_that_decides() {
    use ink::query::{Verdict, Way, clearance};
    use std::sync::Arc;
    let src = "(def outline (rounded-rect-2d 16 12 3))
(def box (subtract (extrude-z outline 0 10) (extrude-z (- outline -2) 2 11)))
(def lid (subtract (extrude-z (- outline 2.3) 6 12) (extrude-z (- outline 0.3) 5 10)))
(def skirt (max lid (- z 9.8)))";
    let (d, _) = field(src, "box");
    let tape = |n: &str| {
        let Value::Field(f, _) = d.def(n).unwrap().clone() else { panic!() };
        Arc::new(Tape::new(&d.g, f))
    };
    let (bx, sk) = (tape("box"), tape("skirt"));
    let covers_skirt = |swapped| Way { grown: bx.clone(), covered: sk.clone(), lo: [-8.3, -6.3, 6.0], hi: [8.3, 6.3, 9.8], swapped };
    let covers_box = |swapped| Way { grown: sk.clone(), covered: bx.clone(), lo: [-8.0, -6.0, 5.6], hi: [8.0, 6.0, 10.0], swapped };
    for ways in [[covers_skirt(false), covers_box(true)], [covers_box(false), covers_skirt(true)]] {
        let (v, _, h) = clearance(&ways, &CTX, 0.28, 1e-3, ink::query::BOXES);
        assert!(matches!(v, Verdict::Proven) && h < 0.02, "{v:?} at {h}");
        let (v, pair, _) = clearance(&ways, &CTX, 0.31, 1e-3, ink::query::BOXES);
        assert!(matches!(v, Verdict::Disproven { .. }) && pair.is_some(), "{v:?}");
    }
}

#[test]
fn micron_gaps_prove_with_coarse_cells() {
    use ink::query::Verdict;
    use std::sync::Arc;
    let tape = |shaft: f64| {
        let src = format!("(def pair (max (subtract (cylinder-z 15 20) (cylinder-z 10 30)) (cylinder-z {shaft} 10)))");
        let (_d, t) = field(&src, "pair");
        Arc::new(t)
    };
    let (lo, hi) = ([-11.0, -11.0, -6.0], [11.0, 11.0, 6.0]);
    assert!(matches!(empty_at(&tape(9.995), &CTX, lo, hi, Some(0.1)).0, Verdict::Proven));
    assert!(matches!(empty_at(&tape(10.001), &CTX, lo, hi, Some(0.1)).0, Verdict::Disproven { .. }));
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to sweeps")]
fn varying_sweeps() {
    let path = "(def straight (vec (vec 0 0 0) (vec 0 0 10) (vec 0 0 20) (vec 0 0 40)))";
    let frustum = PI * 40.0 * (16.0 + 8.0 + 4.0) / 3.0;
    let v = volume(&format!("{path}\n(body b (shape (sweep-varying (lambda (s) (circle-2d (mix 4 2 s))) straight (vec 1 0 0))))"), 0.1);
    assert!((v - frustum).abs() < 0.002 * frustum, "frustum {v} vs {frustum}");
    let twisted = |s: &str| format!("{path}\n(body b (shape (sweep-varying (lambda (s) {s}) straight (vec 1 0 0))))");
    let v = volume(&twisted("(max (circle-2d 6) (rotate-z (rect-2d 10 2) (* 90 s)))"), 0.1);
    assert!((v - 800.0).abs() < 0.002 * 800.0, "twisted bar {v}");
    let v = volume(&twisted("(rotate-z (rect-2d 10 2) (* 90 s))"), 0.1);
    assert!((v - 800.0).abs() < 0.002 * 800.0, "twisted bar alone {v}");
}

#[test]
fn drafted_rims_are_not_thin() {
    let (_d, t) = field(
        "(def ta (tan (deg->rad 2)))
         (def outer (* (cos (deg->rad 2)) (max (- (abs x) 40 (* ta (- z 30))) (- (abs y) 30 (* ta (- z 30))))))
         (def cup (max (max outer (neg z) (- z 30)) (neg (max (+ outer 2) (- 2 z)))))",
        "cup",
    );
    let t = std::sync::Arc::new(t);
    let (_, min) = ink::feature::thickness(&t, &CTX, [-42.0, -32.0, -1.0], [42.0, 32.0, 31.0], 128.0).unwrap().expect("a wall");
    assert!(min > 1.9, "thinnest {min}");
}

#[test]
fn promises_never_outlive_the_field_they_were_made_for() {
    use ink::query::Verdict;
    use ink::tape::Op;
    use std::sync::Arc;
    let promises = |src: &str, name: &str| {
        let (_d, t) = field(src, name);
        t.code.iter().filter(|i| matches!(i.op, Op::Lipschitz)).count()
    };
    let kept = |with: &str, without: &str| promises(with, "f") > promises(without, "f");
    assert!(kept("(def f (move (lipschitz 1 (- x 1)) 3 0 0))", "(def f (move (- x 1) 3 0 0))"));
    let src = "(def slab (max (warp (lipschitz 1 (- (abs (- x (* 5 (/ t 1s)))) 1)) x y z (* -0.2 x)) (box 100 20 20)))
(def ball (move (sphere 0.1) 2.2 0 0))";
    assert!(!kept(&src.replace("(def slab", "(def f"), &src.replace("(def slab", "(def f").replace("(lipschitz 1 ", "(+ 0 ")));
    assert!(kept("(def f (warp (lipschitz 1 (- (abs (- x (* 5 (/ t 1s)))) 1)) x y z (* 2 (/ t 1s))))", "(def f (warp (- (abs (- x (* 5 (/ t 1s)))) 1) x y z (* 2 (/ t 1s))))"));
    let (d, _) = field(src, "slab");
    let tape = |n: &str| {
        let Value::Field(f, _) = d.def(n).unwrap().clone() else { panic!() };
        Arc::new(Tape::new(&d.g, f))
    };
    let (lo, hi) = ([-6.0, -11.0, -11.0], [6.0, 11.0, 11.0]);
    assert!(!matches!(clearance_of(&tape("slab"), &tape("ball"), &CTX, 1.9, lo, hi, 0.02).0, Verdict::Proven));
}

#[test]
fn bounds_never_claim_a_box_the_domain_cut() {
    let d = ink::load_str("(import \"std\")\n(def b (bounds (box 2000 10 10)))\n(def bx (nth (nth b 1) 0))\n", "t", Path::new(ROOT)).unwrap();
    let Some(ink::lang::Value::Field(bx, _)) = d.def("bx") else { panic!("no bx") };
    let bx = d.g.as_const(*bx).unwrap();
    assert!((1000.0..1000.0 + 2.0 * 2000.0 / 256.0).contains(&bx), "{bx}");
    let e = ink::load_str("(import \"std\")\n(def b (bounds (max x (sphere 1e5))))\n(def c (bounds x))\n", "t", Path::new(ROOT)).err().expect("bounds of a half-space");
    assert!(format!("{e:?}").contains("not proven bounded") && format!("{e:?}").contains("line: 3"), "{e:?}");
}

#[test]
fn promised_threads_prove_clearance_across_their_cut() {
    use ink::query::Verdict;
    use std::sync::Arc;
    let src = "(def th (rotate-z (thread-iso 3 0.5) 7))
(def pair (max th (neg (- th 0.04)) (slab-z -0.25 0.25)))";
    let (_d, t) = field(src, "pair");
    let (lo, hi) = ([-1.6, -1.6, -0.3], [1.6, 1.6, 0.3]);
    let (v, _) = empty_at(&Arc::new(t), &CTX, lo, hi, Some(0.02));
    assert!(matches!(v, Verdict::Proven), "{v:?}");
}

#[test]
fn coarse_threads_make_no_promise() {
    use ink::interval::I;
    let promised = |t: &Tape| t.ssa.iter().any(|i| matches!(i.op, ink::tape::Op::Lipschitz));
    let (_d, t) = field("(def f (rotate-z (thread-iso 1 1) 40))", "f");
    let b = [I::new(-1e-8, 9.9e-7), I::new(-1e-8, 9.9e-7), I::new(-5e-7, 5e-7)];
    let q = eval_point(&t, &CTX, [-5e-9, -5e-9, 0.0]);
    assert!(q < -0.29, "{q}");
    assert!(eval_point(&t, &CTX, [4.9e-7, 4.9e-7, 0.0]) > 0.04);
    let lo = ink::centred::centred_lower_max(&[(&t, 0.0)], &CTX, b).unwrap();
    assert!(lo <= q, "lower bound {lo} above f = {q}");
    assert!(!promised(&t));
    assert!(promised(&field("(def f (thread-iso 3 0.5))", "f").1));
}

#[test]
fn std_promises_hold_for_fixed_sizes_only() {
    let promised = |src: &str| field(src, "f").1.ssa.iter().any(|i| matches!(i.op, ink::tape::Op::Lipschitz));
    let w = "(+ 2 (sin (* 10 x)))";
    for site in [
        "(sphere R)",
        "(box (* 6 R) 2 2)",
        "(cylinder-z R 2)",
        "(torus-z 3 R)",
        "(capsule-z 2 R)",
        "(circle-2d R)",
        "(rect-2d (* 6 R) 2)",
        "(thread-iso (+ 8 R) 1)",
        "(sweep-varying (lambda (s) (circle-2d R)) (vec (vec 0 0 0) (vec 0 0 1)) (vec 1 0 0))",
        "(gyroid R)",
    ] {
        assert!(promised(&format!("(def f {})", site.replace('R', "2"))), "{site} fixed");
        assert!(!promised(&format!("(def f {})", site.replace('R', w))), "{site} spatial");
    }
    assert!(!promised("(def f (sweep-varying (lambda (s) (circle-2d (mix 1 11 s))) (vec (vec 0 0 0) (vec 0 0 1)) (vec 1 0 0)))"));
    assert!(promised("(param r 2) (def f (sphere (+ r (/ t 1s))))"));
    assert!(!promised(&format!("(fn g (r) ((lambda () (lipschitz 1 (- (len3 x y z) r))))) (def f (g {w}))")));
    assert!(!promised("(def f (half-space 1 2 3 4))"));
}

#[test]
fn lattices_are_divided_by_their_greatest_gradient() {
    let p = 7.0;
    let mut pts: Vec<[f64; 3]> = (0..20_000)
        .map(|i| {
            let f = |k: usize| ((i as f64 + 0.5) * [0.618_033_988_7, 0.414_213_562_4, 0.732_050_807_6][k]).fract() * p;
            [f(0), f(1), f(2)]
        })
        .collect();
    pts.extend([[0.75 * p, 0.25 * p, 0.25 * p]]);
    {
        let name = "gyroid";
        let (_d, t) = field(&format!("(def f ({name} {p}))"), "f");
        let g = ink::eval::eval_grads(&t, &Ctx::new(0.0, vec![]), &pts);
        let most = g.iter().map(|g| (g[1] * g[1] + g[2] * g[2] + g[3] * g[3]).sqrt()).fold(0.0, f64::max);
        assert!((1.0 - 1e-12..=1.0 + 1e-12).contains(&most), "{name}: greatest sampled gradient {most}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to std's lattices or to integrals")]
fn graded_lattices_take_the_density_asked() {
    for (name, rho) in [("gyroid", 0.2), ("gyroid", 0.6)] {
        let src = format!("(body b (shape (lattice-fill (box 20 20 20) ({name} 10) ({name}-thickness {rho} 10))))");
        let got = volume(&src, 0.1) / 8000.0;
        assert!((got - rho).abs() < 0.002, "{name} at {rho}: {got}");
    }
}

#[test]
fn false_promises_no_longer_prove_clearances() {
    use ink::claims::Status::*;
    let got = assert_statuses(
        "(import \"std\")
         (def pts (vec (vec 0 0 0) (vec 0 0 1)))
         (require spatial-radius (clearance (sphere (+ 10 (* 9 (sin x)))) (* 100 (move (sphere 0.01) -1.5 0 0)) 0.3))
         (require fixed-radius (clearance (sphere 10) (move (sphere 1) 12 0 0) 0.9))
         (require taper (clearance (sweep-varying (lambda (s) (circle-2d (mix 1 11 s))) pts (vec 1 0 0)) (* 100 (move (sphere 0.001) 5 0 0.3)) 0.2))
         (require straight (clearance (sweep-varying (lambda (s) (circle-2d 4)) pts (vec 1 0 0)) (move (sphere 0.5) 5.5 0 0.5) 0.9))
         (require half-space (clearance (half-space 1 0 0 0) (move (sphere 0.01) 1 0 0) 0.9))",
        Some(0.01),
    );
    let got: Vec<(&str, ink::claims::Status)> = got.iter().map(|(n, c)| (n.as_str(), c.status)).collect();
    assert_eq!(got, vec![("spatial-radius", Fails), ("fixed-radius", Holds), ("taper", Fails), ("straight", Holds), ("half-space", Holds),]);
    let got = assert_statuses("(import \"std\") (require underflow (clearance (half-space 2.7e-162 0 0 0) (move (sphere 0.01) 1 0 0) 1.1))", Some(0.01));
    assert!(got.len() == 1 && matches!(got[0].1.evidence, ink::claims::Evidence::Outside(_)), "{got:?}");
}

#[test]
fn std_primitives_hold_over_their_domains() {
    let at = |src: &str, ps: &[[f64; 3]]| {
        let (_d, t) = field(src, "f");
        ps.iter().map(|&p| eval_point(&t, &CTX, p)).collect::<Vec<_>>()
    };
    let bump = "(fn sec (s) (circle-2d (+ 1 (* 10 (exp (neg (square (* 160 (- s 0.03125)))))))))";
    let swept = at(&format!("{bump} (def f (sweep-varying sec (vec (vec 0 0 0) (vec 0 0 100)) (vec 1 0 0)))"), &[[5.0, 0.0, 3.125], [10.9, 0.0, 3.125], [11.1, 0.0, 3.125]]);
    let reference = at(&format!("{bump} (def f (max (sec (/ z 100)) (slab-z 0 100)))"), &[[5.0, 0.0, 3.125], [10.9, 0.0, 3.125], [11.1, 0.0, 3.125]]);
    assert_eq!(swept, reference);
    assert!(reference[1] < 0.0 && reference[2] > 0.0, "{reference:?}");
    assert_eq!(at("(def f (scale (sphere 1) -2))", &[[0.0, 0.0, 0.0], [3.0, 0.0, 0.0], [0.0, -1.5, 0.0]]), [-2.0, 1.0, -0.5]);
    assert_eq!(at("(def f (capsule-z -2 1))", &[[0.0, 0.0, 0.0], [0.0, 0.0, -2.0], [0.0, 0.0, 1.0], [0.0, 0.0, -3.5], [2.0, 0.0, -1.0]]), [-1.0, -1.0, 0.0, 0.5, 1.0]);
    let (_d, pipe) = field("(def f (pipe (vec (vec 1 2 3) (vec 7 -1 5)) 2 1))", "f");
    let (_d, exact) = field("(def f (place (extrude-z (shell (circle-2d 1.5) 1) 0 7) (nth (path-frames (vec (vec 1 2 3) (vec 7 -1 5)) (vec 0 0 1)) 0)))", "f");
    let mut r = Lcg(7);
    for _ in 0..500 {
        let p = [r.range(-3.0, 11.0), r.range(-5.0, 6.0), r.range(-1.0, 9.0)];
        let (a, b) = (eval_point(&pipe, &CTX, p), eval_point(&exact, &CTX, p));
        assert!((a - b).abs() < 1e-9, "at {p:?}: {a} vs {b}");
    }
}

#[test]
fn coincident_faces_both_form_surface() {
    let src = "(def rail (max (tag bottom (neg z)) (tag section (warp (extrude-z (move (rect-2d 12 8) 0 4 0) 0 300) y z x))))";
    let (d, t) = field(src, "rail");
    let names = |ids: &[u32]| -> Vec<String> {
        let mut v: Vec<String> = ids.iter().map(|&i| d.g.tag_names[i as usize].clone()).collect();
        v.sort();
        v
    };
    let p = [150.0, 0.0, 2.220446049250313e-16];
    assert_eq!(eval_point(&t, &CTX, p), 0.0);
    assert_eq!(names(&ink::eval::provenance(&t, &CTX, p)), vec!["rail", "section"]);
    let t = std::sync::Arc::new(t);
    let formed = ink::feature::surface_names(&t, &CTX, [-1.0, -7.0, -1.0], [301.0, 7.0, 9.0], 128.0).0;
    assert_eq!(names(&formed), vec!["bottom", "rail", "section"]);
}

#[test]
fn thin_faces_form_surface() {
    let src = "(import \"std\")\n\
        (body sheet (shape (max (tag outline (rect-2d 350 350)) (tag faces (slab-z 0 0.5)))))\n\
        (body capped (shape (min (tag plate (box 40 40 4)) (tag buried (sphere 1)))))\n";
    let d = ink::load_str(src, "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let hidden = |body: &str, lo: [f64; 3], hi: [f64; 3]| -> Vec<String> {
        let shape = d.body(body).unwrap().shape;
        let t = std::sync::Arc::new(Tape::new(&d.g, shape));
        let formed = ink::feature::surface_names(&t, &CTX, lo, hi, 128.0).0;
        d.named_parts(body, shape).into_iter().filter(|t| !formed.contains(t)).map(|i| d.g.tag_names[i as usize].clone()).collect()
    };
    assert!(hidden("sheet", [-175.0, -175.0, 0.0], [175.0, 175.0, 0.5]).is_empty());
    assert_eq!(hidden("capped", [-20.0, -20.0, -2.0], [20.0, 20.0, 2.0]), vec!["buried"]);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to surface_names (check's unseen-name warning) or to tie slopes")]
fn edge_only_and_weighted_out_names_are_unseen() {
    let scales = ["1", "1e-9", "1e9"];
    for kb in scales {
        for kc in scales {
            let src = format!(
                "(import \"std\")\n\
                (body edged (shape (max (tag block (* {kb} (box 10 10 10))) (tag cut (* {kc} (- (+ x z) 10))))))\n\
                (body weighed (shape (let ((h (clamp (- x 50) 0 1))) (+ (* (- 1 h) (tag cube (* {kb} (box 10 10 10)))) (* h (tag ghost (* {kc} (sphere 3))))))))\n"
            );
            let d = ink::load_str(&src, "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
            for (body, unseen) in [("edged", "cut"), ("weighed", "ghost")] {
                let shape = d.body(body).unwrap().shape;
                let t = std::sync::Arc::new(Tape::new(&d.g, shape));
                let (formed, maybe) = ink::feature::surface_names(&t, &CTX, [-5.0; 3], [5.0; 3], 128.0);
                let maybe: Vec<u32> = maybe.iter().map(|u| u.0).collect();
                let names = |v: Vec<u32>| -> Vec<String> { d.named_parts(body, shape).into_iter().filter(|t| v.contains(t)).map(|i| d.g.tag_names[i as usize].clone()).collect() };
                assert_eq!(names(maybe), vec![unseen], "{body}, its sides scaled by {kb} and {kc}");
                assert_eq!(names(formed).len(), 1, "{body}, its sides scaled by {kb} and {kc}: the box is seen");
            }
        }
    }
}

#[test]
fn an_unseen_name_says_in_how_many_cells_it_was_sought() {
    let src = "(import \"std\")\n(body edged (shape (max (tag block (box 10 2 10)) (tag cut (- (+ x z) 10)))))\n";
    let d = ink::load_str(src, "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let shape = d.body("edged").unwrap().shape;
    let t = std::sync::Arc::new(Tape::new(&d.g, shape));
    let (_, unseen) = ink::feature::surface_names(&t, &CTX, [-5.0, -1.0, -5.0], [5.0, 1.0, 5.0], 128.0);
    let &(_, on, finer) = unseen.first().expect("cut is unseen");
    assert!(on > 64 && finer == 64, "on a path in {on} cells, sought finer in {finer}");
}

#[test]
fn an_unseen_names_count_includes_cells_picked_for_others() {
    let src = "(import \"std\")\n(body solid (shape (max (tag block (box 10 10 10)) (tag group (max (tag a (- (+ x z) 10)) (tag b (- (+ x y) 10)))))))\n";
    let d = ink::load_str(src, "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let shape = d.body("solid").unwrap().shape;
    let t = std::sync::Arc::new(Tape::new(&d.g, shape));
    let (_, unseen) = ink::feature::surface_names(&t, &CTX, [-5.0, -5.0, -5.0], [5.0, 5.0, 5.0], 128.0);
    let group = d.g.tag_names.iter().position(|n| n == "group").unwrap() as u32;
    let &(_, _, finer) = unseen.iter().find(|u| u.0 == group).expect("group is unseen");
    let parts: usize = unseen.iter().filter(|u| u.0 != group).map(|u| u.2).max().unwrap_or(0);
    assert!(finer > 64 && finer >= parts, "group sought finer in {finer}, its parts in up to {parts}");
}

#[test]
fn hidden_constructions_stop_at_other_bodies() {
    let src = "(import \"std\")\n\
        (body block (shape (box 30 30 4)))\n\
        (body cutter (shape (min (tag case (box 10 10 10)) (tag lug (move (sphere 1) 20 0 0)))))\n\
        (body gauge (shape (move (cylinder-z 1 10) 40 0 0)))\n\
        (body fitted (shape (subtract (shape-of block) (min (shape-of cutter) (shape-of gauge) (tag hole (move (cylinder-z 1 10) 0 40 0))))))\n";
    let d = ink::load_str(src, "test", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let hidden = |body: &str| -> Vec<String> {
        let shape = d.body(body).unwrap().shape;
        let t = std::sync::Arc::new(Tape::new(&d.g, shape));
        let formed = ink::feature::surface_names(&t, &CTX, [-16.0, -16.0, -6.0], [16.0, 16.0, 6.0], 128.0).0;
        let hidden = d.named_parts(body, shape).into_iter().filter(|t| !formed.contains(t));
        let mut v: Vec<String> = hidden.map(|i| d.g.tag_names[i as usize].clone()).collect();
        v.sort();
        v
    };
    assert_eq!(hidden("fitted"), vec!["gauge", "hole"]);
    assert!(hidden("cutter").is_empty());
}

#[test]
fn touching_surfaces_are_proven_to_the_models_accuracy() {
    use ink::query::{Verdict, prove_empty};
    use ink::ranged::{ProofOptions, prove};
    use std::sync::Arc;
    let (_, t) = field("(def f (max (box 2 2 2) (warp (move (box 1 1 1) 1.5 0 0) (- (+ x y) y) y z)))", "f");
    let accuracy = 100.0 * ink::lang::ACCURACY;
    let finest = accuracy / 2.0;
    let (lo, hi) = ([-50.0; 3], [50.0; 3]);
    let (_, shared) = field("(def f (max (box 2 2 2) (move (box 1 1 1) 1.5 0 0)))", "f");
    assert!(matches!(prove_empty(&Arc::new(shared), &CTX, lo, hi, None, finest, 0.0).verdict, Verdict::Proven));
    let tape = Arc::new(t);
    let floors = |p: &ink::ranged::Proof| match p.verdict {
        Verdict::Unknown { cell: Some([a, b]), .. } => [p.res, (b[1] - a[1]).min(b[2] - a[2])].map(|w| (w / finest * 1e6).round() / 1e6),
        _ => panic!("touching faces stay undecided asked exactly: {p:?}"),
    };
    let s = prove_empty(&tape, &CTX, lo, hi, None, finest, 0.0);
    assert!(floors(&s) == [1.0; 2], "lands on the floor: {s:?}");
    let opts = ProofOptions { res: None, finest, depth: 0, tol: accuracy, boxes: ink::query::BOXES };
    let p = prove(&tape, &CTX, lo, hi, &opts);
    assert!(p.verdict == Verdict::Proven && !p.exact && p.res >= finest && p.tol == accuracy, "{p:?}");
    let h0 = prove_empty(&tape, &CTX, lo, hi, None, 1000.0 * ink::lang::ACCURACY / 2.0, 0.0);
    assert_eq!(floors(&h0), [10.0; 2]);
    let (v, hr) = empty_at(&tape, &CTX, lo, hi, Some(0.75 * finest));
    assert!(matches!(v, Verdict::Unknown { .. }) && hr == 0.75 * finest, "{v:?} at {hr}");
    let (_, probe) = field("(def f (max (box 2 2 2) (warp (move (box 0.03 0.03 0.03) 1.015 0 0) (- (+ x y) y) y z)))", "f");
    let probe = Arc::new(probe);
    let s = prove_empty(&probe, &CTX, lo, hi, None, finest, 0.0);
    let start = prove_empty(&probe, &CTX, lo, hi, None, f64::INFINITY, 0.0).res;
    assert!(matches!(s.verdict, Verdict::Unknown { .. }) && s.res == start && s.res < finest, "{s:?}, start {start}");
}

#[test]
fn a_narrow_gap_around_a_whole_part_is_refined_to_the_floor() {
    use ink::ranged::{ProofOptions, prove};
    use std::sync::Arc;
    // A curve 0.005 over its own tangent: what is between them is told only where a small piece of it is as good as flat.
    let part = "(max (- z (+ 0.095 (* 6 x))) (- (* 0.1 (exp (* 60 x))) z) (- (abs x) 0.05) (- (abs y) 1) (- (abs z) 1))";
    let (lo, hi) = ([-12.0; 3], [12.0; 3]);
    let finest = ink::lang::ACCURACY / 2.0 * 24.0;
    for (shape, most) in [(part.to_string(), 64.0), (format!("(rotate-x {part} 10)"), 32.0)] {
        let (_, t) = field(&format!("(def f {shape})"), "f");
        let tape = Arc::new(t);
        let opts = ProofOptions { res: None, finest, depth: 0, tol: 0.0, boxes: ink::query::BOXES };
        let at = |threads| rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| prove(&tape, &CTX, lo, hi, &opts));
        let p = at(1);
        assert!(p.verdict == ink::query::Verdict::Proven && p.exact() && p.res > finest && p.res <= most * finest, "{shape}: {p:?}, floor {finest}");
        assert_eq!(format!("{:?}", at(4)), format!("{p:?}"));
    }
    // A turned block's four edges as near the walls round it take no small cells: three faces meet there.
    let (_, t) = field("(def f (max (rotate-z (box 14 14 20) 30) (neg (box 19.1344 19.1344 22))))", "f");
    let p = prove(&Arc::new(t), &CTX, lo, hi, &ProofOptions { res: None, finest, depth: 0, tol: 0.0, boxes: ink::query::BOXES });
    assert!(p.verdict == ink::query::Verdict::Proven && p.exact(), "{p:?}");
}

#[test]
fn face_on_a_grid_plane_keeps_its_area() {
    let (_d, t) = field("(def blk (max (- (abs x) 2) (- (abs y) 2) (- (abs (- z 1)) 1)))", "blk");
    let t = std::sync::Arc::new(t);
    let bottom = |z0: f64| -> (f64, usize) {
        let (pts, h) = ink::feature::surface(&t, &CTX, [-4.25, -3.25, z0], [3.75, 3.25, 3.0], 16.0);
        let pts: Vec<_> = pts.into_iter().filter(|p| p.1[2] < -0.9).collect();
        assert_eq!(h, 0.5);
        (pts.iter().map(|p| p.2).sum(), pts.len())
    };
    let (on, n_on) = bottom(-3.0 + 1e-14);
    let (off, n_off) = bottom(-3.2);
    assert_eq!(n_on, n_off);
    assert!(off > 12.0 && (on - off).abs() < 1e-9, "{on} on a grid plane, {off} off it");
    use ink::feature::plane_area_in_cell as area;
    use ink::v3::{scale, unit};
    let (c, z) = ([0.0; 3], [0.0, 0.0, 1.0]);
    assert!((area(c, 2.0, c, z) - 4.0).abs() < 1e-12);
    assert!((area(c, 2.0, c, unit([1.0, 1.0, 0.0])) - 4.0 * 2f64.sqrt()).abs() < 1e-12);
    assert!((area(c, 2.0, scale([1.0; 3], 2.5 / 3.0), unit([1.0; 3])) - 3f64.sqrt() / 8.0).abs() < 1e-12);
    assert!((area(c, 2.0, [0.0, 0.0, -1.0], z) - 4.0).abs() < 1e-6);
    assert!((area(c, 2.0, [0.0, 0.0, -1.0 - 1e-14], z) - 4.0).abs() < 1e-6);
    assert_eq!(area(c, 2.0, [0.0, 0.0, -1.1], z), 0.0);
}

#[test]
fn clearance_bounds_round_outward_at_any_scale() {
    use ink::query::Verdict;
    use std::sync::Arc;
    let r = 2f64.powi(-600);
    let src = format!(
        "(def a (- x {q}))
(def b (max (max (- (abs (- x {h})) {h}) (- (abs (- y {h})) {h})) (- (abs (- z {h})) {h})))",
        q = r / 4.0,
        h = r / 2.0
    );
    let (d, _) = field(&src, "a");
    let tape = |n: &str| {
        let Value::Field(f, _) = d.def(n).unwrap().clone() else { panic!() };
        Arc::new(Tape::new(&d.g, f))
    };
    match clearance_of(&tape("a"), &tape("b"), &CTX, r / 16.0, [0.0; 3], [r; 3], r) {
        (Verdict::Disproven { value, .. }, Some(_)) => assert!(value < r / 16.0, "{value}"),
        v => panic!("they overlap: {v:?}"),
    }
}

#[test]
fn clearance_over_ranged_params_grows_its_boxes_outward() {
    use ink::eval::ParamSpans;
    use ink::query::Verdict;
    use std::sync::Arc;
    let cases = [
        (
            "(def a (select (- (- x 18014398509481984) 0.0625) 1 -1)) (def b (max (+ (- x 18014398509481984) 0.03125) (- (- 18014398509481984 x) p) (neg y) (- y 2) (neg z) (- z 2)))",
            (0.125, 0.25),
            0.25,
            [18014398509481984.0 - 2.0, 0.0, 0.0],
            [18014398509481984.0, 2.0, 2.0],
            2.0,
        ),
        (
            "(def a (neg (+ (- (- x 1) 0.2) 1.3877787807814457e-17))) (def b (max (+ (- x 1) 8.673617379884035e-19) (- (- 1 x) p) (neg y) (- y 1) (neg z) (- z 1)))",
            (2f64.powi(-56), 2f64.powi(-55)),
            0.2,
            [0.0; 3],
            [1.0; 3],
            1.0,
        ),
    ];
    for (src, span, gap, lo, hi, h) in cases {
        let (d, _) = field(&format!("(param p {}) {src}", ink::eval::span_mid(span)), "a");
        let tape = |n: &str| {
            let Value::Field(f, _) = d.def(n).unwrap().clone() else { panic!() };
            Arc::new(Tape::new(&d.g, f))
        };
        let k = d.param_index("p").unwrap();
        let mut params = vec![0.0; d.params.len()];
        params[k] = ink::eval::span_mid(span);
        let ctx = Ctx { p_spans: ParamSpans::new([(k as u32, span)]), ..Ctx::new(0.0, params) };
        let (v, _) = clearance_of(&tape("a"), &tape("b"), &ctx, gap, lo, hi, h);
        assert!(!matches!(v, Verdict::Proven), "{src}: closer than {gap}, but {v:?}");
    }
}

#[test]
fn witnesses_are_confirmed_with_outward_bounds() {
    use ink::query::Verdict;
    use std::sync::Arc;
    let (_d, t) = field("(def f (+ (- (* x x) (* 0.6 x)) 0.09))", "f");
    let (lo, hi) = ([0.3 - 1e-8, 0.0, 0.0], [0.3 + 1e-8, 1e-10, 1e-10]);
    let tape = Arc::new(t);
    let mut neg = false;
    for k in 0..1000 {
        neg |= eval_point(&tape, &CTX, [0.3 + (k as f64 - 500.0) * 2e-12, 0.0, 0.0]) < 0.0;
    }
    assert!(neg, "the f64 value is negative somewhere near c");
    let (v, _) = empty_at(&tape, &CTX, lo, hi, None);
    assert!(!matches!(v, Verdict::Disproven { .. }), "{v:?}");
}

#[test]
fn distance_upper_bounds_hold_at_any_field_scale() {
    let view = |b: &str| {
        let src = format!("(import \"std\")\n(body a (shape (sphere 1)))\n(body b (shape {b}))\n");
        let v = view(&src);
        let (fa, fb) = (v.doc.body("a").unwrap().shape, v.doc.body("b").unwrap().shape);
        (v, fa, fb)
    };
    let (mut v, fa, fb) = view("(* 1e-12 (move (sphere 1) 10 0 0))");
    let tol = v.accuracy();
    let d = ink::claims::distance(&mut v, fa, fb, ink::claims::ClaimOptions::default()).unwrap();
    let (upper, p, q) = d.upper.expect("a confirmed pair");
    assert!((8.0..8.0 + tol).contains(&upper), "{upper}");
    for (f, x) in [(fa, p), (fb, q)] {
        let t = Tape::new(&v.doc.g, f);
        assert!(ink::eval::eval_interval(&t, &CTX, x.map(ink::interval::I::point), None).hi < 0.0, "{x:?}");
    }
    let (mut v, fa, fb) = view("(max (abs (- x 5)) (move (box 2 2 2) 5 0 0))");
    let Err(e) = ink::claims::distance(&mut v, fa, fb, ink::claims::ClaimOptions::default()) else { panic!("a distance to no material") };
    assert!(e.message.contains("empty"), "{e:?}");
}

#[test]
fn distance_answers_where_a_field_is_flat_away_from_its_solid() {
    for a in ["(sphere 1)", "(min (sphere 1) 1)"] {
        let src = format!("(import \"std\")\n(body a (shape {a}))\n(body b (shape (min (move (sphere 1) 10 0 0) 1)))\n");
        let mut v = view(&src);
        let (fa, fb) = (v.doc.body("a").unwrap().shape, v.doc.body("b").unwrap().shape);
        let tol = v.accuracy();
        let d = ink::claims::distance(&mut v, fa, fb, ink::claims::ClaimOptions::default()).unwrap_or_else(|e| panic!("{a}: {e:?}"));
        let (upper, ..) = d.upper.unwrap_or_else(|| panic!("{a}: a confirmed pair"));
        assert!(d.lower <= 8.0 && 8.0 <= upper && upper - d.lower <= tol, "{a}: [{}, {upper}] accuracy {tol}", d.lower);
    }
}

#[test]
fn distance_brackets_the_gap_beside_a_cut_plane() {
    let src = "(import \"std\")\n(body a (shape (box 10 10 10)))\n\
               (def cap (subtract (move (box 12.6 12.6 10) 0 0 2) (move (box 10.6 10.6 9) 0 0 0.5)))\n\
               (body b (shape (max cap (- z 4.8))))\n";
    let mut v = view(src);
    let (fa, fb) = (v.doc.body("a").unwrap().shape, v.doc.body("b").unwrap().shape);
    let tol = v.accuracy();
    let d = ink::claims::distance(&mut v, fa, fb, ink::claims::ClaimOptions::default()).unwrap();
    let (upper, p, q) = d.upper.expect("a confirmed pair");
    assert!(d.lower <= 0.3 && 0.3 <= upper && upper - d.lower <= tol, "[{}, {upper}] accuracy {tol}", d.lower);
    for (f, x) in [(fa, p), (fb, q)] {
        let r = ink::eval::eval_interval(&Tape::new(&v.doc.g, f), &CTX, x.map(ink::interval::I::point), None);
        assert!(r.hi < 0.0 && r.lo > -1e-6, "{x:?}: {r:?}");
    }
}

#[test]
fn simplified_branches_keep_real_arithmetic() {
    use ink::query::Verdict;
    use std::sync::Arc;
    let (_d, t) = field("(def s (select x 1.0000000074505806 2))\n(def f (- (- (square s) (- (* 2 s) 1)) 2.7755575615628914e-17))", "f");
    let (v, _) = empty_at(&Arc::new(t), &CTX, [-1.0; 3], [1.0; 3], Some(0.25));
    assert!(!matches!(v, Verdict::Disproven { .. }), "{v:?}");
}

#[test]
fn proofs_over_regions_no_root_covers_fail_closed() {
    use ink::query::Verdict;
    use std::sync::Arc;
    let (_d, all) = field("(def f (- 0 1))", "f");
    match empty_at(&Arc::new(all), &CTX, [1e308; 3], [1.1e308; 3], Some(5e307)).0 {
        Verdict::Disproven { witness, .. } => assert!(witness.iter().all(|x| x.is_finite()), "{witness:?}"),
        Verdict::Proven => panic!("the field is -1 everywhere"),
        Verdict::Unknown { .. } => {}
    }
}

#[test]
fn an_attained_bound_in_the_window_says_nothing_past_it() {
    use ink::claims::{ClaimOptions, Status};
    let src =
        "(fn tiny (cx cy) (max (- (abs (* (+ (- x cx) (- y cy)) .7071067811865476)) .005) (- (abs (* (- (- x cx) (- y cy)) .7071067811865476)) .005) (- (abs (- z .345)) .005)))
(fn ball (cx) (- (sqrt (+ (square (- x cx)) (square y) (square z))) 1))
(def a (min (tiny .123 .234) (ball 50) (- 2000 x)))
(def b (min (tiny 4.387 .234) (ball 59) (- 2000 x)))";
    let doc = ink::load_str(src, "window", Path::new(ROOT)).unwrap_or_else(|e| panic!("{e:?}"));
    let field = |n: &str| match doc.def(n).unwrap() {
        Value::Field(f, _) => *f,
        _ => panic!("{n}"),
    };
    let (a, b) = (field("a"), field("b"));
    let mut v = default_view(doc);
    assert!(!v.whole(a) && !v.whole(b));
    let c = ink::claims::check(&mut v, ink::lang::Claim::Clearance(a, b, 4.2498), None, ClaimOptions::default()).unwrap();
    assert!(c.status == Status::Unknown && c.unbounded && matches!(c.attained(), Some((_, true))) && c.at_gap.is_none(), "{c:?}");
    let d = ink::claims::distance(&mut v, a, b, ClaimOptions::default()).unwrap();
    assert_eq!(d.lower, 0.0, "they overlap past the window: {} proven", d.lower);
}

#[test]
fn clearance_between_unbounded_slabs_is_proven_over_all_of_space() {
    use ink::claims::{Evidence, Status};
    let c = run_claims(
        "(def ra (rotate-x (rotate-z (slab-z 0 1) 25) 30))\n(def rb (rotate-x (rotate-z (slab-z 1.5 3) 25) 30))\n\
         (require belts (clearance (slab-z 43.99 50.01) (slab-z 63.99 70.01) 13.9))\n\
         (require turned (clearance ra rb 0.45))\n(require turned-apart (disjoint ra rb))\n\
         (require crossing (disjoint (slab-z 0 1) (max (neg x) (- x 1))))\n",
    );
    let at = |n: &str| &c.iter().find(|x| x.0 == n).unwrap().1;
    assert!(at("belts").status == Status::Holds && matches!(at("belts").evidence, Evidence::ClearanceSearch { .. }) && !at("belts").unbounded, "{:?}", at("belts"));
    assert!(at("turned").status == Status::Holds && !at("turned").unbounded, "{:?}", at("turned"));
    assert!(at("turned-apart").status == Status::Holds && !at("turned-apart").unbounded, "{:?}", at("turned-apart"));
    assert_eq!(at("crossing").status, Status::Fails);

    let other =
        run_claims("(def a (rotate-x (slab-z 0 1) 30)) (def b (rotate-x (slab-z 1.5 3) 29.999999999999996)) (require apart (disjoint a b)) (require gap (clearance a b 0.45))");
    for (_, c) in other {
        assert!(c.status != Status::Holds, "{c:?}");
    }
}

#[test]
fn clearance_from_a_shape_beyond_the_window_searches_around_its_bounded_partner() {
    use ink::claims::Status;
    let c = run_claims("(def a (- 2000 x))\n(require meets (clearance a (move (sphere 1) 2000 0 0) 0.5))\n(require clear (clearance a (move (sphere 1) 1900 0 0) 10))\n");
    assert_eq!(c[0].1.status, Status::Fails, "{:?}", c[0].1);
    assert!(c[1].1.status == Status::Holds && !c[1].1.unbounded, "{:?}", c[1].1);
}

#[test]
fn clearance_at_a_coarse_res_given_still_refines() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let at = |res: f64| {
        let src = "(import \"std\")\n(require clear (clearance (sphere 1) (move (sphere 1) 2.01 0 0) 0.009) (accuracy 0.0005))\n";
        let mut v = view(src);
        run_asserts(&mut v, None, false, ClaimOptions { res: Some(res), ..ClaimOptions::default() }).unwrap().asserts[0].check.clone()
    };
    for res in [0.01, 1.0] {
        let c = at(res);
        assert!(c.status == Status::Holds, "{res}: {c:?}");
    }
}

#[test]
fn clearance_slope_is_bounded_where_the_shapes_meet() {
    use ink::claims::{Evidence, Status};
    let src = "(def hub (subtract (move (cylinder-z 22 8) 0 0 4) (revolve-z (polygon (vec (vec -1 1) (vec 19.5 1) (vec 19.5 9) (vec -1 9))))))\n\
               (def taper (revolve-z (polygon (vec (vec 0 12.5) (vec 19.25 12.5) (vec 17 15) (vec 0 15)))))\n\
               (def socket (min (move (cylinder-z 19.25 12) 0 0 7) taper))\n\
               (def collar (max socket (slab-z 2 8)))\n\
               (require clear (clearance hub collar 0.2) (accuracy 0.01))\n(require too-near (clearance hub collar 0.3) (accuracy 0.01))\n";
    let c = run_claims(src);
    match &c[0].1 {
        ink::claims::Check { status: Status::Holds, evidence: Evidence::ClearanceSearch { .. }, .. } => {}
        x => panic!("{x:?}"),
    }
    assert_eq!(c[1].1.status, Status::Fails, "{:?}", c[1].1);
}

#[test]
fn a_revolve_is_inside_along_its_axis() {
    use ink::claims::Status;
    let src = "(def rod (revolve-z (polygon (vec (vec 0 0) (vec 3 0) (vec 3 10) (vec 0 10)))))\n\
               (def notched (revolve-z (polygon (vec (vec 0 0) (vec 3 0) (vec 3 10) (vec 0 10) (vec 0 7) (vec 2 5) (vec 0 3)))))\n\
               (require rod-axis (subset (probe 0 0 5) rod))\n\
               (require rod-axis-depth (value (warp rod 0 0 5) < -2.999))\n\
               (require notched-axis (subset (probe 0 0 1) notched))\n\
               (require notch-on-axis (disjoint (probe 0 0 5) notched))\n";
    for (name, c) in run_claims(src) {
        assert_eq!(c.status, Status::Holds, "{name}: {c:?}");
    }
}

#[test]
fn a_revolve_keeps_a_wall_whose_floats_look_like_its_axis() {
    use ink::claims::Status;
    let src = "(def a (- (+ (* 1e16 y) y) (* 1e16 y)))\n\
               (def p (max (- a x) (- x 5) (- (abs y) 10)))\n\
               (def turned (revolve-z p))\n\
               (def same (- (revolve-z p) (warp p (len2 x y) z 0)))\n\
               (require wall-kept (disjoint (probe 1 0 3) turned))\n";
    let (d, _) = field(src, "same");
    let Some(Value::Field(f, _)) = d.def("same") else { panic!("same is a field") };
    let dropped = d.g.is_exact(*f) && d.g.as_const(*f) == Some(0.0);
    assert!(dropped, "the turned field differs from the profile read at the radius: {:?}", d.g.nodes[*f as usize]);
    let c = &run_claims(src)[0].1;
    assert_ne!(c.status, Status::Fails, "{c:?}");
}

#[test]
fn a_revolve_leaves_out_grouped_axis_terms() {
    use ink::claims::Status;
    let src = "(def turned (revolve-z (max (max (neg x) (* -2 x)) (- x 3) (- (abs y) 5))))\n\
               (require axis-in (subset (probe 0 0 0) turned))\n\
               (require axis-depth (value (warp turned 0 0 0) < -2.999))\n";
    for (name, c) in run_claims(src) {
        assert_eq!(c.status, Status::Holds, "{name}: {c:?}");
    }
}

#[test]
fn a_revolve_leaves_out_wrapped_axis_groups() {
    use ink::claims::Status;
    let src = "(def tagged (revolve-z (max (tag axis (max (neg x) (* -2 x))) (- x 3) (- (abs y) 5))))\n\
               (def negmin (revolve-z (max (neg (min x (* 2 x))) (- x 3) (- (abs y) 5))))\n\
               (require tagged-depth (value (warp tagged 0 0 0) < -2.999))\n\
               (require negmin-depth (value (warp negmin 0 0 0) < -2.999))\n";
    for (name, c) in run_claims(src) {
        assert_eq!(c.status, Status::Holds, "{name}: {c:?}");
    }
}

#[test]
fn a_revolve_of_std_profiles_is_inside_along_its_axis() {
    use ink::claims::Status;
    let src = "(def pts (vec (vec 0 0) (vec 3 0) (vec 3 10) (vec 0 10)))\n\
               (def scaled (revolve-z (scale (polygon pts) 2)))\n\
               (def exact (revolve-z (polygon-distance pts)))\n\
               (require scaled-axis (subset (probe 0 0 10) scaled))\n\
               (require exact-axis (subset (probe 0 0 5) exact))\n\
               (require exact-depth (value (warp exact 0 0 5) < -2.999))\n";
    for (name, c) in run_claims(src) {
        assert_eq!(c.status, Status::Holds, "{name}: {c:?}");
    }
}

#[test]
fn a_revolve_reads_a_shared_profile_once() {
    let mut src = String::from("(def a0 (neg x))\n");
    for k in 1..=40 {
        src += &format!("(def a{k} (+ a{} a{}))\n", k - 1, k - 1);
    }
    src += "(def turned (revolve-z (max a40 (- x 3) (- (abs y) 5))))\n";
    let start = std::time::Instant::now();
    let (_, t) = field(&src, "turned");
    assert!(start.elapsed().as_secs_f64() < 60.0, "{:?}", start.elapsed());
    let v = eval_point(&t, &CTX, [0.0, 0.0, 0.0]);
    assert!(v < -2.999, "{v}");
}

#[test]
fn a_revolve_reads_a_shared_min_tree_once() {
    let mut binds = String::from("(a0 x) (a1 (* 2 x))");
    for k in 2..=44 {
        binds += &format!(" (a{k} (min a{} a{}))", k - 1, k - 2);
    }
    let src = format!("(def turned (let ({binds}) (revolve-z (neg (min a44 (- 3 x) (- 5 (abs y)))))))\n");
    let start = std::time::Instant::now();
    let (_, t) = field(&src, "turned");
    assert!(start.elapsed().as_secs_f64() < 60.0, "{:?}", start.elapsed());
    let v = eval_point(&t, &CTX, [0.0, 0.0, 0.0]);
    assert!(v < -2.999, "{v}");
}

#[test]
fn fits_beside_a_keyway_are_proven() {
    use ink::claims::Status;
    let src = "(def keyway (max (- (len2 x (- z (clamp z 89 111))) 4) (- 11 y)))\n\
               (def shaft (subtract (move (cylinder-z 15 40) 0 0 100) keyway))\n\
               (def hub (subtract (move (cylinder-z 35 24) 0 0 100) (min (- (len2 x y) 15.01) (max (- (abs x) 4.02) (neg y) (- y 18.3)))))\n\
               (def key (max (- (len2 x (- z (clamp z 90 110))) 3.99) (- 11.005 y) (- y 18.005)))\n\
               (require hub-clears-shaft (disjoint (- shaft 0.005) hub))\n\
               (require key-clears-shaft (disjoint (- shaft 0.004) key))\n";
    for (name, c) in run_claims(src) {
        assert_eq!(c.status, Status::Holds, "{name}: {c:?}");
    }
}

#[test]
fn clearance_search_grows_either_shape() {
    use ink::claims::{Evidence, Status};
    let src = "(def bore (let ((g (move (rect-2d 2 4) 0 3 0))) (* (select g -1 1) (sqrt (square g)))))\n\
               (def cup (subtract (move (cylinder-z 2 4) 0 0 2) (revolve-z bore)))\n\
               (def collar (min (max (move (cylinder-z 0.75 4) 0 0 3) (slab-z 2 2.5)) (* 2 (move (sphere 0.2) 0 0 1.5))))\n\
               (require clear (clearance cup collar 0.2) (accuracy 0.01))\n(require too-near (clearance cup collar 0.27) (accuracy 0.01))\n";
    let c = run_claims(src);
    assert!(c[0].1.status == Status::Holds && matches!(c[0].1.evidence, Evidence::ClearanceSearch { .. }), "{:?}", c[0].1);
    assert_eq!(c[1].1.status, Status::Fails, "{:?}", c[1].1);
}

#[test]
fn a_direction_without_a_length_is_refused() {
    let load = |src: &str, overrides: &[(String, ink::lang::Given)]| ink::load_str_with(&format!("(import \"std\")\n{src}"), "axis.ink", Path::new(ROOT), overrides);
    let err = |src: &str| load(src, &[]).err().unwrap_or_else(|| panic!("loads: {src}"));
    let ball = "(body ball (shape (sphere 1)))\n";
    let e = err(&format!("{ball}(assembly root (instance b ball (at (rot 0 0 0 60))))"));
    assert!(e.message.contains("the axis of (rot 0 0 0 60) has zero length") && e.line == 3, "{e:?}");
    let at_a = format!("(param a 0)\n{ball}(assembly root (instance b ball (at (rot a 0 0 60))))");
    let e = err(&at_a);
    assert!(e.message.contains("(rot a 0 0 60) at axis.ink:4 (assembly root ...) has zero length at a = 0"), "{e:?}");
    let mut d = load(&at_a, &[("a".into(), 2.0.into())]).unwrap();
    let ctx = d.ctx(&[("a".into(), 2.0.into())], 0.0).unwrap();
    let b = d.items("root/b").unwrap().remove(0);
    let world = d.placed_field(&b);
    assert!((eval_point(&Tape::new(&d.g, world), &ctx, [1.5, 0.0, 0.0]) - 0.5).abs() < 1e-12);
    let ranged = |tol: &str, axis: &str| {
        let d = load(&format!("(param a 1 (tol {tol}))\n{ball}(assembly root (instance b ball (at (rot {axis} 60))))"), &[]).unwrap();
        let mut v = default_view(d);
        let spans = v.declared_spans().unwrap();
        v.set_param_spans(&spans)
    };
    let e = ranged("-2 2", "a 0 0").unwrap_err();
    assert!(e.message.contains("(rot a 0 0 60) at axis.ink:4 (assembly root ...) has zero length at a = 0 (squared length 0), within a in [-1, 3]"), "{e:?}");
    ranged("-0.5 2", "a 0 0").unwrap();
    ranged("-1 6", "(cos a) (sin a) 0").unwrap();
    let d = load(&format!("{ball}(assembly root (instance b ball (at (rot (- (/ t 1s) 1) 0 0 60))))"), &[]).unwrap();
    assert!(d.ctx(&[], 1.0).unwrap_err().contains("has zero length at t = 1"));
    let mut v = default_view(d);
    let e = v.set_motion(Some((0.0, 2.0))).unwrap_err();
    assert!(e.message.contains("has zero length at t = 1 (squared length 0), within t in [0, 2]"), "{e:?}");
    v.set_motion(Some((1.5, 3.0))).unwrap();
    let e = err("(body p (shape (sweep (circle-2d 1) (vec (vec 0 0 0) (vec 0 0 10) (vec 0 0 10) (vec 10 0 10)) (vec 1 0 0))))");
    assert!(e.message.contains("(unit (- b a)) has zero length") && e.called_from.iter().any(|c| c.0 == "sweep" && c.2 == 2), "{e:?}");
    let e = err("(body p (shape (sweep (circle-2d 1) (vec (vec 0 0 0) (vec 0 0 10) (vec 10 0 10)) (vec 0 0 1))))");
    assert!(e.message.contains("(unit (cross (cross (nth tans 0) up) (nth tans 0))) has zero length"), "{e:?}");
    load("(def f (unit (vec x y z)))", &[]).unwrap();
}

#[test]
fn a_search_ends_where_a_box_stays_undecided_at_its_finest_cells() {
    use ink::query::{Ended, Verdict, prove_empty};
    use std::sync::Arc;
    let at = |zc: f64, bump: f64| {
        let src = format!("(def f (max (move (box 20 20 4) 0 0 (- {zc} 2)) (min (move (box 20 20 4) 0 0 (+ {zc} 2)) (move (box 2 2 {}) 8 8 {zc}))))", 2.0 * bump);
        Arc::new(field(&src, "f").1)
    };
    let zc = 1.0 / 3.0;
    let shape = |bump: f64| at(zc, bump);
    let region = ([-11.0; 3], [11.0; 3]);
    assert!(matches!(prove_empty(&at(0.0, 0.0), &CTX, region.0, region.1, None, 0.01, 0.0).verdict, Verdict::Proven));
    assert!(matches!(prove_empty(&shape(0.0), &CTX, region.0, region.1, None, 0.01, 0.0).verdict, Verdict::Proven));
    let touch = Arc::new(field(&format!("(def f (max (move (box 20 20 4) 0 0 (- {zc} 2)) (warp (move (box 20 20 4) 0 0 (+ {zc} 2)) x y (- (+ z (* 3 y)) (* 3 y)))))"), "f").1);
    let s = prove_empty(&touch, &CTX, region.0, region.1, None, 0.01, 0.0);
    let Verdict::Unknown { cells, ended: Ended::Finest, cell: Some([lo, hi]), attained: Some(a), .. } = s.verdict else { panic!("{:?}", s.verdict) };
    assert!(cells < 100_000 && a <= 1.0, "{cells} boxes left, holds to {a}");
    assert!(lo[2] <= zc && zc <= hi[2] && hi[0] - lo[0] <= 0.0100001, "{lo:?} {hi:?}");
    assert!(matches!(prove_empty(&touch, &CTX, region.0, region.1, None, 0.025, 0.05).verdict, Verdict::Proven));
    for bump in [0.3, 0.104] {
        let v = prove_empty(&shape(bump), &CTX, region.0, region.1, None, 0.025, 0.05).verdict;
        let Verdict::Disproven { witness, .. } = v else { panic!("a bump {bump} deep: {v:?}") };
        assert!(witness[0] > 7.0 && witness[1] > 7.0 && witness[2] < zc, "{witness:?}");
    }
    let (_, both) = field("(def f (max (box 10 10 10) (move (box 10 10 10) 9.99 0 0)))", "f");
    let both = Arc::new(both);
    let v = prove_empty(&both, &CTX, [-6.0; 3], [16.0; 3], None, 0.0025, 0.005).verdict;
    let Verdict::Unknown { attained: Some(a), .. } = v else { panic!("{v:?}") };
    assert!((0.005..0.1).contains(&a), "holds to {a}");
    assert!(matches!(prove_empty(&both, &CTX, [-6.0; 3], [16.0; 3], None, 0.025, 0.05).verdict, Verdict::Proven));
}

#[test]
fn apertures_clear_over_two_independent_rotations() {
    use ink::claims::Status::{Fails, Holds};
    // The tight bores clear at rest. The off-axis pivot makes the far ends clip during travel.
    let checks = run_claims(
        "(def tip (ranged -2.5 2.5))
         (def tilt (ranged -2.5 2.5))
         (fn turn (f) (move (rotate-y (rotate-x (move f 19.7 -19.7 0) tilt) tip) -19.7 19.7 0))
         (def beam (turn (move (cylinder-z 11.7 40) 0 0 -16.001)))
         (fn rear (r) (subtract (move (box 51.4 51.4 11.405) 0 0 -6.7025) (cylinder-z r 100)))
         (fn pair (r h) (min (move (cylinder-z r h) 0 19.7 0) (move (cylinder-z r h) -19.7 0 0)))
         (def springs (move (pair 2.75 24.405) 0 0 -1.2025))
         (fn cell (r) (turn (subtract (move (box 51.4 51.4 9) 0 0 5.5) (pair r 100))))
         (require clear-beam (clearance beam (rear 13.2924) 0.5))
         (require clear-cell (clearance (cell 3.8) springs 0.2))
         (require tight-beam (clearance beam (rear 12.5) 0.5))
         (require tight-cell (clearance (cell 3.1) springs 0.2))",
    );
    assert_eq!(checks.iter().map(|(_, c)| c.status).collect::<Vec<_>>(), [Holds, Holds, Fails, Fails], "{checks:?}");
}
