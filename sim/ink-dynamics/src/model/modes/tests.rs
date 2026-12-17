use super::*;
use std::path::Path;

static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Dynamics]);

fn of(src: &str) -> Result<Modes, InkError> {
    let d = Doc::load_str_in(&REGISTRY, src, "modes.ink", Path::new("."), &[]).unwrap_or_else(|e| panic!("{} at {}", e.message, e.line));
    modes(&d.reloader().unwrap(), "root", 0.0)
}

fn mass(m: &Modes, label: &str) -> f64 {
    m.model.bodies.iter().find(|b| b.label == label).unwrap_or_else(|| panic!("no body {label}")).mass
}

fn two_mass(m1: f64, k1: f64, m2: f64, k2: f64) -> (f64, f64) {
    let (a, b, c) = (m1 * m2, -(m1 * k2 + m2 * (k1 + k2)), k1 * k2);
    let s = (b * b - 4.0 * a * c).sqrt();
    ((-b - s) / (2.0 * a), (-b + s) / (2.0 * a))
}

fn hz(w2: f64) -> f64 {
    w2.sqrt() / (2.0 * std::f64::consts::PI)
}

fn axis(rotor: &str, idler: &str, hold: &str) -> String {
    format!(
        r#"(import "std")
        (def R (/ 20 pi))
        (def EA 16903N)
        (body cart (shape (box 40 30 20)) (attr density 1.27g/cm3))
        (body rotor (shape (cylinder-z 6 10)) (attr density 7.85g/cm3) (attr spin-inertia {rotor}g*mm2))
        (body idler (shape (cylinder-z 6 10)) (attr density 2.7g/cm3) (attr spin-inertia (* 1g*mm2 {idler})))
        (assembly (axis (s 300))
          (instance cart cart (at) (slide x s))
          (instance rotor rotor (at) (turn z (rad->deg (/ s R))) (effort-limits -450N*mm 450N*mm){hold})
          (instance idler idler (at (move 600 0 0)) (turn z (rad->deg (/ s R))))
          (relate rotor idler (belt-span (vec (vec 0 R 0) (vec 600 R 0)) 50N 0.95 (tensile-stiffness EA)))
          (relate idler cart (belt-span (vec (vec 600 (neg R) 0) (vec (+ s 5) (neg R) 0)) 50N 0.95 (tensile-stiffness EA)))
          (relate cart rotor (belt-span (vec (vec (- s 5) (neg R) 0) (vec 0 (neg R) 0)) 50N 0.95 (tensile-stiffness EA))))
        (assembly root (instance a (axis 300)))"#
    )
}

#[test]
fn a_belt_axis_rings_at_its_two_mass_frequencies() {
    let r = 20.0 / std::f64::consts::PI;
    let ea = 16903.0;
    let k2 = ea * (1.0 / 295.0 + 1.0 / 895.0);
    let hold = " (stiffness (* 1N*mm (* 50 450)))";
    let m = of(&axis("5478.7", "0", hold)).unwrap_or_else(|e| panic!("{}", e.message));
    let cart = mass(&m, "root/a/cart");
    let (lo, hi) = two_mass(5478.7 / (r * r), 22500.0 / (r * r), cart, k2);
    let f: Vec<f64> = m.modes.iter().map(|x| x.frequency).collect();
    assert_eq!(f.len(), 2, "{f:?}");
    let near = |a: f64, b: f64| (a / b - 1.0).abs() < 1e-9;
    assert!(near(f[0], hz(1e6 * lo)) && near(f[1], hz(1e6 * hi)), "{f:?} against {} {}", hz(1e6 * lo), hz(1e6 * hi));
    assert_eq!(m.released, ["root/a/rotor", "root/a/idler", "root/a/cart"]);
    assert!(m.modes[0].moves[0].joint == "root/a/cart" && m.modes[1].moves[0].joint == "root/a/rotor");
    let alone = hz(1e6 * 22500.0 / 5478.7);
    assert!((alone - 322.5).abs() < 0.05, "{alone}");
    let fixed = of(&axis("5478.7", "0", " (stiffness 1e12N*mm)")).unwrap();
    let f0 = fixed.modes[0].frequency;
    assert!((f0 / hz(1e6 * k2 / cart) - 1.0).abs() < 1e-8, "{f0} against {}", hz(1e6 * k2 / cart));
}

#[test]
fn a_pose_a_shape_reads_rings_alike() {
    let plain = of(&axis("5478.7", "0", " (stiffness 22500N*mm)")).unwrap();
    let src = axis("5478.7", "0", " (stiffness 22500N*mm)").replace(
        "(assembly (axis (s 300))",
        "(body (strap (s 0)) (shape (box (+ 1 (* 0.01 s)) 1 1)) (attr density 1g/cm3))\n(assembly (axis (s 300)) (instance strap (strap s) (at (move 0 50 0)))",
    );
    let sized = of(&src).unwrap();
    assert!(sized.pose.is_empty() && plain.pose.len() == 1, "{:?} {:?}", sized.pose, plain.pose);
    let f = |m: &Modes| m.modes.iter().map(|x| x.frequency).collect::<Vec<_>>();
    assert!(f(&sized).len() == 2 && f(&sized).iter().zip(f(&plain)).all(|(a, b)| (a / b - 1.0).abs() < 1e-9), "{:?} {:?}", f(&sized), f(&plain));
}

#[test]
fn an_idler_with_inertia_within_rounding_of_its_heft_has_none() {
    let none = of(&axis("5478.7", "0", " (stiffness 22500N*mm)")).unwrap();
    let crumb = of(&axis("5478.7", "1e-12", " (stiffness 22500N*mm)")).unwrap();
    let f = |m: &Modes| m.modes.iter().map(|x| x.frequency).collect::<Vec<_>>();
    assert!(f(&crumb).len() == 2 && f(&crumb).iter().zip(f(&none)).all(|(a, b)| (a / b - 1.0).abs() < 1e-9), "{:?} {:?}", f(&crumb), f(&none));
}

#[test]
fn a_rigid_line_ties_unequal_masses_together() {
    let m = of(r#"(import "std")
        (body anchor (shape (box 1 1 1)))
        (body a (shape (box 100 100 100)) (attr density 1g/cm3))
        (body b (shape (box 100 100 100)) (attr density 9g/cm3))
        (fn elastic (fa fb sa sb) (relation elastic (couple (vec (vec (vec 0 0 0) (vec 1 0 0) 0 100 100)) 1N)))
        (fn rigid (fa fb sa sb) (relation rigid (couple (vec (vec (vec 0 0 0) (vec 1 0 0))) 0)))
        (assembly root
          (instance anchor anchor)
          (instance a a (at) (slide x 0))
          (instance b b (at (move 0 200 0)) (slide x 0))
          (relate anchor a elastic)
          (relate a b rigid))"#)
    .unwrap_or_else(|e| panic!("{}", e.message));
    let want = hz(1e6 * 100.0 / (mass(&m, "root/a") + mass(&m, "root/b")));
    assert!(m.modes.len() == 1 && (m.modes[0].frequency / want - 1.0).abs() < 1e-9, "{} against {want}", m.modes[0].frequency);
    assert!((want - 15.9155).abs() < 1e-3, "{want}");
    let motion = |j: &str| m.modes[0].moves.iter().find(|x| x.joint == j).unwrap().motion.unwrap();
    assert!((motion("root/b") / motion("root/a") - 1.0).abs() < 1e-9, "{} {}", motion("root/a"), motion("root/b"));
    assert_eq!(m.rigid, ["line 1 of root/a~root/b (rigid)"]);
}

/// By hand: f = sqrt(k / (m + J / r^2)) / 2 pi.
#[test]
fn a_rigid_ratio_reflects_its_inertia() {
    let m = of(r#"(import "std")
        (body anchor (shape (box 1 1 1)))
        (body cart (shape (box 100 100 100)) (attr density 1g/cm3))
        (body pinion (shape (cylinder-z 10 10)) (attr density 7.85g/cm3) (attr spin-inertia 40000g*mm2))
        (fn elastic (fa fb sa sb) (relation elastic (couple (vec (vec (vec -300 0 0) (vec 1 0 0) 0 300 100)) 1N)))
        (fn rack (fa fb sa sb) (relation rack (couple (vec (vec (vec 0 10 0) (vec 1 0 0))) 0)))
        (assembly (axis (s 0))
          (instance anchor anchor (at (move -300 0 0)))
          (instance cart cart (at (move 0 200 0)) (slide x s))
          (instance pinion pinion (at) (turn z (rad->deg (/ (neg s) 10))))
          (relate anchor cart elastic)
          (relate cart pinion rack))
        (assembly root (instance a (axis 0)))"#)
    .unwrap_or_else(|e| panic!("{}", e.message));
    let want = hz(1e6 * 100.0 / (mass(&m, "root/a/cart") + 40000.0 / 100.0));
    assert!(m.modes.len() == 1 && (m.modes[0].frequency / want - 1.0).abs() < 1e-9, "{} against {want}", m.modes[0].frequency);
    let motion = |j: &str| m.modes[0].moves.iter().find(|x| x.joint == j).unwrap().motion.unwrap();
    assert!((motion("root/a/pinion") / motion("root/a/cart") + (0.1f64).to_degrees()).abs() < 1e-9, "{} {}", motion("root/a/cart"), motion("root/a/pinion"));
}

#[test]
fn a_joint_its_stiffness_holds_rings_without_a_coordinate() {
    let alone = of(r#"(import "std") (body b (shape (box 100 100 100)) (attr density 1g/cm3))
        (assembly root (instance b b (at) (slide x 0) (stiffness 100N/mm)))"#)
    .unwrap();
    let k = |k: f64, m: &Modes, b: &str| hz(1e6 * k / mass(m, b));
    assert!(
        alone.modes.len() == 1 && (alone.modes[0].frequency / k(100.0, &alone, "root/b") - 1.0).abs() < 1e-12,
        "{:?}",
        alone.modes.iter().map(|x| x.frequency).collect::<Vec<_>>()
    );
    let mixed = of(r#"(import "std") (body b (shape (box 100 100 100)) (attr density 1g/cm3))
        (assembly (axis (s 0))
          (instance a b (at) (slide x s) (stiffness 100N/mm))
          (instance b b (at (move 0 200 0)) (slide x 0) (stiffness 25N/mm)))
        (assembly root (instance a (axis 0)))"#)
    .unwrap();
    let f: Vec<f64> = mixed.modes.iter().map(|x| x.frequency).collect();
    let want = [k(25.0, &mixed, "root/a/b"), k(100.0, &mixed, "root/a/a")];
    assert!(f.len() == 2 && f.iter().zip(want).all(|(a, b)| (a / b - 1.0).abs() < 1e-12), "{f:?} against {want:?}");
    assert_eq!(mixed.released, ["root/a/b"]);
}

#[test]
fn a_belts_efficiencies_keep_their_meaning_beside_its_stiffness() {
    let src = |more: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0)
            (body rotor (shape (cylinder-z 6 10)) (attr density 7.85g/cm3) (attr spin-inertia 1000g*mm2))
            (assembly (axis (q 0))
              (instance a rotor (at) (turn z q) (effort-limits -100000N*mm 100000N*mm))
              (instance b rotor (at (move 100 0 0)) (turn z q))
              (relate a b (belt-drive 10 10 50N {more})))
            (assembly root (instance a (axis (* 10 (/ t 1s)))))
            (load backdrive root/a/b (torque 0 0 100N*mm))"#
        )
    };
    let effort = |more: &str| {
        let d = Doc::load_str_in(&REGISTRY, &src(more), "modes.ink", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
        crate::build(&d.reloader().unwrap(), "root", [0.0; 3], 0.5, &[], false).unwrap().at(0.5).effort[0]
    };
    assert!((effort("0.95 0.8") + 80.0).abs() < 1e-6, "{}", effort("0.95 0.8"));
    assert!((effort("0.95 (tensile-stiffness 16903N)") + 95.0).abs() < 1e-6, "{}", effort("0.95 (tensile-stiffness 16903N)"));
    assert!((effort("0.95 0.8 (tensile-stiffness 16903N)") + 80.0).abs() < 1e-6);
    let m = of(&src("0.95 (tensile-stiffness 16903N)")).unwrap();
    assert!(
        m.springs.len() == 2 && m.springs.iter().all(|s| (s.stiffness - 169.03).abs() < 1e-9 && s.site == "modes.ink:6"),
        "{:?}",
        m.springs.iter().map(|s| (s.stiffness, &s.site)).collect::<Vec<_>>()
    );
    let err = |src: &str| Doc::load_str_in(&REGISTRY, src, "modes.ink", Path::new("."), &[]).err().unwrap_or_else(|| panic!("loaded: {src}")).message;
    assert!(err(&src("(tensile-stiffness 1N) (tensile-stiffness 2N)")).contains("given twice"));
    assert!(err(&src("(tensile-stiffness 1N)").replace("50N", r#""unknown""#)).contains("known pretension"));
    let screw = src("0.95").replace("(belt-drive 10 10 50N 0.95)", "(lead-screw 8 0.9 (tensile-stiffness 1000N))");
    assert!(err(&screw).contains("its length"), "{}", err(&screw));
}

#[test]
fn a_back_efficiency_that_is_not_finite_is_refused() {
    let src = r#"(import "std") (gravity 0 0 0)
        (body rotor (shape (cylinder-z 6 10)) (attr density 7.85g/cm3) (attr spin-inertia 1000g*mm2))
        (assembly (axis (q 0))
          (instance a rotor (at) (turn z q) (effort-limits -100000N*mm 100000N*mm))
          (instance b rotor (at (move 100 0 0)) (turn z q))
          (relate a b (belt-drive 10 10 50N 0.95 (* -1e300 1e300) (tensile-stiffness 16903N))))
        (assembly root (instance a (axis (* 10 (/ t 1s)))))"#;
    let e = of(src).err().expect("refused").message;
    assert!(e.contains("-inf back") && e.contains("back a finite number"), "{e}");
}

#[test]
fn a_belts_tensile_stiffness_is_a_force() {
    let src = |ea: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0)
            (body rotor (shape (cylinder-z 6 10)) (attr density 7.85g/cm3) (attr spin-inertia 1000g*mm2))
            (assembly (axis (q 0))
              (instance a rotor (at) (turn z q) (effort-limits -100000N*mm 100000N*mm))
              (instance b rotor (at (move 100 0 0)) (turn z q))
              (relate a b (belt-drive 10 10 50N 0.95 (tensile-stiffness {ea}))))
            (assembly root (instance a (axis (* 10 (/ t 1s)))))"#
        )
    };
    let lbf = 10000.0 / 4.4482216152605;
    for (ea, k) in [("10000N", 100.0), ("10kN", 100.0), (&format!("{lbf}lbf") as &str, 100.0), ("(* 1000 3.8lbf)", 38.0 * 4.4482216152605)] {
        let m = of(&src(ea)).unwrap_or_else(|e| panic!("{ea}: {}", e.message));
        assert!(m.springs.len() == 2 && m.springs.iter().all(|s| (s.stiffness - k).abs() < 1e-9 * k), "{ea}: {:?}", m.springs.iter().map(|s| s.stiffness).collect::<Vec<_>>());
    }
    for ea in ["10mm", "10N*m", "10kg", "10000"] {
        let e = Doc::load_str_in(&REGISTRY, &src(ea), "modes.ink", Path::new("."), &[]).err().unwrap_or_else(|| panic!("loaded: {ea}"));
        assert!(e.message.contains("a tensile stiffness (EA)") && e.message.contains("force"), "{ea}: {}", e.message);
    }
    let e = Doc::load_str_in(&REGISTRY, &src("-1000N"), "modes.ink", Path::new("."), &[]).err().expect("loaded: -1000N");
    assert!(e.message.contains("a tensile stiffness (EA) is -1000 N: a stiffness is at least 0 and finite"), "{}", e.message);
    for ea in ["(* 1N (exp 1000))", "(neg (* 1N (exp 1000)))"] {
        let e = Doc::load_str_in(&REGISTRY, &src(ea), "modes.ink", Path::new("."), &[]).and_then(|_| of(&src(ea)).map(|_| ())).err().unwrap_or_else(|| panic!("modes of {ea}"));
        assert!(e.message.contains("a stiffness is at least 0 and finite"), "{ea}: {}", e.message);
    }
    let param = src("ea").replace("(gravity 0 0 0)", "(gravity 0 0 0) (param ea -1000N)");
    let e = of(&param).err().expect("a negative EA refused");
    assert!(e.message.contains("a stiffness is at least 0 and finite"), "{}", e.message);
}

#[test]
fn a_joints_stiffness_has_its_motions_units() {
    let src = |m: &str, k: &str| {
        format!(
            r#"(import "std") (body b (shape (box 100 100 100)) (attr density 1g/cm3))
        (assembly (axis (s 0)) (instance b b (at) ({m} s) (stiffness {k})))
        (assembly root (instance a (axis 0)))"#
        )
    };
    let err = |src: &str| Doc::load_str_in(&REGISTRY, src, "modes.ink", Path::new("."), &[]).err().map(|e| e.message);
    assert!(err(&src("slide x", "100N*m")).is_some_and(|e| e.contains("a slide's stiffness")), "{:?}", err(&src("slide x", "100N*m")));
    assert!(err(&src("turn z", "5N/mm")).is_some_and(|e| e.contains("a turn's stiffness")), "{:?}", err(&src("turn z", "5N/mm")));
    assert!(err(&src("slide x", "100N/mm")).is_none());
    let m = of(&src("turn z", "2N*m")).unwrap();
    assert!((m.springs[0].stiffness - 2000.0).abs() < 1e-9 && m.springs[0].turn, "{}", m.springs[0].stiffness);
}

#[test]
fn a_rigid_belt_on_a_released_shaft_reflects_its_ratio() {
    let src = r#"(import "std")
        (body rotor (shape (cylinder-z 5 10)) (attr density 1g/cm3) (attr spin-inertia 1000g*mm2))
        (body shaft (shape (cylinder-z 5 10)) (attr density 1g/cm3) (attr spin-inertia 3000g*mm2))
        (body fly (shape (cylinder-z 5 10)) (attr density 1g/cm3) (attr spin-inertia 8000g*mm2))
        (assembly (m (s 0))
          (instance rotor rotor (at) (turn z s) (stiffness 20000N*mm))
          (instance shaft shaft (at (move 100 0 0)) (turn z (/ s 2)))
          (instance fly fly (at (move 100 200 0)) (turn z (/ s 2)))
          (relate rotor shaft (belt-drive 10 20 50N 0.95))
          (relate shaft fly (belt-drive 10 10 50N 0.95 (tensile-stiffness 10000N))))
        (assembly root (instance a (m 0)))"#;
    let e = of(&src.replacen("50N", r#""unknown""#, 1)).err().expect("unknown installation").message;
    assert!(e.contains("unknown installed pretension"), "{e}");
    let m = of(src).unwrap_or_else(|e| panic!("{}", e.message));
    let (kh, kb): (f64, f64) = (20000.0, 2.0 * (10000.0 / 200.0) * 100.0);
    let (m1, m2) = (1000.0 + 3000.0 / 4.0, 8000.0);
    let (k11, k12, k22) = (kh + kb / 4.0, -kb / 2.0, kb);
    let (a, b, c) = (m1 * m2, -(k11 * m2 + k22 * m1), k11 * k22 - k12 * k12);
    let sq = (b * b - 4.0 * a * c).sqrt();
    let want = [hz(1e6 * (-b - sq) / (2.0 * a)), hz(1e6 * (-b + sq) / (2.0 * a))];
    let f: Vec<f64> = m.modes.iter().map(|x| x.frequency).collect();
    assert!(f.len() == 2 && f.iter().zip(want).all(|(x, y)| (x / y - 1.0).abs() < 1e-9), "{f:?} against {want:?}");
    assert!((want[0] - 166.7819772).abs() < 1e-6 && (want[1] - 574.0399595).abs() < 1e-6, "{want:?}");
    assert_eq!(m.rigid, ["line 1 of root/a/rotor~root/a/shaft (belt-drive)", "line 2 of root/a/rotor~root/a/shaft (belt-drive)"]);
}

#[test]
fn a_joint_supporting_a_springs_end_is_released() {
    let m = of(r#"(import "std")
        (body anchor (shape (box 2 2 2)) (attr density 1g/cm3))
        (body carriage (shape (box 40 40 10)) (attr density 1g/cm3))
        (body pulley (shape (cylinder-z 10 6)) (attr density 1g/cm3) (attr spin-inertia 500g*mm2))
        (assembly (m (c 0))
          (instance a anchor (at (move -300 0 0)))
          (instance cart carriage (at (move 0 0 -20)) (slide x 0))
          (instance p pulley (at (move 0 0 20) (frame-of cart)) (turn z 0))
          (relate a p (belt-span (vec (vec -200 10 0) (vec c 10 0)) 50N 0.95 (tensile-stiffness 10000N)))
          (relate p a (belt-span (vec (vec c -10 0) (vec -200 -10 0)) 50N 0.95 (tensile-stiffness 10000N))))
        (assembly root (instance m (m 0)))"#)
    .unwrap_or_else(|e| panic!("{}", e.message));
    let along = hz(1e6 * 100.0 / (mass(&m, "root/m/cart") + mass(&m, "root/m/p")));
    let turn = hz(1e6 * 100.0 * 100.0 / 500.0);
    let f: Vec<f64> = m.modes.iter().map(|x| x.frequency).collect();
    assert!(f.len() == 2 && (f[0] / along - 1.0).abs() < 1e-9 && (f[1] / turn - 1.0).abs() < 1e-9, "{f:?} against {along} {turn}");
    assert!((turn - 711.76).abs() < 0.01 && (along - 376.3).abs() < 1.0, "{along} {turn}");
    assert_eq!(m.released, ["root/m/p", "root/m/cart"]);
}

#[test]
fn a_body_tied_only_by_drives_to_a_released_joint_is_refused() {
    let e = of(r#"(import "std")
        (body rotor (shape (cylinder-z 5 10)) (attr density 1g/cm3) (attr spin-inertia 1000g*mm2))
        (body shaft (shape (cylinder-z 5 10)) (attr density 1g/cm3) (attr spin-inertia 3000g*mm2))
        (body arm (shape (cylinder-z 5 10)) (attr density 1g/cm3) (attr spin-inertia 50000g*mm2))
        (assembly (m (s 0))
          (instance rotor rotor (at) (turn z (* 2 s)) (stiffness 20000N*mm))
          (instance shaft shaft (at (move 200 0 0)) (turn z s))
          (instance arm arm (at (move 200 0 50)) (turn z (/ s 5)))
          (relate rotor shaft (belt-drive 10 20 50N 0.95 (tensile-stiffness 10000N))))
        (assembly root (instance a (m 0)))"#)
    .err()
    .expect("refused");
    assert!(e.message.contains("root/a/arm (with a.s)") && e.hint.as_ref().is_some_and(|h| h.contains("gear-mesh")), "{} | {:?}", e.message, e.hint);
}

#[test]
fn a_body_no_joint_moves_shares_its_coordinates_mode() {
    let m = of(r#"(import "std") (body b (shape (box 100 100 100)) (attr density 1g/cm3))
        (assembly (axis (s 0))
          (instance b b (at) (slide x s) (stiffness 100N/mm))
          (instance c b (at (move s 300 0))))
        (assembly root (instance a (axis 0)))"#)
    .unwrap();
    let want = hz(1e6 * 100.0 / (mass(&m, "root/a/b") + mass(&m, "root/a/c")));
    assert!(m.modes.len() == 1 && (m.modes[0].frequency / want - 1.0).abs() < 1e-12, "{}", m.modes[0].frequency);
    let c = m.modes[0].moves.iter().find(|x| x.joint == "root/a/c").expect("the body's share");
    assert!(c.motion.is_none() && (c.energy - 0.5).abs() < 1e-6, "{:?} {}", c.motion, c.energy);
}

#[test]
fn a_joints_stiffness_clause_is_checked() {
    let src = |clauses: &str| {
        format!(
            r#"(import "std") (body b (shape (box 100 100 100)) (attr density 1g/cm3))
            (assembly (axis (s 0)) (instance b b (at) {clauses}))
            (assembly root (instance a (axis 0)))"#
        )
    };
    let err = |src: &str| Doc::load_str_in(&REGISTRY, src, "modes.ink", Path::new("."), &[]).err().map(|e| e.message).unwrap_or_default();
    assert!(err(&src("(slide x s) (stiffness 1N/mm) (stiffness 2N/mm)")).contains("stiffness"));
    assert!(err(&src("(stiffness 100N/mm)")).contains("stiffness"));
    assert!(err(&src("(slide x s) (stiffness (* 1N/mm (* 100 (/ t 1s))))")).contains("not of x y z or t"));
    let e = of(&src("(slide x s) (stiffness -5N/mm)")).err().expect("refused");
    assert!(e.message.contains("at least 0"), "{}", e.message);
}

#[test]
fn two_stiff_joints_on_one_coordinate_ring_apart() {
    let m = of(r#"(import "std") (body b (shape (box 100 100 100)) (attr density 1g/cm3))
        (assembly (grip (w 0))
          (instance l b (at (move -100 0 0)) (slide x (neg w)) (stiffness 100N/mm))
          (instance r b (at (move 100 0 0)) (slide x w) (stiffness 25N/mm)))
        (assembly root (instance g (grip 0)))"#)
    .unwrap();
    let k = |k: f64, b: &str| hz(1e6 * k / mass(&m, b));
    let f: Vec<f64> = m.modes.iter().map(|x| x.frequency).collect();
    let want = [k(25.0, "root/g/r"), k(100.0, "root/g/l")];
    assert!(f.len() == 2 && f.iter().zip(want).all(|(a, b)| (a / b - 1.0).abs() < 1e-12), "{f:?} against {want:?}");
}

#[test]
fn a_belts_numbers_are_checked_as_effort_checks_them() {
    let src = || axis("5478.7", "0", " (stiffness 22500N*mm)");
    let e = of(&src().replace("(tensile-stiffness EA)", "EA")).err().expect("refused");
    assert!(e.message.contains("16903 back") && e.hint.as_ref().is_some_and(|h| h.contains("(tensile-stiffness EA)")), "{} | {:?}", e.message, e.hint);
    let e = of(&src().replacen("50N 0.95 (tensile-stiffness EA)", "-5N 0.95 (tensile-stiffness EA)", 1)).err().expect("refused");
    assert!(e.message.contains("is -5: it is a tension"), "{}", e.message);
    let e = of(&src().replacen("50N 0.95 (tensile-stiffness EA)", "(* 1e308N 10) 0.95 (tensile-stiffness EA)", 1)).err().expect("refused");
    assert!(e.message.contains("is inf: it is a tension, at least 0 and finite"), "{}", e.message);
    let e = of(&src().replacen("50N 0.95 (tensile-stiffness EA)", "50N 1.5 (tensile-stiffness EA)", 1)).err().expect("refused");
    assert!(e.message.contains("1.5 forward") && e.hint.is_none(), "{} | {:?}", e.message, e.hint);
}

/// By hand: the characteristic cubic of k_L (x - a)^2 + k_R (b - x)^2 + k_T (a - b)^2 + (k_h / R^2) a^2.
#[test]
fn a_belt_axis_with_an_idler_rings_at_its_three_mass_frequencies() {
    let r = 20.0 / std::f64::consts::PI;
    let ea = 16903.0;
    let m = of(&axis("5478.7", "2000", " (stiffness 5000N*mm)")).unwrap_or_else(|e| panic!("{}", e.message));
    let cart = mass(&m, "root/a/cart");
    let (kl, kr, kt, kh) = (ea / 295.0, ea / 295.0, ea / 600.0, 5000.0 / (r * r));
    let mm = [cart, 5478.7 / (r * r), 2000.0 / (r * r)];
    let kk = [[kl + kr, -kl, -kr], [-kl, kl + kt + kh, -kt], [-kr, -kt, kr + kt]];
    let det = |w2: f64| {
        let a: Vec<Vec<f64>> = (0..3).map(|i| (0..3).map(|j| kk[i][j] - if i == j { w2 * mm[i] } else { 0.0 }).collect()).collect();
        a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1]) - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0]) + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0])
    };
    let mut roots = Vec::new();
    let grid: Vec<f64> = (0..4000).map(|i| 1e-4 * 10f64.powf(i as f64 / 400.0)).collect();
    for w in grid.windows(2) {
        let (mut a, mut b) = (w[0], w[1]);
        if det(a).signum() == det(b).signum() {
            continue;
        }
        for _ in 0..200 {
            let c = 0.5 * (a + b);
            if det(a).signum() == det(c).signum() { a = c } else { b = c }
        }
        roots.push(hz(1e6 * 0.5 * (a + b)));
    }
    let f: Vec<f64> = m.modes.iter().map(|x| x.frequency).collect();
    assert_eq!(roots.len(), 3, "{roots:?}");
    assert!(f.len() == 3 && f.iter().zip(&roots).all(|(a, b)| (a / b - 1.0).abs() < 1e-9), "{f:?} against {roots:?}");
}

#[test]
fn a_joint_held_by_its_stiffness_rings_and_nothing_held_is_refused() {
    let src = |k: &str| {
        format!(
            r#"(import "std") (body b (shape (box 100 100 100)) (attr density 1g/cm3))
            (assembly (axis (s 0)) (instance b b (at) (slide x s){k}))
            (assembly root (instance a (axis 0)))"#
        )
    };
    let m = of(&src(" (stiffness 100N/mm)")).unwrap();
    let want = hz(1e6 * 100.0 / mass(&m, "root/a/b"));
    assert!(m.modes.len() == 1 && (m.modes[0].frequency / want - 1.0).abs() < 1e-12, "{}", m.modes[0].frequency);
    assert!((want - 50.33).abs() < 0.01, "{want}");
    let e = of(&src("")).err().expect("refused");
    assert!(e.message.contains("states a stiffness"), "{}", e.message);
}

#[test]
fn a_soft_modes_frequency_is_independent_of_a_stiff_neighbor() {
    let m = of(r#"(import "std") (body b (shape (box 50 50 50)) (attr mass 1000g))
(assembly root (instance soft b (at) (slide x 0) (stiffness 1N/mm))
 (instance stiff b (at (move 0 100 0)) (slide x 0) (stiffness 1e15N/mm)))"#)
    .unwrap();
    assert!((m.modes[0].frequency - hz(1000.0)).abs() < 1e-7, "{}", m.modes[0].frequency);
    let m = of(r#"(import "std") (body b (shape (box 50 50 50)) (attr mass 1000g))
(assembly root (instance soft b (at (move 0 300 0)) (slide x 0) (stiffness 1N/mm))
 (instance a b (at) (slide x 0)) (instance c b (at (move 100 0 0)) (slide x 0))
 (relate a c (belt-span (vec (vec 0 0 0) (vec 100 0 0)) 1N 1 (tensile-stiffness 1e17N))))"#)
    .unwrap();
    let f: Vec<f64> = m.modes.iter().map(|x| x.frequency).collect();
    assert!(f.len() == 3 && f[0] == 0.0 && (f[1] - hz(1000.0)).abs() < 1e-7 && (f[2] / hz(2e18) - 1.0).abs() < 1e-9, "{f:?}");
}

/// The soft mode by hand: sqrt(1e6 x 1 x (1/2000 + 1/1000)) / 2 pi.
#[test]
fn a_free_chain_of_a_stiff_and_a_soft_span_is_free() {
    let m = of(r#"(import "std") (body b (shape (box 50 50 50)) (attr mass 1000g))
(assembly root (instance a b (at) (slide x 0)) (instance c b (at (move 100 0 0)) (slide x 0)) (instance e b (at (move 200 0 0)) (slide x 0))
 (relate a c (belt-span (vec (vec 0 0 0) (vec 100 0 0)) 1N 1 (tensile-stiffness 1e17N)))
 (relate c e (belt-span (vec (vec 100 0 0) (vec 200 0 0)) 1N 1 (tensile-stiffness 100N))))"#)
    .unwrap();
    let f: Vec<f64> = m.modes.iter().map(|x| x.frequency).collect();
    assert!(f.len() == 3 && f[0] == 0.0 && (f[1] / hz(1500.0) - 1.0).abs() < 1e-9, "{f:?}");
}

#[test]
fn opposed_unstretched_belts_have_one_spans_stiffness() {
    let src = r#"(import "std")
    (body block (shape (box 50 50 50)) (attr mass 1000g))
    (assembly root
      (instance left block (at (move -100 0 0)))
      (instance cart block (at) (slide x 0))
      (instance right block (at (move 100 0 0)))
      (relate left cart (belt-span (vec (vec -100 0 0) (vec 0 0 0)) 0 1 (tensile-stiffness 1000N)))
      (relate cart right (belt-span (vec (vec 0 0 0) (vec 100 0 0)) 0 1 (tensile-stiffness 1000N))))"#;
    let m = of(src).unwrap();
    assert!((m.modes[0].frequency - hz(10000.0)).abs() < 1e-6, "{}", m.modes[0].frequency);
    let rounded = src.replace("(vec 100 0 0)", "(vec 100 0.000005 0)");
    let m = of(&rounded).unwrap();
    assert!((m.modes[0].frequency - hz(10000.0)).abs() < 1e-6);
    let mismatched = src.replacen("tensile-stiffness 1000", "tensile-stiffness 500", 1);
    assert!(of(&mismatched).err().unwrap().message.contains("both directions of displacement"));
    let taut = of(&src.replace("0 1 (tensile-stiffness", "1N 1 (tensile-stiffness")).unwrap();
    assert!((taut.modes[0].frequency - hz(20000.0)).abs() < 1e-6);
}
