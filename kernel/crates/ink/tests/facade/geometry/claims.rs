use super::*;

#[test]
fn claims_run_on_a_model_view() {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    let src = "(import \"std\")\n(body a (shape (box 10 10 10)))\n\
               (body b (shape (move (box 10 10 10) (* 39 (/ t 1s)) 0 0)))\n(body c (shape (move (sphere 2) 12 12 0)))\n\
               (require clear (clearance (shape-of a) (shape-of c) 6))\n(require near (clearance (shape-of a) (shape-of c) 9))\n\
               (require meet (overlaps (shape-of a) (shape-of b)))\n(require slow (value (* (/ t 1s) (/ t 1s)) <= 0.25))\n\
               (require gone (empty (max x (- 600 (abs y)))))\n";
    let mut v = view(src);
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let c: Vec<_> = r.asserts.iter().map(|a| &a.check).collect();
    assert!(c[0].status == Status::Holds && matches!(c[0].evidence, Evidence::ClearanceSearch { verdict: ink::query::Verdict::Proven, .. }), "{:?}", c[0]);
    assert!(c[1].status == Status::Fails && matches!(c[1].evidence, Evidence::ClearanceSearch { pair: Some(_), .. }), "{:?}", c[1]);
    assert!(c[2].status == Status::Holds && matches!(c[2].evidence, Evidence::Overlaps(..)), "{:?}", c[2]);
    assert!(c[3].status == Status::Holds && matches!(c[3].evidence, Evidence::Value(0.0)), "{:?}", c[3]);
    assert!(c[4].status == Status::Unknown && c[4].in_window == Some(Status::Holds) && c[4].unbounded, "{:?}", c[4]);
    let count = |s: Status| r.asserts.iter().filter(|a| a.check.status == s).count();
    assert_eq!((count(Status::Holds), count(Status::Fails), count(Status::Unknown)), (3, 1, 1));
    assert!(v.set_motion(Some((1.0, 0.0))).is_err());
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let r = run_asserts(&mut v, Some("meet"), false, ClaimOptions::default()).unwrap();
    let c = &r.asserts[0].check;
    let t = |c: &ink::claims::Check| c.motion.as_ref().and_then(|m| m.motion.t).unwrap_or(f64::NAN);
    assert!(c.status == Status::Fails && matches!(&c.evidence, Evidence::Overlaps(..)) && t(c) > 0.25, "{c:?}");
    let c = &run_asserts(&mut v, Some("slow"), false, ClaimOptions::default()).unwrap().asserts[0].check;
    let past = |e: &Evidence| match e {
        Evidence::Value(x) => *x > 0.25,
        Evidence::ValueSpan(s) => s.witness.as_ref().is_some_and(|w| w.1 > 0.25),
        _ => false,
    };
    assert!(c.status == Status::Fails && c.accuracy.is_some() && past(&c.evidence) && t(c) > 0.5, "{c:?}");
    assert!(run_asserts(&mut v, Some("missing"), false, ClaimOptions::default()).is_err());
}

#[test]
fn a_placement_past_the_floats_is_not_integrated_in_its_frame() {
    use ink::claims::Status::*;
    for at in ["(move (exp 1000) 0 0)", "(move 0 (- (exp 1000)) 0)", "(move 0 0 (* s (exp 1000)))"] {
        let c = assert_statuses(
            &format!("(import \"std\")\n(param s 1 (tol 0 1))\n(body b (shape (box 1 1 1)))\n(assembly root (instance c b (at {at})))\n(require v (integral root 1 > 0.5))\n"),
            None,
        );
        assert!(c[0].1.status != Holds, "{at}: {c:?}");
    }
}

#[test]
fn an_integral_over_parts_of_mixed_size_resolves_each() {
    let src = "(import \"std\")\n\
               (body block (shape (box 25 25 25)) (attr g 0))\n\
               (body shim (shape (box 1 1 .01)) (attr g 1))\n\
               (assembly root (instance b block) (instance s shim (at (move 300 0 0))))\n\
               (require shim-volume (integral root (attr g) < .0105))\n";
    let got = assert_statuses(src, None);
    assert_eq!(got[0].1.status, ink::claims::Status::Holds, "{:?}", got[0].1);
}

#[test]
fn an_integral_claim_is_not_decided_by_samples_that_miss_a_layer() {
    let src = "(import \"std\")\n\
               (body b (shape (box 100 100 100)) (attr density (* 1g/mm3 (select (- (abs x) .15) .001 0))))\n\
               (require light (integral b (attr density) < 1))\n";
    let got = assert_statuses(src, None);
    assert_eq!(got[0].1.status, ink::claims::Status::Fails, "{:?}", got[0].1);
}

#[test]
fn integral_and_mean_claims() {
    use ink::claims::{Evidence, Status::*};
    let src = "(import \"std\")\n\
               (body blk (shape (move (rotate-z (box 10 20 30) 30) 6 12 18)) (attr density .002g/mm3))\n\
               (require x-in (mean blk x < 6.2))\n(require x-in-above (mean blk x > 5.8))\n(require x-out (mean blk x < 5.8))\n\
               (require square-in (mean blk (vec (- x 6) (- 6 x) (- y 12) (- 12 y)) < 0.2))\n\
               (require square-out (mean blk (vec (- x 6) (- 6 x) (- 12.4 y) (- y 12)) < 0.2))\n\
               (require z-in (mean blk z (weight (attr density)) > 17.8))\n\
               (require mass-in (integral blk (attr density) > 11.8))\n(require mass-out (integral blk (attr density) < 11.8))\n\
               (body heavy (shape (move (box 10 10 10) 5 0 0)) (attr density .003g/mm3))\n\
               (body light (shape (move (box 10 10 10) 15 0 0)) (attr density .001g/mm3))\n\
               (assembly pair (instance h heavy) (instance l light))\n\
               (require com-in (mean pair x (weight (attr density)) < 7.65))\n(require com-out (mean pair x (weight (attr density)) < 7.35))\n\
               (require centroid (mean pair x > 9.85))\n\
               (body graded (shape (move (box 20 10 10) 10 0 0)) (attr density (* 1g/mm3 (select (- x 10) .003 .001))))\n\
               (assembly turned (instance g graded (at (rot-z 180) (move 100 0 0))))\n\
               (require graded-in (mean graded x (weight (attr density)) > 7.35))\n\
               (require turned-in (mean turned/g x (weight (attr density)) > 92.35))\n(require turned-out (mean turned x (weight (attr density)) > 92.65))\n\
               (body plastic (shape (box 10 10 10)) (attr material \"pla\"))\n\
               (require pla-in (integral plastic (attr density) < 1.25))\n(require pla-out (integral plastic (attr density) < 1.23))\n";
    let got = assert_statuses(src, None);
    let names: Vec<(&str, ink::claims::Status)> = got.iter().map(|(n, c)| (n.as_str(), c.status)).collect();
    assert_eq!(
        names,
        vec![
            ("x-in", Holds),
            ("x-in-above", Holds),
            ("x-out", Fails),
            ("square-in", Holds),
            ("square-out", Fails),
            ("z-in", Holds),
            ("mass-in", Holds),
            ("mass-out", Fails),
            ("com-in", Holds),
            ("com-out", Fails),
            ("centroid", Holds),
            ("graded-in", Holds),
            ("turned-in", Holds),
            ("turned-out", Fails),
            ("pla-in", Holds),
            ("pla-out", Fails),
        ]
    );
    let Evidence::Mean { means, .. } = &got[3].1.evidence else { panic!("{:?}", got[3]) };
    assert_eq!(means.iter().map(|m| m.1).collect::<Vec<_>>(), vec![Holds, Holds, Holds, Holds]);
    let Evidence::Mean { means, .. } = &got[4].1.evidence else { panic!("{:?}", got[4]) };
    assert_eq!(means.iter().map(|m| m.1).collect::<Vec<_>>(), vec![Holds, Holds, Fails, Holds]);
    for (name, c) in &got {
        let exact = match name.as_str() {
            "x-in" | "x-in-above" | "x-out" => (6.0, 6000.0),
            "z-in" => (18.0, 12.0),
            "com-in" | "com-out" | "graded-in" => (7.5, 4.0),
            "centroid" => (10.0, 2000.0),
            "turned-in" | "turned-out" => (92.5, 4.0),
            _ => continue,
        };
        let Evidence::Mean { weight, means, .. } = &c.evidence else { panic!("{name}: {c:?}") };
        assert!(means.len() == 1 && means[0].1 == c.status && c.accuracy.is_some(), "{name}: {c:?}");
        assert!((means[0].0 - exact.0).abs() < 0.01 * exact.0 && (weight - exact.1).abs() < 0.01 * exact.1, "{name}: {means:?} {weight}");
    }
}

#[test]
fn integral_and_mean_claims_say_what_they_cannot_answer() {
    use ink::claims::{Check, Evidence, Status::*};
    let src = "(import \"std\")\n\
               (require slab-volume (integral (slab-z 0 20) 1 > 5))\n(require slab-mean (mean (slab-z 0 20) z < 30))\n\
               (require nothing (mean (max (sphere 1) (move (sphere 1) 5 0 0)) x < 0))\n\
               (assembly none)\n(require none-mass (integral none 1 < -1))\n(require none-moments (integral none (vec x y) <= 0))\n\
               (require none-mean (mean none x < 1))\n";
    let got = assert_statuses(src, Some(5.0));
    for res in [0.0, -1.0] {
        let empty = assert_statuses("(body b (shape 1))\n(require a (mean b x < 1))\n(require v (integral b 1 > 1))\n", Some(res));
        let s: Vec<_> = empty.iter().map(|(n, c)| (n.as_str(), c.status)).collect();
        assert_eq!(s, vec![("a", Unknown), ("v", Fails)], "res {res}");
    }
    let s: Vec<_> = got.iter().map(|(n, c)| (n.as_str(), c.status, c.unbounded)).collect();
    assert_eq!(
        s,
        vec![
            ("slab-volume", Unknown, true),
            ("slab-mean", Unknown, true),
            ("nothing", Unknown, false),
            ("none-mass", Fails, false),
            ("none-moments", Holds, false),
            ("none-mean", Unknown, false),
        ]
    );
    let note = |c: &Check, says: &str| assert!(c.note.is_some_and(|n| n.contains(says)), "{c:?}");
    for k in [2, 5] {
        note(&got[k].1, "not positive");
    }
    let integrals = |c: &Check| match &c.evidence {
        Evidence::Integral { integrals, .. } => integrals.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
        e => panic!("{e:?}"),
    };
    assert_eq!(integrals(&got[3].1), vec![0.0]);
    assert_eq!(integrals(&got[4].1), vec![0.0; 2]);
    let err = |src: &str| match ink::load_str(&format!("(import \"std\")\n{src}"), "claims", Path::new(ROOT)) {
        Err(e) => format!("{e:?}"),
        Ok(_) => panic!("loaded: {src}"),
    };
    let e = err("(require a (mean (sphere 3) x (weight (attr density)) < 1))");
    assert!(e.contains("is a field, with no attributes"), "{e}");
    let e = err("(body b (shape (sphere 3)) (attr density .002g/mm3))\n(require a (integral b (attr mass) > 0))");
    assert!(e.contains("'b' has no attr 'mass'") && e.contains("its attrs: density"), "{e}");
    let e = err("(body b (shape (sphere 3)) (attr density 1270g/mm3))");
    assert!(e.contains("write 1270kg/m3") && e.contains("1270g/cm3"), "{e}");
    let dir = crate::common::Scratch::new("material-density");
    std::fs::write(dir.join("m.json"), r#"{"E": 2100, "density": 1270}"#).unwrap();
    let e = format!("{:?}", ink::load_str("(body b (shape (- x 1)) (attr material (read-json \"m.json\")))", "m", &dir).err().expect("refused"));
    assert!(e.contains("material's density 1270"), "{e}");
    let e = err("(body b (shape (sphere 3)) (attr material \"pla\"))\n(require a (integral b (attr material) > 0))");
    assert!(e.contains("is a string, not a number or a field"), "{e}");
    let e = err("(def d (attr density))");
    assert!(e.contains("outside an integrand"), "{e}");
    let e = err("(assembly none)\n(require a (mean none x (weight (attr density)) < 1))");
    assert!(e.contains("the target 'none' has no bodies"), "{e}");
    let pair = "(body a (shape (sphere 1)) (attr d 1))\n(body b (shape (move (sphere 1) 5 0 0)) (attr d 2))\n\
                (assembly pair (instance a a) (instance b b))\n";
    let e = err(&format!("{pair}(require v (integral pair (if (< (attr d) 2) (vec 0) (vec 0 100)) < 10))"));
    assert!(e.contains("is 1 field for 'pair/a' but 2 fields for 'pair/b'"), "{e}");
    let e = err(&format!("{pair}(require m (mean pair (if (< (attr d) 2) (vec x) (vec x y)) < 10))"));
    assert!(e.contains("is 1 field for 'pair/a' but 2 fields for 'pair/b'"), "{e}");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to integral claims over ranged params or t")]
fn integral_claims_split_their_scope() {
    use ink::claims::{ClaimOptions, Evidence, Status::*, run_asserts};
    let src = "(import \"std\")\n(param off 0 (tol 0 4))\n(body b (shape (move (box 10 10 10) (+ 5 off) 0 0)))\n\
               (require fails-past-the-middle (mean b x < 7.5))\n\
               (body m (shape (move (box 10 10 10) (* 10 (/ t 1s)) 0 0)))\n(require moving-holds (mean m x < 10.5))\n\
               (body g (shape (box (+ 10 (* 10 (/ t 1s))) 10 10)))\n(require growing-holds (mean g x < 0.5))\n";
    let mut v = view(src);
    let spans = v.declared_spans().unwrap();
    v.set_param_spans(&spans).unwrap();
    let sampled = |c: &ink::claims::Check| match &c.evidence {
        Evidence::Mean { sampled: Some(s), .. } => s.clone(),
        e => panic!("{e:?}"),
    };
    let opts = ClaimOptions { res: Some(0.5), ..ClaimOptions::default() };
    let run = |v: &mut ink::view::ModelView, name: &str| run_asserts(v, Some(name), false, opts).unwrap().asserts.remove(0).check;
    let c = run(&mut v, "fails-past-the-middle");
    let s = sampled(&c);
    assert!(c.status == Fails && c.ranged.len() == 1 && s.failing.as_ref().is_some_and(|w| w.len() == 1 && w[0].1 > 2.5 && w[0].1 <= 3.0), "{c:?}");
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let c = run(&mut v, "moving-holds");
    assert!(c.status == Holds && c.accuracy.is_some() && c.motion.as_ref().is_some_and(|m| m.bound && m.rigid), "{c:?}");
    let c = run(&mut v, "growing-holds");
    assert!(c.status == Unknown && c.motion.as_ref().is_some_and(|m| !m.bound && !m.rigid && m.between.is_some()), "{c:?}");
}

#[test]
fn integrals_of_a_body_that_only_moves_rigidly_are_carried_by_its_placement() {
    use ink::claims::{ClaimOptions, Status::*, run_asserts};
    let src = "(import \"std\")\n\
               (body bar (shape (rotate-z (move (box 10 2 2) 5 0 0) (* 90 (/ t 1s)))))\n\
               (require bar-x (mean bar x > -0.01))\n(require bar-x-1 (mean bar x > 1))\n\
               (require bar-mass (integral bar 1 < 40.01))\n\
               (body post (shape (cylinder-z 3 20)) (attr density 2e-3g/mm3))\n\
               (body crank (shape (move (box 40 6 4) 20 0 0)) (attr density 1e-3g/mm3))\n\
               (assembly root (instance p post (at (move 35 35 0))) (instance c crank (at) (turn z (* 90deg/s t))))\n\
               (require root-x (mean root x (weight (attr density)) > 18.9))\n\
               (require root-x-25 (mean root x (weight (attr density)) < 25))\n\
               (require bar-xx (mean bar (* x x) < 100))\n\
               (require apart (mean (min (box 2 2 2) (move (box 2 2 2) (* 10 (/ t 1s)) 0 0)) x < 5.5))\n\
               (require stretched (mean (warp (box 2 2 2) (/ x (+ 1 (/ t 1s))) y z) x < 1))\n\
               (require mirrored (mean (mirror-x (move (box 2 2 2) (* 3 (/ t 1s)) 0 0)) x < 1))\n";
    let mut v = view(src);
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let got: Vec<(String, ink::claims::Check)> = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts.into_iter().map(|a| (a.name, a.check)).collect();
    let rigid = |c: &ink::claims::Check| c.motion.as_ref().is_some_and(|m| m.rigid && m.bound);
    let at = |c: &ink::claims::Check| c.motion.as_ref().and_then(|m| m.motion.t);
    for (name, c) in &got {
        match name.as_str() {
            "bar-x" | "bar-mass" | "root-x" => assert!(c.status == Holds && c.accuracy.is_some() && rigid(c), "{name}: {c:?}"),
            "bar-x-1" => assert!(c.status == Fails && c.accuracy.is_some() && rigid(c) && at(c).is_some_and(|t| t > 0.87), "{name}: {c:?}"),
            "root-x-25" => assert!(c.status == Fails && rigid(c) && at(c).is_some_and(|t| t < 0.4), "{name}: {c:?}"),
            _ => assert!(c.status == Unknown && !rigid(c) && c.motion.as_ref().is_some_and(|m| m.between.is_some()), "{name}: {c:?}"),
        }
    }
    assert_eq!(got.len(), 9);
}

#[test]
fn rigid_measures_read_real_numbers_finite_terms_and_bounded_shapes() {
    use ink::claims::{ClaimOptions, Status::*, run_asserts};
    let src = "(import \"std\")\n(param big 1e16)\n(def pole (ln (square (- (/ t 1s) 0.5))))\n\
               (body b (shape (move (box 2 2 2) (+ 5 (* 10 (/ t 1s))) 0 0)))\n\
               (require sum (mean b (- (+ (* 1e16 x) x) (* 1e16 x)) < 1))\n\
               (require quotient (mean b (* 1e16 (- (* 49 (/ x 49)) x)) < -5))\n\
               (require fixed (mean b (- (+ (+ big x) 1) big) < 0.5))\n\
               (require stretched (volume (warp (box 2 2 2) (+ (- (+ (* 1e16 x) (* 0.5 x)) (* 1e16 x)) (- x (* 10 (/ t 1s)))) y z) > 7))\n\
               (body rot (shape (move (move (move (rotate-z (box 2 2 2) (* 90 (/ t 1s))) 1e16 0 0) 1 0 0) -1e16 0 0)))\n\
               (require moved (mean rot x < 0.5))\n\
               (require pole-integrand (mean b (- (+ (* x pole) 10) (* x pole)) > 5))\n\
               (def slab (warp (box 2 2 2) (- (+ (- x (* 10 (/ t 1s))) (* pole y)) (* pole y)) y z))\n\
               (require pole-warp (volume slab < 10))\n(require pole-thick (min-thickness slab > 1.5) (res 0.25))\n\
               (def half (move x (* 10 (/ t 1s)) 0 0))\n\
               (require zero (integral half 0 < 1))\n(require cancelled (integral half (- x x) < 1))\n";
    let mut v = view(src);
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let got: Vec<(String, ink::claims::Check)> =
        run_asserts(&mut v, None, false, ClaimOptions { res: Some(1.0), ..ClaimOptions::default() }).unwrap().asserts.into_iter().map(|a| (a.name, a.check)).collect();
    assert_eq!(got.len(), 10);
    for (name, c) in &got {
        match name.as_str() {
            "fixed" => assert!(c.status == Fails && c.motion.as_ref().is_some_and(|m| m.rigid), "{name}: {c:?}"),
            _ => assert!(c.status != Holds, "{name}: {c:?}"),
        }
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to integrals over moving bodies or placements")]
fn integrals_over_moving_bodies_are_taken_in_their_frames() {
    use ink::claims::{ClaimOptions, Evidence, Status::*, run_asserts};
    let src = "(import \"std\")\n\
               (def steel 7.85e-3g/mm3)\n(def aluminium 2.70e-3g/mm3)\n(def pla 1.24e-3g/mm3)\n\
               (body base (shape (cylinder-z 75 15)) (attr density steel))\n\
               (body post (shape (cylinder-z 8 300)) (attr density aluminium))\n\
               (fn arm-bar (length) (move (box length 16 10) (+ 8 (* 0.5 length)) 0 0))\n\
               (body arm (shape (arm-bar 300)) (attr density aluminium))\n\
               (body long-arm (shape (arm-bar 550)) (attr density aluminium))\n\
               (body head (shape (cylinder-z 40 60)) (attr density pla))\n\
               (param swing 0 (tol 0 360))\n\
               (assembly swung (instance base base (at (move 0 0 7.5))) (instance post post (at (move 0 0 165)))\n\
                 (instance arm arm (at (move 0 0 310) (rot-z swing))) (instance head head (at (move 280 0 275) (rot-z swing))))\n\
               (assembly long-swung (instance base base (at (move 0 0 7.5))) (instance post post (at (move 0 0 165)))\n\
                 (instance arm long-arm (at (move 0 0 310) (rot-z swing))) (instance head head (at (move 530 0 275) (rot-z swing))))\n\
               (fn along (k) (+ (* (cos (deg->rad (* 45 k))) x) (* (sin (deg->rad (* 45 k))) y)))\n\
               (require mass (integral swung (attr density) < 3000))\n\
               (require long-stands (mean long-swung (map along (range 8)) (weight (attr density)) < (* 75 (cos (deg->rad 22.5)))))\n\
               (body cube (shape (box 10 10 10)))\n\
               (assembly tilted (instance c cube (at (rot-z swing) (rot-x 30) (move 0 0 50))))\n\
               (require tilted-z (integral tilted z > 45000))\n";
    let mut v = view(src);
    let spans = v.declared_spans().unwrap();
    v.set_param_spans(&spans).unwrap();
    let got: Vec<(String, ink::claims::Check)> = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts.into_iter().map(|a| (a.name, a.check)).collect();
    let integral = |c: &ink::claims::Check| match &c.evidence {
        Evidence::Integral { integrals, sampled, .. } => (integrals[0].0, sampled.clone()),
        e => panic!("{e:?}"),
    };
    let statuses: Vec<(&str, ink::claims::Status)> = got.iter().map(|(n, c)| (n.as_str(), c.status)).collect();
    assert_eq!(statuses, vec![("mass", Holds), ("long-stands", Fails), ("tilted-z", Holds)]);
    let (mass, sampled) = integral(&got[0].1);
    assert!(sampled.is_none() && (mass - 2747.2).abs() < 0.01 * 2747.2, "{mass:?} {sampled:?}");
    let (z, sampled) = integral(&got[2].1);
    assert!((z - 50000.0).abs() < 0.01 * 50000.0, "{z:?} {sampled:?}");
    let Evidence::Mean { sampled: Some(s), .. } = &got[1].1.evidence else { panic!("{:?}", got[1]) };
    assert!(s.failing.is_some(), "{s:?}");
}

#[test]
fn integrals_in_frames_read_placements_as_the_evaluator_does() {
    use ink::claims::{ClaimOptions, Evidence, Status::*, run_asserts};
    let run = |src: &str| {
        let mut v = view(src);
        let spans = v.declared_spans().unwrap();
        v.set_param_spans(&spans).unwrap();
        run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts.into_iter().map(|a| (a.name, a.check)).collect::<Vec<_>>()
    };
    let statuses = |got: &[(String, ink::claims::Check)]| got.iter().map(|(n, c)| (n.clone(), c.status)).collect::<Vec<_>>();
    let named = |v: Vec<(&str, ink::claims::Status)>| v.into_iter().map(|(n, s)| (n.to_string(), s)).collect::<Vec<_>>();
    let got = run("(import \"std\")\n(param p 1e16)\n(param angle 0 (tol 0 360))\n(body cube (shape (box 1 1 1)))\n\
                   (assembly root (instance c cube (at (rot-z angle) (move 0 0 (- (+ p 1) p)))))\n\
                   (require lifted (mean root z > 0.5))\n(require at-zero (mean root z < 0.1))\n");
    assert_eq!(statuses(&got), named(vec![("lifted", Fails), ("at-zero", Holds)]), "{got:?}");
    let got = run("(import \"std\")\n(param p 0 (tol 0 1))\n(body cube (shape (box 1 1 1)))\n\
                   (assembly root (instance c cube (at (move p 0 0))))\n(require half (integral root (select z 1 0) < 2))\n");
    let Evidence::Integral { integrals, .. } = &got[0].1.evidence else { panic!("{got:?}") };
    assert!(got[0].1.status == Holds && (integrals[0].0 - 0.5).abs() < 0.01, "{got:?}");
}

#[test]
fn an_integral_claim_stops_where_its_bounds_decide_it() {
    use ink::claims::{ClaimOptions, Evidence, Status::Holds, run_asserts};
    let src = "(import \"std\")\n(body b (shape (sphere 10)))\n(require far (integral b 1 < 10000))\n(require near (integral b 1 < 4190))\n";
    let mut v = view(src);
    let got = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap().asserts;
    let res: Vec<f64> = got
        .iter()
        .map(|a| match &a.check.evidence {
            Evidence::Integral { integrals, res, .. } => {
                assert!(a.check.status == Holds && (integrals[0].0 / 4188.79 - 1.0).abs() < 0.02, "{}: {:?}", a.name, a.check);
                *res
            }
            e => panic!("{e:?}"),
        })
        .collect();
    assert!(res[0] > res[1], "far stopped at boxes of {}, near at {}", res[0], res[1]);
}

#[test]
fn asserts_know_their_file() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let dir = crate::common::Scratch::new("own");
    std::fs::write(dir.join("base.ink"), "(require false-there (value 1 < 0))\n").unwrap();
    let src = "(import \"base.ink\" as base)\n\n(require true-here (value 1 > 0))\n";
    let doc = ink::load_str(src, "top.ink", &dir).unwrap_or_else(|e| panic!("{e:?}"));
    let at: Vec<_> = doc.asserts.iter().map(|a| (a.name.as_str(), doc.is_own(a), a.line)).collect();
    assert_eq!(at, vec![("base.false-there", false, 1), ("true-here", true, 3)]);
    let mut v = default_view(doc);
    let r = run_asserts(&mut v, None, true, ClaimOptions::default()).unwrap();
    assert!(r.asserts.len() == 1 && r.asserts[0].name == "true-here" && r.asserts[0].check.status == Status::Holds);
    assert_eq!(r.asserts[0].source, "top.ink:3");
    assert_eq!(r.imported_not_run, Some(1));
    assert!(run_asserts(&mut v, Some("base.false-there"), true, ClaimOptions::default()).is_err());
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    assert!(r.asserts.len() == 2 && r.asserts.iter().any(|a| a.check.status != Status::Holds) && r.imported_not_run.is_none());
}

#[test]
fn stl_input_is_read_strictly() {
    let facet = |v: [&str; 3]| format!("facet normal 0 0 0\n outer loop\n  vertex {}\n  vertex {}\n  vertex {}\n endloop\nendfacet\n", v[0], v[1], v[2]);
    let tet = |v: &str| {
        format!(
            "solid t\n{}{}{}{}endsolid t\n",
            facet(["0 0 0", "0 1 0", "1 0 0"]),
            facet(["0 0 0", "1 0 0", v]),
            facet(["0 0 0", "0 0 1", "0 1 0"]),
            facet(["1 0 0", "0 1 0", "0 0 1"])
        )
    };
    let read = |text: &str| ink::grid::read_stl(text.as_bytes());
    assert_eq!(read(&tet("0 0 1")).unwrap().len(), 4);
    assert_eq!(read(&tet("0 0 1,0")).unwrap_err(), "STL line 13: expected 'vertex x y z', three numbers, got 'vertex 0 0 1,0'");
    assert!(read(&tet("5mm 0 0 1")).unwrap_err().starts_with("STL line 13:"));
    let cut = tet("0 0 1").lines().take(26).collect::<Vec<_>>().join("\n");
    assert_eq!(read(&cut).unwrap_err(), "STL ends inside a facet at line 26: the file is truncated");
    for (text, line) in [(tet("0 0 1").replace("facet normal 0 0 0", "facet garbage"), "STL line 2:"), (tet("0 0 1").replace("endloop", "endloop garbage"), "STL line 7:")] {
        assert!(read(&text).unwrap_err().starts_with(line));
    }
    assert!(read("solid empty\nendsolid empty\n").unwrap().is_empty());
    let mut binary = vec![b' '; 84 + 50];
    binary[..5].copy_from_slice(b"solid");
    binary[80..84].copy_from_slice(&1_u32.to_le_bytes());
    binary[84..].fill(0);
    assert_eq!(ink::grid::read_stl(&binary).unwrap().len(), 1, "a solid binary header stays binary");
    let dir = crate::common::Scratch::new("stl-strict");
    std::fs::write(dir.join("point.stl"), format!("solid p\n{}endsolid p\n", facet(["1 1 1", "1 1 1", "1 1 1"]))).unwrap();
    let e = ink::load_str("(def m (import-stl \"point.stl\" (res 0.5)))", "t", &dir).err().unwrap();
    assert!(e.message.contains("STL has no triangles of nonzero area (1 degenerate facet)"), "{e:?}");
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    std::fs::write(dir.join("lib/point.stl"), tet("0 0 1")).unwrap();
    std::fs::write(dir.join("lib/part.ink"), r#"(fn part () (import-stl "point.stl" (res 0.5)))"#).unwrap();
    let d = ink::load_str(r#"(import "lib/part.ink") (def m (part))"#, "t", &dir).unwrap();
    assert_eq!(d.g.grids.len(), 1);
}

fn write_stl(path: &Path, tris: &[[[f32; 3]; 3]]) {
    let mut b = vec![0u8; 80];
    b.extend((tris.len() as u32).to_le_bytes());
    for t in tris {
        b.extend([0u8; 12]);
        t.iter().flatten().for_each(|c| b.extend(c.to_le_bytes()));
        b.extend([0u8; 2]);
    }
    std::fs::write(path, b).unwrap();
}

fn box_tris(lo: [f32; 3], hi: [f32; 3]) -> Vec<[[f32; 3]; 3]> {
    let v = |i: usize| -> [f32; 3] { std::array::from_fn(|a| if (i >> a) & 1 == 1 { hi[a] } else { lo[a] }) };
    [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]].iter().flat_map(|q| [[v(q[0]), v(q[1]), v(q[2])], [v(q[0]), v(q[2]), v(q[3])]]).collect()
}

fn adjacent_cubes() -> Vec<[[f32; 3]; 3]> {
    let mut t = box_tris([-2.0, -1.0, -1.0], [0.0, 1.0, 1.0]);
    t.extend(box_tris([0.0, -1.0, -1.0], [2.0, 1.0, 1.0]).into_iter().filter(|t| t.iter().any(|v| v[0] != 0.0)));
    let v = |y: f32, z: f32| [0.0, y, z];
    t.extend([[v(-1.0, -1.0), v(1.0, -1.0), v(-1.0, 1.0)], [v(1.0, -1.0), v(1.0, 1.0), v(-1.0, 1.0)]]);
    t
}

fn box_distance(p: [f64; 3], lo: [f64; 3], hi: [f64; 3]) -> f64 {
    let q: [f64; 3] = std::array::from_fn(|a| (lo[a] - p[a]).max(p[a] - hi[a]));
    let out = q.iter().map(|v| v.max(0.0).powi(2)).sum::<f64>().sqrt();
    out + q[0].max(q[1]).max(q[2]).min(0.0)
}

#[test]
fn a_meshs_samples_are_its_solids_signed_distance() {
    use ink::grid::MeshDistance;
    let tris = |t: &[[[f32; 3]; 3]]| -> Vec<[[f64; 3]; 3]> { t.iter().map(|t| t.map(|v| v.map(|c| c as f64))).collect() };
    let mut flipped = box_tris([-1.0; 3], [1.0; 3]);
    flipped.iter_mut().for_each(|t| t.swap(1, 2));
    let (c, s) = (0.8f64, 0.6f64);
    let rot = |q: [f64; 3]| [c * q[0] - s * q[1], s * c * q[0] + c * c * q[1] - s * q[2], s * s * q[0] + s * c * q[1] + c * q[2]];
    let unrot = |q: [f64; 3]| [c * q[0] + s * c * q[1] + s * s * q[2], -s * q[0] + c * c * q[1] + s * c * q[2], -s * q[1] + c * q[2]];
    let ax = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let mut oct = Vec::new();
    for sx in [-1.0, 1.0] {
        for sy in [-1.0, 1.0] {
            for sz in [-1.0, 1.0] {
                let v = |a: usize, sg: f64| rot(ax[a].map(|x: f64| x * sg));
                oct.push([v(0, sx), v(1, sy), v(2, sz)]);
            }
        }
    }
    let inside_box = |lo: [f64; 3], hi: [f64; 3]| move |p: [f64; 3]| box_distance(p, lo, hi) < 0.0;
    let cases: Vec<(&str, Vec<[[f64; 3]; 3]>, Box<dyn Fn([f64; 3]) -> bool>)> = vec![
        ("cube", tris(&box_tris([-1.0; 3], [1.0; 3])), Box::new(inside_box([-1.0; 3], [1.0; 3]))),
        ("flipped", tris(&flipped), Box::new(inside_box([-1.0; 3], [1.0; 3]))),
        ("octahedron", oct, Box::new(move |p: [f64; 3]| unrot(p).iter().map(|x| x.abs()).sum::<f64>() < 1.0)),
        ("adjacent", tris(&adjacent_cubes()), Box::new(inside_box([-2.0, -1.0, -1.0], [2.0, 1.0, 1.0]))),
    ];
    for (name, t, inside) in cases {
        let md = MeshDistance::new(&t);
        assert_eq!(md.odd_edges(), 0, "{name}");
        let (h, origin, dims) = (0.07, [-1.31, -1.29, -1.33], [38, 38, 38]);
        let (values, unclear) = md.sample(origin, h, dims);
        assert_eq!(unclear, 0, "{name}");
        for (n, v) in values.iter().enumerate() {
            let q = ink::grid::ijk(n, dims);
            let p: [f64; 3] = std::array::from_fn(|a| origin[a] + h * q[a] as f64);
            let d = t.iter().map(|t| tri_dist(p, t)).fold(f64::INFINITY, f64::min);
            let d = if inside(p) { -d } else { d };
            assert!((v - d).abs() <= 1e-9, "{name}: sample {v} at {p:?}, distance {d}");
        }
    }
    let mut t = box_tris([-1.0; 3], [1.0; 3]);
    assert!(MeshDistance::new(&tris(&t[..11])).odd_edges() > 0);
    t.extend([t[0], t[0]]);
    assert_eq!(MeshDistance::new(&tris(&t)).odd_edges(), 0);
}

fn tri_dist(p: [f64; 3], t: &[[f64; 3]; 3]) -> f64 {
    let sub = |a: [f64; 3], b: [f64; 3]| -> [f64; 3] { std::array::from_fn(|k| a[k] - b[k]) };
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
    let inside = (0..3).all(|k| dot(n, cross(sub(t[k], p), sub(t[(k + 1) % 3], p))) >= 0.0);
    if inside { (dot(n, sub(t[0], p)) / dot(n, n).sqrt()).abs() } else { (0..3).map(|k| seg_dist(p, t[k], t[(k + 1) % 3])).fold(f64::INFINITY, f64::min) }
}

#[test]
fn claims_on_an_import_are_measured_on_its_samples() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let dir = crate::common::Scratch::new("import");
    let cube = box_tris([0.0; 3], [10.0; 3]);
    write_stl(&dir.join("cube.stl"), &cube);
    write_stl(&dir.join("open.stl"), &cube[..11]);
    let src = "(import \"std\")\n(body c (shape (import-stl \"cube.stl\" (res 0.5))))\n\
               (body f (shape (import-stl \"cube.stl\" (res 0.1) (region (8 0 0) (12 10 10)))))\n\
               (body o (shape (import-stl \"open.stl\" (res 0.5))))\n\
               (def block (box 2 2 2))\n\
               (require apart (disjoint (shape-of c) (move block 12 5 5)))\n\
               (require apart-0.2 (disjoint (shape-of c) (move block 11.2 5 5)))\n\
               (require hit (disjoint (shape-of c) (move block 9 5 5)))\n\
               (require hit-0.2 (disjoint (shape-of c) (move block 10.8 5 5)))\n\
               (require deep (value (warp (shape-of c) 5 5 5) < -4))\n\
               (require fine-apart-0.2 (disjoint (shape-of f) (move block 11.2 5 5)))\n\
               (require fine-cut (disjoint (shape-of f) (move block 5 5 5)))\n\
               (require open-apart (disjoint (shape-of o) (move block 12 5 5)))\n\
               (require plain (disjoint block (move block 30 0 0)))\n";
    let doc = ink::load_str(src, "import.ink", &dir).unwrap_or_else(|e| panic!("{e:?}"));
    let mut v = default_view(doc);
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let got: Vec<(&str, Status, bool)> = r.asserts.iter().map(|a| (a.name.as_str(), a.check.status, a.check.asked.is_none())).collect();
    use Status::*;
    assert_eq!(
        got,
        vec![
            ("apart", Holds, true),
            ("apart-0.2", Holds, true),
            ("hit", Fails, true),
            ("hit-0.2", Fails, true),
            ("deep", Holds, true),
            ("fine-apart-0.2", Holds, true),
            ("fine-cut", Holds, true),
            ("open-apart", Holds, true),
            ("plain", Holds, false),
        ]
    );
    let s = &r.asserts[0].check.inexact.samples;
    assert!(s.len() == 1 && s[0].what == "cube.stl" && s[0].kind == "mesh" && s[0].res == 0.5 && s[0].band.is_none(), "{s:?}");
    let (measured, probes) = s[0].measured.unwrap();
    assert!(measured <= 0.5 * 3f64.sqrt() / 2.0 && measured > 0.05 && probes > 1000, "{s:?}");
    let o = &r.asserts[7].check.inexact.samples[0];
    assert!(o.note.as_deref().is_some_and(|n| n.contains("not closed")), "{o:?}");
    assert!(r.asserts[8].check.inexact.samples.is_empty());
}

#[test]
fn imported_pin_clearance_over_the_stroke_and_below_the_import_noise() {
    use ink::claims::{ClaimOptions, Evidence, Status, run_asserts};
    let dir = crate::common::Scratch::new("pin-fit");
    let cylinder = |name: &str, inner: f32, outer: f32| {
        let mut tris = Vec::new();
        for i in 0..128 {
            let p = |r: f32, j: usize, z| {
                let (s, c) = (std::f32::consts::TAU * ((i + j) % 128) as f32 / 128.0).sin_cos();
                [r * c, r * s, z]
            };
            let ends = |r| [p(r, 0, -0.1), p(r, 1, -0.1), p(r, 0, 0.1), p(r, 1, 0.1)];
            let [a, b, c, d] = ends(outer);
            let [e, f, g, h] = ends(inner);
            for [u, v, w, x] in [[a, b, d, c], [f, e, g, h], [c, d, h, g], [b, a, e, f]] {
                tris.extend([[u, v, w], [w, x, u]].into_iter().filter(|[a, b, c]| a != b && b != c && a != c));
            }
        }
        write_stl(&dir.join(name), &tris);
    };
    cylinder("bore.stl", 0.24, 0.3);
    cylinder("pin.stl", 0.0, 0.2);
    cylinder("tight.stl", 0.0, 0.239);
    cylinder("press.stl", 0.0, 0.245);
    let src = r#"(import "std")
        (t-span 0 1s)
        (def bore (import-stl "bore.stl" (res 0.008)))
        (def pin (import-stl "pin.stl" (res 0.008)))
        (require slide (clearance (move pin 0 0 (* 0.1 (/ t 1s))) bore 0.02) (accuracy 0.001))
        (require press (clearance bore (import-stl "press.stl" (res 0.008)) 0) (accuracy 0.001))
        (require tight (clearance bore (import-stl "tight.stl" (res 0.008)) 0) (accuracy 0.001))
        (require offset (clearance (move pin 0.05 0 0) bore 0) (accuracy 0.001))"#;
    let mut v = default_view(ink::load_str(src, "fit.ink", &dir).unwrap());
    v.set_motion(Some((0.0, 1.0))).unwrap();
    let r = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let c: Vec<_> = r.asserts.iter().map(|a| &a.check).collect();
    assert_eq!(c[0].status, Status::Holds);
    assert!(c[0].motion.as_ref().unwrap().ranged && !c[0].holds_guaranteed(), "{:?}", c[0]);
    assert!(matches!(c[0].evidence, Evidence::Vacuous(_)), "{:?}", c[0]);
    assert_eq!(c[1].status, Status::Fails);
    let Evidence::Empty(proof) = &c[1].evidence else { panic!("{:?}", c[1]) };
    let ink::query::Verdict::Disproven { witness: [x, y, z], .. } = proof.verdict else { panic!("{proof:?}") };
    assert!((0.24..0.245).contains(&x.hypot(y)) && z.abs() < 0.1, "{proof:?}");
    assert!(c[2].inexact.samples.iter().all(|s| s.measured.unwrap().0 > 0.001));
    assert_eq!(c[2].status, Status::Unknown);
    assert_eq!(c[3].status, Status::Fails);
}
