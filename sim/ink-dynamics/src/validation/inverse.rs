use super::{O, WORLD, diag, model, reacting};
use crate::answers::near;
use crate::{Model, split};

#[test]
fn p1_compound_pendulum() {
    let mut m = reacting(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body bar (shape (move (box 20 300 10) 0 150 0)) (attr density 2.7g/cm3))
        (assembly (pendulum (angle 0)) (instance bar bar (at (rot-x -90)) (turn z angle) (effort-limits -1000N*mm 1000N*mm)))
        (assembly root (instance p (pendulum (* 60 (sin (* 180deg/s t))))))"#,
        &["root/p/bar"],
    );
    let (mass, l, w, h) = (162.0, 300.0, 20.0, 10.0);
    m.set_mass("root/p/bar", mass, [0.0, l / 2.0, 0.0], diag(mass * (l * l + h * h) / 12.0, mass * (w * w + h * h) / 12.0, mass * (l * l + w * w) / 12.0));
    let io = 4.865400e-3;
    let pins = [(0.0, 0.0, 1.852225), (0.25, 0.219804, 1.566478), (0.5, 0.125575, 1.371717), (1.25, -0.219804, 1.566478), (1.5, -0.125575, 1.371717)];
    for ((t, table), (_, px, pz)) in [(0.0, 0.0), (0.25, 125.266), (0.5, 156.160), (1.25, -125.266), (1.5, -156.160)].into_iter().zip(pins) {
        let pi = std::f64::consts::PI;
        let (th, thdd) = (pi / 3.0 * (pi * t).sin(), -pi / 3.0 * pi * pi * (pi * t).sin());
        let tau = 1000.0 * (io * thdd + 0.162 * 9.81 * 0.15 * th.sin());
        let at = m.at(t);
        let e = at.effort[0];
        near(e, tau, 1e-6 * 156.16, "P1 against its formula");
        near(e, table, 5e-4 + 1e-6 * 156.16, "P1 against its table");
        let (f, _) = at.reactions[0].in_frame(&WORLD);
        near(f[0], px, 5e-7 + 1e-6 * 1.85, &format!("P1 pin force x at {t} s"));
        near(f[1], 0.0, 1e-12, &format!("P1 pin force y at {t} s"));
        near(f[2], pz, 5e-7 + 1e-6 * 1.85, &format!("P1 pin force z at {t} s"));
        near(at.reactions[0].local().1[2], e, 1e-9 * 156.16, "P1 reaction about the joint's axis");
    }
}

#[test]
fn p2_slider_crank() {
    let mut m = model(
        r#"(import "std") (gravity 0 -9.81m/s2 0)
        (def r 50) (def l 150)
        (body crank (shape (move (box 50 4 4) 25 0 0)) (attr density 1g/cm3))
        (body rod (shape (move (box 150 4 4) 75 0 0)) (attr density 1g/cm3))
        (body piston (shape (box 10 10 10)) (attr density 1g/cm3))
        (assembly (slider (phi 0))
          (instance crank crank (at) (turn z phi) (effort-limits -1e6N*mm 1e6N*mm))
          (instance rod rod (at (rot-z (rad->deg (asin (/ (* (neg r) (sin (deg->rad phi))) l)))) (move (* r (cos (deg->rad phi))) (* r (sin (deg->rad phi))) 0)))
          (instance piston piston (at (move (+ (* r (cos (deg->rad phi))) (sqrt (- (* l l) (* r r (square (sin (deg->rad phi))))))) 0 0))))
        (assembly root (instance s (slider (* 3600 (/ t 1s)))))"#,
    );
    let bar = |mass: f64, len: f64| diag(0.0, mass * len * len / 12.0, mass * len * len / 12.0);
    m.set_mass("root/s/crank", 500.0, [25.0, 0.0, 0.0], bar(500.0, 50.0));
    m.set_mass("root/s/rod", 300.0, [75.0, 0.0, 0.0], bar(300.0, 150.0));
    m.set_mass("root/s/piston", 400.0, O, diag(0.0, 0.0, 0.0));
    let table = [196.200, 4028.046, 2166.705, -1919.188, -2910.655, -1694.855, -196.200, 1355.026, 2714.455, 1919.188, -1970.505, -3688.218];
    for (k, tau) in table.into_iter().enumerate() {
        near(m.at(30.0 * k as f64 / 3600.0).effort[0], tau, 5e-4 + 1e-6 * 4028.0, &format!("P2 at {} deg", 30 * k));
    }
}

#[test]
fn p3_four_bar() {
    let mut m = model(
        r#"(import "std") (gravity 0 -9.81m/s2 0)
        (def a 100) (def b 400) (def c 300) (def o4 350)
        (body crank (shape (move (box 100 4 4) 50 0 0)) (attr density 1g/cm3))
        (body coupler (shape (move (box 400 4 4) 200 0 0)) (attr density 1g/cm3))
        (body rocker (shape (move (box 300 4 4) 150 0 0)) (attr density 1g/cm3))
        (fn ax (p) (* a (cos (deg->rad p))))
        (fn ay (p) (* a (sin (deg->rad p))))
        (fn ee (p) (sqrt (+ (square (- o4 (ax p))) (square (ay p)))))
        (fn th3 (p) (+ (atan2 (neg (ay p)) (- o4 (ax p))) (acos (/ (- (+ (* b b) (square (ee p))) (* c c)) (* 2 b (ee p))))))
        (fn bx (p) (+ (ax p) (* b (cos (th3 p)))))
        (fn by (p) (+ (ay p) (* b (sin (th3 p)))))
        (assembly (fourbar (p 0))
          (instance crank crank (at) (turn z p) (effort-limits -1e6N*mm 1e6N*mm))
          (instance coupler coupler (at (rot-z (rad->deg (th3 p))) (move (ax p) (ay p) 0)))
          (instance rocker rocker (at (rot-z (rad->deg (atan2 (by p) (- (bx p) o4)))) (move o4 0 0))))
        (assembly root (instance f (fourbar (* (rad->deg 10) (/ t 1s)))))"#,
    );
    let bar = |mass: f64, len: f64| diag(0.0, mass * len * len / 12.0, mass * len * len / 12.0);
    m.set_mass("root/f/crank", 200.0, [50.0, 0.0, 0.0], bar(200.0, 100.0));
    m.set_mass("root/f/coupler", 800.0, [200.0, 0.0, 0.0], bar(800.0, 400.0));
    m.set_mass("root/f/rocker", 600.0, [150.0, 0.0, 0.0], bar(600.0, 300.0));
    let table = [-596.597, 758.051, 224.960, -739.629, -1001.557, -441.039, 594.408, 1154.747];
    for (k, tau) in table.into_iter().enumerate() {
        let t = (45.0 * k as f64).to_radians() / 10.0;
        near(m.at(t).effort[0], tau, 5e-4 + 1e-6 * 1154.7, &format!("P3 at {} deg", 45 * k));
    }
}

#[test]
fn p5_lead_screw() {
    let mut m = model(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body rotor (shape (cylinder-z 3 10)) (attr density 7.8g/cm3) (attr spin-inertia 6800g*mm2))
        (body load (shape (box 20 20 20)) (attr density 1g/cm3))
        (def H 16) (def T 0.4)
        (assembly (lift (z 0))
          (instance rotor rotor (at) (turn z (* 45 z)) (effort-limits -1000N*mm 1000N*mm))
          (instance load load (at (move 50 0 0)) (slide z z)))
        (assembly root (instance l (lift (* H (- (/ (/ t 1s) T) (/ (sin (/ (* 2 pi (/ t 1s)) T)) (* 2 pi)))))))"#,
    );
    m.set_mass("root/l/load", 3000.0, O, diag(0.0, 0.0, 0.0));
    assert_eq!(m.spin_inertia, ["root/l/rotor"]);
    for (t, tau) in [(0.0, 37.471440), (0.05, 41.541310), (0.1, 43.227105), (0.2, 37.471440), (0.3, 31.715774), (0.35, 33.401570)] {
        near(m.at(t).effort[0], tau, 5e-7 + 1e-6 * 43.2, &format!("P5 at {t} s"));
    }
}

#[test]
fn p6_geared_arm() {
    let mut m = model(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body arm (shape (move (box 400 30 10) 200 0 0)) (attr density 2.7g/cm3))
        (body payload (shape (sphere 5)) (attr density 7.8g/cm3))
        (body rotor (shape (cylinder-z 3 10)) (attr density 7.8g/cm3) (attr spin-inertia 5400g*mm2))
        (assembly link (instance arm arm) (instance payload payload (at (move 400 0 0))))
        (assembly (geared (theta 0))
          (instance l link (at (rot-x 90)) (turn z theta))
          (instance rotor rotor (at (rot-x 90) (move 0 -100 0)) (turn z (* 50 theta)) (effort-limits -1000N*mm 1000N*mm)))
        (assembly root (instance g (geared (+ -90 (* 180 (- (/ t 1s) (/ (sin (* 360deg/s t)) (* 2 pi))))))))"#,
    );
    let (mass, l, w, h) = (324.0, 400.0, 30.0, 10.0);
    m.set_mass("root/g/l/arm", mass, [l / 2.0, 0.0, 0.0], diag(mass * (w * w + h * h) / 12.0, mass * (l * l + h * h) / 12.0, mass * (l * l + w * w) / 12.0));
    m.set_mass("root/g/l/payload", 500.0, O, diag(0.0, 0.0, 0.0));
    for (t, tau) in [(0.1, 26.764807), (0.25, 58.370822), (0.5, 51.953760), (0.75, -29.116747), (0.9, -24.659095)] {
        near(m.at(t).effort[0], tau, 5e-7 + 1e-6 * 69.1, &format!("P6 at {t} s"));
    }
    let s = m.steps((0.0, 1.0));
    assert!(s.unchecked.is_empty() && s.loose.is_empty());
    let peak = s.ends.windows(2).map(|w| m.at(ink_core::eval::span_mid((w[0], w[1]))).effort[0].abs()).fold(0.0, f64::max);
    assert!((peak - 69.0853703).abs() < 1e-6, "P6 peak {peak} over {} steps", s.ends.len() - 1);
}

#[test]
fn p8_steered_wheel() {
    let wheel = |steer: &str| {
        let mut m = reacting(
            &format!(
                r#"(import "std") (gravity 0 0 -9.81m/s2)
            (body wheel (shape (cylinder-z 50.8 38.1)) (attr density 1g/cm3))
            (assembly (spinning (spin 0)) (instance wheel wheel (at (rot-y 90)) (turn z spin) (effort-limits -1e6N*mm 1e6N*mm)))
            (assembly (module (steer 0) (spin 0)) (instance s (spinning spin) (at) (turn z steer) (effort-limits -1e6N*mm 1e6N*mm)))
            (assembly root (instance m (module {steer} (rad->deg (* (/ 4 0.0508) (/ t 1s))))))"#
            ),
            &["root/m/s/wheel"],
        );
        let (mass, r, w) = (200.0, 50.8, 38.1);
        let (it, ia) = (mass * (3.0 * r * r + w * w) / 12.0, 0.5 * mass * r * r);
        m.set_mass("root/m/s/wheel", mass, O, diag(it, it, ia));
        m
    };
    let steady = wheel("(* 360 (/ t 1s))");
    for t in [0.0, 0.125, 0.3] {
        let at = steady.at(t);
        let e = &at.effort;
        assert!(e.iter().all(|x| x.abs() < 1e-9 * 127.67), "P8 at constant rates, t {t}: {e:?}");
        let a = 2.0 * std::f64::consts::PI * t;
        let (f, mo) = at.reactions[0].in_frame(&WORLD);
        let want = [-127.6743 * a.sin(), 127.6743 * a.cos(), 0.0];
        for k in 0..3 {
            near(mo[k], want[k], 5e-4 + 1e-6 * 127.67, &format!("P8 bearing moment [{k}] at {t} s"));
            near(f[k], [0.0, 0.0, 0.2 * 9.81][k], 1e-9, &format!("P8 bearing force [{k}] at {t} s"));
        }
    }
    near(steady.at(0.125).reactions[0].in_frame(&WORLD).1[0], -90.279, 5e-4 + 1e-6 * 127.67, "P8 bearing moment x at 0.125 s, the table's");
    let spun = wheel("(rad->deg (* 10 (/ t 1s) (/ t 1s)))");
    let paths: Vec<&str> = spun.actuators.iter().map(|a| a.path.as_str()).collect();
    let (steer, spin) = (paths.iter().position(|p| *p == "root/m/s").unwrap(), paths.iter().position(|p| *p == "root/m/s/wheel").unwrap());
    let at = spun.at(0.5);
    let e = &at.effort;
    near(e[steer], 3.064510, 5e-7 + 1e-6 * 3.06, "P8 steer spin-up");
    near(e[spin], 0.0, 1e-9 * 203.2, "P8 spin torque while steering up");
    let mo = at.reactions[0].in_frame(&WORLD).1;
    near(mo[0], -203.200 * 2.5f64.sin(), 5e-4 + 1e-6 * 203.2, "P8 spin-up's gyroscopic moment x");
    near(mo[1], 203.200 * 2.5f64.cos(), 5e-4 + 1e-6 * 203.2, "P8 spin-up's gyroscopic moment y");
    near(mo[2], 3.064510, 5e-7 + 1e-6 * 203.2, "P8 spin-up's moment about the steer axis");
}

#[test]
fn p9_plate_on_its_diagonal() {
    let plate = |angle: &str| {
        let mut m = reacting(
            &format!(
                r#"(import "std") (gravity 0 0 0)
            (body plate (shape (box 300 200 5)) (attr density 2.7g/cm3)
              (frame diag (axes (origin 0 0 0) (x 0 0 1) (z -300 -200 0))))
            (assembly (spinner (a 0)) (instance plate plate (at (rot-x 30) (rot-z 20)) diag (turn z a) (effort-limits -1e6N*mm 1e6N*mm)))
            (assembly root (instance s (spinner (rad->deg {angle}))))"#
            ),
            &["root/s/plate"],
        );
        m.set_mass("root/s/plate", 810.0, O, diag(2701688.0, 6076688.0, 8775000.0));
        m
    };
    let iu = (90000.0 * 2.701688e-3 + 40000.0 * 6.076688e-3) / 130000.0;
    for ((angle, alpha), couple) in
        [("(* 25 (/ t 1s) (/ t 1s))", 50.0), ("(* 100 (/ t 1s))", 0.0), ("(+ (* 100 (/ t 1s)) (* 25 (/ t 1s) (/ t 1s)))", 50.0)].into_iter().zip([77.885, 15576.923, 15577.118])
    {
        let at = plate(angle).at(0.0);
        let e = at.effort[0];
        near(e, 1000.0 * iu * alpha, 1e-6 * 187.007 + 1e-9 * 15576.9, &format!("P9 {angle}"));
        near(e, 1000.0 * [0.0, 0.187007][usize::from(alpha > 0.0)], 5e-4, &format!("P9 {angle} against its table"));
        let (f, mo) = at.reactions[0].local();
        near(mo[2], e, 1e-9 * 15577.1, &format!("P9 {angle}: the reaction about the diagonal is the drive's"));
        near(mo[0].hypot(mo[1]), couple, 5e-4 + 1e-6 * 15577.1, &format!("P9 {angle}: the bearing couple"));
        assert!(f.iter().all(|x| x.abs() < 1e-9), "P9 {angle}: no force on a plate turning about its centre without gravity: {f:?}");
        let w = &at.reactions[0];
        let on = |d: f64| -> [f64; 12] { std::array::from_fn(|k| if k < 9 { w.frame[k] } else { w.frame[k] + d * w.frame[3 * (k - 9) + 2] }) };
        let part = |path, load| split::Part { path, carries: split::Carries::Radial, pulls: false, load, given: load, coupled: None, rating: "" };
        let supports = [part("b1", on(-250.0)), part("b2", on(250.0))];
        let (shares, _) = split::split(w, &supports, Some(split::Drive { turn: true, axis: 2 })).unwrap_or_else(|e| panic!("P9 {angle}: {e}"));
        let force = [31.153846, 0.155769, 31.154236][usize::from(alpha > 0.0) + usize::from(angle.contains('+'))];
        for (k, s) in shares.iter().enumerate() {
            near(s[0].hypot(s[1]), force, 5e-7 + 1e-6 * 31.15, &format!("P9 {angle}: bearing {k}'s force"));
            assert!(s[2..].iter().all(|x| x.abs() < 1e-12 * 31.15), "P9 {angle}: a radial bearing carries force across its axis alone: {s:?}");
        }
        near(shares[0][0] + shares[1][0], 0.0, 1e-9 * 31.15, &format!("P9 {angle}: opposite forces"));
        near(shares[0][1] + shares[1][1], 0.0, 1e-9 * 31.15, &format!("P9 {angle}: opposite forces"));
    }
}

#[test]
fn p4_belt_force() {
    let mut m = reacting(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (def vf 660mm/s) (def tau 0.012853596s)
        (body carriage (shape (box 40 40 20)) (attr density 1g/cm3))
        (assembly (axis (x 0)) (instance c carriage (at) (slide x x) (effort-limits -1000N 1000N)))
        (assembly root (instance a (axis (* vf (- t (* tau (- 1 (exp (neg (/ t tau))))))))))"#,
        &["root/a/c"],
    );
    m.set_mass("root/a/c", 1500.0, O, diag(1.0, 1.0, 1.0));
    for (t, belt) in [(0.0, 77.021249), (0.005, 52.200138), (0.01, 35.377957), (0.02, 16.250059), (0.05, 1.574786), (0.1, 0.032198)] {
        let at = m.at(t);
        near(at.reactions[0].local().0[0], belt, 5e-7 + 1e-6 * 77.0, &format!("P4 belt force at {t} s"));
        near(at.effort[0], belt, 5e-7 + 1e-6 * 77.0, &format!("P4 the slide's effort at {t} s"));
    }
}

#[test]
fn p10_modern_robotics_chain() {
    let chain = |g: f64, theta: [f64; 3], rate: [f64; 3], acc: [f64; 3], tip: f64| {
        let arg = |k: usize| format!("(+ {} (* {} (/ t 1s)) (* {} (/ t 1s) (/ t 1s)))", theta[k], rate[k], 0.5 * acc[k]);
        let mut m = model(&format!(
            r#"(import "std") (gravity 0 0 (* -1m/s2 {g}))
            (body l1 (shape (move (sphere 10) 0 0 89.159)) (attr density 1g/cm3))
            (body l2 (shape (move (sphere 10) 280 135.85 89.159)) (attr density 1g/cm3))
            (body l3 (shape (move (sphere 10) 675 16.15 89.159)) (attr density 1g/cm3))
            (assembly a3 (instance l3 l3) (frame c (axes (origin 425 0 89) (x 1 0 0) (z 0 -1 0)))
              (frame ee (axes (origin 817.25 16.15 89.159) (x 0 0 -1) (z 1 0 0))))
            (assembly (a2 (t3 0)) (instance l2 l2) (instance j3 a3 (axes (origin 425 0 89) (x 1 0 0) (z 0 1 0)) c (turn z (rad->deg t3)))
              (frame c (axes (origin 0 0 89) (x 1 0 0) (z 0 -1 0))))
            (assembly (a1 (t2 0) (t3 0)) (instance l1 l1) (instance j2 (a2 t3) (axes (origin 0 0 89) (x 1 0 0) (z 0 1 0)) c (turn z (rad->deg t2)))
              (frame c (axes (origin -500 0 500) (x 1 0 -1) (z -1 0 -1))))
            (assembly (robot (t1 0) (t2 0) (t3 0))
              (instance j1 (a1 t2 t3) (axes (origin -500 0 500) (x 1 0 -1) (z 1 0 1)) c (turn z (* (sqrt 2) (rad->deg t1)))))
            (assembly root (instance arm (robot {} {} {})))
            (def ee (frame-of root/arm/j1/j2/j3 ee))
            (def s (* -1 {tip} (+ (nth (get ee "x") 0) (nth (get ee "y") 0) (nth (get ee "z") 0))))
            (def u (* -1 {tip} (+ (nth (get ee "x") 1) (nth (get ee "y") 1) (nth (get ee "z") 1))))
            (def w (* -1 {tip} (+ (nth (get ee "x") 2) (nth (get ee "y") 2) (nth (get ee "z") 2))))
            (load tip root/arm/j1/j2/j3/l3 (force (* 1N s) (* 1N u) (* 1N w)) (torque (* 1N*mm (* 1000 s)) (* 1N*mm (* 1000 u)) (* 1N*mm (* 1000 w))) (at ee))"#,
            arg(0),
            arg(1),
            arg(2)
        ));
        m.set_mass("root/arm/j1/l1", 3700.0, [0.0, 0.0, 89.159], diag(10267000.0, 10267000.0, 6660000.0));
        m.set_mass("root/arm/j1/j2/l2", 8393.0, [280.0, 135.85, 89.159], diag(15107400.0, 226890000.0, 226890000.0));
        m.set_mass("root/arm/j1/j2/j3/l3", 2275.0, [675.0, 16.15, 89.159], diag(4095000.0, 49443300.0, 49443300.0));
        let f = m.at(0.0).f.clone();
        assert_eq!(m.coords.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["arm.t1", "arm.t2", "arm.t3"]);
        f.iter().map(|x| x / 1000.0).collect::<Vec<f64>>()
    };
    let (theta, rate) = ([0.1; 3], [0.1, 0.2, 0.3]);
    let close = |got: Vec<f64>, want: [f64; 3], what: &str| (0..3).for_each(|k| near(got[k], want[k], 5e-8, &format!("P10 {what} [{k}]")));
    close(chain(9.8, theta, rate, [2.0, 1.5, 1.0], 1.0), [74.69616155, -33.06766016, -3.23057314], "tau with the tip wrench");
    close(chain(9.8, theta, rate, [2.0, 1.5, 1.0], 0.0), [74.69616155 - 1.40954608, -33.06766016 - 1.85771497, -3.23057314 - 1.392409], "M theta'' + c + g");
    let mass = [[22.5433380, -0.307146754, -0.00718426391], [-0.307146754, 1.96850717, 0.432157368], [-0.00718426391, 0.432157368, 0.191630858]];
    for (k, column) in mass.iter().enumerate() {
        let mut acc = [0.0; 3];
        acc[k] = 1.0;
        close(chain(0.0, theta, [0.0; 3], acc, 0.0), *column, &format!("M column {k}"));
    }
    close(chain(0.0, theta, rate, [0.0; 3], 0.0), [0.26453118, -0.05505157, -0.00689132], "c");
    close(chain(9.8, theta, [0.0; 3], [0.0; 3], 0.0), [28.40331262, -37.64094817, -5.4415892], "g");
    close(chain(0.0, theta, [0.0; 3], [0.0; 3], 1.0), [1.40954608, 1.85771497, 1.392409], "J^T F_tip");
}

/// By hand: ZMP x = -M_y / F_z, summing m (x (a_z + g) - z a_x) over the point masses and the load.
#[test]
fn tipping_by_hand() {
    let mut m = reacting(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body base (shape (move (box 120 80 20) 0 0 10)) (attr density 1g/cm3))
        (body link (shape (move (box 150 10 10) 75 0 0)) (attr density 1g/cm3) (frame tip (at (move 150 0 0))))
        (body block (shape (box 10 10 10)) (attr density 1g/cm3))
        (assembly (arm (theta 0))
          (instance base base)
          (instance link link (at (move 0 0 100)) (turn y theta) (effort-limits -1e9N*mm 1e9N*mm))
          (instance block block (frame-of link tip)))
        (assembly root (instance a (arm (* 60 (sin (* 180deg/s t))))))
        (load payload root/a/link (force 0 0 -0.981N) (at (frame-of root/a/link tip)))"#,
        &["root", "root/a/link"],
    );
    m.set_mass("root/a/base", 2000.0, [0.0, 0.0, 10.0], diag(0.0, 0.0, 0.0));
    m.set_mass("root/a/link", 0.0, O, diag(0.0, 0.0, 0.0));
    m.set_mass("root/a/block", 500.0, O, diag(0.0, 0.0, 0.0));
    let (pi, g, l, h) = (std::f64::consts::PI, 9810.0, 150.0, 100.0);
    for t in [0.0, 0.2, 0.5, 0.8, 1.3] {
        let a = pi / 3.0;
        let (th, w, al) = (a * (pi * t).sin(), a * pi * (pi * t).cos(), -a * pi * pi * (pi * t).sin());
        let (s, c) = th.sin_cos();
        let (x, z) = (l * c, h - l * s);
        let (ax, az) = (-l * (c * w * w + s * al), l * (s * w * w - c * al));
        let fz = 1e-6 * (2000.0 * g + 500.0 * (az + g)) + 0.981;
        let my = 1e-6 * 500.0 * (z * ax - x * (az + g)) - 0.981 * x;
        let at = m.at(t);
        let (f, mo) = at.reactions[0].in_frame(&WORLD);
        near(f[2], fz, 1e-9 * fz, &format!("the ground's force at {t} s"));
        near(-mo[1] / f[2], -my / fz, 1e-9 * l, &format!("the zero-moment point at {t} s"));
        let (f, _) = at.reactions[1].in_frame(&WORLD);
        near(f[0], 1e-6 * 500.0 * ax, 1e-9 * fz, &format!("the shoulder's force x at {t} s"));
        near(f[2], 1e-6 * 500.0 * (az + g) + 0.981, 1e-9 * fz, &format!("the shoulder's force z at {t} s"));
    }
}

fn corexy_masses(m: &mut Model, jw: f64) -> (f64, f64, f64) {
    let (mh, mg, mw) = (300.0, 700.0, 8.0);
    m.set_mass("root/xy/head", mh, O, diag(0.0, 0.0, 0.0));
    m.set_mass("root/xy/gantry", mg, O, diag(0.0, 0.0, 0.0));
    for k in ["A", "B"] {
        m.set_mass(&format!("root/xy/motor{k}/rotor"), 30.0, O, diag(0.0, 0.0, 5300.0));
        m.set_mass(&format!("root/xy/pulley{k}"), 8.0, O, diag(0.0, 0.0, 180.0));
        m.set_mass(&format!("root/xy/grub{k}"), 0.5, [5.0, 0.0, 0.0], diag(0.0, 0.0, 0.0));
        for w in ["corner", "foot", "out", "back"] {
            m.set_mass(&format!("root/xy/{w}{k}"), mw, O, diag(0.0, 0.0, jw));
        }
    }
    (mh, mg, mw)
}

/// By hand: M_XX = m_h + m_A + m_B + 2 J / R2 + 4 x 150 / R2, M_YY = m_h + m_g + 32 + m_A + m_B + 2 J / R2;
/// motor torques (R / 2)(f_x +- f_y), X'' = -110 (pi/2)2 sin(pi t/2), Y'' = -110 (pi/3)2 sin(pi t/3).
#[test]
fn p16_corexy_lissajous() {
    let mut m = reacting(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (import "../tests/fixtures/dynamics/corexy.ink" as c)
        (assembly root (instance xy (c.corexy (* 110 (sin (/ (* pi (/ t 1s)) 2))) (* 110 (sin (/ (* pi (/ t 1s)) 3))))))"#,
        &["root/xy/motorA/rotor", "root/xy/motorB/rotor"],
    );
    let jw = 150.0;
    let j = 5300.0 + 180.0 + 2.0 * jw + 0.5 * 25.0;
    let (mh, mg, mw) = corexy_masses(&mut m, jw);
    m.without_losses();
    assert!(m.unseparated.is_empty(), "what the tensions leave out: {:?}", m.unseparated);
    let belts: Vec<(f64, f64)> = ["A", "B"].iter().map(|k| m.strip(&format!("root/xy/belt{k}"))).map(|(lam, _, len)| (lam, len)).collect();
    let pi = std::f64::consts::PI;
    let (r, w, foot, h) = (20.0 / pi, 350.0, 350.0, 20.0);
    for ((lam, l), top, k) in [(belts[0], 400.0, "A"), (belts[1], 350.0, "B")] {
        let want = 1.2e-3 * 1.4 * 6.0 * (4.0 * w + 2.0 * top + 2.0 * foot - 2.0 * h - 4.0 * r + 3.0 * pi * r);
        near(lam * l, want, 1e-2 * want, &format!("P16 belt {k}'s mass"));
    }
    let couples = |(lam, l): (f64, f64)| lam * (l - (2.0 * w - 2.0 * h - 4.0 * r + pi * r));
    let (ma, mb) = (belts[0].0 * belts[0].1, belts[1].0 * belts[1].1);
    let spin = 2.0 * j / (r * r);
    let mxx = mh + ma + mb + spin + 4.0 * jw / (r * r);
    let myy = mh + mg + 4.0 * mw + ma + mb + spin;
    let mxy = couples(belts[0]) - couples(belts[1]);
    let mass = |t: f64, k: usize| {
        let at = m.at(t);
        1e6 * at.f[k] / at.q[k][2]
    };
    near(mass(3.0, 0), mxx, 1e-6 * mxx, "P16 effective mass along x");
    near(mass(2.0, 1), myy, 1e-6 * myy, "P16 effective mass along y");
    for t in [0.5, 1.0, 1.5, 2.0, 3.0, 4.5] {
        let (xa, ya) = (-110.0 * (pi / 2.0).powi(2) * (pi * t / 2.0).sin(), -110.0 * (pi / 3.0).powi(2) * (pi * t / 3.0).sin());
        let (fx, fy) = (1e-6 * (mxx * xa + mxy * ya), 1e-6 * (mxy * xa + myy * ya));
        let f = &m.at(t).f;
        near(r / 2.0 * (f[0] + f[1]), r / 2.0 * (fx + fy), 1e-9 + 1e-6 * 1.5, &format!("P16 motor A at {t} s"));
        near(r / 2.0 * (f[0] - f[1]), r / 2.0 * (fx - fy), 1e-9 + 1e-6 * 1.5, &format!("P16 motor B at {t} s"));
        let at = m.at(t);
        for (k, motor) in ["root/xy/motorA/rotor", "root/xy/motorB/rotor"].into_iter().enumerate() {
            let a = m.actuators.iter().position(|x| x.path == motor).unwrap();
            let noise = at.reactions[k].rounding().1 + 1e-9 * (1.0 + at.effort[a].abs());
            near(at.reactions[k].local().1[2], at.effort[a], noise, &format!("P16 {motor}'s shaft passes its effort at {t} s (to rounding)"));
        }
    }
    let s = m.steps((0.0, 12.0));
    assert!(s.loose.is_empty() && s.unchecked.is_empty(), "{} loose, {} unchecked of {}", s.loose.len(), s.unchecked.len(), s.ends.len() - 1);
    assert!(s.ends.len() < 400 && s.basis.contains("root/xy/motorA/rotor with root/xy/pulleyA, root/xy/grubA"), "{} steps: {}", s.ends.len() - 1, s.basis);
}

fn braking_corexy(paths: &[&str]) -> (Model, f64) {
    let mut m = reacting(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
            (import "../tests/fixtures/dynamics/corexy.ink" as c)
            (assembly root (instance xy (c.corexy 0 (* 60 (sin (* 180deg/s t))))))"#,
        paths,
    );
    let (mh, mg, mw) = corexy_masses(&mut m, 0.0);
    for k in ["A", "B"] {
        m.set_strip_mass(&format!("root/xy/belt{k}"), 0.0);
    }
    (m, mh + mg + 4.0 * mw)
}

#[test]
fn p16_corexy_braking_loses_at_its_gantry() {
    let ((lossy, carried), (mut ideal, _)) = (braking_corexy(&[]), braking_corexy(&[]));
    ideal.without_losses();
    let (pi, t) = (std::f64::consts::PI, 0.25);
    let (acc, speed) = (-60.0 * pi * pi * (pi * t).sin(), 60.0 * pi * (pi * t).cos());
    let power = |m: &Model| {
        let at = m.at(t);
        (0..m.actuators.len()).map(|a| at.effort[a] * at.rate[a] * pi / 180.0).sum::<f64>()
    };
    let given = 1e-6 * carried * acc * speed;
    assert!(given < 0.0, "braking: the gantry gives the belts {given} N mm/s");
    near(power(&lossy) - power(&ideal), -(1.0 - 0.95) * given, 1e-9 * power(&ideal).abs(), "P16's motors' power, less the gantry's loss");
}

#[test]
fn p16_a_gantry_idler_takes_no_more_than_the_gantrys_loss() {
    let paths = ["root/xy/outA", "root/xy/backA", "root/xy/outB", "root/xy/backB"];
    let ((lossy, _), (mut ideal, _)) = (braking_corexy(&paths), braking_corexy(&paths));
    ideal.without_losses();
    let (pi, t) = (std::f64::consts::PI, 0.45);
    let loss = (1.0 / 0.95 - 1.0) * 1.032 * 1e-3 * 60.0 * pi * pi * (pi * t).sin();
    let (l, i) = (lossy.at(t), ideal.at(t));
    for (r, path) in paths.iter().enumerate() {
        let d = l.reactions[r].force[1] - i.reactions[r].force[1];
        assert!(d.abs() <= 1.01 * loss, "{path}: {d} N along y, the gantry's whole loss {loss}");
    }
}

#[test]
fn a_cord_between_carts_on_one_line_loses_nothing() {
    let m = reacting(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
(body cart (shape (box 40 40 20)) (attr mass 20g))
(assembly (pair (s 0))
  (instance a cart (at) (slide x s) (effort-limits -1000N 1000N))
  (instance b cart (at (move 100 0 0)) (slide x s))
  (relate a b (belt-span (vec (vec 20 0 0) (vec 80 0 0)) 10N 0.95)))
(assembly root (instance p (pair (* 100 (/ t 1s) (/ t 1s)))))
(load drag root/p/b (force 50N 0 0))"#,
        &["root", "root/p/a", "root/p/b"],
    );
    let at = m.at(0.5);
    near(at.effort[0], -49.992, 1e-9, "the drive, nothing lost");
    near(at.reactions[1].force[0] + at.reactions[2].force[0], at.reactions[0].force[0], 1e-9, "the carts' joints sum to the rail's");
}

const PULSE: &str = r#"(fn lncosh (z) (ln (* 0.5 (+ (exp z) (exp (neg z))))))
    (fn pulse (t0 t1 w a)
      (let ((tau (/ w (* 4 a))) (h (/ (- t1 t0) (* 2 tau))) (s (/ (- (/ t 1s) (* 0.5 (+ t0 t1))) tau)))
        (* w tau (+ h (lncosh (* 0.5 (+ s h))) (neg (lncosh (* 0.5 (- s h))))))))"#;

#[test]
fn p17_intake_deploy() {
    let mut m = model(&format!(
        r#"(import "std") (gravity 0 0 -9.81m/s2) {PULSE}
        (body block (shape (box 10 10 10)) (attr density 1g/cm3))
        (fn hopper (p) (let ((a (* 0.017453 p))) (+ 124.838713 (* 146.64208 (- (* 0.240079 (sin a)) (cos a))) (* 90.817561 (+ (* 0.240079 (cos a)) (sin a))))))
        (assembly (intake (deploy 130))
          (instance arm block (at (rot-y 90) (move 0 -304.643 168.888)) (turn z (- 130 deploy)))
          (instance hopper block (at (move 0 (neg (hopper (- 130 deploy))) 0)))
          (instance motor block (at (move 0 0 300)) (turn z (* 48.796296 (- 130 deploy))) (effort-limits -1e6N*mm 1e6N*mm)))
        (assembly root (instance robot (intake (- 130 (pulse 0.05 (+ 0.05 (/ 130 360)) 360 5400)))))"#
    ));
    let (mass, dy, dz, io) = (5449.4, 156.50, 156.27, 0.33518e9);
    m.set_mass("root/robot/arm", mass, [-dz, dy, 0.0], diag(0.0, 0.0, io - mass * (dy * dy + dz * dz)));
    m.set_mass("root/robot/hopper", 2957.5, O, diag(0.0, 0.0, 0.0));
    m.set_mass("root/robot/motor", 0.0, O, diag(0.0, 0.0, 0.0));
    let table = [(0.0, 304.2098), (0.05, 918.9786), (0.1, 279.3217), (0.2, -49.3014), (0.3, -212.4634), (0.411, -893.7510), (0.6, -241.3865)];
    for (t, motor) in table {
        near(m.at(t).effort[0], motor, 5e-5 + 1e-6 * 919.08, &format!("P17 motor at {t} s"));
    }
    let mut hold = model(
        r#"(import "std") (gravity 0 0 -9.81m/s2)
        (body block (shape (box 10 10 10)) (attr density 1g/cm3))
        (assembly (intake (deploy 130)) (instance arm block (at (rot-y 90) (move 0 -304.643 168.888)) (turn z (- 130 deploy)) (effort-limits -1e6N*mm 1e6N*mm)))
        (assembly root (instance robot (intake 130)))"#,
    );
    hold.set_mass("root/robot/arm", mass, [-dz, dy, 0.0], diag(0.0, 0.0, io - mass * (dy * dy + dz * dz)));
    near(hold.at(0.0).effort[0] / 1000.0, 8.36627, 5e-6, "P17 holding stowed");
}

#[test]
fn p18_climb() {
    let mut m = reacting(
        &format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2) {PULSE}
        (body block (shape (box 10 10 10)) (attr density 1g/cm3))
        (assembly (climber (climb 209.55))
          (instance robot block (at (move 0 0 (neg climb))))
          (instance motor block (at) (turn z (* 88.904796 climb)) (effort-limits -1e6N*mm 1e6N*mm)))
        (assembly root (instance c (climber (- 209.55 (pulse 9.2 (+ 9.2 (/ 158.75 300)) 300 1500)))))"#
        ),
        &["root/c/robot"],
    );
    m.set_mass("root/c/robot", 68779.0, O, diag(0.0, 0.0, 0.0));
    m.set_mass("root/c/motor", 0.0, O, diag(0.0, 0.0, 0.0));
    for (t, tau) in [(9.2, -501.3143), (9.3, -462.7064), (9.464, -434.8634), (9.6, -417.5584), (9.729, -368.3516)] {
        let at = m.at(t);
        near(at.effort[0], tau, 5e-5 + 1e-6 * 501.3, &format!("P18 at {t} s"));
        near(at.reactions[0].local().0[2], -tau * 1551.6814 / 1000.0, 5e-5 * 1.552 + 1e-6 * 777.9, &format!("P18 the bar's load at {t} s"));
    }
    near(m.at(0.0).effort[0], -434.8328, 5e-5, "P18 holding");
}

/// Integrating the three circular flanks of a GT2 tooth gives 0.727542 mm²
/// above the 0.63 mm backing. With 0.37 mm phase the last 0.531 mm has just
/// 0.001638 mm² of tooth. On the short cut a fractional whole tooth is 4% off.
#[test]
fn the_mass_of_a_cut_timing_belt_includes_its_last_part_of_a_tooth() {
    let belt = |length: f64, density: &str| {
        model(&format!(
            r#"(import "std") (gravity 0 0 -9.81m/s2)
        (def L {length})
        (fn route (e) (path (vec (path-line (vec e 0 0) (vec (+ e L) 0 0))) (vec 0 0 1)))
        (body (band (e 0)) (shape (belt-along gt2-2mm (route e) 6 1 0.37))
          (attr carried (belt-carried gt2-2mm (route e) 6 1 0.37)) (attr density {density}))
        (body block (shape (box 10 10 10)) (attr mass 1g))
        (assembly (rig (e 0)) (instance b (band e)) (instance c block (at) (slide x e) (effort-limits -100N 100N)))
        (assembly root (instance r (rig (* t 10mm/s))))"#,
        ))
    };
    let pitch = 2. * 0.63 + 0.727542;
    let tail = 0.531 * 0.63 + 0.001638;
    for (length, density, area) in
        [(1744.531, "1.31g/cm3", 872. * pitch + tail), (4.531, "1.31g/cm3", 2. * pitch + tail), (4.531, "(select (- x 2) 1.31g/cm3 2.62g/cm3)", 3. * pitch + 2. * tail)]
    {
        let m = belt(length, density);
        let (lam, err, len) = m.strip("root/r/b");
        let want = area * 6. * 0.00131;
        assert!(m.unsettled.is_empty(), "{:?}", m.unsettled);
        near(lam * len, want, err * len, "the cut belt's mass band");
        near(lam * len, want, 0.01 * want, "the cut belt's mass");
    }
}
