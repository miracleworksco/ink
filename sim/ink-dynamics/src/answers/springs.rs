use super::{asserts_at, asserts_in, claims, claims_at_moment, doc, every_claim_at, load_error, model, near};
use ink_lang::claims::{Evidence, Status};

#[test]
fn a_sprung_drives_limit_jumps_are_steps_too() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (body cart (shape (box 100 30 30)) (attr mass 1kg))
        (assembly (axis (s 0)) (instance c cart (at) (slide x s) (effort-limits -1000N (* 1N (select (- (abs (- (/ t 1s) 0.123456)) 0.0001) 0.1 1000))) (stiffness 100N/mm)))
        (assembly root (instance a (axis (* 100 (/ t 1s) (/ t 1s)))))
        (springs) (require lag (value (abs (following-error root/a/c)) < 0.01))"#;
    let a = asserts_at(src, &[]).into_iter().find(|a| a.name == "effort-limits:root/a/c").unwrap();
    assert_eq!(a.check.status, Status::Fails);
}

#[test]
fn a_files_physics_is_what_it_says_not_what_it_reads() {
    let src = |springs: &str, read: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s) {springs}
            (body block (shape (box 50 50 50)) (attr mass 1000g))
            (assembly (axis (x 0)) (instance b block (at) (slide x x) (stiffness 100N/mm) (effort-limits -100N 100N)))
            (assembly root (instance a (axis (* 100 (/ t 1s) (/ t 1s)))))
            {read}"#
        )
    };
    let effort = |src: String| {
        let e = claims_at_moment(&src, 0.5).into_iter().find(|x| x.0 == "effort-limits:root/a/b").unwrap();
        100.0 - e.3
    };
    let read = "(require lag (value (abs (following-error root/a/b)) < 1))";
    near(effort(src("", "")), 0.2, 1e-9, "rigid: m a");
    let (said, said_and_read) = (effort(src("(springs)", "")), effort(src("(springs)", read)));
    assert!((said - said_and_read).abs() < 1e-9 && (said - 0.2).abs() > 1e-3, "with (springs), its spring's whether read or not: {said} and {said_and_read}");
    let why = load_error(&src("", read));
    assert!(why.contains("says no (springs)"), "{why}");
}

#[test]
fn a_claim_reads_a_following_error() {
    let src = |claim: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.1s)
            (body b (shape (box 100 100 100)) (attr density 1g/cm3))
            (assembly (axis (c 0)) (instance b b (at) (slide x c) (stiffness 100N/mm)) (instance f b (at (move 0 300 0))))
            (assembly root (instance a (axis (select (- (/ t 1s) 0.01) 5 0))))
            {claim}"#
        )
    };
    let status = |claim: &str| asserts_at(&src(claim), &[]).into_iter().find(|x| x.name == "lag").map(|x| (x.check.status, x.check.evidence)).unwrap();
    assert_eq!(status("(springs) (require lag (value (abs (following-error root/a/b)) < 5.001))").0, Status::Holds);
    assert_eq!(status("(springs) (require lag (value (* 0 (diff (following-error root/a/b) t)) < 1))").0, Status::Unknown);
    let invalid = src("(springs) (require lag (value (abs (following-error root/a/b)) < 5.001))")
        .replace("(axis (select (- (/ t 1s) 0.01) 5 0))", "(axis (+ (select (- (/ t 1s) 0.01) 5 0) (* 0 (diff (select (- (/ t 1s) 0.02) 0 1) t))))");
    let a = asserts_at(&invalid, &[]);
    assert!(a.iter().any(|r| r.name == "lag" && r.check.status == Status::Unknown));
    assert_eq!(status("(springs) (require lag (value (abs (following-error root/a/b)) < 5.0001))").0, Status::Unknown);
    assert_eq!(status("(springs) (require lag (value (abs (following-error root/a/b)) < 4.9999))").0, Status::Unknown);
    assert_eq!(status("(springs) (require lag (value (abs (following-error root/a/b)) < 4.99))").0, Status::Fails);
    let (st, why) = status("(springs) (require lag (value (abs (following-error root/a/f)) < 1))");
    assert!(st == Status::Unknown && format!("{why:?}").contains("is no joint released for springs (those are: root/a/b)"), "{st:?} {why:?}");
    let fed = src("(springs) (def lag (following-error root/a/b)) (command root/a/b (* -10 lag))").replace("(stiffness 100N/mm)", "(stiffness 100N/mm) (effort-limits -100N 100N)");
    let why = load_error(&fed.replace("(axis (select (- (/ t 1s) 0.01) 5 0))", "(axis (simulate 5))"));
    assert!(why.contains("reads a reaction, a tension, an RMS effort or a following error"), "{why}");
    let plain = src("(springs) (require lag (value (abs (following-error root/a/b)) < 1))").replace(" (stiffness 100N/mm)", "");
    let why = asserts_at(&plain, &[]).into_iter().find(|x| x.name == "lag").map(|x| format!("{:?}", x.check.evidence)).unwrap();
    assert!(why.contains("nothing under root states a stiffness"), "{why}");
}

fn sprung_block(span: &str, k: &str, extra_joint: &str, motion: &str, tail: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 {span})
        (body b (shape (box 100 100 100)) (attr mass 1000g))
        (assembly (axis (c 0)) (instance b b (at) (slide x c) (stiffness {k}) {extra_joint}))
        (assembly root (instance a (axis {motion})))
        (springs) (def lag (following-error root/a/b))
        {tail}"#
    )
}

#[test]
fn a_late_settling_claim_is_undecided_where_the_ringing_is_damped_away() {
    let src = sprung_block(
        "3s",
        "4430N/mm",
        "",
        "(select (- (/ t 1s) 0.01) 1.5e-4 0)",
        "(require late-under (value (select (- (/ t 1s) 2.5) 0 (abs lag)) < 1.02e-4)) (require late-over (value (select (- (/ t 1s) 2.5) 1 (abs lag)) > 1.2e-4))",
    );
    let a = asserts_at(&src, &[]);
    for n in ["late-under", "late-over"] {
        let c = &a.iter().find(|x| x.name == n).unwrap().check;
        assert!(c.status == Status::Unknown && format!("{:?}", c.evidence).contains("following-error:root/a/b"), "{n}: {:?} {:?}", c.status, c.evidence);
    }
}

#[test]
fn a_claim_inside_a_commands_jump_is_undecided() {
    let src = sprung_block("1s", "3947841.760435743N/mm", "", "(select (- (/ t 1s) 0.1) 0.00035 0)", "(require bad (value lag < 0.00018))");
    let status = |span| asserts_in(&src, &[], Some(span)).into_iter().find(|x| x.name == "bad").unwrap().check;
    let inside = status((0.100000000001, 0.1000000000011));
    assert_eq!(inside.status, Status::Unknown, "{:?}", inside.evidence);
    let after = status((0.1001, 0.1002));
    assert_eq!(after.status, Status::Fails, "{:?}", after.evidence);
}

#[test]
fn a_springs_rms_at_one_stiffness_does_not_cover_its_range() {
    let motion = "(* 0.1 (- 1 (cos (* (sqrt 100000) (/ t 1s)))))";
    let block = sprung_block("0.1s", "(* K 1N/mm)", "(actuator)", motion, "(require rms (value (effort-rms root/a/b) < 30N))");
    let src = format!("(param K 212.5 (tol -187.5 187.5)) {block}");
    let rms = |pinned: &[(&str, f64)]| asserts_at(&src, pinned).into_iter().find(|x| x.name == "rms").unwrap().check;
    // The midpoint passes, but the same drive resonates inside the range.
    assert_eq!(rms(&[("K", 212.5)]).status, Status::Holds);
    assert_eq!(rms(&[("K", 100.0)]).status, Status::Fails);
    let range = rms(&[]);
    assert_eq!(range.status, Status::Unknown, "{:?}", range.evidence);
    assert!(matches!(&range.evidence, Evidence::Unsolved(e) if e.message.contains("ranged 'K'")), "{:?}", range.evidence);
}

#[test]
fn a_springs_effort_claim_reads_its_spring() {
    let src = sprung_block("0.1s", "100N/mm", "(effort-limits -15N 15N)", "(* 0.1 (- 1 (cos (* (sqrt 100000) (/ t 1s)))))", "");
    let a = asserts_at(&src, &[]);
    let e = &a.iter().find(|x| x.name == "effort-limits:root/a/b").unwrap().check;
    let v = match e.evidence {
        Evidence::Value(v) => v,
        ref other => panic!("{other:?}"),
    };
    assert!(e.status == Status::Fails && v < 0.0, "{:?} {v}", e.status);
    assert!(e.inexact.notes.iter().any(|n| n.contains("its spring's force")), "{:?}", e.inexact.notes);
    let peak = crate::simulation(&doc(&src)).unwrap().unwrap().springs().joints[0].effort.unwrap();
    assert!((peak - 149.31).abs() < 0.05, "{peak} N");
    let status = |limits: f64, rms: &str| {
        let a = asserts_at(
            &format!("{} (require r (value (effort-rms root/a/b) < {rms}N))", src.replace("(effort-limits -15N 15N)", &format!("(effort-limits -{limits}N {limits}N)"))),
            &[],
        );
        let st = |n: &str| a.iter().find(|x| x.name == n).unwrap().check.status;
        (st("effort-limits:root/a/b"), st("r"))
    };
    assert_eq!(status(peak + 0.005, "63.8872"), (Status::Unknown, Status::Unknown));
    assert_eq!(status(peak - 0.005, "63.8874"), (Status::Unknown, Status::Unknown));
    assert_eq!(status(peak + 0.05, "63.92"), (Status::Holds, Status::Holds));
    let measured = |limits: f64| {
        let src = src
            .replace("(box 100 100 100)) (attr mass 1000g)", "(sphere 62.035)) (attr density 1g/cm3)")
            .replace("(effort-limits -15N 15N)", &format!("(effort-limits -{limits}N {limits}N)"));
        asserts_at(&src, &[]).into_iter().find(|x| x.name == "effort-limits:root/a/b").unwrap().check.status
    };
    assert_eq!((measured(peak + 0.05), measured(peak + 1.6)), (Status::Unknown, Status::Holds));
    let behind = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.1s)
        (body b (shape (box 100 100 100)) (attr density 1g/cm3))
        (assembly (axis (c 0))
          (instance arm b (at) (slide y c) (effort-limits -1000N 1000N))
          (instance s b (at (move 0 0 200) (frame-of arm)) (slide x 0) (stiffness 100N/mm)))
        (assembly root (instance a (axis (* 10 (/ t 1s) (/ t 1s)))))
        (springs) (def lag (following-error root/a/s))"#;
    let a = asserts_at(behind, &[]);
    let e = &a.iter().find(|x| x.name == "effort-limits:root/a/arm").unwrap().check;
    assert!(
        e.status == Status::Unknown && format!("{:?}", e.evidence).contains("move what the file's simulation releases for its springs (root/a/s)"),
        "{:?} {:?}",
        e.status,
        e.evidence
    );
}

#[test]
fn springs_enter_a_simulation_where_a_following_error_is_read() {
    let src = |extra: &str| {
        format!(
            r#"(import "std") (import "../tests/fixtures/dynamics/stepper.ink" as m) (gravity 0 0 -9.81m/s2) (t-span 0 1s)
            (body bar (shape (move (rounded-box 20 300 10 2) 0 150 0)) (attr density 2.7g/cm3))
            (body cart (shape (box 100 100 100)) (attr mass 2kg))
            (assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle)))
            (assembly (axis (x 0)) (instance c cart (at (move 200 0 0)) (slide x x)) (instance motor (m.drive (* x 9))))
            (def swing (simulate 60))
            (assembly root (instance p (pendulum swing)) (instance a (axis (* 20 (- 1 (cos (* 360deg/s t)))))))
            (require swing-within (value (abs swing) < 60.01))
            {extra}"#
        )
    };
    let a = asserts_at(&src(""), &[]);
    let status = |n: &str| a.iter().find(|x| x.name == n).map(|x| (x.check.status, format!("{:?}", x.check.evidence).contains("through a solve"))).unwrap();
    assert_eq!((status("swing-within"), status("effort-limits:root/a/motor/rotor")), ((Status::Holds, false), (Status::Unknown, true)));
    let sim = crate::simulation(&doc(&src(""))).unwrap().unwrap();
    assert!(sim.model().released().is_empty());
    let plain = r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body b (shape (box 100 100 100)) (attr density 1g/cm3))
        (assembly (axis (c 0)) (instance b b (at) (slide z c) (effort-limits -15N 15N)))
        (assembly root (instance a (axis (* 10 (/ t 1s)))))"#;
    let c = &asserts_at(plain, &[])[0].check;
    assert_eq!(c.status, Status::Holds, "{:?}", c.evidence);
    let read = src("(springs) (def lag (following-error root/a/motor/rotor))");
    let e = crate::simulation(&doc(&read)).unwrap().err().expect("refused");
    assert!(e.contains("root/a/c (with a.x) move with a coordinate that also commands joints released for springs"), "{e}");
}

#[test]
fn an_actuator_stating_no_stiffness_keeps_its_coordinate() {
    let src = |extra: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.008s)
            (def R (/ 20 pi))
            (def EA 16903N)
            (body cart (shape (box 40 30 20)) (attr density 1.27g/cm3))
            (body rotor (shape (cylinder-z 6 10)) (attr density 7.85g/cm3) (attr spin-inertia 5478.7g*mm2))
            (body idler (shape (cylinder-z 6 10)) (attr density 2.7g/cm3) (attr spin-inertia 0))
            (assembly (axis (s 300))
              (instance cart cart (at) (slide x s))
              (instance rotor rotor (at) (turn z (rad->deg (/ s R))) (effort-limits -1N*mm 1N*mm))
              (instance idler idler (at (move 600 0 0)) (turn z (rad->deg (/ s R))))
              (relate rotor idler (belt-span (vec (vec 0 R 0) (vec 600 R 0)) 50N 0.95 (tensile-stiffness EA)))
              (relate idler cart (belt-span (vec (vec 600 (neg R) 0) (vec (+ s 5) (neg R) 0)) 50N 0.95 (tensile-stiffness EA)))
              (relate cart rotor (belt-span (vec (vec (- s 5) (neg R) 0) (vec 0 (neg R) 0)) 50N 0.95 (tensile-stiffness EA))))
            (assembly root (instance a (axis (+ 300 (* 10 (- 1 (cos (* 20 180deg/s t))))))))
            {extra}"#
        )
    };
    let rigid = asserts_at(&src(""), &[]);
    let r = &rigid.iter().find(|x| x.name == "effort-limits:root/a/rotor").unwrap().check;
    assert_eq!(r.status, Status::Fails);
    let read = src("(springs) (def lag (following-error root/a/cart)) (require lag-small (value (abs lag) < 1))");
    let sim = crate::simulation(&doc(&read)).unwrap().unwrap();
    assert_eq!(sim.model().released().iter().map(|r| r.0).collect::<Vec<_>>(), ["root/a/idler", "root/a/cart"]);
    let a = asserts_at(&read, &[]);
    let e = &a.iter().find(|x| x.name == "effort-limits:root/a/rotor").unwrap().check;
    assert!(e.status == Status::Unknown && format!("{:?}", e.evidence).contains("its load runs through them"), "{:?} {:?}", e.status, e.evidence);
    assert_eq!(a.iter().find(|x| x.name == "lag-small").unwrap().check.status, Status::Holds);
}

#[test]
fn a_sprung_drives_eased_limit_dipping_is_not_held() {
    let src = |limit: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body b (shape (box 50 50 50)) (attr mass 1000g))
        (assembly (axis (x 0)) (instance b b (at) (slide x x) (stiffness 100N/mm) (effort-limits -100N {limit})))
        (assembly root (instance a (axis (* 100 (/ t 1s) (/ t 1s)))))
        (springs)"#
        )
    };
    let dip = |limit: f64, depth: f64| format!("(* 1N (- {limit} (* {depth} (exp (neg (square (/ (- t 0.123456s) 0.000001s)))))))");
    let status = |limit: &str| asserts_at(&src(limit), &[]).into_iter().find(|a| a.name == "effort-limits:root/a/b").unwrap().check.status;
    assert_eq!(status("-1N (accuracy 2N)"), Status::Holds);
    assert_eq!(status(&dip(1.0, 0.9)), Status::Unknown);
    let limit = format!("{} (accuracy 2N)", dip(-1.0, 0.9));
    assert_eq!(status(&limit), Status::Unknown);
    let eased = src(&limit);
    let (m, sim) = (model(&eased), crate::simulation(&doc(&eased)).unwrap().unwrap());
    let loose = |tol: f64| crate::spring_steps(&m, 0, &sim, 0, 100.0, (0.0, 1.0), tol).loose.iter().any(|s| s.0 <= 0.123456 && 0.123456 <= s.1);
    assert!(loose(2.0) && !loose(0.0));
}

#[test]
fn a_command_leaving_and_coming_back_inside_a_step_is_bounded() {
    let pulse = "(select (- (/ t 1s) 0.1) 0 (select (- (/ t 1s) 0.1000000001) -0.00035 0))";
    for command in [pulse, "(select (- (/ t 1s) 0.1) 0 (+ -0.00035 (* 600000 (- (/ t 1s) 0.1))))"] {
        let src =
            sprung_block("1s", "3947841.760435743N/mm", "(effort-limits -1000N 1000N)", command, "(require bad (value lag < 0.00018)) (require roomy (value (abs lag) < 0.01))");
        let status = |span, name: &str| asserts_in(&src, &[], Some(span)).into_iter().find(|x| x.name == name).unwrap().check;
        let inside = (0.100000000001, 0.1000000000011);
        for name in ["bad", "effort-limits:root/a/b"] {
            let c = status(inside, name);
            assert_eq!(c.status, Status::Unknown, "{command}: {name} {:?}", c.evidence);
        }
        assert_eq!(status(inside, "roomy").status, Status::Holds, "{command}");
    }
    let over = |claim: &str, name: &str| {
        let src = sprung_block("1s", "3947841.760435743N/mm", "(effort-limits -1000N 1000N)", pulse, claim);
        asserts_in(&src, &[], None).into_iter().find(|x| x.name == name).unwrap().check
    };
    for (claim, name) in [("(require bad (value lag < 0.00018))", "bad"), ("", "effort-limits:root/a/b")] {
        let c = over(claim, name);
        assert_eq!(c.status, Status::Unknown, "{name} {:?}", c.evidence);
    }
    assert_eq!(over("(require roomy (value (abs lag) < 0.01))", "roomy").status, Status::Holds);
}

#[test]
fn a_rate_inside_a_switch_is_its_bounds_not_the_quintics() {
    for (command, claim) in
        [("(select (- (/ t 1s) 0.1) 0.00035 0)", "(value (diff lag t) > 1000)"), ("(select (- (/ t 1s) 0.1) 0 (* 100 (- (/ t 1s) 0.1)))", "(value (diff lag t) > 10)")]
    {
        let src = sprung_block("1s", "3947841.760435743N/mm", "", command, &format!("(require fast {claim})"));
        let c = asserts_in(&src, &[], Some((0.100000000001, 0.1000000000011))).into_iter().find(|x| x.name == "fast").unwrap().check;
        assert_eq!(c.status, Status::Fails, "{command}: {:?}", c.evidence);
    }
}

/// An upright arm on a sprung hinge leans until its spring meets the push and its weight, which leans with it: 981 N mm a radian,
/// and what a load on its tip asks the same way.
#[test]
fn a_part_that_leans_is_pushed_further_by_its_own_weight() {
    let arm = |stiffness: f64, up: f64, more: &str, inside: &str, limit: f64| {
        let src = format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 0.2s) (springs)
            (body base (shape (box 60 60 10)) (attr mass 1kg)) (body arm (shape (move (box 20 20 200) 0 0 (/ {up} 2))) (attr mass 1kg) (frame tip (at (move 0 0 {up}))))
            (assembly armed (instance s arm) {inside})
            (assembly (rig (a 0deg)) (instance b base (at (move 0 0 -20))) (instance p armed (at) (turn y a) (stiffness {stiffness}N*mm)) {more})
            (assembly root (instance m (rig 0deg))) (load push root/m/p/s (torque 0N*mm 10N*mm 0N*mm))
            (require e (value (abs (following-error root/m/p)) < {limit}))"#
        );
        let e = every_claim_at(&src, &[]).into_iter().find(|c| c.0 == "e").unwrap();
        (e.1, e.2)
    };
    let leans = |stiffness: f64, up: f64, more: &str, inside: &str, per_rad: f64| {
        let deg = (10.0 / (stiffness - per_rad)).to_degrees();
        for (share, status) in [(0.998, Status::Fails), (1.002, Status::Holds)] {
            let said = arm(stiffness, up, more, inside, share * deg);
            assert_eq!(said.0, status, "{stiffness} {up} {more} {inside}: {share} of {deg}: {}", said.1);
        }
    };
    for stiffness in [2000.0, 5000.0, 20000.0] {
        leans(stiffness, 200.0, "", "", 981.0);
        // Hanging, its weight pulls it back.
        leans(stiffness, -200.0, "", "", -981.0);
    }
    // A push down on its tip moves with the tip, one that stays where it is does not, and one stated on the part's own axes turns too.
    leans(4000.0, 200.0, "(load down p/s (force 0N 0N -5N) (at (frame-of p/s tip)))", "", 981.0 + 1000.0);
    leans(4000.0, 200.0, "(load down p/s (force 0N 0N -5N) (at (at (move 0 0 200))))", "", 981.0);
    leans(4000.0, 200.0, "", "(load down s (force 0N 0N -5N) (at (frame-of s tip)))", 981.0);
    // Under 981 N mm a radian it falls: a clear no to any limit it passes, and no yes to one it has not reached.
    for (stiffness, limit, status) in [(970.0, 0.55, Status::Fails), (970.0, 3.0, Status::Unknown), (400.0, 3.0, Status::Fails)] {
        let said = arm(stiffness, 200.0, "", "", limit);
        assert!(said.0 == status && (status == Status::Fails || said.1.contains("too soft to hold root/m/p up")), "{stiffness} {limit}: {said:?}");
    }
}

/// A part that gives way leaves open what it carries or is carried by, and no part beside it.
#[test]
fn a_part_that_gives_way_takes_no_other_with_it() {
    let (w, own) = (40.0f64, 1e5f64.sqrt());
    let car = |t: f64| 5.0 * w * w / (own * own - w * w) * ((w * t).sin() - w / own * (own * t).sin());
    let peak = (0..=100_000).map(|k| car(1e-5 * f64::from(k)).abs()).fold(0.0, f64::max);
    let said = |arm: &str, push: f64, place: &str, limit: f64| {
        let src = format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s) (springs)
            (body arm (shape (move (box 20 20 200) 0 0 100)) (attr mass 1kg)) (body block (shape (box 60 60 60)) (attr mass 1kg))
            (assembly (rig (a 0deg) (x 0mm)) (instance c block (at (move 300 0 0)) (slide x x) (stiffness 100N/mm) (effort-limits -{limit}N {limit}N))
                (instance p arm {place} (turn y a) (stiffness {arm}N*mm)))
            (assembly root (instance m (rig 0deg (* 5mm (sin (* {w}rad (/ t 1s)))))))
            (load push root/m/p (torque 0N*mm {push}N*mm 0N*mm))
            (require car (value (abs (following-error root/m/c)) < {})) (require arm (value (abs (following-error root/m/p)) < 1))"#,
            0.01 * limit
        );
        let all = every_claim_at(&src, &[]);
        ["car", "arm", "root/m/c"].map(|n| all.iter().find(|c| c.0.contains(n)).map(|c| (c.1, c.2.clone())).unwrap())
    };
    let (apart, on) = ("(at)", "(at (move 0 0 40) (frame-of c))");
    // Too soft to stand; thrown too far to tell at the start; held.
    for (arm, push) in [("500", 5.0), ("5000", 3000.0), ("5000", 5.0)] {
        for (share, status) in [(0.998, Status::Fails), (1.002, Status::Holds)] {
            let [car, tilt, effort] = said(arm, push, apart, share * 100.0 * peak);
            assert_eq!((car.0, effort.0), (status, status), "{arm} {push}: {share} of {peak}: {car:?} {effort:?}");
            assert_eq!(tilt.0 == Status::Holds, (arm, push) == ("5000", 5.0), "{tilt:?}");
        }
    }
    let [car, _, effort] = said("500", 5.0, on, 200.0 * peak);
    assert!(car.0 != Status::Holds && effort.0 != Status::Holds, "{car:?} {effort:?}");
}

/// A stiff part is told as finely beside one that swings far as it is alone.
#[test]
fn a_part_that_swings_far_blurs_no_other() {
    let (w, own) = (40.0f64, 1e5f64.sqrt());
    let car = |t: f64| 5.0 * w * w / (own * own - w * w) * ((w * t).sin() - w / own * (own * t).sin());
    let peak = (0..=100_000).map(|k| car(1e-5 * f64::from(k)).abs()).fold(0.0, f64::max);
    for (share, status) in [(0.998, Status::Fails), (1.002, Status::Holds)] {
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s) (springs) (body block (shape (box 60 60 60)) (attr mass 1kg))
            (assembly (rig (x 0mm)) (instance c block (at) (slide x x) (stiffness 100N/mm)) (instance far block (at (move 0 500 0)) (slide x 0mm) (stiffness 0.5N/mm)))
            (assembly root (instance m (rig (* 5mm (sin (* {w}rad (/ t 1s)))))))
            (load push root/m/far (force 50N 0N 0N))
            (require car (value (abs (following-error root/m/c)) < {})) (require far (value (following-error root/m/far) < 200.5))"#,
            share * peak
        );
        // By hand the other swings to 2 F / k, 200 mm.
        let all = every_claim_at(&src, &[]);
        assert_eq!(["car", "far"].map(|n| all.iter().find(|c| c.0 == n).unwrap().1), [status, Status::Holds], "{share} of {peak}: {all:?}");
    }
}

/// A part gives further on a base that turns, for the base throws it out harder the further out it is.
#[test]
fn a_part_on_a_turning_base_is_thrown_as_far_out_as_it_has_given() {
    let held = |src: &dyn Fn(f64) -> String, peak: f64, what: &str| {
        for (share, status) in [(0.995, Status::Fails), (1.005, Status::Holds)] {
            assert_eq!(claims(&src(share * peak)).remove(0).1, status, "{what}: {share} of {peak}");
        }
    };
    let part = "(body tab (shape (cylinder-z 20 5)) (attr density 2.7g/cm3)) (body part (shape (box 80 80 80)) (attr mass 1kg))";
    let head = r#"(import "std") (gravity 0 0 0) (t-span 0 0.1s) (springs)"#;
    // A slide 20 mm out, on 100 N/mm, let go at w: x'' = w^2 (20 + x) - k/m x, from rest. Weighed where it is written,
    // it pulls 2 m w^2 20, 1600 N at 200 rad/s, where it pulls 2666.7.
    for w in [30.0f64, 100.0, 200.0] {
        let slide = |limit: f64| {
            format!(
                "{head} {part} (assembly (rig (a 0deg) (x 0mm)) (instance tab tab (at (move 0 0 -60)) (turn z a))
                (instance p part (at (move 20 0 60) (frame-of tab)) (slide x x) (stiffness 100N/mm) (effort-limits -{limit}N {limit}N)))
                (assembly root (instance m (rig (* {w}rad (/ t 1s)) 0mm)))"
            )
        };
        held(&slide, 100.0 * 2.0 * w * w * 20.0 / (1e5 - w * w), &format!("a slide at {w} rad/s"));
    }
    // An arm 100 mm long on a sprung hinge 200 mm out, half a degree off the radius: thrown back to it with
    // m w^2 200 100 for each radian, beside its spring's.
    let (inertia, k) = (1000.0 * (1e4 + 6400.0 / 6.0) * 1e-6, 1e5);
    for w in [20.0f64, 60.0] {
        let arm = |limit: f64| {
            format!(
                "{head} {part} (assembly (rig (a 0deg) (b 0deg)) (instance tab tab (at (move 0 0 -60)) (turn z a))
                (instance p part (at (rot-z 0.5) (move 200 0 60) (frame-of tab)) (turn z b) (stiffness {k}N*mm) (effort-limits -{limit}N*mm {limit}N*mm)))
                (assembly root (instance m (rig (* {w}rad (/ t 1s)) 0deg)))"
            )
            .replace("(shape (box 80 80 80))", "(shape (move (box 80 80 80) 100 0 0))")
        };
        let thrown = 1e-3 * w * w * 200.0 * 100.0;
        assert!((k + thrown) / inertia > 7e3, "it comes round in the span");
        held(&arm, k * 2.0 * thrown * 0.5f64.to_radians() / (k + thrown), &format!("an arm at {w} rad/s"));
    }
}

/// A table turning freely keeps its angular momentum: it slows as the sprung part on it is thrown out, by as much.
#[test]
fn a_free_table_slows_as_what_it_carries_gives() {
    let src = r#"(import "std") (gravity 0 0 0) (t-span 0 0.02s) (springs)
        (body tab (shape (cylinder-z 100 10)) (attr mass 1kg)) (body part (shape (box 80 80 80)) (attr mass 1kg)) (def spin (simulate 0deg 1500deg/s))
        (assembly (rig (a 0deg) (x 0mm)) (instance tab tab (at) (turn z a)) (instance p part (at (move 100 0 60) (frame-of tab)) (slide x x) (stiffness 100N/mm)))
        (assembly root (instance m (rig spin 0mm)))
        (require lag (value (abs (following-error root/m/p)) < 5))"#;
    let sim = crate::simulation(&doc(src)).unwrap().unwrap();
    let own = 0.5 * 100.0 * 100.0 + 6400.0 / 6.0;
    let w0 = 1500f64.to_radians();
    for t in [0.005, 0.01, 0.017] {
        let (w, x) = (sim.at(0, t).unwrap()[1].to_radians(), sim.at(1, t).unwrap()[0]);
        let kept = w0 * (own + 1e4) / (own + (100.0 + x).powi(2));
        assert!(x > 0.2, "it gives {x} mm at {t} s");
        near(w, kept, 0.02 * (w0 - kept), &format!("at {t} s, {x} mm out"));
    }
}

/// The forces are read to first order in the gives: where a give is no longer small, what that leaves out is a band on it.
#[test]
fn a_give_too_large_for_its_forces_is_not_settled() {
    // A table let go turning, its sprung part thrown out until the spring holds the energy that its turn has lost.
    let (own, m, w) = (0.5 * 100.0 * 100.0 + 6400.0 / 6.0, 1.0, 1500f64.to_radians());
    let inertia = |x: f64| own + m * (100.0 + x).powi(2);
    let furthest = |k: f64| {
        let over = |x: f64| 1e3 * k * x * x > (w * inertia(0.0)).powi(2) * (1.0 / inertia(0.0) - 1.0 / inertia(x));
        let (mut lo, mut hi) = (1e-9, 1e4);
        for _ in 0..200 {
            let x = 0.5 * (lo + hi);
            if over(x) { hi = x } else { lo = x }
        }
        lo
    };
    let status = |k: f64, share: f64| {
        let limit = share * furthest(k);
        let src = format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 0.3s) (springs)
            (body tab (shape (cylinder-z 100 10)) (attr mass 1kg)) (body part (shape (box 80 80 80)) (attr mass 1kg)) (def spin (simulate 0deg 1500deg/s))
            (assembly (rig (a 0deg) (x 0mm)) (instance tab tab (at) (turn z a)) (instance p part (at (move 100 0 60) (frame-of tab)) (slide x x) (stiffness {k}N/mm)))
            (assembly root (instance m (rig spin 0mm)))
            (require lag (value (abs (following-error root/m/p)) < {limit}))"#
        );
        asserts_at(&src, &[]).into_iter().find(|x| x.name == "lag").unwrap().check.status
    };
    assert!(furthest(500.0) < 0.5 && furthest(5.0) > 20.0, "{} {}", furthest(500.0), furthest(5.0));
    assert_eq!((status(500.0, 0.98), status(500.0, 1.02)), (Status::Fails, Status::Holds));
    for share in [0.7, 0.9, 1.1, 1.3] {
        assert_eq!(status(5.0, share), Status::Unknown, "{share} of a give of {} mm", furthest(5.0));
    }
}
