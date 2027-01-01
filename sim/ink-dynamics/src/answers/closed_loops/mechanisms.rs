use super::super::{doc, every_claim_at, model, near, reacting, values_at};
use super::{
    BENCH, Body, DIMS, FourBar, Free, JOINTS, KINDS, LID, LINE, MASSES, PINNED, V2, WORLD, across, at, bar, by, cross2, dot2, exact, fourbar, fourbar_free, lid, point_acc, sum,
};
use ink_core::V3;
use ink_core::v3::{cross, dot};
use ink_lang::claims::Status;

/// The crank's torque, the closing pin's force and each joint's reaction, each against the free bodies' to 1e-9 of the largest
/// force (and of the largest torque): P3's linkage through a turn at 10 rad/s, and benchmark 32's at 30 rad/s.
#[test]
fn a_four_bars_torque_pin_forces_and_reactions_are_its_free_bodies() {
    for (dims, masses, rate) in [(DIMS, MASSES, 10.0), (BENCH, [30.0, 120.0, 100.0], 30.0)] {
        let src = fourbar(dims, "0 -9.81m/s2 0", "", &format!("(* (rad->deg {rate}) (/ t 1s))"), PINNED, "");
        let mut m = reacting(&src, &JOINTS, false).unwrap_or_else(|e| panic!("{}", e.message));
        exact(&mut m, dims, masses);
        assert!(m.unseparated.is_empty() && m.unlinked.is_empty() && m.driven_by_nothing.is_empty(), "{:?} {:?} {:?}", m.unseparated, m.unlinked, m.driven_by_nothing);
        let moments: Vec<f64> = (0..24).map(|k| (15.0 * k as f64).to_radians() / rate).collect();
        let free: Vec<FourBar> = moments.iter().map(|&t| fourbar_free(dims, masses, [rate * t, rate, 0.0], [0.0, -9810.0])).collect();
        let force = free.iter().flat_map(|f| f.pins).map(|p| p[0].hypot(p[1])).fold(0.0, f64::max);
        let torque = free.iter().map(|f| f.tau.abs()).fold(0.0, f64::max);
        let (ftol, ttol) = (1e-9 * force, 1e-9 * torque.max(force * dims[1]));
        for (&t, f) in moments.iter().zip(&free) {
            let now = m.at(t);
            assert!(now.coupling.is_none() && now.lossless.is_empty(), "t {t}: {:?}", now.coupling);
            near(now.effort[0], f.tau, ttol, &format!("the crank's torque at {t} s"));
            let [pa, pb, pc, pd] = f.pins;
            near(now.tensions[0], dot2(pc, at(f.th[2])), ftol, "the closing pin's force on the rocker along it");
            near(now.tensions[1], dot2(pc, across(f.th[2])), ftol, "the closing pin's force on the rocker across it");
            for (l, want) in [dot2(pc, at(f.th[2])), dot2(pc, across(f.th[2]))].into_iter().enumerate() {
                let band = now.tension_rounding(l);
                assert!(band.is_finite() && band < 1e-6 * force && (now.tensions[l] - want).abs() <= band, "line {l} at {t} s: {} against {want}, read to {band}", now.tensions[l]);
            }
            let b = by(at(f.th[0]), dims[0]);
            for (r, (pin, point, what)) in [(pa, [0.0; 2], "crank"), (pb, b, "coupler"), (pd, [dims[3], 0.0], "rocker")].into_iter().enumerate() {
                assert!(m.reaction_refused(r, &now).is_none(), "{what}: {:?}", m.reaction_refused(r, &now));
                let (force, moment) = now.reactions[r].in_frame(&WORLD);
                near(force[0], pin[0], ftol, &format!("the {what}'s joint's force along x at {t} s"));
                near(force[1], pin[1], ftol, &format!("the {what}'s joint's force along y at {t} s"));
                // A pin's force and no more, but the crank's, which passes its torque.
                near(moment[2], cross2(point, pin) + if r == 0 { f.tau } else { 0.0 }, ttol, &format!("the {what}'s joint's moment about the world's z at {t} s"));
                near(
                    now.reactions[r].local().1[2],
                    if r == 0 { f.tau } else { 0.0 },
                    ttol,
                    &format!("the {what}'s joint passes {} about its axis", if r == 0 { "its effort" } else { "nothing" }),
                );
            }
        }
        if dims == DIMS {
            // The reference table's torques (validation.rs, P3), which the closure leaves as they were.
            for (k, tau) in [-596.597, 758.051, 224.960, -739.629, -1001.557, -441.039, 594.408, 1154.747].into_iter().enumerate() {
                near(m.at((45.0 * k as f64).to_radians() / rate).effort[0], tau, 5e-4 + 1e-6 * 1154.7, &format!("P3 at {} deg", 45 * k));
            }
        }
    }
}

/// The clamp's load ramps up over the last 15 degrees of a quintic stroke.
/// Rounding near the final angle leaves the clamp's branch undecided, yet
/// the force along the rocker's tangent settles smoothly to 180 N.
#[test]
fn a_four_bars_clamping_force_settles_at_the_end_of_its_stroke() {
    let angle = "(let ((u (/ t 0.6s))) (* 110 u u u (+ 10 (* u (- (* 6 u) 15)))))";
    let force = "(let ((r (clamp (/ (- p 95) 15) 0 1))) (* 180N r r (- 3 (* 2 r))))";
    let close = format!("{PINNED} (load clamp rocker (force (* {force} (sin (th4 p))) (* (neg {force}) (cos (th4 p))) 0) (at (frame-of rocker pin)))");
    let src = fourbar([40.0, 135.0, 95.0, 140.0], "0 -9.81m/s2 0", "", angle, &close, "");
    let steps = model(&src).steps((0.0, 0.6));
    assert!(steps.loose.is_empty() && steps.unchecked.is_empty(), "{:?} {:?}", steps.loose, steps.unchecked);
}

/// The same linkage tilted in space (its assembly turned about x and moved), gravity askew: the pin's lines and the joints are
/// read in the world, and what the loop's plane does not hold (the weight across it) is each tree joint's.
#[test]
fn a_four_bar_tilted_in_space_is_the_same_loop() {
    let (tilt, g) = (35f64.to_radians(), [1.5, -9.2, 3.0]);
    let src = fourbar(DIMS, "1.5m/s2 -9.2m/s2 3m/s2", "(at (rot-x 35) (move 10 20 30))", "(* (rad->deg 10) (/ t 1s))", PINNED, "");
    let mut m = reacting(&src, &JOINTS, false).unwrap_or_else(|e| panic!("{}", e.message));
    exact(&mut m, DIMS, MASSES);
    // The plane's x is the world's, its y and z the world's turned by `tilt` about x.
    let (y, z): ([f64; 3], [f64; 3]) = ([0.0, tilt.cos(), tilt.sin()], [0.0, -tilt.sin(), tilt.cos()]);
    let along = |u: [f64; 3]| 1000.0 * (0..3).map(|k| g[k] * u[k]).sum::<f64>();
    for k in 0..12 {
        let t = (30.0 * k as f64).to_radians() / 10.0;
        let f = fourbar_free(DIMS, MASSES, [10.0 * t, 10.0, 0.0], [1000.0 * g[0], along(y)]);
        let now = m.at(t);
        assert!(now.coupling.is_none(), "t {t}: {:?}", now.coupling);
        near(now.effort[0], f.tau, 1e-9 * 2000.0, &format!("the crank's torque at {t} s"));
        near(now.tensions[0], dot2(f.pins[2], at(f.th[2])), 1e-9 * 20.0, "the pin's force along the rocker");
        near(now.tensions[1], dot2(f.pins[2], across(f.th[2])), 1e-9 * 20.0, "the pin's force across the rocker");
        for (r, mass) in [(0, MASSES[0] + MASSES[1]), (2, MASSES[2])] {
            let (force, _) = now.reactions[r].in_frame(&WORLD);
            near((0..3).map(|k| force[k] * z[k]).sum(), -1e-6 * mass * along(z), 1e-9 * 20.0, "what the joint carries, its weight across the loop's plane");
        }
        let (force, _) = now.reactions[2].in_frame(&WORLD);
        near((0..3).map(|k| force[k] * y[k]).sum(), f.pins[3][1], 1e-9 * 20.0, "the rocker's joint's force in the plane");
    }
}

/// A claim reads them as it reads any reaction and tension, and none is refused: nothing moves with a joint that is not on it.
#[test]
fn a_loops_claims_read_its_reactions_and_tensions() {
    let tail = r#"(def closing (tension root/f/coupler root/f/rocker))
(def at-d (reaction root/f/rocker (at)))
(def at-b (reaction root/f/coupler (at)))
(require pin-x (value (nth closing 0) > -1e9N)) (require pin-y (value (nth closing 1) > -1e9N))
(require rocker-x (value (nth at-d 0) > -1e9N)) (require rocker-y (value (nth at-d 1) > -1e9N))
(require coupler-x (value (nth at-b 0) > -1e9N)) (require coupler-y (value (nth at-b 1) > -1e9N))"#;
    let src = fourbar(DIMS, "0 -9.81m/s2 0", "", "(* (rad->deg 10) (/ t 1s))", PINNED, tail);
    let m = reacting(&src, &JOINTS, false).unwrap_or_else(|e| panic!("{}", e.message));
    for t in [0.05, 0.3, 0.55] {
        let (of, now) = (values_at(&src, t), m.at(t));
        near(of("pin-x"), now.tensions[0], 1e-9 * 20.0, "the pin's force along the rocker");
        near(of("pin-y"), now.tensions[1], 1e-9 * 20.0, "the pin's force across the rocker");
        for (r, what) in [(1, "coupler"), (2, "rocker")] {
            let (force, _) = now.reactions[r].in_frame(&WORLD);
            near(of(&format!("{what}-x")), force[0], 1e-9 * 20.0, what);
            near(of(&format!("{what}-y")), force[1], 1e-9 * 20.0, what);
        }
    }
    let all = every_claim_at(&src, &[]);
    assert!(all.iter().all(|c| c.1 == Status::Holds), "{all:?}");
    for r in &m.reactions {
        assert!(r.moves_with.is_empty(), "{}: {:?}", r.path, r.moves_with);
    }
}

/// Validation's P2: a crank r, a rod l and a piston, the crank at 600 rpm.
const CRANK: (f64, f64, f64) = (50.0, 150.0, 20.0 * std::f64::consts::PI);
const SLIDER_MASSES: [f64; 3] = [500.0, 300.0, 400.0];

fn slider_crank(rod: &str, close: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 0.1s)
{KINDS}
(def r 50) (def l 150)
(body crank (shape (move (box 50 4 4) 25 0 0)) (attr density 1g/cm3) (frame pin (at (move 50 0 0))))
(body rod (shape (move (box 150 4 4) 75 0 0)) (attr density 1g/cm3))
(body piston (shape (box 10 10 10)) (attr density 1g/cm3))
(fn beta (p) (asin (/ (* (neg r) (sin (deg->rad p))) l)))
(fn travel (p) (+ (* r (cos (deg->rad p))) (sqrt (- (* l l) (* r r (square (sin (deg->rad p))))))))
(assembly (slider (phi 0))
  (instance crank crank (at) (turn z phi) (effort-limits -1e6N*mm 1e6N*mm))
  {rod}
  (instance piston piston (at) (slide x (travel phi)))
  {close})
(assembly root (instance s (slider (* 3600 (/ t 1s)))))"#
    )
}

/// The rod's angle and the piston's travel with their rates and accelerations, at the crank's (phi, w, al).
fn slider_motion([phi, w, al]: [f64; 3]) -> ([f64; 3], [f64; 3]) {
    let (r, l, _) = CRANK;
    let beta = (-r * phi.sin() / l).asin();
    let wb = -r * phi.cos() * w / (l * beta.cos());
    let alb = (r * phi.sin() * w * w - r * phi.cos() * al + l * beta.sin() * wb * wb) / (l * beta.cos());
    let x = r * phi.cos() + l * beta.cos();
    let v = -r * phi.sin() * w - l * beta.sin() * wb;
    let acc = -r * (al * phi.sin() + w * w * phi.cos()) - l * (alb * beta.sin() + wb * wb * beta.cos());
    ([beta, wb, alb], [x, v, acc])
}

/// The slider-crank with its rod a body on the crank's pin, pinned to the piston: the crank's torque, the wrist pin's force, the
/// rod's force on the crank's pin and the piston's side load, each its free bodies' (eight equations) to 1e-9 of the largest.
#[test]
fn a_slider_cranks_torque_wrist_pin_and_side_load_are_its_free_bodies() {
    let src = slider_crank("(instance rod rod (frame-of crank pin) (turn z (- (rad->deg (beta phi)) phi)))", "(relate rod piston (pin (frame-of piston)))");
    let mut m = reacting(&src, &["root/s/crank", "root/s/rod", "root/s/piston"], false).unwrap_or_else(|e| panic!("{}", e.message));
    let (r, l, w) = CRANK;
    let [mc, mr, mp] = SLIDER_MASSES;
    m.set_mass("root/s/crank", mc, [r / 2.0, 0.0, 0.0], bar(mc, r));
    m.set_mass("root/s/rod", mr, [l / 2.0, 0.0, 0.0], bar(mr, l));
    m.set_mass("root/s/piston", mp, [0.0; 3], [[0.0; 3]; 3]);
    let moments: Vec<f64> = (0..24).map(|k| (15.0 * k as f64).to_radians() / w).collect();
    let solved: Vec<Vec<f64>> = moments
        .iter()
        .map(|&t| {
            let crank = [w * t, w, 0.0];
            let (rod, piston) = slider_motion(crank);
            let pb = by(at(crank[0]), r);
            let (ab, px) = (point_acc([0.0; 2], crank, r), [piston[0], 0.0]);
            let mut free = Free {
                bodies: vec![
                    Body { m: mc, i: mc * r * r / 12.0, c: by(pb, 0.5), a: by(ab, 0.5), alpha: 0.0 },
                    Body { m: mr, i: mr * l * l / 12.0, c: sum(pb, by(at(rod[0]), l / 2.0)), a: point_acc(ab, rod, l / 2.0), alpha: rod[2] },
                    Body { m: mp, i: 0.0, c: px, a: [piston[2], 0.0], alpha: 0.0 },
                ],
                unknowns: Vec::new(),
                g: [0.0, -9810.0],
            };
            // The ground's pin on the crank, the crank's on the rod, the rod's on the piston, the guide's push and moment on the
            // piston, the crank's torque: 0 and 1, 2 and 3, 4 and 5, 6, 7, 8.
            free.pin(None, 0, [0.0; 2]);
            free.pin(Some(0), 1, pb);
            free.pin(Some(1), 2, px);
            free.push(None, 2, px, px, [0.0, 1.0]);
            free.moment(2);
            free.moment(0);
            free.solve()
        })
        .collect();
    let force = solved.iter().flat_map(|x| &x[..7]).fold(0.0f64, |m, x| m.max(x.abs()));
    let (ftol, ttol) = (1e-9 * force, 1e-9 * force * l);
    for (&t, x) in moments.iter().zip(&solved) {
        let now = m.at(t);
        assert!(now.coupling.is_none(), "t {t}: {:?}", now.coupling);
        near(now.effort[0], x[8], ttol, &format!("the crank's torque at {t} s"));
        near(now.tensions[0], x[4], ftol, "the wrist pin's force on the piston along its travel");
        near(now.tensions[1], x[5], ftol, "the wrist pin's force on the piston across it");
        let (rod, _) = now.reactions[1].in_frame(&WORLD);
        near(rod[0], x[2], ftol, "the crank's pin's force on the rod along x");
        near(rod[1], x[3], ftol, "the crank's pin's force on the rod along y");
        near(now.reactions[1].local().1[2], 0.0, ttol, "the rod's joint passes nothing about its axis");
        let (guide, _) = now.reactions[2].in_frame(&WORLD);
        near(guide[0], 0.0, ftol, "the guide holds nothing along the piston's travel");
        near(guide[1], x[6], ftol, "the piston's side load");
        near(x[7], 0.0, ttol, "the guide's moment, the piston's centre on its wrist pin");
    }
    for (k, tau) in [196.200, 4028.046, 2166.705, -1919.188, -2910.655, -1694.855, -196.200, 1355.026, 2714.455, 1919.188, -1970.505, -3688.218].into_iter().enumerate() {
        near(m.at(30.0 * k as f64 / 3600.0).effort[0], tau, 5e-4 + 1e-6 * 4028.0, &format!("P2 at {} deg", 30 * k));
    }
}

/// The textbook's slider-crank: a rod of no mass is a link pinned at the crank's pin and at the piston. With F the piston's
/// m a, the rod's force is F / cos beta, the side load m g + F tan beta, and the crank's torque its own and the rod's moment.
#[test]
fn a_rod_of_no_mass_is_a_pinned_link_with_the_textbooks_force() {
    let link = r#"(relate crank piston (pin-link (get (frame-of crank pin) "origin") (get (frame-of piston) "origin")))"#;
    let src = slider_crank("", link);
    let mut m = reacting(&src, &["root/s/crank", "root/s/piston"], false).unwrap_or_else(|e| panic!("{}", e.message));
    let (r, l, w) = CRANK;
    let [mc, _, mp] = SLIDER_MASSES;
    m.set_mass("root/s/crank", mc, [r / 2.0, 0.0, 0.0], bar(mc, r));
    m.set_mass("root/s/piston", mp, [0.0; 3], [[0.0; 3]; 3]);
    for k in 0..24 {
        let t = (15.0 * k as f64).to_radians() / w;
        let ([beta, ..], [_, _, acc]) = slider_motion([w * t, w, 0.0]);
        // The rod pulls the piston toward the crank's pin, along -(cos beta, sin beta): its tension T has T (-cos beta) = m a.
        let tension = -1e-6 * mp * acc / beta.cos();
        let side = 1e-6 * mp * 9810.0 + tension * beta.sin();
        // The crank about its pivot: 0 = tau - m g (r / 2) cos phi + (pin x T (cos beta, sin beta)).
        let pin = by(at(w * t), r);
        let tau = 1e-6 * mc * 9810.0 * (r / 2.0) * (w * t).cos() - cross2(pin, by(at(beta), tension));
        let now = m.at(t);
        assert!(now.coupling.is_none(), "t {t}: {:?}", now.coupling);
        near(now.tensions[0], tension, 1e-9 * 400.0, &format!("the rod's force at {t} s"));
        near(now.effort[0], tau, 1e-9 * 400.0 * l, "the crank's torque");
        let (guide, _) = now.reactions[1].in_frame(&WORLD);
        near(guide[1], side, 1e-9 * 400.0, "the piston's side load");
        near(guide[0], 0.0, 1e-9 * 400.0, "the guide holds nothing along the travel");
        assert!(m.reaction_refused(0, &now).is_none() && m.reaction_refused(1, &now).is_none());
    }
}

/// The horn's and the lid's mass (g) and centre along each (mm); the link's, where it is a body.
const LID_MASSES: [(f64, f64); 3] = [(2.0, 6.0), (150.0, 60.0), (1.5, 15.5)];
const LINK: &str = "(instance link link (frame-of horn tip) (turn z (- (rad->deg (slant a)) a)))\n  (relate link lid (pin (frame-of lid lug)))";

/// The lid's angle, the horn's tip and the lug at the servo's angle `a`.
fn lid_pose(a: f64) -> (f64, V2, V2) {
    let (s, horn, lug, rod) = LID;
    let k = sum(s, by(at(a), horn));
    let size = k[0].hypot(k[1]);
    let lift = k[1].atan2(k[0]) + ((lug * lug + size * size - rod * rod) / (2.0 * lug * size)).acos();
    (lift, k, by(at(lift), lug))
}

/// The lid held at a pose, by hand: the link's force T (pulling the lug toward the horn's tip, along u) balances the lid's weight
/// about its hinge, T (lug x u) = m g c cos(lift); the hinge then holds m g up less T u, each of the link's pins |T|, and the
/// servo the link's moment about its shaft and the horn's own weight. Read at several held poses with the link a line.
#[test]
fn a_lid_held_by_a_horn_and_a_pinned_link_is_its_statics_by_hand() {
    let [(mh, ch), (ml, cl), _] = LID_MASSES;
    for a in [-45f64, -10.0, 20.0, 60.0] {
        let tail = r#"(def hinge (reaction root/e/lid (at)))
(require hinge-load (value (norm (vec (nth hinge 0) (nth hinge 1))) < 5N))
(require link-load (value (abs (nth (tension root/e/horn root/e/lid) 0)) < 5N))"#;
        let src = lid(LINE, &format!("{a}"), tail);
        let mut m = reacting(&src, &["root/e/horn", "root/e/lid"], false).unwrap_or_else(|e| panic!("{}", e.message));
        m.set_mass("root/e/horn", mh, [ch, 0.0, 0.0], [[0.0; 3]; 3]);
        m.set_mass("root/e/lid", ml, [cl, 0.0, 0.0], [[0.0; 3]; 3]);
        let (lift, k, lug) = lid_pose(a.to_radians());
        let u = by(sum(k, by(lug, -1.0)), 1.0 / LID.3);
        near(u[0].hypot(u[1]), 1.0, 1e-12, "the link's length");
        let (wl, wh) = (1e-6 * ml * 9810.0, 1e-6 * mh * 9810.0);
        let tension = wl * cl * lift.cos() / cross2(lug, u);
        let hinge = [-tension * u[0], wl - tension * u[1]];
        let torque = cross2(sum(k, by(LID.0, -1.0)), by(u, tension)) + wh * ch * a.to_radians().cos();
        let now = m.at(0.0);
        assert!(now.coupling.is_none() && m.reaction_refused(1, &now).is_none(), "{:?}", now.coupling);
        near(now.tensions[0], tension, 1e-9 * wl, &format!("the link's force at {a} deg"));
        let (force, moment) = now.reactions[1].in_frame(&WORLD);
        near(force[0], hinge[0], 1e-9 * wl, "the hinge's load along x");
        near(force[1], hinge[1], 1e-9 * wl, "the hinge's load along y");
        near(moment[2], 0.0, 1e-9 * wl * cl, "the hinge passes nothing about its axis");
        near(now.effort[0], torque, 1e-9 * wl * cl, "the servo's torque");
        // The measured lid's claims settle: the model's centres are the boxes' to their measure.
        let all = every_claim_at(&src, &[]);
        assert!(all.iter().all(|c| c.1 == Status::Holds), "{a}: {all:?}");
    }
}

/// The link as a body with its own mass, on a joint on the horn's tip and pinned to the lug: its two pins' forces now differ by
/// its weight. Three free bodies (nine equations) at each held pose.
#[test]
fn a_link_with_mass_carries_its_weight_between_its_pins() {
    let [(mh, ch), (ml, cl), (mk, ck)] = LID_MASSES;
    for a in [-45f64, 20.0, 60.0] {
        let src = lid(LINK, &format!("{a}"), "");
        let mut m = reacting(&src, &["root/e/horn", "root/e/lid", "root/e/link"], false).unwrap_or_else(|e| panic!("{}", e.message));
        m.set_mass("root/e/horn", mh, [ch, 0.0, 0.0], [[0.0; 3]; 3]);
        m.set_mass("root/e/lid", ml, [cl, 0.0, 0.0], [[0.0; 3]; 3]);
        m.set_mass("root/e/link", mk, [ck, 0.0, 0.0], [[0.0; 3]; 3]);
        let (lift, k, lug) = lid_pose(a.to_radians());
        let u = by(sum(lug, by(k, -1.0)), 1.0 / LID.3);
        let still = |m: f64, c: V2| Body { m, i: 0.0, c, a: [0.0; 2], alpha: 0.0 };
        let mut free = Free {
            bodies: vec![still(mh, sum(LID.0, by(at(a.to_radians()), ch))), still(ml, by(at(lift), cl)), still(mk, sum(k, by(u, ck)))],
            unknowns: Vec::new(),
            g: [0.0, -9810.0],
        };
        // The servo's shaft on the horn, the hinge on the lid, the horn's tip on the link, the link on the lug, the servo's torque.
        free.pin(None, 0, LID.0);
        free.pin(None, 1, [0.0; 2]);
        free.pin(Some(0), 2, k);
        free.pin(Some(2), 1, lug);
        free.moment(0);
        let x = free.solve();
        let now = m.at(0.0);
        assert!(now.coupling.is_none(), "{:?}", now.coupling);
        let tol = 1e-9 * 1e-6 * ml * 9810.0;
        near(now.effort[0], x[8], tol * cl, &format!("the servo's torque at {a} deg"));
        near(now.tensions[0], dot2([x[6], x[7]], at(lift)), tol, "the lug's pin's force on the lid along it");
        near(now.tensions[1], dot2([x[6], x[7]], across(lift)), tol, "the lug's pin's force on the lid across it");
        for (r, i, what) in [(1, 2, "the hinge's load"), (2, 4, "the horn's tip's force on the link")] {
            let (force, _) = now.reactions[r].in_frame(&WORLD);
            near(force[0], x[i], tol, what);
            near(force[1], x[i + 1], tol, what);
        }
        let ends = [x[4].hypot(x[5]), x[6].hypot(x[7])];
        assert!((ends[0] - ends[1]).abs() > 1e-3 * 1e-6 * mk * 9810.0, "the link's two pins carry {ends:?}: they differ by its weight");
    }
}

/// The lid swung by the servo over its travel: the hinge's load, the link's force and the servo's limits settle over the motion.
#[test]
fn a_swung_lids_hinge_load_and_ratings_settle() {
    let tail = r#"(def hinge (reaction root/e/lid (at)))
(require hinge-load (value (norm (vec (nth hinge 0) (nth hinge 1))) < 5N))
(require link-load (value (abs (nth (tension root/e/horn root/e/lid) 0)) < 5N))
(require link-works (value (abs (nth (tension root/e/horn root/e/lid) 0)) > 1N))"#;
    let src = lid(LINE, "(- (* 52.5 (- 1 (cos (* 180deg/s t)))) 45)", tail);
    let all = every_claim_at(&src, &[]);
    assert_eq!(all.len(), 4, "{all:?}");
    assert!(all.iter().all(|c| c.1 == Status::Holds), "{all:?}");
    let m = model(&src);
    assert!(m.unlinked.is_empty() && m.unseparated.is_empty(), "{:?} {:?}", m.unlinked, m.unseparated);
    // Without the link the lid moves with the horn and is not on it: its hinge's load is refused, and the lid is named unlinked.
    let bare = lid("", "(- (* 52.5 (- 1 (cos (* 180deg/s t)))) 45)", "(require hinge-load (value (nth (reaction root/e/lid (at)) 1) < 5N))");
    let refused = every_claim_at(&bare, &[]);
    let hinge = refused.iter().find(|c| c.0 == "hinge-load").expect("the claim");
    assert!(hinge.1 == Status::Unknown && hinge.2.contains("moves_with") && hinge.2.contains("a pinned link"), "{hinge:?}");
    assert_eq!(model(&bare).unlinked.len(), 1);
}

/// A spatial loop (RSSR): a crank turning about z drives a rocker turning about -y through a pushrod with a ball at each end, the
/// rod a link's line between the balls. Its closed form is A cos psi + B sin psi = C.
const RSSR: [f64; 5] = [30.0, 80.0, 40.0, 50.0, 95.0];
const RSSR_G: [f64; 3] = [2.0, -3.0, -9.0];

fn rssr(tail: &str) -> String {
    let [r1, d, h, r2, len] = RSSR;
    format!(
        r#"(import "std") (gravity 2m/s2 -3m/s2 -9m/s2) (t-span 0 1.5s)
{KINDS}
(def r1 {r1}) (def d {d}) (def h {h}) (def r2 {r2}) (def len {len})
(body crank (shape (move (box 30 4 4) 15 0 0)) (attr density 1g/cm3) (frame ball (at (move 30 0 0))))
(body rocker (shape (move (box 50 4 4) 25 0 0)) (attr density 1g/cm3) (frame ball (at (move 50 0 0))))
(fn xx (p) (- (* r1 (cos (deg->rad p))) d))
(fn yy (p) (* r1 (sin (deg->rad p))))
(fn aa (p) (* -2 (xx p) r2))
(def bb (* 2 h r2))
(fn cc (p) (- (* len len) (square (xx p)) (square (yy p)) (* h h) (* r2 r2)))
(fn psi (p) (- (atan2 bb (aa p)) (acos (/ (cc p) (sqrt (+ (square (aa p)) (* bb bb)))))))
(assembly (rssr (p 0))
  (instance crank crank (at) (turn z p) (effort-limits -1e6N*mm 1e6N*mm))
  (instance rocker rocker (at (rot-x 90) (move d 0 h)) (turn z (rad->deg (psi p))))
  (relate crank rocker (pin-link (get (frame-of crank ball) "origin") (get (frame-of rocker ball) "origin"))))
(assembly root (instance m (rssr (rad->deg (+ (* 4 (/ t 1s)) (* 0.5 (sin (* 3 (/ t 1s)))))))))
{tail}"#
    )
}

/// The pushrod's force, the rocker's hinge's six loads and the crank's torque, by hand in three dimensions: the rocker's angle and
/// its rates from the loop's equation differentiated twice, the rod's force from the rocker's moment about its axis, the rest
/// Newton's and Euler's equations of the rocker (a thin bar about its end, its angular momentum along its axis).
#[test]
fn a_spatial_pushrod_between_two_balls_is_its_free_bodies_in_three_dimensions() {
    let src = rssr("");
    let mut m = reacting(&src, &["root/m/crank", "root/m/rocker"], false).unwrap_or_else(|e| panic!("{}", e.message));
    let [r1, d, h, r2, len] = RSSR;
    let (m1, m2) = (120.0, 200.0);
    m.set_mass("root/m/crank", m1, [r1 / 2.0, 0.0, 0.0], bar(m1, r1));
    m.set_mass("root/m/rocker", m2, [r2 / 2.0, 0.0, 0.0], bar(m2, r2));
    let g = by(RSSR_G, 1000.0);
    let axis: V3 = [0.0, -1.0, 0.0];
    for k in 0..30 {
        let t = 0.05 * k as f64;
        let (phi, w, al) = (4.0 * t + 0.5 * (3.0 * t).sin(), 4.0 + 1.5 * (3.0 * t).cos(), -4.5 * (3.0 * t).sin());
        let (x, y) = (r1 * phi.cos() - d, r1 * phi.sin());
        let (a, b, c) = (-2.0 * x * r2, 2.0 * h * r2, len * len - x * x - y * y - h * h - r2 * r2);
        let psi = b.atan2(a) - (c / a.hypot(b)).acos();
        let (p, dp, ddp): (V3, V3, V3) = ([r1 * phi.cos(), r1 * phi.sin(), 0.0], [-r1 * phi.sin(), r1 * phi.cos(), 0.0], [-r1 * phi.cos(), -r1 * phi.sin(), 0.0]);
        // The rocker's ball from its pivot, and its derivatives by psi.
        let (q, dq, ddq): (V3, V3, V3) = ([r2 * psi.cos(), 0.0, r2 * psi.sin()], [-r2 * psi.sin(), 0.0, r2 * psi.cos()], [-r2 * psi.cos(), 0.0, -r2 * psi.sin()]);
        let pivot: V3 = [d, 0.0, h];
        let apart = sum(p, by(sum(pivot, q), -1.0));
        near(dot(apart, apart).sqrt(), len, 1e-9, "the rod's length");
        // |P - Q|^2 = len^2, once and twice by t.
        let wp = dot(apart, dp) * w / dot(apart, dq);
        let rate = sum(by(dp, w), by(dq, -wp));
        let alp = (dot(rate, rate) + dot(apart, sum(by(ddp, w * w), sum(by(dp, al), by(ddq, -wp * wp))))) / dot(apart, dq);
        let u = by(apart, 1.0 / len);
        let about = (m2 * r2 * r2 / 12.0 + m2 * r2 * r2 / 4.0) * 1e-6 * alp;
        let (centre, weight) = (by(q, 0.5), by(g, 1e-6 * m2));
        let tension = (about - dot(cross(centre, weight), axis)) / dot(cross(q, u), axis);
        let acc = by(sum(by(dq, alp), by(ddq, wp * wp)), 0.5);
        let force = sum(by(acc, 1e-6 * m2), sum(by(weight, -1.0), by(u, -tension)));
        let hinge = sum(by(axis, about), sum(by(cross(centre, weight), -1.0), by(cross(q, u), -tension)));
        let moment = sum(hinge, cross(pivot, force));
        let torque = 1e-6 * (m1 * r1 * r1 / 3.0) * al - cross(by(p, 0.5), by(g, 1e-6 * m1))[2] + cross(p, by(u, tension))[2];
        let now = m.at(t);
        assert!(now.coupling.is_none() && m.reaction_refused(1, &now).is_none(), "t {t}: {:?}", now.coupling);
        near(now.tensions[0], tension, 1e-9 * 5.0, &format!("the pushrod's force at {t} s"));
        near(now.effort[0], torque, 1e-9 * 500.0, &format!("the crank's torque at {t} s"));
        let (got, about_origin) = now.reactions[1].in_frame(&WORLD);
        for k in 0..3 {
            near(got[k], force[k], 1e-9 * 5.0, &format!("the rocker's hinge's force {k} at {t} s"));
            near(about_origin[k], moment[k], 1e-9 * 500.0, &format!("the rocker's hinge's moment {k} at {t} s"));
        }
        near(dot(hinge, axis), 0.0, 1e-9 * 500.0, "the rocker's hinge passes nothing about its axis");
    }
}

/// A servo holding the lid by its own stiffness (2 N m a radian): the loop moves as one along the servo's angle, so it rings at
/// sqrt(K / J) / 2 pi, J the horn's and the lid's inertia as the linkage reflects it there, and the link's line is held rigid.
#[test]
fn a_loop_rings_on_its_drives_stiffness_as_one() {
    let src = lid(LINE, "20", "").replace("(effort-limits -300N*mm 300N*mm))", "(effort-limits -300N*mm 300N*mm) (stiffness 2N*m))");
    let modes = crate::modes::modes(&doc(&src).reloader().unwrap(), "root", 0.0).unwrap_or_else(|e| panic!("{}", e.message));
    let reflected = model(&src).at(0.0).gm[0][0] * (180.0 / std::f64::consts::PI).powi(2);
    let want = (1e6 * 2000.0 / reflected).sqrt() / (2.0 * std::f64::consts::PI);
    assert_eq!(modes.modes.len(), 1, "{:?}", modes.modes.iter().map(|m| m.frequency).collect::<Vec<_>>());
    near(modes.modes[0].frequency, want, 1e-9 * want, "the lid's ringing on its servo");
    // The lid's swing over the horn's is the linkage's ratio there.
    let pose = |a: f64| lid_pose(a.to_radians()).0;
    let ratio = (pose(20.0 + 1e-4) - pose(20.0 - 1e-4)) / 2e-4f64.to_radians();
    let motion = |j: &str| modes.modes[0].moves.iter().find(|x| x.joint == j).unwrap_or_else(|| panic!("{j} moves")).motion.unwrap();
    near(motion("root/e/lid") / motion("root/e/horn"), ratio, 1e-6, "the lid's motion over the horn's");
}
