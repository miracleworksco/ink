use super::super::{claims, claims_at_moment, every_claim_at, load_error, model, near, reacting};
use super::{DIMS, JOINTS, KINDS, MASSES, PINNED, WORLD, across, at, dot2, exact, fourbar, fourbar_free, lid, states};
use crate::simulate;
use ink_lang::claims::Status;

/// The four-bar driven from its rocker, the crank and the coupler passive: where the crank and the coupler come into line (the
/// rocker's extremes) the rocker cannot turn the crank, the crank's rate is not defined and no force along them is fixed.
fn rocker_driven(motion: &str, tail: &str) -> String {
    let [a, b, c, d] = DIMS;
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
{KINDS}
(def a {a}) (def b {b}) (def c {c}) (def o4 {d})
(body crank (shape (move (box {a} 4 4) {} 0 0)) (attr density 1g/cm3) (frame pin (at (move {a} 0 0))))
(body coupler (shape (move (box {b} 4 4) {} 0 0)) (attr density 1g/cm3))
(body rocker (shape (move (box {c} 4 4) {} 0 0)) (attr density 1g/cm3) (frame pin (at (move {c} 0 0))))
(fn cx (q) (+ o4 (* c (cos (deg->rad q)))))
(fn cy (q) (* c (sin (deg->rad q))))
(fn ff (q) (sqrt (+ (square (cx q)) (square (cy q)))))
(fn th2 (q) (+ (atan2 (cy q) (cx q)) (acos (/ (- (+ (* a a) (square (ff q))) (* b b)) (* 2 a (ff q))))))
(fn th3 (q) (atan2 (- (cy q) (* a (sin (th2 q)))) (- (cx q) (* a (cos (th2 q))))))
; the rocker's angle where the crank and the coupler lie in one line, stretched out: |AC| = a + b
(def dead (rad->deg (acos (/ (- (square (+ a b)) (* o4 o4) (* c c)) (* 2 o4 c)))))
(assembly (fourbar (q 0))
  (instance rocker rocker (at (move o4 0 0)) (turn z q) (effort-limits -1e7N*mm 1e7N*mm))
  (instance crank crank (at) (turn z (rad->deg (th2 q))))
  (instance coupler coupler (frame-of crank pin) (turn z (- (rad->deg (th3 q)) (rad->deg (th2 q)))))
  (relate coupler rocker (pin (frame-of rocker pin))))
(assembly root (instance f (fourbar {motion})))
{tail}"#,
        a / 2.0,
        b / 2.0,
        c / 2.0
    )
}

/// The rocker eased off its dead point as t^4, so the crank's angle, its square root's, leaves it with a finite acceleration (at a
/// steady speed the crank's would be without bound, and so the forces: a motion no mechanism makes).
const EASED: &str = "(+ dead (* 20 (square (square (/ t 1s)))))";

const READ: &str = r#"(require pin (value (nth (tension root/f/coupler root/f/rocker) 0) > -1e12N))
(require ground (value (nth (reaction root/f/crank (at)) 0) > -1e12N))"#;

/// At the dead point, and as near it as a rate still reads finite, the pin's force, the reactions and the effort are refused,
/// each saying so; away from it they are read. A motion that ends at the dead point is unknown, and one that stays clear holds.
#[test]
fn a_dead_point_refuses_its_forces_and_its_effort() {
    for (motion, at_t) in [("dead", 0.0), ("(+ dead 1e-11)", 0.0), (EASED, 1e-4)] {
        let src = rocker_driven(motion, READ);
        let m = model(&src);
        let now = m.at(at_t);
        let why = now.coupling.clone().unwrap_or_default();
        assert!(why.contains("dead point") || why.contains("not a finite number"), "{motion}: {why:?}, tensions {:?}", now.tensions);
        assert!(now.tensions.is_empty(), "{motion}: {:?}", now.tensions);
        let effort = m.refusal(0, &now).unwrap_or_default();
        assert!(effort.contains("dead point") || effort.contains("not a finite number") || effort.contains("no finite"), "{motion}: the effort's refusal: {effort:?}");
        for c in claims_at_moment(&src, at_t) {
            assert!(c.1 == Status::Unknown, "{motion}: {c:?}");
        }
    }
    let clear = rocker_driven(EASED, READ);
    let m = model(&clear);
    let now = m.at(0.5);
    assert!(now.coupling.is_none() && now.tensions.iter().all(|t| t.is_finite()) && m.refusal(0, &now).is_none(), "{:?}", now.coupling);
    let through = every_claim_at(&clear, &[]);
    assert!(through.iter().all(|c| c.1 == Status::Unknown), "a motion from the dead point: {:?}", through.iter().map(|c| (&c.0, c.1)).collect::<Vec<_>>());
    let limits = through.iter().find(|c| c.0.starts_with("effort-limits")).expect("the rocker's limits");
    assert!(limits.2.contains("dead point") || limits.2.contains("finite"), "{limits:?}");
    let away = every_claim_at(&rocker_driven("(+ dead 5 (* 15 (/ t 1s)))", READ), &[]);
    assert!(away.iter().all(|c| c.1 == Status::Holds), "clear of the dead point: {away:?}");
}

/// Held ever nearer the pose where its coupler and rocker come into line (a toggle: 91.8 degrees of this crank), the closing
/// pin's force grows as the balances fix it less, and what it is read to grows with it: at each pose it is the free bodies' to
/// within its own rounding, or it is refused.
#[test]
fn a_loops_forces_near_a_dead_point_stay_inside_their_rounding() {
    let (dims, masses) = ([40.0, 30.0, 35.0, 50.0], [40.0, 30.0, 35.0]);
    let limit = ((40f64.powi(2) + 50f64.powi(2) - 65f64.powi(2)) / (2.0 * 40.0 * 50.0)).acos().to_degrees();
    let mut read = 0;
    for short in [10.0, 1.0, 1e-2, 1e-4, 1e-6, 1e-8, 1e-10] {
        let pose = limit - short;
        let mut m = reacting(&fourbar(dims, "0 -9.81m/s2 0", "", &format!("{pose:.17}"), PINNED, ""), &JOINTS, false).unwrap_or_else(|e| panic!("{}", e.message));
        exact(&mut m, dims, masses);
        let now = m.at(0.0);
        if let Some(why) = &now.coupling {
            assert!(short <= 1e-6 && why.contains("dead point") && m.refusal(0, &now).is_some(), "{short} deg short of it: {why}");
            continue;
        }
        read += 1;
        let f = fourbar_free(dims, masses, [pose.to_radians(), 0.0, 0.0], [0.0, -9810.0]);
        for (l, want) in [dot2(f.pins[2], at(f.th[2])), dot2(f.pins[2], across(f.th[2]))].into_iter().enumerate() {
            let band = now.tension_rounding(l);
            assert!((now.tensions[l] - want).abs() <= band, "{short} deg short of the toggle, line {l}: {} against {want}, read to {band}", now.tensions[l]);
            assert!(band <= 1e-3 * (1.0 + want.abs()), "{short} deg short of the toggle, line {l}: {want} read only to {band}");
        }
    }
    assert!(read >= 4, "read at {read} poses");
}

/// A slider-crank driven from its piston, its rod a link: at top dead centre the rod lies along the crank, and the crank's balance
/// reads the rod's force through no arm. A hair off it the arm is a ten-millionth of the crank: refused as the dead point is.
#[test]
fn a_rod_in_line_with_its_crank_is_a_dead_point() {
    let src = |travel: &str| {
        format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
{KINDS}
(def r 50) (def l 150)
(body crank (shape (move (box 50 4 4) 25 0 0)) (attr density 1g/cm3) (frame pin (at (move 50 0 0))))
(body piston (shape (box 10 10 10)) (attr density 1g/cm3))
(fn phi (x) (acos (/ (- (+ (* x x) (* r r)) (* l l)) (* 2 x r))))
(assembly (ram (x 0))
  (instance piston piston (at) (slide x x) (effort-limits -1e9N 1e9N))
  (instance crank crank (at) (turn z (rad->deg (phi x))))
  (relate crank piston (pin-link (get (frame-of crank pin) "origin") (get (frame-of piston) "origin"))))
(assembly root (instance s (ram {travel})))
(require rod (value (nth (tension root/s/crank root/s/piston) 0) > -1e12N))"#
        )
    };
    for travel in ["200", "(- 200 1e-12)"] {
        let m = model(&src(travel));
        let now = m.at(0.0);
        let why = now.coupling.clone().unwrap_or_default();
        assert!(why.contains("dead point") || why.contains("not a finite number"), "{travel}: {why:?} {:?}", now.tensions);
        assert!(m.refusal(0, &now).is_some(), "{travel}: the piston's effort is refused");
        let c = claims_at_moment(&src(travel), 0.0);
        assert!(c.iter().all(|c| c.1 == Status::Unknown), "{travel}: {c:?}");
    }
    // Clear of it, the rod's force by hand: the crank's weight about its pivot over the rod's arm about it.
    let m = model(&src("180"));
    let now = m.at(0.0);
    assert!(now.coupling.is_none() && now.tensions[0].is_finite() && m.refusal(0, &now).is_none(), "{:?}", now.coupling);
}

/// Two links in parallel between one pair of parts share by their stiffness, which the model does not give: no share is guessed.
/// Neither is a closure holding what a joint already holds (a parallelogram's second coupler).
#[test]
fn a_redundant_loop_is_refused_not_shared() {
    let twin = r#"(relate horn lid (twin (get (frame-of horn tip) "origin") (get (frame-of lid lug) "origin")))"#;
    let kind = r#"(fn twin (p q)
  (lambda (fa fb sa sb)
    (let ((u (unit (- p q))))
      (relation twin (couple (vec (vec "link" (+ q (vec 0 0 10)) u) (vec "link" (- q (vec 0 0 10)) u)) 0)))))"#;
    let tail = "(require link (value (nth (tension root/e/horn root/e/lid) 0) > -1e9N))\n(require hinge (value (nth (reaction root/e/lid (at)) 1) > -1e9N))";
    let src = lid(twin, "20", tail).replace("(def sx 28)", &format!("{kind}\n(def sx 28)"));
    let m = model(&src);
    let now = m.at(0.0);
    let why = now.coupling.clone().expect("refused");
    assert!(why.contains("redundant") && why.contains("line 1 of") && why.contains("line 2 of"), "{why}");
    assert!(now.tensions.is_empty());
    let c = every_claim_at(&src, &[]);
    for name in ["link", "hinge"] {
        let x = c.iter().find(|x| x.0 == name).expect("the claim");
        assert!(x.1 == Status::Unknown && x.2.contains("redundant"), "{x:?}");
    }
    // A parallelogram (crank and rocker alike, coupler and ground alike) with a second coupler between their middles.
    let para = [100.0, 300.0, 100.0, 300.0];
    let second = format!("{PINNED}\n  (relate crank rocker (pin-link (vec (* 0.5 (ax p)) (* 0.5 (ay p)) 0) (get (frame-of rocker mid) \"origin\")))");
    let read = "(require pin (value (nth (tension root/f/coupler root/f/rocker) 0) > -1e9N))";
    let one = every_claim_at(&fourbar(para, "0 -9.81m/s2 0", "", "(+ 40 (* 60 (/ t 1s)))", PINNED, read), &[]);
    assert!(one.iter().all(|c| c.1 == Status::Holds), "a parallelogram closed once: {one:?}");
    let two = every_claim_at(&fourbar(para, "0 -9.81m/s2 0", "", "(+ 40 (* 60 (/ t 1s)))", &second, read), &[]);
    let pin = two.iter().find(|c| c.0 == "pin").expect("the claim");
    assert!(pin.1 == Status::Unknown && pin.2.contains("redundant"), "{pin:?}");
}

/// A loop placed off its closed form (its formulas a rocker 1 mm longer than the rocker's pin is along it) does not close: the pin
/// would do work the motion does not, and its forces, its reactions and the effort, another mechanism's, are refused. A coupler
/// whose formulas are 1 mm longer closes, as that mechanism: where its eye is drilled is its shape's to claim.
#[test]
fn a_loop_that_does_not_close_is_refused() {
    let read = "(require pin (value (nth (tension root/f/coupler root/f/rocker) 0) > -1e9N))";
    let closed = fourbar(DIMS, "0 -9.81m/s2 0", "", "(* (rad->deg 10) (/ t 1s))", PINNED, read);
    let c = every_claim_at(&closed.replace("(def c 300)", "(def c 301)"), &[]);
    assert!(c.iter().all(|c| c.1 == Status::Unknown && c.2.contains("the loop does not close")), "{c:?}");
    assert_eq!(c.len(), 2, "the pin's force and the crank's limits: {c:?}");
    let longer = every_claim_at(&closed.replace("(def b 400)", "(def b 401)"), &[]);
    assert!(longer.iter().all(|c| c.1 == Status::Holds), "{longer:?}");
}

/// A link's line takes no pretension, no efficiency and no stiffness, and does not share a coupling with a belt's line.
#[test]
fn a_links_line_is_written_bare() {
    let with = |couple: &str| {
        fourbar(DIMS, "0 -9.81m/s2 0", "", "0", "(relate coupler rocker (odd (frame-of rocker pin)))", "")
            .replace("(fn pin-link", &format!("(fn odd (f) (lambda (fa fb sa sb) (let ((o (get f \"origin\")) (ux (get f \"x\"))) (relation odd {couple}))))\n(fn pin-link"))
    };
    for (couple, why) in [
        (r#"(couple (vec (vec "link" o ux)) 5N)"#, "holds no pretension"),
        (r#"(couple (vec (vec "link" o ux)) "unknown")"#, "holds no pretension"),
        (r#"(couple (vec (vec "link" o ux)) (held 5N))"#, "holds no pretension"),
        (r#"(couple (vec (vec "link" o ux)) 0 0.9)"#, "joint's friction is not modelled"),
        (r#"(couple (vec (vec "link" o ux)) 0 (tensile-stiffness 100N))"#, "the link is rigid"),
        (r#"(couple (vec (vec "link" o ux) (vec o ux)) 0)"#, "all links' lines or none"),
        (r#"(couple (vec (vec "link" o ux 3)) 0)"#, "a link's line is (vec \"link\" P U)"),
    ] {
        let e = load_error(&with(couple));
        assert!(e.contains(why), "{couple}: {e}");
    }
}

/// What the bodies' measured masses can move the pin's force and a joint's load by is carried through the closure as through any
/// coupling: each mass source, moved by its whole bound either way, moves them by no more than their bands, which are their sum.
#[test]
fn a_loops_forces_carry_their_masses_bands() {
    // Flat-sided bars are measured to roundoff. Curved bars give the pin and rocker resolvable mass uncertainty.
    let src = fourbar(DIMS, "0 -9.81m/s2 0", "", "(* (rad->deg 10) (/ t 1s))", PINNED, "").replace("(box length 4 4)", "(rounded-box length 4 4 1)");
    let mut m = reacting(&src, &JOINTS, false).unwrap_or_else(|e| panic!("{}", e.message));
    for t in [0.05, 0.31] {
        let base = m.at_once(t);
        assert!(base.mass_t.iter().all(|b| *b > 0.0 && b.is_finite()), "{:?}", base.mass_t);
        let reach = base.mass_reach(2, &WORLD);
        let (rocker, _) = base.reactions[2].in_frame(&WORLD);
        let mut moved = vec![0.0; base.tensions.len()];
        let mut moved_r = [0.0; 2];
        for j in 0..m.mass_source_count() {
            for by in [1.0, -1.0] {
                m.move_source(j, by);
                let now = m.at_once(t);
                m.move_source(j, -by);
                let (f, _) = now.reactions[2].in_frame(&WORLD);
                for l in 0..moved.len() {
                    let d = (now.tensions[l] - base.tensions[l]).abs();
                    assert!(d <= base.mass_t[l] * (1.0 + 1e-9), "source {j} moves line {l} by {d}, its band {}", base.mass_t[l]);
                    moved[l] += 0.5 * d;
                }
                for k in 0..2 {
                    let d = (f[k] - rocker[k]).abs();
                    assert!(d <= reach[k] * (1.0 + 1e-9), "source {j} moves the rocker's load {k} by {d}, its band {}", reach[k]);
                    moved_r[k] += 0.5 * d;
                }
            }
        }
        for l in 0..moved.len() {
            near(moved[l], base.mass_t[l], 1e-6 * base.mass_t[l], "the pin's band is its sources' moves, summed");
        }
        for k in 0..2 {
            assert!(moved_r[k] <= reach[k] * (1.0 + 1e-9) && moved_r[k] >= 0.5 * reach[k], "the rocker's band {k}: {} against {}", moved_r[k], reach[k]);
        }
    }
    // A claim inside the band of its bound is not settled; past it, it is decided.
    let pin = m.at(0.05).tensions[0];
    let band = m.at(0.05).mass_t[0];
    let claim = |bound: f64| {
        let read = format!("(require pin (value (nth (tension root/f/coupler root/f/rocker) 0) > {bound:.9}N))");
        let c = claims_at_moment(&format!("{src}\n{read}"), 0.05);
        c.into_iter().find(|c| c.0 == "pin").expect("the claim").1
    };
    assert_eq!(claim(pin - 0.5 * band), Status::Unknown, "inside the masses' band");
    assert_eq!(claim(pin - 3.0 * band), Status::Holds, "past it");
    assert_eq!(claim(pin + 3.0 * band), Status::Fails, "past it the other way");
}

/// An effort claim's steps through a loop's closure are read at their moments, not bounded between them, saying why.
#[test]
fn a_loops_effort_is_read_at_moments_not_bounded_between() {
    let src = fourbar(DIMS, "0 -9.81m/s2 0", "", "(* (rad->deg 10) (/ t 1s))", PINNED, "");
    let c = claims(&src);
    assert_eq!(c.len(), 1, "{c:?}");
    assert!(c[0].1 == Status::Holds && c[0].3.contains("closes a loop"), "{c:?}");
    let why = model(&src).bounded(0).err().expect("no bound through a closure");
    assert!(why.contains("closes a loop"), "{why}");
}

/// The crank's acceleration (rad/s^2) where nothing drives it: the torque its free bodies need is linear in it, and is none.
fn released(dims: [f64; 4], masses: [f64; 3], th: f64, w: f64) -> f64 {
    let tau = |al: f64| fourbar_free(dims, masses, [th, w, al], [0.0, -9810.0]).tau;
    -tau(0.0) / (tau(1.0) - tau(0.0))
}

/// The four-bar released from rest with no power, its crank's angle simulated: the loop's dependent joints follow their closed
/// form (reduced coordinates), so the motion is the free bodies' with no torque on the crank, stepped here by Runge and Kutta's
/// fourth-order rule at 20 microseconds, and the closing pin's force at each state is theirs.
#[test]
fn a_released_four_bar_swings_as_its_free_bodies() {
    let src = fourbar(DIMS, "0 -9.81m/s2 0", "", "(simulate 30)", PINNED, "");
    let exactly = || {
        let mut m = states(&src);
        exact(&mut m, DIMS, MASSES);
        m
    };
    let traj = simulate::simulate(exactly(), (0.0, 0.6), &[(30.0, 0.0)]).unwrap();
    assert!(traj.stopped.is_none(), "{:?}", traj.stopped);
    let (h, mut th, mut w, mut t) = (2e-5, 30f64.to_radians(), 0.0, 0.0);
    let rate = |th: f64, w: f64| (w, released(DIMS, MASSES, th, w));
    let model = exactly();
    for until in [0.1, 0.25, 0.4, 0.6] {
        while t < until - 0.5 * h {
            let k1 = rate(th, w);
            let k2 = rate(th + 0.5 * h * k1.0, w + 0.5 * h * k1.1);
            let k3 = rate(th + 0.5 * h * k2.0, w + 0.5 * h * k2.1);
            let k4 = rate(th + h * k3.0, w + h * k3.1);
            th += h / 6.0 * (k1.0 + 2.0 * k2.0 + 2.0 * k3.0 + k4.0);
            w += h / 6.0 * (k1.1 + 2.0 * k2.1 + 2.0 * k3.1 + k4.1);
            t += h;
        }
        let [x, v, a, ..] = traj.at(0, until).unwrap();
        near(x.to_radians(), th, 1e-6, &format!("the crank's angle at {until} s"));
        near(v.to_radians(), w, 1e-5 * w.abs().max(1.0), &format!("its rate at {until} s"));
        near(a.to_radians(), released(DIMS, MASSES, th, w), 1e-4 * 100.0, &format!("its acceleration at {until} s"));
        // The closing pin's force at the simulated state against the free bodies' there.
        let (xr, vr, ar) = (x.to_radians(), v.to_radians(), a.to_radians());
        let free = fourbar_free(DIMS, MASSES, [xr, vr, ar], [0.0, -9810.0]);
        let now = model.state(until, &[[x, v, a]]);
        assert!(now.coupling.is_none(), "{:?}", now.coupling);
        near(free.tau, 0.0, 1e-4 * 1000.0, "no torque on the crank");
        near(now.tensions[0], dot2(free.pins[2], at(free.th[2])), 1e-9 * 20.0, "the pin's force along the rocker");
        near(now.tensions[1], dot2(free.pins[2], across(free.th[2])), 1e-9 * 20.0, "the pin's force across the rocker");
    }
    assert!(w.abs() > 1.0, "the linkage swings: {w} rad/s at 0.6 s");
}

/// A four-bar whose crank cannot turn round (crank 40, coupler 30, rocker 35, ground 50) pushed toward where its coupler and
/// rocker come into line, at 91.8 degrees: there the crank's angle no longer says where the loop is, and the simulation stops
/// short of it, saying it is a dead point. Up to its stop the motion is read.
#[test]
fn a_simulation_stops_at_a_loops_dead_point() {
    let dims = [40.0, 30.0, 35.0, 50.0];
    let src = fourbar(dims, "0 -9.81m/s2 0", "", "swing", PINNED, "(command root/f/crank 1e9)\n(require reach (value swing < 1e9))")
        .replace("(assembly root", "(def swing (simulate 0))\n(assembly root")
        .replace("-1e6N*mm 1e6N*mm", "-2N*mm 2N*mm");
    let limit = ((40f64.powi(2) + 50f64.powi(2) - 65f64.powi(2)) / (2.0 * 40.0 * 50.0)).acos().to_degrees();
    let traj = simulate::simulate(states(&src), (0.0, 0.6), &[(0.0, 0.0)]).unwrap();
    let (at, why) = traj.stopped.clone().expect("stopped at the dead point");
    assert!(why.contains("dead point"), "{why}");
    let (last, x) = (*traj.t.last().unwrap(), traj.x.last().unwrap()[0][0]);
    assert!(x > limit - 2.0 && x < limit && last <= at, "stopped at {x} deg, t = {at}, short of {limit}");
    assert!(traj.x.iter().all(|x| x[0].iter().all(|v| v.is_finite())), "every state read is a number");
    let early = claims_at_moment(&src, 0.5 * last);
    assert_eq!(early.iter().find(|c| c.0 == "reach").unwrap().1, Status::Holds, "{early:?}");
    let late = claims_at_moment(&src, 0.59);
    let reach = late.iter().find(|c| c.0 == "reach").unwrap();
    assert!(reach.1 == Status::Unknown && reach.2.contains("the simulation stopped at t =") && reach.2.contains("dead point"), "{reach:?}");
}
