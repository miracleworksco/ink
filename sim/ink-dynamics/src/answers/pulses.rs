use super::{claims, doc, near};
use ink_lang::claims::Status;

/// A 2 kg cart on a drive of 100 N/mm, its limit this, pushed by `load` as the drive is moved along `motion`.
fn sprung(limit: f64, motion: &str, load: &str) -> Status {
    let src = format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 2s) (springs) (body cart (shape (box 80 80 80)) (attr mass 2kg))
        (assembly (axis (s 0mm)) (instance c cart (at) (slide x s) (stiffness 100N/mm) (effort-limits -{limit}N {limit}N)))
        (assembly root (instance x (axis {motion})))
        (load f root/x/c (force {load} 0N 0N))"#
    );
    claims(&src).remove(0).1
}

/// A push of `size` newtons at `at` seconds, some `width` seconds long.
fn pulse(size: f64, at: f64, width: f64) -> String {
    format!("(* {size}N (exp (neg (square (/ (- t {at}s) {width}s)))))")
}

/// By hand an impulse J leaves the cart J / m, and its drive's spring J sqrt(k / m): 0.319 N s, 71.34 N. A simulation's
/// steps are chosen by its state, which does not move until the push they step over is past.
#[test]
fn a_push_shorter_than_a_simulations_step_is_not_passed_over() {
    let (root, slow) = (std::f64::consts::PI.sqrt(), "(* 11mm/s t)");
    let peak = 6000.0 * 3e-5 * root * (1e5f64 / 2.0).sqrt();
    let half = std::f64::consts::PI * (2.0f64 / 1e5).sqrt();
    let one = |size: f64, at: f64, width: f64| pulse(size, at, width);
    for (what, motion, load, most) in [
        ("as found", slow.to_string(), one(6000.0, 1.00006, 3e-5), peak),
        ("a tenth as long", slow.into(), one(6e4, 0.7312, 3e-6), peak),
        ("one its spring half gives to", slow.into(), one(600.0, 0.7312, 3e-4), 0.9975 * peak),
        ("on a steady push", slow.into(), format!("(+ 20N {})", one(6000.0, 1.3, 3e-5)), 20.0 + peak),
        ("pushed back as it returns", slow.into(), format!("(- {} {})", one(6000.0, 0.9, 3e-5), one(6000.0, 0.9 + half, 3e-5)), 2.0 * peak),
        // Its drive jumps 0.7 mm on, and the cart after it.
        ("jolted by its drive", "(+ (* 11mm/s t) (/ (* 35mm (- t 0.91s)) (sqrt (+ (square (* 100 (- t 0.91s))) (square 0.001s)))))".into(), "0N".into(), 70.0),
    ] {
        assert_eq!(sprung(0.98 * most, &motion, &load), Status::Fails, "{what}: {most} N by hand");
        assert_eq!(sprung(1.02 * most, &motion, &load), Status::Holds, "{what}: {most} N by hand");
    }
    // Slow beside the spring, which gives F (1 + 2 m / k w^2) of it. Its first touch moves the cart 1e-170 mm, which ink
    // reads as none.
    for (what, at, width) in [("a slow push", 1.0, 0.05), ("late in a quiet run", 1.9, 0.027)] {
        let most = 10.0 * (1.0 + 2.0 * 2.0 / (1e5 * width * width));
        assert_eq!(sprung(0.98 * most, slow, &one(10.0, at, width)), Status::Fails, "{what}: {most} N by hand");
        assert_eq!(sprung(1.02 * most, slow, &one(10.0, at, width)), Status::Holds, "{what}: {most} N by hand");
    }
}

#[test]
fn a_simulated_motion_keeps_what_a_short_push_gave_it() {
    let root = std::f64::consts::PI.sqrt();
    let speed = |src: &str| crate::simulation(&doc(src)).unwrap().unwrap().at(0, 2.0).unwrap()[1];
    let cart = |load: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 2s) (body cart (shape (box 80 80 80)) (attr mass 2kg)) (def u (simulate 0mm 100mm/s))
            (assembly (axis (s 0mm)) (instance c cart (at) (slide x s))) (assembly root (instance x (axis u)))
            (load f root/x/c (force {load} 0N 0N))"#
        )
    };
    // 0.319 N s on 2 kg.
    near(speed(&cart(&pulse(6000.0, 1.00006, 3e-5))), 100.0 + 1e3 * 0.09 * root, 1e-3, "pushed for 30 us");
    // Half its 10 N mm of motion taken by a bump 0.01 mm long.
    near(speed(&cart(&format!("(* {}N (exp (neg (square (/ (- u 50mm) 0.01mm)))))", -500.0 / root))), 100.0 * 0.5f64.sqrt(), 1e-3, "over a bump");
    let rotor = |drive: &str| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 2s) (body rotor (shape (cylinder-z 10 30)) (attr mass 100g) (attr spin-inertia 5000g*mm2))
            (def a (simulate 0)) (assembly (spin (a 0)) (instance rotor rotor (at) (turn z a) (effort-limits -100N*m 100N*m)))
            (assembly root (instance s (spin a))) {drive}"#
        )
    };
    let given = (1e6f64 * 0.09 * root / 5000.0).to_degrees();
    let bell = "(exp (neg (square (/ (- t 1.00006s) 0.00003s))))";
    for (what, drive) in [
        ("commanded", format!("(command root/s/rotor (* 3000N*mm {bell}))")),
        ("by a torque", format!("(load f root/s/rotor (torque 0N*mm 0N*mm (* 3000N*mm {bell})))")),
        ("by a push whose arm swings out", format!("(load f root/s/rotor (force 0N 3N 0N) (at (move (* 1000mm {bell}) 0 0)))")),
    ] {
        near(speed(&rotor(&drive)), given, 1e-3 * given, what);
    }
}

/// Where the machine turns, or a push is taken back, within what would be one step: neither the pushes' sum over it nor
/// how the machine stands at its middle says what lands on the part.
#[test]
fn a_simulated_part_is_moved_by_what_comes_and_goes_within_a_step() {
    let slid = |bodies: &str, rig: &str, root: &str, load: &str, gravity: &str| {
        let src = format!(
            r#"(import "std") (gravity 0 {gravity} 0) (t-span 0 2s) (body part (shape (box 80 80 80)) (attr mass 1kg)) {bodies}
            (def q (simulate 0mm)) (assembly (rig (a 0deg) (x 0mm)) {rig}) (assembly root (instance m (rig {root} q))) {load}"#
        );
        crate::simulation(&doc(&src)).unwrap().unwrap().at(0, 2.0).unwrap()[0]
    };
    let slide = "(instance part part (at) (slide x x))";
    // 1 N s and back 50 ms later.
    for tent in ["(max 0 (- 1 (abs (/ (- t {}) 0.01s))))", "(* 0.5641895835477563 (exp (neg (square (/ (- t {}) 0.01s)))))"] {
        let at = |t: &str| tent.replace("{}", t);
        let load = format!("(load f root/m/part (force (* 100N (- {} {})) 0N 0N))", at("1.1s"), at("1.15s"));
        near(slid("", slide, "0deg", &load, "0m/s2"), 50.0, 1e-3, "pushed and pushed back");
    }
    let on = "(instance beam beam (at) (turn z a)) (instance part part (at (frame-of beam)) (slide x x))";
    let beam = "(body beam (shape (box 400 10 30)) (attr mass 1kg))";
    // x'' = w^2 x + sin(a) F / m, marched in steps of a microsecond.
    let marched = |a: &dyn Fn(f64) -> f64, pull: &dyn Fn(f64) -> f64| {
        let (d, mut x, mut v) = (1e-6, 0.0, 0.0);
        for k in 1_000_000..2_000_000 {
            let t = (f64::from(k) + 0.5) * d;
            let w = (a(t + 1e-6) - a(t - 1e-6)) / 2e-6;
            v += d * (w * w * (x + 0.5 * d * v) + a(t).sin() * pull(t));
            x += d * v;
        }
        x
    };
    let dip = marched(&|t| 10f64.to_radians() * (-((t - 1.2) / 0.02).powi(2)).exp(), &|_| -9810.0);
    near(slid(beam, on, "(* 10deg (exp (neg (square (/ (- t 1.2s) 0.02s)))))", "", "-9.81m/s2"), dip, 1e-3, "tipped and set level");
    // Turned across, pushed along what the slide is then, and turned back.
    let across = marched(&|t| 90f64.to_radians() * (-((t - 1.2) / 0.02).powi(4)).exp(), &|t| 141_047.0 * (-((t - 1.2) / 0.004).powi(2)).exp());
    let push = "(load f root/m/part (force 0N (* 141.047N (exp (neg (square (/ (- t 1.2s) 0.004s))))) 0N))";
    near(slid(beam, on, "(* 90deg (exp (neg (square (square (/ (- t 1.2s) 0.02s))))))", push, "0m/s2"), across, 1e-4 * across, "turned to a push");
}
