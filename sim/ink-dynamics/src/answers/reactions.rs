use super::{asserts_at, claim_value, claims_at_moment, every_claim_at, every_value, load_error, model, near, reacting, rotor, words};
use ink_lang::claims::Status;

#[test]
fn a_tolerance_only_a_reaction_reads_leaves_the_effort_decided() {
    let c = every_claim_at(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (param T 6 (tol -0.1 0.1))
        (body bar (shape (move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3))
        (body plate (shape (move (box 200 200 T) 0 0 -100)) (attr density 2.7g/cm3))
        (assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle) (effort-limits -130N*mm 130N*mm)))
        (assembly root (instance p (pendulum (* 60 (sin (* 180deg/s t))))) (instance plate plate))
        (require held (value (nth (reaction root (at)) 2) > 0))"#,
        &[],
    );
    let of = |n: &str| c.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {c:?}"));
    assert_eq!(of("effort-limits:root/p/bar").1, Status::Holds, "{c:?}");
    assert!(of("held").1 == Status::Unknown && words(&of("held").2).contains(&"T"), "{c:?}");
}

#[test]
fn a_spin_only_a_reaction_carries_leaves_the_efforts_steps_alone() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        (body link (shape (move (box 150 10 10) 75 0 0)) (attr density 2.7g/cm3))
        (body fan (shape (cylinder-z 40 5)) (attr density 1.2g/cm3))
        (assembly (arm (th 0)) (instance link link (at) (turn y th) (effort-limits -1e6N*mm 1e6N*mm)))
        (assembly root (instance a (arm (* 30 (sin (* 180deg/s t))))) (instance fan fan (at (move 0 200 0)) (turn z (* 360 100 (/ t 1s)))))"#;
    let alone = model(src).steps((0.0, 2.0));
    let cli = reacting(src, &["root", "root/a/link"], false).unwrap().steps((0.0, 2.0));
    assert!(alone.ends == cli.ends && cli.loose.is_empty(), "{} steps alone, {} with the reactions ({} loose)", alone.ends.len() - 1, cli.ends.len() - 1, cli.loose.len());
    let c = every_claim_at(&format!("{src}\n(require up (value (nth (reaction root) 2) > 0))"), &[]);
    assert!(c.iter().all(|x| x.1 == Status::Holds), "{c:?}");
}

#[test]
fn a_reaction_claim_leaves_an_effort_claim_alone_and_decides_with_its_band() {
    let c = every_claim_at(&format!("{ROTOR_FAST}\n(def r (reaction root/s/disc (at)))\n(require fz-under (value (nth r 2) < 80N))\n(require fz-over (value (nth r 2) > 0))"), &[]);
    let of = |n: &str| c.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {c:?}"));
    assert_eq!(of("effort-limits:root/s/disc").1, Status::Holds, "{c:?}");
    assert_eq!(of("fz-under").1, Status::Holds, "{c:?}");
    assert_eq!(of("fz-over").1, Status::Fails, "{c:?}");
}

#[test]
fn a_second_load_location_cannot_shorten_the_lever_arm() {
    let arm = |at: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (body b (shape (box 10 10 10)) (attr density 1g/cm3))
            (assembly (arm (angle 0)) (instance b b (at) (turn z angle) (effort-limits -500N*mm 500N*mm)))
            (assembly root (instance a (arm (* 10 (/ t 1s)))))
            (load p root/a/b (force 0 1N 0) {at})"#
        )
    };
    let near = "(at (move 1 0 0))";
    let far = "(at (move 1000 0 0))";
    claim_value(&arm(near), "effort-limits:root/a/b", Status::Holds, 499.0, 1e-6);
    claim_value(&arm(far), "effort-limits:root/a/b", Status::Fails, -500.0, 1e-6);
    for pair in [format!("{far} {near}"), format!("{near} {far}")] {
        let e = load_error(&arm(&pair));
        assert!(e.contains("one (at FRAME) per load"), "{e}");
    }
}

#[test]
fn a_load_reading_a_reaction_is_refused() {
    let e = load_error(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body slider (shape (box 40 40 20)) (attr density 7.85g/cm3))
        (assembly (axis (x 0)) (instance s slider (at) (slide x x) (effort-limits -1e4N 1e4N)))
        (assembly root (instance a (axis (* 100 (sin (* 1rad/s t))))))
        (def n (reaction root/a/s (at)))
        (load friction root/a/s (force (* -0.3 (nth n 2)) 0 0))"#,
    );
    assert!(e.contains("the load friction reads a reaction") && e.contains("(slip R)"), "{e}");
}

#[test]
fn a_load_on_an_assembly_moving_inside_is_refused() {
    let e = match reacting(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body upper (shape (move (box 200 10 10) 100 0 0)) (attr density 2.7g/cm3) (frame elbow (at (move 200 0 0))))
        (body fore (shape (move (box 150 10 10) 75 0 0)) (attr density 2.7g/cm3) (frame tip (at (move 150 0 0))))
        (assembly (arm (sh 0) (el 0))
          (instance upper upper (at) (turn y sh) (effort-limits -1e6N*mm 1e6N*mm))
          (instance fore fore (frame-of upper elbow) (turn y el) (effort-limits -1e6N*mm 1e6N*mm)))
        (assembly root (instance a (arm (* 40 (sin (* 2 (/ t 1s)))) (* 30 (cos (* 3 (/ t 1s)))))))
        (load push root/a (force 0 0 -10N) (at (frame-of root/a/fore tip)))"#,
        &[],
        false,
    ) {
        Ok(_) => panic!("built"),
        Err(e) => e.message,
    };
    assert!(e.contains("the load on root/a") && e.contains("root/a/upper, root/a/fore"), "{e}");
}

#[test]
fn a_reaction_names_what_moves_with_it_unseparated() {
    let m = reacting(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body link (shape (move (box 150 10 10) 75 0 0)) (attr density 2.7g/cm3) (frame tip (at (move 150 0 0))))
        (body block (shape (box 20 20 20)) (attr density 7.85g/cm3))
        (body post (shape (move (box 10 10 100) 0 0 50)) (attr density 2.7g/cm3) (frame top (at (move 0 0 100))))
        (assembly (a (th 0)) (instance link link (at) (turn y th) (effort-limits -1e6N*mm 1e6N*mm)) (instance block block (frame-of link tip)))
        (assembly (b (th 0)) (instance link link (at) (turn y th) (effort-limits -1e6N*mm 1e6N*mm)) (instance block block (at (move 150 0 0) (rot-y th))))
        (assembly (c (th 0))
          (instance post post (at (move 150 0 -100)))
          (instance link link (at) (turn y th) (effort-limits -1e6N*mm 1e6N*mm))
          (instance block block (at (move 0 0 (* 0.5 (+ (nth (get (frame-of link tip) "origin") 2) (nth (get (frame-of post top) "origin") 2)))) (frame-of link tip))))
        (assembly root (instance a (a (* 30 (sin (* 1rad/s t))))) (instance b (b (* 30 (sin (* 1rad/s t)))) (at (move 0 300 0))) (instance c (c 0) (at (move 0 600 0))))"#,
        &["root/a/link", "root/b/link", "root/c/link"],
        false,
    )
    .unwrap();
    let with: Vec<&[String]> = m.reactions.iter().map(|r| &r.moves_with[..]).collect();
    assert!(with[0].is_empty() && with[1] == ["root/b/block"] && with[2] == ["root/c/block"], "{with:?}");
}

#[test]
fn an_unbounded_body_leaves_a_reaction_unfound() {
    let m = reacting(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body link (shape (move (box 150 10 10) 75 0 0)) (attr density 2.7g/cm3))
        (body floor (shape (+ z 50)) (attr density 1g/cm3))
        (assembly (arm (th 0)) (instance link link (at) (turn y th) (effort-limits -1e6N*mm 1e6N*mm)))
        (assembly root (instance a (arm (* 30 (sin (* 180deg/s t))))) (instance floor floor))"#,
        &["root", "root/a/link"],
        false,
    )
    .unwrap();
    let why = m.reaction_refusal(0, &m.at(0.3)).unwrap_or_default();
    assert!(m.reactions[0].unbounded == ["root/floor"] && why.contains("not proven bounded"), "{why}");
    assert!(m.reaction_refusal(1, &m.at(0.3)).is_none());
}

#[test]
fn a_departure_within_its_measure_gives_a_reaction_its_band() {
    let c = every_claim_at(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 12s)
        (body cart (shape (move (box 100 100 10) 0 0 -5)) (attr density 1g/cm3))
        (body wheel (shape (subtract (cylinder-z 20 5) (pattern-polar (move (cylinder-z 2 10) 15 0 0) 4))) (attr density 2.7g/cm3))
        (fn phase (a) (* 3 (/ a (+ 1 (* 100 (- (square (sin (* 0.01 a))) (- 1 (square (cos (* 0.01 a))))))))))
        (assembly (m (a 0)) (instance c cart (at) (slide x a) (effort-limits -1e4N 1e4N)) (instance w wheel (at (move 0 0 50)) (turn z (phase a))))
        (assembly root (instance m (m (* 110 (sin (/ (* pi (/ t 1s)) 2))))))
        (require up (value (nth (reaction root (at)) 2) > 0))"#,
        &[],
    );
    let up = c.iter().find(|x| x.0 == "up").unwrap();
    let unknown: f64 = up.3.rsplit("root/m/w (").next().and_then(|s| s.split(" g mm").next()).and_then(|s| s.parse().ok()).unwrap_or(f64::NAN);
    assert!(up.1 == Status::Holds && (0.01..0.03).contains(&unknown) && up.3.contains("a spinning body it carries moving it by no more than that"), "{unknown} {up:?}");
}

#[test]
fn a_rotor_that_repeats_about_its_own_line_has_its_real_imbalance() {
    let src = |off: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body wheel (shape (move (cylinder-z 250 200) {off} 0 0)) (attr density 7.85g/cm3))
        (assembly (spinner (a 0)) (instance w wheel (at (rot-x 90)) (turn z a) (effort-limits -1e9N*mm 1e9N*mm)))
        (assembly root (instance s (spinner (* 360 100 (/ t 1s)))))
        (def r (reaction root/s/w (at)))
        (require fx (value (nth r 0) > -1e12N)) (require fz (value (nth r 2) > -1e12N))
        (require across (value (abs (nth r 0)) < 1N)) (require far (value (abs (nth r 0)) < 20000N))"#
        )
    };
    let weight = 308.269 * 9.81;
    let real = 308.269 * 2e-10 * (200.0 * std::f64::consts::PI).powi(2);
    for (t, turned) in [(0.0, 0.0f64), (0.00125, 45.0), (0.0025, 90.0), (0.004, 144.0)] {
        let c = claims_at_moment(&src("2e-7"), t);
        let of = |n: &str| c.iter().find(|x| x.0 == n).unwrap().3;
        near(of("fz") + real * turned.to_radians().sin() * 0.0, weight, 0.02 * weight, "the weight");
        near(of("fx"), -real * turned.to_radians().cos(), 0.02 * real, "its real imbalance, going round");
    }
    let c = every_claim_at(&src("2e-7"), &[]);
    let of = |n: &str| c.iter().find(|x| x.0 == n).unwrap();
    assert!(of("across").1 == Status::Holds && of("far").1 == Status::Holds, "{:?}", of("across"));
    let m = reacting(&src("2e-7"), &["root/s/w"], true).unwrap_or_else(|e| panic!("{}", e.message));
    let r = m.reactions.iter().position(|r| r.path == "root/s/w").expect("the wheel's joint's reaction");
    let unknown: f64 = m.unknown_at(r, 0.0).iter().map(|s| s.0).sum();
    assert_eq!(unknown, 0.0, "nothing is unknown of a wheel that repeats about its own line");
    let c = claims_at_moment(&src("0.3"), 0.0);
    near(c.iter().find(|x| x.0 == "fx").unwrap().3.abs(), 36510.0, 0.02 * 36510.0, "a real imbalance");
}

/// By hand: the slot, 0.3402 g at 12 mm, at 100 rev/s is 4.082e-6 kg m x (200 pi / s)^2 = 1.612 N.
#[test]
fn a_pulley_round_but_for_a_slot_has_the_slots_imbalance_and_the_slots_band() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body pulley (shape (subtract (cylinder-z 20 10) (cylinder-z 2.5 12) (move (box 14 3 3) 12 0 0))) (attr density 2.7g/cm3))
        (assembly (spinner (a 0)) (instance w pulley (at (rot-x 90)) (turn z a) (effort-limits -1e9N*mm 1e9N*mm)))
        (assembly root (instance s (spinner (* 360 100 (/ t 1s)))))
        (def r (reaction root/s/w (at)))
        (require fx (value (nth r 0) > -1e12N))"#;
    let slot = 126.0 * 2.7e-3 * 12.0 * 1e-6 * (200.0 * std::f64::consts::PI).powi(2);
    let c = claims_at_moment(src, 0.0);
    near(c.iter().find(|x| x.0 == "fx").unwrap().3.abs(), slot, 0.03 * slot, "the slot's imbalance");
    let m = reacting(src, &["root/s/w"], true).unwrap_or_else(|e| panic!("{}", e.message));
    let r = m.reactions.iter().position(|r| r.path == "root/s/w").expect("the pulley's joint's reaction");
    let unknown: f64 = m.unknown_at(r, 0.0).iter().map(|s| s.0).sum();
    assert!(unknown < 0.05 * slot, "what is not known of the slot, {unknown} N, beside the slot's {slot} N");
}

const ROTOR_FAST: &str = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
    (body disc (shape (subtract (cylinder-z 50 10) (move (cylinder-z 5 20) 30 0 0))) (attr density 7.85g/cm3))
    (assembly (spinner (a 0)) (instance disc disc (at (rot-x 90)) (turn z a) (effort-limits -1e4N*mm 1e4N*mm)))
    (assembly root (instance s (spinner (* 360 100 (/ t 1s)))))"#;

#[test]
fn a_reaction_claim_at_one_moment_reads_the_real_value() {
    let c = claims_at_moment(&format!("{ROTOR_FAST}\n(require under (value (nth (reaction root/s/disc (at)) 2) < 50N))"), 0.0625);
    let under = c.iter().find(|x| x.0 == "under").unwrap();
    assert!(under.1 == Status::Fails && (under.3 - 79.009).abs() < 0.1, "{under:?}");
}

#[test]
fn a_banded_claim_says_its_worst_case_and_its_widths() {
    let c = every_claim_at(
        &format!("{ROTOR_FAST}\n(def r (reaction root/s/disc (at)))\n(require fz-under (value (nth r 2) < 80N))\n(require fx-under (value (+ (nth r 0) (nth r 2)) < 120N))"),
        &[],
    );
    let of = |n: &str| c.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("no claim {n}: {c:?}"));
    assert_eq!(of("fz-under").1, Status::Holds, "{c:?}");
    let why = &of("fx-under").2;
    assert!(
        of("fx-under").1 == Status::Unknown && why.contains("reaction:root/s/disc.fx within 73.1") && why.contains("disc.fz within 73.1") && !why.contains(".mx"),
        "{:?}",
        of("fx-under")
    );
    let at = claims_at_moment(&format!("{ROTOR_FAST}\n(require w (value (nth (reaction root/s/disc (at)) 2) < 80N))"), 0.0625);
    assert_eq!(at[0].1, Status::Holds);
    let x = every_value(&format!("{ROTOR_FAST}\n(require fz-under (value (nth (reaction root/s/disc (at)) 2) < 80N))"), "fz-under");
    assert!((x - 79.226).abs() < 0.1, "a banded hold's value {x}");
}

#[test]
fn a_bearing_tilting_moment_claim_decides() {
    let c = every_claim_at(&format!("{ROTOR_FAST}\n(require mx-small (value (abs (nth (reaction root/s/disc) 3)) < 100N*mm))"), &[]);
    let mx = c.iter().find(|x| x.0 == "mx-small").unwrap();
    assert_eq!(mx.1, Status::Holds, "{mx:?}");
}

#[test]
fn a_path_with_no_joint_names_what_moves_with_it() {
    let m = reacting(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body link (shape (move (box 150 10 10) 75 0 0)) (attr density 2.7g/cm3) (frame tip (at (move 150 0 0))))
        (body bracket (shape (move (box 20 20 20) 10 0 0)) (attr density 2.7g/cm3) (frame end (at (move 20 0 0))))
        (body block (shape (box 20 20 20)) (attr density 7.85g/cm3))
        (assembly (g (th 0)) (instance link link (at) (turn y th) (effort-limits -1e6N*mm 1e6N*mm)) (instance bracket bracket (frame-of link tip))
          (instance block block (at (move 170 0 0) (rot-y th))))
        (assembly (h (th 0)) (instance link link (at) (turn y th) (effort-limits -1e6N*mm 1e6N*mm)) (instance bracket bracket (frame-of link tip))
          (instance block block (frame-of bracket end)))
        (assembly root (instance g (g (* 30 (sin (* 1rad/s t))))) (instance h (h (* 30 (sin (* 1rad/s t)))) (at (move 0 300 0))))"#,
        &["root/g/bracket", "root/h/bracket"],
        false,
    )
    .unwrap();
    assert!(m.reactions[0].moves_with == ["root/g/block"] && m.reactions[1].moves_with.is_empty(), "{:?} {:?}", m.reactions[0].moves_with, m.reactions[1].moves_with);
}

#[test]
fn a_claim_reading_two_reactions_takes_the_steps_of_both() {
    let c = every_claim_at(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 2s)
        (body bracket (shape (box 20 20 20)) (attr density 2.7g/cm3))
        (body disc (shape (cylinder-z 40 5)) (attr density 1.2g/cm3))
        (assembly root (instance b bracket (at (move 0 0 100))) (instance d disc (at (rot-x 90) (move 0 200 0)) (turn z (* 360 100 (/ t 1s)))))
        (def a (reaction root/b (at)))
        (def s (reaction root/d (frame-of root/d)))
        (require both (value (+ (nth a 2) (nth s 1)) > 0))"#,
        &[],
    );
    let both = c.iter().find(|x| x.0 == "both").unwrap();
    assert_eq!(both.1, Status::Fails, "{both:?}");
}

#[test]
fn a_load_an_assembly_declares_is_placed_with_it() {
    let base = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body leaf (shape (move (box 60 4 80) 30 0 -40)) (attr density 2.7g/cm3) (frame tip (at (move 60 0 -40))))"#;
    let root = r#"(assembly root (instance a (door (* 40 (/ t 1s)))) (instance b (door (* 40 (/ t 1s))) (at (rot-z 90) (move 100 0 0))))"#;
    let door = |spring: &str| format!("(assembly (door (angle 0)) (instance leaf leaf (at (move 0 0 120)) (turn z angle) (effort-limits -1e4N*mm 1e4N*mm)) {spring})");
    let own = model(&format!("{base} {} {root}", door("(load spring leaf (force 0 (* 1N (* -0.5 angle)) 0) (at (frame-of leaf tip)))")));
    let top = model(&format!(
        "{base} {} {root}
        (load sa root/a/leaf (force 0 (* 1N (* -0.5 (* 40 (/ t 1s)))) 0) (at (frame-of root/a/leaf tip)))
        (load sb root/b/leaf (force (* 1N (* 0.5 (* 40 (/ t 1s)))) 0 0) (at (frame-of root/b/leaf tip)))",
        door("")
    ));
    let none = model(&format!("{base} {} {root}", door("")));
    for t in [0.1, 0.5, 0.9] {
        let (a, b, c) = (own.at(t), top.at(t), none.at(t));
        for k in 0..2 {
            near(a.effort[k], b.effort[k], 1e-9 * b.effort[k].abs().max(1.0), "an assembly's load against the same load at the top level");
            assert!((a.effort[k] - c.effort[k]).abs() > 100.0, "the spring moves the effort at {t}: {} {}", a.effort[k], c.effort[k]);
        }
    }
}

#[test]
fn a_slide_carries_axial_force_along_its_declared_axis() {
    let src = r#"(import "std")
        (gravity -10m/s2 0 0)
        (body block (shape (box 50 50 50)) (attr mass 1000g))
        (assembly (axis (s 0)) (instance c block (at) (slide x s) (effort-limits -20N 20N)))
        (assembly root (instance a (axis 0)))
        (require axial-rating (value (abs (nth (reaction root/a/c) 0)) < 5N))"#;
    let cs = claims_at_moment(src, 0.0);
    let c = cs.iter().find(|c| c.0 == "axial-rating").unwrap();
    assert!(c.1 == Status::Fails && (c.3 - 10.0).abs() < 1e-6, "{c:?}");
}

#[test]
fn a_bearing_claim_measures_the_component_peak_in_its_frame() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
(body block (shape (box 50 50 50)) (attr mass 1000g))
(assembly (axis (s 0)) (instance c block (at) (slide x s)))
(assembly root (instance m (axis 0)))
(load push root/m/c (force 0 (* 1N (+ 9 (cos (* 2 pi (- (/ t 1s) 0.25))))) 0))
(require bearing (value (abs (nth (reaction root/m/c (at)) 1)) <= 9.9999N))"#;
    claim_value(src, "bearing", Status::Fails, 10.0, 1e-7);
}

#[test]
fn a_reaction_within_its_masses_accuracy_of_its_bound_is_not_decided() {
    let r = asserts_at(&rotor("12.806", "(require held (value (nth (reaction root/j/r) 5) < 12.806N*mm))"), &[]).into_iter().find(|x| x.name == "held").unwrap();
    assert_ne!(r.check.status, Status::Fails, "{:?}", r.check.evidence);
}

#[test]
fn a_snapped_off_axis_imbalance_recenters_its_band_and_preserves_axial_inertia() {
    // Unit check: when `known_round` snaps a transverse first moment `h = E` to zero,
    // it reports `snapped[0] == h` (so the caller's band radius `E + |h| == 2E` encloses
    // the full `[0, 2E]` range) and preserves exact spin-axis inertia `I_cm_zz + m r^2`.
    let mass = 10.0;
    let r = 0.5;
    let c = [r, 0.0, 2.0];
    let i_cm = [[4.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 8.0]];
    let axis = ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
    let h = mass * r;
    let (proj_c, proj_i, made, snapped) = crate::model::spin_known_round(mass, c, &i_cm, axis, [h, 100.0]);
    assert_eq!(proj_c, [0.0, 0.0, 2.0]);
    assert!(made[0], "center should snap when h == known1");
    assert!((snapped[0] - h).abs() <= 1e-12, "snapped[0] = {}, want {h}", snapped[0]);
    let want_izz = i_cm[2][2] + mass * r * r;
    assert!((proj_i[2][2] - want_izz).abs() <= 1e-12, "I_zz = {}, want {want_izz}", proj_i[2][2]);

    // Unit check: projecting a radial first-moment perturbation `dh` (at fixed raw second moments
    // about the nominal center `c = [r, 0, 2]`) onto the spin axis preserves the exact linear
    // `2 * r * dh` spin-axis inertia sensitivity (instead of only the quadratic `-dh^2 / m`).
    let dh = 0.25;
    let dc = [dh / mass, 0.0, 0.0];
    let raw_di = [[0.0, 0.0, 0.0], [0.0, -dh * dh / mass, 0.0], [0.0, 0.0, -dh * dh / mass]];
    let mut delta = (0.0, dc, raw_di);
    crate::model::spin_project_measure(mass, c, proj_c, axis, [true, true], true, false, &mut delta);
    assert_eq!(delta.1, [0.0, 0.0, 0.0], "transverse center delta projected out");
    assert!((delta.2[2][2] - 2.0 * r * dh).abs() <= 1e-12, "dI_zz = {}, want {}", delta.2[2][2], 2.0 * r * dh);

    // Unit check: large axial offset (`1e8 mm`) must NOT erase the `2 * r * dh` axial inertia
    // sensitivity through `z^2` cancellation, on either the z axis or a tilted axis `(0.6, 0, 0.8)`.
    let c_far = [r, 0.0, 1e8];
    let proj_far = [0.0, 0.0, 1e8];
    let mut delta_far = (0.0, dc, raw_di);
    crate::model::spin_project_measure(mass, c_far, proj_far, axis, [true, true], true, false, &mut delta_far);
    assert!((delta_far.2[2][2] - 2.0 * r * dh).abs() <= 1e-12, "far-z dI_zz = {}, want {}", delta_far.2[2][2], 2.0 * r * dh);

    // Tilted axis regression: `u = (0.6, 0, 0.8)`, axial offset `1e8`, mass `10`, `dc = (0.8, 1e-9, -0.6)`,
    // `r0 = (0, 0.5, 0)`, fixed raw second moments (`raw_di = -m (|dc|^2 I - dc dc^T)`).
    // Exact axial inertia delta is `u^T dI u = 2 * m * (r0 · dc_perp) = 2 * 10 * 0.5 * 1e-9 = 1e-8`.
    let u_tilt = [0.6, 0.0, 0.8];
    let axis_tilt = ([0.0, 0.0, 0.0], u_tilt);
    let r0_tilt = [0.0, 0.5, 0.0];
    let z_tilt = 1e8;
    let c_tilt = [z_tilt * u_tilt[0] + r0_tilt[0], z_tilt * u_tilt[1] + r0_tilt[1], z_tilt * u_tilt[2] + r0_tilt[2]];
    let proj_tilt = [z_tilt * u_tilt[0], z_tilt * u_tilt[1], z_tilt * u_tilt[2]];
    let dc_tilt = [0.8, 1e-9, -0.6];
    let dc_tilt2 = dc_tilt[0] * dc_tilt[0] + dc_tilt[1] * dc_tilt[1] + dc_tilt[2] * dc_tilt[2];
    let raw_di_tilt = std::array::from_fn(|a| std::array::from_fn(|b| -mass * ((if a == b { dc_tilt2 } else { 0.0 }) - dc_tilt[a] * dc_tilt[b])));
    let mut delta_tilt = (0.0, dc_tilt, raw_di_tilt);
    crate::model::spin_project_measure(mass, c_tilt, proj_tilt, axis_tilt, [true, true], true, false, &mut delta_tilt);
    let di_uu_tilt: f64 = (0..3).map(|a| (0..3).map(|b| u_tilt[a] * delta_tilt.2[a][b] * u_tilt[b]).sum::<f64>()).sum();
    let want_tilt = 2.0 * mass * (r0_tilt[1] * dc_tilt[1]);
    assert!((di_uu_tilt - want_tilt).abs() <= 1e-14, "tilted far-z dI_uu = {di_uu_tilt}, want {want_tilt}");

    // Unit check: snapping a center at `(r, 0, 0)` onto the z axis under a purely axial
    // first-moment perturbation `dh_z` preserves the joint-origin mixed moment `-r * dh_z` in `dI_xz`
    // when inertia is not projected (`round = [true, false]`).
    let c0 = [r, 0.0, 0.0];
    let proj_c0 = [0.0, 0.0, 0.0];
    let dh_z = 0.4;
    let mut delta_z = (0.0, [0.0, 0.0, dh_z / mass], [[0.0; 3]; 3]);
    crate::model::spin_project_measure(mass, c0, proj_c0, axis, [true, false], true, false, &mut delta_z);
    assert!((delta_z.1[2] - dh_z / mass).abs() <= 1e-12, "axial center delta preserved");
    assert!((delta_z.2[0][2] + r * dh_z).abs() <= 1e-12, "dI_xz = {}, want {}", delta_z.2[0][2], -r * dh_z);

    // Unit check: mass error `dm` about measurement origin `(r, 0, -L)` changes joint `I_xz` by
    // `r * L * dm` both when `c = (r, 0, 0)` snaps AND when `c = (0, 0, 0)` is already on-axis
    // (`snapped_center = false`, as in `own_round` where `round = [true; 2]` still projects `I_xz`).
    let dm = 0.2;
    let big_l = 100.0;
    let rse_snapped = crate::model::spin_radial_shift_error(c0, [r, 0.0, -big_l], axis, true, 0.0, dm);
    assert!(rse_snapped >= r * big_l * dm, "snapped radial_shift_error {rse_snapped} must enclose r * L * dm = {}", r * big_l * dm);
    let rse_on_axis = crate::model::spin_radial_shift_error([0.0, 0.0, 0.0], [r, 0.0, -big_l], axis, false, 0.0, dm);
    assert!(rse_on_axis >= r * big_l * dm, "on-axis radial_shift_error {rse_on_axis} must enclose r * L * dm = {}", r * big_l * dm);
    // Unit check: with zero measurement error (`known == 0`), `known_round` must NOT snap small real
    // departures (e.g. a 4 mm cube `2^-30` mm off-axis, or a `4 x (4 + 2^-28) x 4` box), keeping them
    // in the model instead of discarding them.
    let tiny_r = 2.0_f64.powi(-30);
    let cube_i = [[10.0, 0.0, 0.0], [0.0, 10.0 + 2.0_f64.powi(-28), 0.0], [0.0, 0.0, 10.0]];
    let (kept_c, kept_i, kept_made, kept_snapped) = crate::model::spin_known_round(mass, [tiny_r, 0.0, 0.0], &cube_i, axis, [0.0, 0.0]);
    assert_eq!(kept_made, [false, false], "zero known error must not snap nominal departures");
    assert_eq!(kept_snapped, [0.0, 0.0]);
    assert_eq!(kept_c[0], tiny_r, "off-axis cube center must remain at {tiny_r}");
    assert_eq!(kept_i[1][1] - kept_i[0][0], 2.0_f64.powi(-28), "transverse inertia difference must be preserved");

    // Unit check: projecting an exact-symmetric body onto its coordinate symmetry axis `e_z`
    // preserves its full axial COM error `(0, 0, dc_z)` intact (even if the joint axis is tilted
    // by `1e-5` rad, its component transverse to the joint is never zeroed) and avoids injecting
    // a bogus `2 m r0 · dc_perp` parallel-axis shift into `d.2`.
    let mut exact_d = (0.0, [0.1, -0.2, 0.3], [[1.0, 2.0, 3.0], [2.0, 4.0, 5.0], [3.0, 5.0, 6.0]]);
    let off_c = [40.0, 0.0, 10.0];
    crate::model::spin_project_measure(mass, off_c, off_c, (off_c, [0.0, 0.0, 1.0]), [true, true], false, true, &mut exact_d);
    assert_eq!(exact_d.1, [0.0, 0.0, 0.3], "exact symmetry projection keeps axial COM error along symmetry axis");
    assert_eq!(exact_d.2[2][2], 6.0, "exact symmetry projection does not inject spurious 2 m r0 * dc_perp shift");
    assert_eq!(exact_d.2[0][2], 0.0, "exact 2-fold projection zeroes mixed I_xz");
    assert_eq!(exact_d.2[1][2], 0.0, "exact 2-fold projection zeroes mixed I_yz");

    // Unit check: `radial_shift_error` at axially offset center `(0, 0, 11)` with `m.about = (0.01, 0, 1)`
    // (`snapped_center = false`): projecting CM inertia removes `m/(m+dm) * dm * 0.01 * 10 ≈ 0.0196` from `I_xz`.
    let removed_ixz = (mass / (mass + dm)) * dm * 0.01 * 10.0;
    let rse_axial_c = crate::model::spin_radial_shift_error([0.0, 0.0, 11.0], [0.01, 0.0, 1.0], axis, false, 0.0, dm);
    assert!(rse_axial_c >= removed_ixz, "axially offset center radial_shift_error {rse_axial_c} must enclose removed I_xz {removed_ixz}");

    // Model-level regression: two nearly-cancelling off-axis holes (radius 2, height 5,
    // at x = +15 and x = -15.03 mm) in a spinning aluminum disc at constant 1000 rad/s.
    // The true transverse first moment (h_real ~ 0.00509 g*mm) lies inside the parts'
    // measurement error (E ~ 0.00668 g*mm), so the estimate snaps to zero; recentering
    // the uncertainty band to `E + |h|` (~ 0.01157 N) must keep the band above `E + |h|`
    // and prevent a false `Holds` at 0.008 N (which lies inside `[h - E, h + E]`).
    let w = 1000.0f64;
    let deg_per_s = w.to_degrees();
    let wheel_src = |z_off: f64, reqs: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 0.01s)
            (body wheel (shape (subtract (cylinder-z 20 5)
                (move (cylinder-z 2 10) 15 0 0)
                (move (cylinder-z 2 10) -15.03 0 0))) (attr density 2.7g/cm3))
            (assembly rotor (instance w wheel (at (move 0 0 {z_off}))))
            (assembly (spinner (a 0)) (instance r rotor (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm)))
            (assembly root (instance s (spinner (* {deg_per_s} (/ t 1s)))))
            (load preload root/s/r/w (force 0 0 -10N))
            (def r (reaction root/s/r (at)))
            {reqs}"#
        )
    };
    let src = wheel_src(0.0, "(require tight (value (abs (nth r 0)) < 0.008N))\n(require wide (value (abs (nth r 0)) < 1N))");
    let m = reacting(&src, &["root/s/r"], true).unwrap_or_else(|e| panic!("{}", e.message));
    let mr = m.made_round.iter().find(|b| b.body == "root/s/r/w").expect("expected snapped wheel in made_round");
    let r_idx = m.reactions.iter().position(|r| r.path == "root/s/r").unwrap();
    let (f_nom, _) = m.at(0.0).reactions[r_idx].local();
    assert!(f_nom[0].abs() <= 1e-12 && f_nom[1].abs() <= 1e-12, "expected snapped transverse centrifugal force to be 0, got {:?}", f_nom);
    // Exact transverse first moment of the 0.03 mm hole offset: pi * 2^2 * 5 * 2.7e-3 * 0.03 g*mm.
    let h_real = std::f64::consts::PI * 4.0 * 5.0 * 2.7e-3 * 0.03;
    let f_real = 1e-6 * h_real * w * w;
    let f_band: f64 = m.unknown_at(r_idx, 0.0).iter().map(|s| s.0).sum();
    // Measured error alone is ~0.00668 N; recentering adds the snapped estimate (~f_real ~ 0.00509 N),
    // so the reported `made_round.first` and reaction band must match `E + |h|` (> 0.011 N).
    assert!((f_band - 1e-6 * mr.first * w * w).abs() <= 1e-9, "f_band {f_band} vs made_round {}", 1e-6 * mr.first * w * w);
    assert!(f_band > 0.006 + 0.9 * f_real, "recentered transverse centrifugal band {f_band} must enclose E + |h| (true force {f_real})");
    let cs = asserts_at(&src, &[]);
    let tight = cs.iter().find(|x| x.name == "tight").unwrap();
    let wide = cs.iter().find(|x| x.name == "wide").unwrap();
    assert_eq!(tight.check.status, Status::Unknown, "recentered band must prevent false Holds at 0.008 N (inside [h - E, h + E]): {:?}", tight.check);
    assert_eq!(wide.check.status, Status::Holds, "wide bound should still hold: {:?}", wide.check);

    // Axially offset rotor regression: mounting the same wheel at z = 100 mm from the joint
    // produces a transverse bearing moment `|z| * |h| * w^2` at the joint origin; the reaction
    // moment band must carry at least `|z| * f_band_off` (~1.29 N*mm vs ~0.13 N*mm without the lever arm).
    let z_off = 100.0;
    let off_src = wheel_src(z_off, "(require tight-m (value (abs (nth r 3)) < 0.8N*mm))\n(require wide-m (value (abs (nth r 3)) < 10N*mm))");
    let mo = reacting(&off_src, &["root/s/r"], true).unwrap_or_else(|e| panic!("{}", e.message));
    let r_off = mo.reactions.iter().position(|r| r.path == "root/s/r").unwrap();
    let f_band_off: f64 = mo.unknown_at(r_off, 0.0).iter().map(|s| s.0).sum();
    let m_band: f64 = mo.unknown_at(r_off, 0.0).iter().map(|s| s.1).sum();
    assert!(m_band >= z_off * f_band_off, "axial offset moment band {m_band} N*mm must carry |z| * f_band_off >= {}", z_off * f_band_off);
    let cs_off = asserts_at(&off_src, &[]);
    let tight_m = cs_off.iter().find(|x| x.name == "tight-m").unwrap();
    let wide_m = cs_off.iter().find(|x| x.name == "wide-m").unwrap();
    assert_eq!(tight_m.check.status, Status::Unknown, "axial lever-arm moment band must prevent false Holds at 0.8 N*mm: {:?}", tight_m.check);
    assert_eq!(wide_m.check.status, Status::Holds, "wide moment bound should hold: {:?}", wide_m.check);

    // Radially offset `own_round` regression: compare the same slotted wheel mounted on-axis
    // (`R = 0`) vs at radial offset `R = 50 mm` under simultaneous gimbal precession (`w_x = w_z = w`).
    // `Model::unknown` must add `R * first` into `d2`, increasing the moment band above the on-axis
    // wheel by at least `1e-6 * (R * first) * w^2`.
    let r_off_mm = 50.0;
    let rad_src = |r_mm: f64| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 0.01s)
            (body wheel (shape (subtract (cylinder-z 20 5) (move (cylinder-z 3 10) 12 0 0))) (attr density 2.7g/cm3))
            (assembly rotor (instance w wheel (at (move {r_mm} 0 0))))
            (assembly (spinner (a 0)) (instance r rotor (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm)))
            (assembly (gimbal (b 0) (a 0)) (instance s (spinner a) (at) (turn x b) (effort-limits -1e9N*mm 1e9N*mm)))
            (assembly root (instance g (gimbal (* {deg_per_s} (/ t 1s)) (* {deg_per_s} (/ t 1s)))))
            (def r (reaction root/g/s/r (at)))
            (require fx (value (abs (nth r 0)) < 1e9N))"#
        )
    };
    let mr_on = reacting(&rad_src(0.0), &["root/g/s/r"], true).unwrap_or_else(|e| panic!("{}", e.message));
    let r_on = mr_on.reactions.iter().position(|r| r.path == "root/g/s/r").unwrap();
    let m_band_on: f64 = mr_on.unknown_at(r_on, 0.0).iter().map(|s| s.1).sum();
    let mr_rad = reacting(&rad_src(r_off_mm), &["root/g/s/r"], true).unwrap_or_else(|e| panic!("{}", e.message));
    let entry_rad = mr_rad.made_round.iter().find(|b| b.body == "root/g/s/r/w").expect("expected own_round wheel in made_round");
    let r_rad = mr_rad.reactions.iter().position(|r| r.path == "root/g/s/r").unwrap();
    let m_band_rad: f64 = mr_rad.unknown_at(r_rad, 0.0).iter().map(|s| s.1).sum();
    let added = m_band_rad - m_band_on;
    assert!(entry_rad.first > 0.0, "expected positive first-moment band, got {}", entry_rad.first);
    let rad_contrib = 1e-6 * (r_off_mm * entry_rad.first) * w * w;
    assert!(added >= rad_contrib, "radially offset own_round added moment band {added} N*mm (off {m_band_rad} vs on {m_band_on}) must be >= R * first * w^2 ({rad_contrib} N*mm)");
    // Also isolate `Model::unknown`'s `shift_d2` term directly by subtracting the entire `entry_rad.second`
    // contribution (`d2_coeff = (1 + sqrt(2)) w^2`, `d1_coeff = 3 w^2` at `w_x = w_z = w`).
    let without_shift_d2 = 1e-6 * entry_rad.second * (4.0 + std::f64::consts::SQRT_2) * w * w;
    let shift_only = m_band_rad - without_shift_d2;
    assert!(
        shift_only >= 0.9 * rad_contrib,
        "Model::unknown radial shift_d2 contribution {shift_only} N*mm (m_band {m_band_rad} - without_shift {without_shift_d2}) must be >= 0.9 * R * first * w^2 ({rad_contrib} N*mm)"
    );

    // Span regression: a 4 mm cube mounted `2^-30` mm off-axis spun at `w = 1e6 rad/s` has a real
    // centrifugal force `m * r * w^2 = 0.1728 g * 2^-30 mm * 1e12 s^-2 * 1e-6 ≈ 1.609e-4 N`.
    // `Model::departure` must NOT drop this offset under `ROUNDING * reach`, so a claim
    // `(abs (nth r 0)) < 1e-4N` over the span must NOT falsely Hold.
    let w_fast = 1.0e6_f64;
    let deg_fast = w_fast.to_degrees();
    let cube_src = format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 0.01s)
        (body cube (shape (move (box 4 4 4) {tiny_r:.20} 0 0)) (attr density 2.7g/cm3))
        (assembly (spinner (a 0)) (instance c cube (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm)))
        (assembly root (instance s (spinner (* {deg_fast} (/ t 1s)))))
        (def r (reaction root/s/c (at)))
        (require tight (value (abs (nth r 0)) < 0.0001N))
        (require wide (value (abs (nth r 0)) < 0.001N))"#
    );
    let cs_cube = asserts_at(&cube_src, &[]);
    let cube_tight = cs_cube.iter().find(|x| x.name == "tight").unwrap();
    let cube_wide = cs_cube.iter().find(|x| x.name == "wide").unwrap();
    assert_ne!(cube_tight.check.status, Status::Holds, "2^-30 mm off-axis cube at 1e6 rad/s must not falsely Hold under 1e-4 N: {:?}", cube_tight.check);
    assert_eq!(cube_wide.check.status, Status::Holds, "wide bound 1e-3 N should hold: {:?}", cube_wide.check);

    // Group cancellation regression: two large opposite boxes (`±2.1e6 g*mm` first moment) bracketing
    // the same `2^-30` mm off-axis cube must NOT cancel the cube's `1.609e-4 N` load to zero.
    let cancel_src = format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 0.01s)
        (body big (shape (move (box 100 100 100) 1000 0 0)) (attr mass 2097.152g))
        (body cube (shape (move (box 4 4 4) {tiny_r:.20} 0 0)) (attr density 2.7g/cm3))
        (assembly rotor
          (instance a big (at))
          (instance c cube (at))
          (instance b big (at (rot-z 180))))
        (assembly (spinner (a 0)) (instance r rotor (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm)))
        (assembly root (instance s (spinner (* {deg_fast} (/ t 1s)))))
        (def r (reaction root/s/r (at)))
        (require tight (value (abs (nth r 0)) < 0.0001N))"#
    );
    let cs_cancel = asserts_at(&cancel_src, &[]);
    let cancel_tight = cs_cancel.iter().find(|x| x.name == "tight").unwrap();
    assert_ne!(cancel_tight.check.status, Status::Holds, "opposite large bodies must not cancel the 2^-30 mm cube's centrifugal force: {:?}", cancel_tight.check);
}
