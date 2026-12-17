use super::super::{claims_at_moment, doc, model, near, reacting};
use super::{DIMS, KINDS, PINNED, WORLD, fourbar, states};
use crate::simulate;
use ink_lang::claims::Status;

/// An arm turning about z at the origin and a block on a slide along x that stays where it is, joined by a link's line along x
/// through (X, 1, 0): the arm moves along the line there and the block does not, so the loop does not close.
fn arm_and_block(x: &str, arm: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn rod (p) (lambda (fa fb sa sb) (relation rod (couple (vec (vec "link" p (vec 1 0 0))) 0))))
(body arm (shape (move (box 20 4 4) 10 0 0)) (attr density 1g/cm3))
(body block (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (m (a 0))
  {arm}
  (instance block block (at) (slide x 0))
  (relate arm block (rod (vec {x} 1 0))))
(assembly root (instance m (m 30)))"#
    )
}

/// A link's line is the same line wherever along it its point P is written, and so is whether its parts move as one along it.
/// Held to a share of their motion at P, a P two million km along the line (where the arm's motion across the line is 2e9
/// times its motion along it) passed a separation of the arm's whole speed as rounding; each part is read where the line passes
/// nearest it, and the refusal is the same at every P, along the coordinate, over t, and where the modes read the line.
#[test]
fn a_links_line_closes_or_not_wherever_along_it_its_point_is() {
    let turned = "(instance arm arm (at) (turn z a) (effort-limits -1e6N*mm 1e6N*mm) (stiffness 2N*m))";
    let spun = "(instance arm arm (at) (turn z (* 90 (/ t 1s))))\n  (instance drive block (at (move 0 0 50)) (slide z a) (effort-limits -1e6N 1e6N))";
    for (arm, rate) in [(turned, "separates its parts at 0.017453 mm per unit of"), (spun, "separates its parts at 1.570796 mm/s over t")] {
        let refused: Vec<String> = ["0", "7", "-3e4", "2e9"]
            .iter()
            .map(|x| {
                let m = model(&arm_and_block(x, arm));
                let now = m.at(0.0);
                let why = now.coupling.clone().unwrap_or_else(|| panic!("P at {x}: read as closed, the link's force {:?}", now.tensions));
                assert!(why.contains(rate) && now.tensions.is_empty(), "P at {x}: {why}");
                assert!(arm != turned || m.refusal(0, &now).is_some_and(|e| e.contains(rate)), "P at {x}: the arm's effort: {:?}", m.refusal(0, &now));
                why
            })
            .collect();
        assert!(refused.iter().all(|why| *why == refused[0]), "{refused:?}");
    }
    for x in ["0", "2e9"] {
        let err = crate::modes::modes(&doc(&arm_and_block(x, turned)).reloader().unwrap(), "root", 0.0).err().unwrap_or_else(|| panic!("P at {x}: modes read"));
        assert!(err.message.contains("0.017453 mm per unit of"), "P at {x}: {}", err.message);
    }
}

/// Two blocks on slides along x, the first driven, joined by a link along x: `second` is where the second is, of the first's q.
fn two_slides(second: &str, first: &str, motion: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
{KINDS}
(def len 100)
(body block (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (pair (q 0))
  (instance a block (at) (slide x q) (effort-limits -1e6N 1e6N){first})
  (instance b block (at) (slide x {second}))
  (relate a b (pin-link (get (frame-of a) "origin") (get (frame-of b) "origin"))))
(assembly root (instance p (pair {motion})))
(require rod (value (nth (tension root/p/a root/p/b) 0) > -1e9N))"#
    )
}

/// The second block placed at q + L + q^2 / L: at q = 0 the two move at one speed along the link, so each speed's check passes,
/// and at 50 mm/s they gather 2 v^2 / L = 50 mm/s^2 apart there. No rigid link has those accelerations: its force, the
/// reactions and the effort are refused, saying so. The same pair placed L apart closes, the link's force its block's m a.
#[test]
fn a_loop_closed_in_speed_alone_at_one_moment_is_refused() {
    let bent = two_slides("(+ q len (/ (* q q) len))", "", "(* 50 (/ t 1s))");
    let m = model(&bent);
    let now = m.at(0.0);
    let why = now.coupling.clone().unwrap_or_else(|| panic!("read as closed, the link's force {:?}", now.tensions));
    assert!(why.contains("at this moment alone") && why.contains("gather -50.000000 mm/s2 apart") && why.contains("does not close"), "{why}");
    assert!(now.tensions.is_empty() && m.refusal(0, &now).is_some_and(|e| e.contains("at this moment alone")), "{:?}", m.refusal(0, &now));
    for c in claims_at_moment(&bent, 0.0) {
        assert!(c.1 == Status::Unknown && c.2.contains("at this moment alone"), "{c:?}");
    }
    let later = m.at(0.3).coupling.clone().unwrap_or_default();
    assert!(later.contains("separates its parts at"), "off q = 0 its speeds differ too: {later}");
    // Held still at q = 0 it is a link between two blocks at rest, which is what it is there.
    assert!(model(&two_slides("(+ q len (/ (* q q) len))", "", "0")).at(0.0).coupling.is_none());
    let straight = two_slides("(+ q len)", "", "(* 25 (square (/ t 1s)))");
    let (m, now) = (model(&straight), model(&straight).at(0.4));
    let mass = m.at(0.4).gm[0][0] / 2.0;
    assert!(now.coupling.is_none() && m.refusal(0, &now).is_none(), "{:?}", now.coupling);
    // The link, written from b toward a, pulls b back as a speeds up at 50 mm/s2: it pushes, by m a.
    near(now.tensions[0], -1e-6 * mass * 50.0, 1e-9 * 1e-6 * mass * 50.0, "the link's force on the second block");
    assert!(claims_at_moment(&straight, 0.4).iter().all(|c| c.1 == Status::Holds));
}

/// The same of a loop that turns: a four-bar whose rocker's angle is its closed form plus a term square in the crank's angle
/// from 40 degrees. At 40 degrees its pose and its rates are the closed form's and its accelerations are not.
#[test]
fn a_turning_loop_closed_in_speed_alone_at_one_moment_is_refused() {
    let read = "(require pin (value (nth (tension root/f/coupler root/f/rocker) 0) > -1e9N))";
    let closed = fourbar(DIMS, "0 -9.81m/s2 0", "", "(+ 40 (* (rad->deg 10) (/ t 1s)))", PINNED, read);
    assert!(model(&closed).at(0.0).coupling.is_none() && claims_at_moment(&closed, 0.0).iter().all(|c| c.1 == Status::Holds));
    let bent = closed.replace("(turn z (rad->deg (th4 p)))", "(turn z (+ (rad->deg (th4 p)) (* 1e-3 (square (- p 40)))))");
    assert_ne!(bent, closed);
    let m = model(&bent);
    let now = m.at(0.0);
    let why = now.coupling.clone().unwrap_or_else(|| panic!("read as closed, the pin's force {:?}", now.tensions));
    assert!(why.contains("at this moment alone") && why.contains("mm/s2 apart"), "{why}");
    assert!(now.tensions.is_empty() && m.refusal(0, &now).is_some(), "{:?}", m.refusal(0, &now));
    assert!(claims_at_moment(&bent, 0.0).iter().all(|c| c.1 == Status::Unknown));
    // Held at 40 degrees the pose is the closed form's, and so are its statics.
    let held = bent.replace("(+ 40 (* (rad->deg 10) (/ t 1s)))", "40");
    let still = closed.replace("(+ 40 (* (rad->deg 10) (/ t 1s)))", "40");
    let (got, want) = (model(&held).at(0.0), model(&still).at(0.0));
    assert!(got.coupling.is_none() && got.tensions == want.tensions, "{:?} {:?} {:?}", got.coupling, got.tensions, want.tensions);
}

/// A slider-crank whose rod is as long as its crank, on the branch where the piston stays at the crank's centre: the crank
/// and the rod turn as one about it, and with nothing along the piston's slide the rod's force is none. Coasting at 90 deg/s
/// from 60 degrees, the crank's inertia never changes and no force grows, yet at 90 degrees the rod stands across the slide,
/// which then reads its force through nothing: a dead point (the piston may leave the centre there). A step from one side
/// of it to the other lands no stage in the band a moment refuses, and was taken; the closure turning over between two of a
/// step's evaluations stops it there.
#[test]
fn a_simulation_does_not_step_over_a_dead_point_it_coasts_through() {
    let src = format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
{KINDS}
(body crank (shape (move (box 50 4 4) 25 0 0)) (attr density 1g/cm3) (frame pin (at (move 50 0 0))))
(body piston (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (slider (phi 0))
  (instance crank crank (at) (turn z phi) (effort-limits -1e6N*mm 1e6N*mm))
  (instance piston piston (at) (slide x 0))
  (relate crank piston (pin-link (get (frame-of crank pin) "origin") (get (frame-of piston) "origin"))))
(assembly root (instance s (slider (simulate 60 90))))"#
    );
    let model = states(&src);
    for (angle, reads) in [(60.0, true), (89.0, true), (90.0, false), (91.0, true), (120.0, true)] {
        let now = model.state(0.0, &[[angle, 90.0, 0.0]]);
        assert_eq!(now.coupling.is_none(), reads, "at {angle} deg: {:?}", now.coupling);
        assert!(!reads || now.tensions[0].abs() < 1e-12, "at {angle} deg the rod's force is {:?}", now.tensions);
    }
    let traj = simulate::simulate(states(&src), (0.0, 1.0), &[(60.0, 90.0)]).unwrap();
    let (at, why) = traj.stopped.clone().unwrap_or_else(|| panic!("stepped through 90 degrees to {:?} deg at t = {:?}", traj.x.last().unwrap()[0], traj.t.last()));
    assert!(why.contains("dead point"), "{why}");
    let (last, [x, v, _]) = (*traj.t.last().unwrap(), traj.x.last().unwrap()[0]);
    assert!(x > 89.99 && x < 90.0 && (v - 90.0).abs() < 1e-6, "stopped at {x} deg, {v} deg/s");
    assert!(last <= at && (at - 1.0 / 3.0).abs() < 1e-3, "it reaches 90 degrees at 1/3 s: stopped at t = {at}, its last state at {last}");
    assert!(traj.x.iter().all(|x| x[0][0] < 90.0), "no state is read past the dead point");
}

/// A trammel at rest: a block on a slide along x and one on a slide along y, a link between them at 45 degrees, gravity along
/// the diagonal. Each slide's balance reads the one link, and they agree while the two blocks weigh the same: the link's force
/// is sqrt 2 m g. A block's measured mass moved alone, they do not agree, and nothing holds the trammel still at that mass. So
/// what the masses may move the link's force and the slides' loads by has no bound (half the change, the two balances'
/// least-squares share, was given as one).
#[test]
fn a_mass_that_leaves_no_equilibrium_bounds_nothing() {
    let src = format!(
        r#"(import "std") (gravity 6.9m/s2 6.9m/s2 0) (t-span 0 1s)
{KINDS}
(body east (shape (box 10 10 10)) (attr density 1g/cm3))
(body north (shape (box 10 10 10)) (attr density 1g/cm3))
(body lift (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (trammel (p 0))
  (instance a east (at (move 50 0 0)) (slide x 0))
  (instance b north (at (move 0 50 0)) (slide y 0))
  (instance c lift (at (move 0 0 100)) (slide z p) (effort-limits -1e6N 1e6N))
  (relate a b (pin-link (get (frame-of a) "origin") (get (frame-of b) "origin"))))
(assembly root (instance m (trammel 0)))
(require rod (value (nth (tension root/m/a root/m/b) 0) > 0.001N))"#
    );
    let mut m = reacting(&src, &["root/m/a", "root/m/b", "root/m/c"], false).unwrap_or_else(|e| panic!("{}", e.message));
    let now = m.at_once(0.0);
    assert!(now.coupling.is_none(), "{:?}", now.coupling);
    let weight = now.tensions[0] / 2f64.sqrt();
    assert!(weight > 6e-3 && weight < 8e-3, "a gram at 6.9 m/s2: {weight}");
    assert!(now.mass_t[0].is_infinite(), "the link's force's band over its masses: {}", now.mass_t[0]);
    for r in 0..2 {
        assert!(now.mass_reach(r, &WORLD).iter().any(|x| x.is_infinite()), "slide {r}'s load's band: {:?}", now.mass_reach(r, &WORLD));
    }
    assert!(now.mass_reach(2, &WORLD).iter().all(|x| x.is_finite()), "the lift's, which the link does not reach: {:?}", now.mass_reach(2, &WORLD));
    let rod = claims_at_moment(&src, 0.0).into_iter().find(|c| c.0 == "rod").expect("the claim");
    assert_eq!(rod.1, Status::Unknown, "{rod:?}");
    // The first block's mass moved by its measure's bound: no tensions meet the two balances, and the moment says so.
    let moved = (0..m.mass_source_count()).any(|j| {
        m.move_source(j, 1.0);
        let unmet = m.at_once(0.0).coupling.is_some_and(|why| why.contains("not met"));
        m.move_source(j, -1.0);
        unmet
    });
    assert!(moved, "some mass within its measure leaves the trammel unbalanced");
}

/// Modes read a link's line as a moment's forces do. A second block placed at q + L + 5 t moves as the first along q and
/// leaves it at 5 mm/s: the loop does not close over t, and no frequency is given for it (the check along each coordinate
/// alone passed it). A line of no direction divided to no number, which passed every comparison: it is refused by name.
#[test]
fn modes_refuse_a_link_its_forces_are_refused_for() {
    let sprung = " (stiffness 100N/mm)";
    let modes = |src: &str| crate::modes::modes(&doc(src).reloader().unwrap(), "root", 0.0);
    let leaving = two_slides("(+ q len (* 5 (/ t 1s)))", sprung, "0");
    let err = modes(&leaving).err().expect("no modes of a loop that does not close");
    assert!(err.message.contains("separates its parts at -5.000000 mm/s over t") && err.message.contains("does not close"), "{}", err.message);
    let why = model(&leaving).at(0.0).coupling.clone().expect("nor its forces");
    assert_eq!(why, err.message);
    let dull = two_slides("(+ q len)", sprung, "0").replace("(unit (- p q))", "(- p p)");
    let err = modes(&dull).err().expect("no modes along a line of no direction");
    assert!(err.message.contains("zero or non-finite direction"), "{}", err.message);
    let why = model(&dull).at(0.0).coupling.clone().expect("nor its forces");
    assert!(why.contains("zero or non-finite direction"), "{why}");
    // Closed, the two blocks ring as one on the first's stiffness: sqrt(K / (2 m)) / 2 pi.
    let closed = two_slides("(+ q len)", sprung, "0");
    let read = modes(&closed).unwrap_or_else(|e| panic!("{}", e.message));
    let want = (1e6 * 100.0 / model(&closed).at(0.0).gm[0][0]).sqrt() / (2.0 * std::f64::consts::PI);
    assert_eq!(read.modes.len(), 1);
    near(read.modes[0].frequency, want, 1e-9 * want, "two blocks a link ties, on one's stiffness");
}

/// An arm turning at 1 rad/s about z through the origin and a block placed at t^2 / 2 mm along x, joined by a link's line
/// along x through P: `p` is P's x, which may move with t.
fn turning_arm_and_gathering_block(p: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(fn rod (p) (lambda (fa fb sa sb) (relation rod (couple (vec (vec "link" p (vec 1 0 0))) 0))))
(body arm (shape (move (box 20 4 4) 10 0 0)) (attr density 1g/cm3))
(body block (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (m (a 0))
  (instance arm arm (at) (turn z (rad->deg (/ t 1s))))
  (instance block block (at) (slide x (* 0.5 (square (/ t 1s)))))
  (instance drive block (at (move 0 0 50)) (slide z a) (effort-limits -1e6N 1e6N) (stiffness 100N/mm))
  (relate arm block (rod (vec {p} 0 0))))
(assembly root (instance m (m 0)))"#
    )
}

/// A link's line is the same line while its point P slides along it, at any speed. At t = 0 the arm's point on the line and
/// the block move as one along it (both at rest there) and the block gathers 1 mm/s2: no link's motion. Held within a share
/// of its terms, a P sliding at 2e9 mm/s put the arm's turning of that slide (w x dP/dt, 2e9 mm/s2 across the line) among
/// them, and the 1 mm/s2 passed as their rounding. The closure's rate is read where the line passes nearest each part, P's
/// slide along it taken out: the refusal is the same wherever P is and however it moves, in a moment's forces and in modes.
#[test]
fn a_links_line_closes_or_not_however_its_point_slides_along_it() {
    let refused: Vec<String> = ["0", "7", "-3e4", "(* 2e9 (/ t 1s))", "(+ 5 (* -3e12 (/ t 1s)))", "(* 1e9 (square (/ t 1s)))"]
        .iter()
        .map(|p| {
            let src = turning_arm_and_gathering_block(p);
            let now = model(&src).at(0.0);
            let why = now.coupling.clone().unwrap_or_else(|| panic!("P at {p}: read as closed, the link's force {:?}", now.tensions));
            assert!(why.contains("at this moment alone") && why.contains("gather 1.000000 mm/s2 apart") && now.tensions.is_empty(), "P at {p}: {why}");
            let err = crate::modes::modes(&doc(&src).reloader().unwrap(), "root", 0.0).err().unwrap_or_else(|| panic!("P at {p}: modes read"));
            assert_eq!(err.message, why, "P at {p}");
            why
        })
        .collect();
    assert!(refused.iter().all(|why| *why == refused[0]), "{refused:?}");
    // A loop that closes stays closed while its line's point slides: two blocks a link ties, speeding up as one.
    let straight = two_slides("(+ q len)", "", "(* 25 (square (/ t 1s)))");
    let slid = straight.replace("(vec \"link\" q (unit (- p q)))", "(vec \"link\" (+ q (* 2e9 (/ t 1s) (unit (- p q)))) (unit (- p q)))");
    assert_ne!(slid, straight);
    let (still, sliding) = (model(&straight).at(0.4), model(&slid).at(0.4));
    assert!(still.coupling.is_none() && sliding.coupling.is_none(), "{:?} {:?}", still.coupling, sliding.coupling);
    near(sliding.tensions[0], still.tensions[0], 1e-9 * still.tensions[0].abs(), "the link's force, its point 8e8 mm along it");
}

/// An arm on a passive pivot about z at the origin, its weight held by a link's line along x through (S, H, 0) to a block
/// driven along x: the line passes H mm from the pivot wherever along it S puts its point.
fn arm_hung_from_a_line(s: &str, h: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn rod (p) (lambda (fa fb sa sb) (relation rod (couple (vec (vec "link" p (vec 1 0 0))) 0))))
(body arm (shape (move (box 20 4 4) 10 0 0)) (attr density 1g/cm3))
(body block (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (m (q 0))
  (instance arm arm (at) (turn z (rad->deg (neg (/ q {h})))))
  (instance block block (at (move 30 {h} 0)) (slide x q) (effort-limits -1e6N 1e6N))
  (relate arm block (rod (vec {s} {h} 0))))
(assembly root (instance m (m 0)))"#
    )
}

/// Whether a pose is a dead point does not rest on where along its line a link's point P is written. The arm's balance
/// reads the line through an arm of H mm, and that was held against P's own distance from the pivot: with the line 1 mm off
/// the pivot, a P at the pivot's foot read the pose and one 2 km along the same line refused it; with the line 1e-5 mm off
/// (the block 30 mm away: a link all but through the pivot), a P at the foot read a force of a million newtons there and
/// one at the block refused it. The reach is the line's own: how far from the joint's axis it runs where it meets its parts.
#[test]
fn a_dead_point_is_the_lines_not_its_points() {
    let weight = 1e-6 * 100.0 * 9810.0;
    let at = |s: &str, h: &str| {
        let mut m = reacting(&arm_hung_from_a_line(s, h), &["root/m/arm", "root/m/block"], false).unwrap_or_else(|e| panic!("{}", e.message));
        m.set_mass("root/m/arm", 100.0, [10.0, 0.0, 0.0], [[0.0; 3]; 3]);
        let now = m.at(0.0);
        (now.coupling.clone(), now.tensions.clone(), m.refusal(0, &now))
    };
    // 1 mm off the pivot: the link holds the arm's weight, 10 mm out, through 1 mm, wherever P is.
    for s in ["0", "7", "30", "-3e4", "2e6", "2e9"] {
        let (why, tensions, effort) = at(s, "1");
        assert!(why.is_none() && effort.is_none(), "P at {s}: {why:?} {effort:?}");
        near(tensions[0].abs(), 10.0 * weight, 1e-9 * 10.0 * weight, &format!("the link's force, P at {s}"));
    }
    // 1e-5 mm off it, a third of a millionth of the 30 mm to where it meets the block: a dead point, wherever P is.
    for s in ["0", "7", "30", "-3e4", "2e6"] {
        let (why, tensions, effort) = at(s, "1e-5");
        let why = why.unwrap_or_else(|| panic!("P at {s}: read through 1e-5 mm, the link's force {tensions:?}"));
        assert!(why.contains("dead point") && tensions.is_empty() && effort.is_some_and(|e| e.contains("dead point")), "P at {s}: {why}");
    }
}

/// An equal-radius slider-crank on the branch where its piston stays at the crank's centre, the crank's angle written:
/// q(t) = pi / 2 - 100 (t - 0.00045) (t - 0.00055), which passes 90 degrees (the rod square to the slide: a dead point) at
/// 0.45 ms and comes back through it at 0.55 ms. Beside it a wheel coasts, which is all the simulation steps: nothing of its
/// motion asks for a shorter step. The first step, 1 ms, evaluates at 0.2, 0.3, 0.8, 0.89 and 1 ms: every one is clear of
/// the dead point by more than a moment refuses, and the slide reads the rod's force through cos q, 3.75e-6 at 0.3 ms and
/// 8.75e-6 at 0.8 ms, both the same side of 0. The step was taken, and the simulation ran on to 0.18 s. The closure's
/// rates over t at the two evaluations say it dips between them: the step is refused, and the simulation stops short of
/// the first crossing.
#[test]
fn a_simulation_does_not_step_over_a_dead_point_crossed_twice_between_two_evaluations() {
    let src = format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
{KINDS}
(body crank (shape (move (box 50 4 4) 25 0 0)) (attr density 1g/cm3) (frame pin (at (move 50 0 0))))
(body piston (shape (box 10 10 10)) (attr density 1g/cm3))
(body wheel (shape (cylinder-z 20 10)) (attr density 1g/cm3))
(def T (/ t 1s))
(assembly (slider (phi 0) (psi 0))
  (instance crank crank (at) (turn z phi) (effort-limits -1e9N*mm 1e9N*mm))
  (instance piston piston (at) (slide x 0))
  (instance wheel wheel (at (move 0 0 100)) (turn z psi) (effort-limits -1e6N*mm 1e6N*mm))
  (relate crank piston (pin-link (get (frame-of crank pin) "origin") (get (frame-of piston) "origin"))))
(assembly root (instance s (slider (rad->deg (- (/ pi 2) (* 100 (- T 0.00045) (- T 0.00055)))) (simulate 0 90))))"#
    );
    let model = states(&src);
    // The slide reads the rod through cos q: read at the step's evaluations, refused in the 0.3 ms about the crossings.
    for (t, reads) in [(0.0, true), (0.0002, true), (0.0003, true), (0.00045, false), (0.0005, false), (0.00055, false), (0.0008, true), (0.001, true)] {
        let crank = [std::f64::consts::FRAC_PI_2 - 100.0 * (t - 0.00045) * (t - 0.00055), -100.0 * (2.0 * t - 0.001), -200.0].map(f64::to_degrees);
        let now = model.state(t, &[crank, [90.0 * t, 90.0, 0.0]]);
        assert_eq!(now.coupling.is_none(), reads, "at {t} s: {:?}", now.coupling);
    }
    let traj = simulate::simulate(states(&src), (0.0, 1.0), &[(0.0, 90.0)]).unwrap();
    let (at, why) = traj.stopped.clone().unwrap_or_else(|| panic!("ran to t = {:?}", traj.t.last()));
    assert!(why.contains("dead point"), "{why}");
    let last = *traj.t.last().unwrap();
    assert!(last <= at && at < 0.00045, "it first reaches 90 degrees at 0.45 ms: stopped at t = {at}, its last state at {last}");
    // cos q falls to a millionth, where a moment is refused, 0.062 ms before the first crossing.
    assert!(at > 0.00038 && at < 0.00039, "stopped at {at}");
    assert!((traj.x.last().unwrap()[0][1] - 90.0).abs() < 1e-9, "the wheel coasts: {:?}", traj.x.last().unwrap()[0]);
}

/// Two bars on passive pivots about z, at the origin and 2^-14 mm along -x, pinned to each other at (1, -1): the pin's
/// lines along x and y turn the first through arms of [1, 1] mm and the second through [1, 1 + 2^-14], and a torque of
/// 2^-14 N mm on the second is held by pin forces of exactly [1, -1] N, which are what each pivot carries. Solved through
/// the balances' squares the forces came 9.7e-8 N off, and each pivot's load was said known to 4e-9 N: what the solve
/// reads a line's force to did not reach the joints the line loads. They are solved from the balances (to 1e-11 N here)
/// and each pivot's band holds what its lines' forces are read to.
#[test]
fn a_pins_reactions_carry_what_its_forces_are_read_to() {
    let src = format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
{KINDS}
(def d (/ 1 16384))
(body bar (shape (box 4 4 4)) (attr density 1g/cm3) (frame pin (at (move 1 -1 0))))
(assembly (truss (p 0))
  (instance a bar (at) (turn z 0))
  (instance b bar (at (move (neg d) 0 0)) (turn z 0))
  (instance c bar (at (move 0 0 100)) (slide z p) (effort-limits -1e6N 1e6N))
  (relate a b (pin (frame-of a pin))))
(assembly root (instance m (truss 0)))
(load twist root/m/b (torque 0 0 (* 1N*mm d)))"#
    );
    let m = reacting(&src, &["root/m/a", "root/m/b", "root/m/c"], false).unwrap_or_else(|e| panic!("{}", e.message));
    let now = m.at(0.0);
    assert!(now.coupling.is_none(), "{:?}", now.coupling);
    let delta = 2f64.powi(-14);
    // Each pivot holds its bar against the pin: the first carries (1, -1) N, the second (-1, 1) N, beside 6e-7 N of weight.
    for (r, pivot, want) in [(0, [0.0; 3], [1.0, -1.0]), (1, [-delta, 0.0, 0.0], [-1.0, 1.0])] {
        assert!(m.reaction_refused(r, &now).is_none(), "{:?}", m.reaction_refused(r, &now));
        let (force, _) = now.reactions[r].in_frame(&WORLD);
        let (band, _) = m.reaction_rounding(r, &now, pivot);
        for k in 0..2 {
            let off = (force[k] - want[k]).abs();
            assert!(off <= band && band < 1e-6, "pivot {r}'s load {k}: {} against {}, off by {off}, read to {band}", force[k], want[k]);
        }
        assert!(band >= now.tension_solve_rounding(0).max(now.tension_solve_rounding(1)), "pivot {r}'s band {band} holds its lines' {:?}", now.tension_scale);
    }
    // The pin's force on the second bar, (X, Y): the first's balance, X + Y = 0; the second's, X + (1 + d) Y = -d.
    for (l, want) in [1.0, -1.0].into_iter().enumerate() {
        let (off, band) = ((now.tensions[l] - want).abs(), now.tension_rounding(l));
        assert!(off <= band && band < 1e-6 && off < 1e-9, "the pin's force {l}: {} against {want}, read to {band}", now.tensions[l]);
    }
}

/// An equal-radius slider-crank, its crank held by a spring and its piston on a slide along y through the crank's centre.
/// The rod's length holds y (y - 2 r sin q) = 0: the piston stays at the centre, or rides at 2 r sin q. At q = y = 0 the two
/// meet, and the rod (along x, square to the slide and through the crank's pivot) holds neither joint to first order. Its
/// line, moving nothing, was left out, and the frequency given was the crank's alone, the piston at rest: on the other way
/// through that pose the piston moves 2 r a radian and the crank swings 4 m r^2 heavier. No frequency is the mechanism's
/// there. Off that pose the piston is held at the centre and the crank rings alone.
#[test]
fn modes_refuse_a_dead_point_where_two_ways_on_have_two_inertias() {
    let at = |angle: f64| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
{KINDS}
(body crank (shape (move (box 50 4 4) 25 0 0)) (attr density 1g/cm3) (frame pin (at (move 50 0 0))))
(body piston (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (slider (phi 0))
  (instance crank crank (at) (turn z phi) (effort-limits -1e6N*mm 1e6N*mm) (stiffness 2N*m))
  (instance piston piston (at) (slide y 0))
  (relate crank piston (pin-link (get (frame-of crank pin) "origin") (get (frame-of piston) "origin"))))
(assembly root (instance s (slider {angle})))"#
        )
    };
    let modes = |src: &str| crate::modes::modes(&doc(src).reloader().unwrap(), "root", 0.0);
    for angle in [0.0, 180.0, 1e-5] {
        let err = modes(&at(angle)).err().unwrap_or_else(|| panic!("at {angle} deg: modes read"));
        assert!(err.message.contains("dead point") && err.message.contains("no frequency is the mechanism's"), "at {angle} deg: {}", err.message);
        let why = model(&at(angle)).at(0.0).coupling.clone().unwrap_or_else(|| panic!("at {angle} deg: forces read"));
        assert!(why.contains("dead point"), "at {angle} deg: {why}");
    }
    for angle in [30.0, 90.0, -120.0] {
        let read = modes(&at(angle)).unwrap_or_else(|e| panic!("at {angle} deg: {}", e.message));
        let alone = model(&at(angle)).at(0.0).gm[0][0] * (180.0 / std::f64::consts::PI).powi(2);
        let want = (1e6 * 2000.0 / alone).sqrt() / (2.0 * std::f64::consts::PI);
        let rings: Vec<f64> = read.modes.iter().map(|m| m.frequency).filter(|f| *f > 0.0).collect();
        assert_eq!(rings.len(), 1, "at {angle} deg: {rings:?}");
        near(rings[0], want, 1e-9 * want, &format!("the crank alone at {angle} deg, its piston held at the centre"));
    }
}

/// An arm turning at 1 rad/s about z through the origin and a block gathering (1, 1, 0) mm/s2 from rest, joined by a link's
/// line along (1, 1, 0) / sqrt 2 through `p`.
fn turning_arm_and_block_gathering_along_a_diagonal(p: &str) -> String {
    format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(fn rod (p) (lambda (fa fb sa sb) (relation rod (couple (vec (vec "link" p (unit (vec 1 1 0)))) 0))))
(body arm (shape (move (box 20 4 4) 10 0 0)) (attr density 1g/cm3))
(body block (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (m (a 0))
  (instance arm arm (at) (turn z (rad->deg (/ t 1s))))
  (instance block block (at (rot-z 45)) (slide x (* (/ (sqrt 2) 2) (square (/ t 1s)))))
  (instance drive block (at (move 0 0 50)) (slide z a) (effort-limits -1e6N 1e6N) (stiffness 100N/mm))
  (relate arm block (rod {p})))
(assembly root (instance m (m 0)))"#
    )
}

/// A link's line along (1, 1, 0) / sqrt 2 through P = 2^88 t (1, 1, 0) is the line through the origin at every t. At
/// t = 0 the arm's point on it and the block are at rest along it, and the block gathers sqrt 2 mm/s2: no link's motion.
/// The direction as a float is not of length 1 to its last bit, so P's slide taken out of its rate along that direction
/// left 2^36 mm/s of it, along the line: the arm turning that gave the closure's rate nothing and what it is held within
/// 97 mm/s2, and the block's sqrt 2 passed as rounding. The slide is taken out before anything is rounded: the refusal
/// is the same with P at rest, sliding at 2^88 mm/s, and written 2^52 mm along the line.
#[test]
fn a_links_line_closes_or_not_however_fast_its_point_slides_along_a_diagonal() {
    let refused: Vec<String> =
        ["(vec 0 0 0)", "(* 309485009821345068724781056 (/ t 1s) (vec 1 1 0))", "(vec 4503599627370496 4503599627370496 0)", "(* -3e12 (/ t 1s) (unit (vec 1 1 0)))"]
            .iter()
            .map(|p| {
                let src = turning_arm_and_block_gathering_along_a_diagonal(p);
                let now = model(&src).at(0.0);
                let why = now.coupling.clone().unwrap_or_else(|| panic!("P at {p}: read as closed, the link's force {:?}", now.tensions));
                assert!(why.contains("at this moment alone") && why.contains("gather 1.414214 mm/s2 apart") && now.tensions.is_empty(), "P at {p}: {why}");
                let err = crate::modes::modes(&doc(&src).reloader().unwrap(), "root", 0.0).err().unwrap_or_else(|| panic!("P at {p}: modes read"));
                assert_eq!(err.message, why, "P at {p}");
                why
            })
            .collect();
    assert!(refused.iter().all(|why| *why == refused[0]), "{refused:?}");
}

/// An arm on a pivot about z at the origin, joined by a link's line along (1, 1, 0) / sqrt 2 through `p` to a block on a
/// slide along it at (400000, 400000 + C, 0): the line passes C / sqrt 2 mm from the pivot wherever along it `p` stands.
/// `arm` and `block` are their joints, of the coordinate q the block slides by.
fn arm_and_block_on_a_diagonal(gravity: &str, p: &str, c: &str, arm: &str, block: &str) -> String {
    format!(
        r#"(import "std") (gravity {gravity}) (t-span 0 1s)
(fn rod (p) (lambda (fa fb sa sb) (relation rod (couple (vec (vec "link" p (unit (vec 1 1 0)))) 0))))
(def H (/ {c} (sqrt 2)))
(body arm (shape (move (box 20 4 4) 10 0 0)) (attr density 1g/cm3))
(body block (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (m (q 0))
  (instance arm arm (at) (turn z (rad->deg (neg (/ q H)))){arm})
  (instance block block (at (rot-z 45) (move 400000 (+ 400000 {c}) 0)) (slide x q){block})
  (relate arm block (rod {p})))
(assembly root (instance m (m 0)))"#
    )
}

/// Whether a pose is a dead point, and what a link's force is, do not rest on where along its line its point is written.
/// The arm's balance reads the line through (P - O) x U, whose two products were each rounded before they were subtracted:
/// with P at (2^52, 2^52 + 1, 0) on the line 1 / sqrt 2 mm from the pivot they cancel 52 bits, and the arm read 0.5 mm.
/// The line's reach is 566 km (where it meets the block), so a moment refuses it under 0.566 mm: P at (0, 1, 0) read the
/// pose and P 2^52 mm along the same line refused it. The line is read as the line alone, its products summed whole.
#[test]
fn a_links_line_reads_the_same_wherever_along_it_its_point_is_written() {
    let weight = 1e-6 * 100.0 * 9810.0;
    let at = |p: &str, c: &str| {
        let src = arm_and_block_on_a_diagonal("0 -9.81m/s2 0", p, c, "", " (effort-limits -1e6N 1e6N)");
        let mut m = reacting(&src, &["root/m/arm", "root/m/block"], false).unwrap_or_else(|e| panic!("{}", e.message));
        m.set_mass("root/m/arm", 100.0, [10.0, 0.0, 0.0], [[0.0; 3]; 3]);
        let now = m.at(0.0);
        (now.coupling.clone(), now.tensions.clone(), m.refusal(0, &now))
    };
    // 1 / sqrt 2 mm off the pivot: the link holds the arm's weight, 10 mm out, through 0.7071 mm, wherever P is.
    let held: Vec<f64> = ["(vec 0 1 0)", "(vec 4503599627370496 4503599627370497 0)", "(vec 7 8 0)", "(vec -30000 -29999 0)", "(vec -4503599627370496 -4503599627370495 0)"]
        .iter()
        .map(|p| {
            let (why, tensions, effort) = at(p, "1");
            assert!(why.is_none() && effort.is_none(), "P at {p}: {why:?} {effort:?}");
            near(tensions[0].abs(), 10.0 * weight * 2f64.sqrt(), 1e-9 * 10.0 * weight, &format!("the link's force, P at {p}"));
            tensions[0]
        })
        .collect();
    assert!(held.iter().all(|t| (t - held[0]).abs() <= 1e-12 * held[0].abs()), "{held:?}");
    // 0.75 / sqrt 2 = 0.53 mm off it, under a millionth of the reach: a dead point, wherever P is.
    for p in ["(vec 0 0.75 0)", "(vec 1125899906842624 1125899906842624.75 0)", "(vec -30000 -29999.25 0)"] {
        let (why, tensions, effort) = at(p, "0.75");
        let why = why.unwrap_or_else(|| panic!("P at {p}: read through 0.53 mm, the link's force {tensions:?}"));
        assert!(why.contains("dead point") && why.contains("of a reach of 5.657e5") && tensions.is_empty() && effort.is_some_and(|e| e.contains("dead point")), "P at {p}: {why}");
    }
}

/// The block on a passive slide along the line, weighing 1 N along it (100 g at 7.071 m/s2 along x and along y), fixes the link's force whatever P is: its
/// balance reads the line's direction alone. What the link then turns the arm's pivot by about the world's origin is
/// that force through 1 / sqrt 2 mm. Read as P x U with P at (2^52, 2^52 + 1, 0), it came out through 0.5 mm, and the
/// pivot's moment was said known to a billionth of that: 0.2 N mm off, inside a band of 5e-10 N mm. The line's moment is
/// its own, and the same wherever P is written: the arm's effort and the pivot's moment are the force through 0.7071 mm.
#[test]
fn a_links_moment_is_its_lines_wherever_along_it_its_point_is_written() {
    let pull = 1e-6 * 100.0 * 7071.0 * 2f64.sqrt();
    let read: Vec<(f64, f64, f64)> = ["(vec 0 1 0)", "(vec 4503599627370496 4503599627370497 0)", "(vec -30000 -29999 0)"]
        .iter()
        .map(|p| {
            let src = arm_and_block_on_a_diagonal("7.071m/s2 7.071m/s2 0", p, "1", " (effort-limits -1e6N*mm 1e6N*mm)", "")
                .replace("(turn z (rad->deg (neg (/ q H))))", "(turn z q)")
                .replace("(slide x q)", "(slide x (* (neg H) (/ (* q pi) 180)))");
            let mut m = reacting(&src, &["root/m/arm", "root/m/block"], false).unwrap_or_else(|e| panic!("{}", e.message));
            m.set_mass("root/m/arm", 0.0, [0.0; 3], [[0.0; 3]; 3]);
            m.set_mass("root/m/block", 100.0, [0.0; 3], [[0.0; 3]; 3]);
            let now = m.at(0.0);
            assert!(now.coupling.is_none() && m.refusal(0, &now).is_none(), "P at {p}: {:?} {:?}", now.coupling, m.refusal(0, &now));
            near(now.tensions[0].abs(), pull, 1e-9 * pull, &format!("the link's force, P at {p}"));
            let (_, moment) = now.reactions[0].in_frame(&WORLD);
            let (_, band) = m.reaction_rounding(0, &now, [0.0; 3]);
            let off = (moment[2].abs() - pull / 2f64.sqrt()).abs();
            assert!(off <= band && band < 1e-6, "P at {p}: the pivot's moment {} against {}, off by {off}, read to {band}", moment[2], pull / 2f64.sqrt());
            (now.tensions[0], moment[2], now.f[0])
        })
        .collect();
    for r in &read {
        assert!((r.0 - read[0].0).abs() <= 1e-12 * pull && (r.1 - read[0].1).abs() <= 1e-12 * pull && (r.2 - read[0].2).abs() <= 1e-12 * pull, "{read:?}");
    }
    near(read[0].2.abs().to_degrees(), pull / 2f64.sqrt(), 1e-9 * pull, "the arm's effort, the link's force through 0.7071 mm");
}

/// Two bars on sprung pivots about z at (0, 0) and (-1, 0), pinned to each other at (1, -1): a triangle, rigid. The pin's
/// line along x holds the two pivots' turning through [1, -1] and its line along y through [1, -2]: two holds, two
/// joints, nothing left to move. Each hold over its own part's motion there ([1, 1] along x and [1, 2] along y) read
/// both lines [1, -1], alike, and modes refused the triangle as a dead point. Scaled a joint and a line at a time the
/// holds keep their rank: the triangle is rigid, and what rings is the block beside it. A pin on the line of the two
/// pivots, at (1, 0), does hold them alike (the pin moves across that line for either, to first order): a dead point.
#[test]
fn modes_hold_a_pin_between_two_pivots_as_the_triangle_it_is() {
    let at = |pin: &str| {
        format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
{KINDS}
(body bar (shape (box 4 4 4)) (attr density 1g/cm3) (frame pin (at (move {pin} 0))))
(body block (shape (box 10 10 10)) (attr density 1g/cm3))
(assembly (truss (p 0))
  (instance a bar (at) (turn z 0) (stiffness 2N*m))
  (instance b bar (at (move -1 0 0)) (turn z 0) (stiffness 2N*m))
  (instance c block (at (move 0 0 100)) (slide z p) (effort-limits -1e6N 1e6N) (stiffness 100N/mm))
  (relate a b (pin (frame-of a pin))))
(assembly root (instance m (truss 0)))"#
        )
    };
    let modes = |src: &str| crate::modes::modes(&doc(src).reloader().unwrap(), "root", 0.0);
    let read = modes(&at("1 -1")).unwrap_or_else(|e| panic!("a rigid triangle: {}", e.message));
    let block = model(&at("1 -1")).at(0.0).gm[0][0];
    let want = (1e6 * 100.0 / block).sqrt() / (2.0 * std::f64::consts::PI);
    let rings: Vec<f64> = read.modes.iter().map(|m| m.frequency).filter(|f| *f > 0.0).collect();
    assert_eq!(rings.len(), 1, "the triangle holds its two pivots still: {rings:?}");
    near(rings[0], want, 1e-9 * want, "the block on its own stiffness");
    assert!(model(&at("1 -1")).at(0.0).coupling.is_none());
    let err = modes(&at("1 0")).err().expect("a pin in line with its two pivots");
    assert!(err.message.contains("dead point") && err.message.contains("no frequency is the mechanism's"), "{}", err.message);
}

/// What a link turns a pivot by is its line's from the pivot, wherever the world's origin is. `arm_and_block_on_a_diagonal`
/// with the whole mechanism Y mm up y: the pivot at (0, Y, 0), the line along (1, 1, 0) through (Px, Y + Py, 0), 1 / sqrt 2
/// mm off the pivot. The line was read as its nearest point to the world's origin, and the pivot taken from that: with Y
/// 2^52 mm that point is 2^51.5 mm from the origin, so rounded to half a millimetre, and the 0.7071 mm the line stands
/// off the pivot was whatever that left. The arm's balance reads (P - O) x U from P, O and U as written: the link holds
/// the arm's weight, 10 mm out, through 0.7071 mm, at the origin and 2^52 mm from it, wherever along the line P is.
#[test]
fn a_links_leverage_is_its_lines_wherever_its_pivot_stands() {
    let (far, weight) = (2f64.powi(52), 1e-6 * 100.0 * 9810.0);
    let held: Vec<f64> = [(0.0, [0.0, 1.0]), (0.0, [far, far + 1.0]), (far, [0.0, 1.0]), (far, [7.0, 8.0]), (far, [-far, 1.0 - far]), (-far, [7.0, 8.0])]
        .into_iter()
        .map(|(y, [px, py])| {
            let origin = arm_and_block_on_a_diagonal("0 -9.81m/s2 0", &format!("(vec {px} {} 0)", y + py), "1", "", " (effort-limits -1e6N 1e6N)");
            let src = origin.replace("(at) (turn", &format!("(at (move 0 {y} 0)) (turn")).replace("(move 400000 (+ 400000 1) 0)", &format!("(move 400000 {} 0)", y + 400001.0));
            assert!(src.contains(&format!("(at (move 0 {y} 0)) (turn")) && src.contains(&format!("(move 400000 {} 0)", y + 400001.0)), "{src}");
            let mut m = reacting(&src, &["root/m/arm", "root/m/block"], false).unwrap_or_else(|e| panic!("{}", e.message));
            m.set_mass("root/m/arm", 100.0, [10.0, 0.0, 0.0], [[0.0; 3]; 3]);
            let now = m.at(0.0);
            assert!(now.coupling.is_none(), "the pivot {y} mm up, P at ({px}, {}): {:?}", y + py, now.coupling);
            near(now.tensions[0].abs(), 10.0 * weight * 2f64.sqrt(), 1e-9 * 10.0 * weight, &format!("the link's force, the pivot {y} mm up, P at ({px}, {})", y + py));
            now.tensions[0]
        })
        .collect();
    assert!(held.iter().all(|t| (t - held[0]).abs() <= 1e-12 * held[0].abs()), "{held:?}");
}

/// A link's direction of any length is a direction, to modes as to a moment's forces: two blocks tied along (-1e-200, 0, 0)
/// ring as the two tied along (-1, 0, 0) do. Modes took the direction's length by squaring it, which for 1e-200 is
/// nothing, and refused a link a moment reads; whether a line is one is now the line's own to say, for both.
#[test]
fn modes_read_a_links_direction_of_any_length_as_a_moment_does() {
    let modes = |src: &str| crate::modes::modes(&doc(src).reloader().unwrap(), "root", 0.0);
    let closed = two_slides("(+ q len)", " (stiffness 100N/mm)", "0");
    let short = closed.replace("(unit (- p q))", "(vec -1e-200 0 0)");
    assert_ne!(closed, short);
    let (unit, tiny) = (modes(&closed).unwrap_or_else(|e| panic!("{}", e.message)), modes(&short).unwrap_or_else(|e| panic!("along 1e-200: {}", e.message)));
    assert_eq!(tiny.modes.len(), 1);
    assert_eq!(tiny.modes[0].frequency, unit.modes[0].frequency);
    let (now, read) = (model(&short).at(0.0), model(&closed).at(0.0));
    assert!(now.coupling.is_none() && read.coupling.is_none(), "{:?}", now.coupling);
    assert_eq!(now.tensions, read.tensions);
}
