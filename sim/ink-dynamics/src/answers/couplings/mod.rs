mod braking;
mod frames;
mod kinds;
mod planetary;
mod uncertainty;

use super::{claims_at_moment, model, near};
use ink_lang::claims::Status;

pub(super) const COUPLED_SCREW: &str = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
        (import "../tests/fixtures/dynamics/carriage.ink" as car)
        (def spec (get (read-json "../tests/fixtures/dynamics/ratings.json") "nut"))
        (body nut (shape (cylinder-z 14 40)) (attr density 7.85g/cm3) (frame load (at)))
        (body screw (shape (cylinder-z 6 600)) (attr density 7.85g/cm3))
        (body block (shape (box 50 50 50)) (attr mass 2000g))
        (assembly (axis (a 0))
          (instance rail car.rail)
          (instance c car.carriage (frame-of rail) (slide x (* 4 (/ a 360))))
          (instance block block (at (move 0 0 33) (frame-of c)))
          (instance n nut (at (rot-y 90) (move 0 0 20) (frame-of c)))
          (instance sc screw (at (rot-y 90) (move 0 0 20) (frame-of rail)) (turn z a) (effort-limits -1e5N*mm 1e5N*mm))
          (relate sc n (lead-screw 4 0.9)))
        (assembly root (instance x (axis (* 90 (+ 150 (* 50 (sin (* 360deg/s t))))))))"#;

pub(super) fn frictions_do_their_loss(src: &str, t: f64) {
    let m = model(src);
    let work = m.friction_work(&m.at(t));
    assert!(work.iter().any(|w| w.1 != 0.0), "a loss charged: {work:?}");
    for (k, (done, charged)) in work.into_iter().enumerate() {
        near(done, charged, 1e-9 * (1.0 + charged.abs()), &format!("coordinate {k}: the frictions' work against their charge"));
    }
}

pub(super) fn effort_at(src: &str, t: f64) -> (Status, String, f64) {
    let c = claims_at_moment(src, t);
    let e = c.into_iter().find(|x| x.0.starts_with("effort-limits")).expect("an effort claim");
    (e.1, e.2, e.3)
}

pub(super) fn rack_train(m_e: &str, o_e: &str, loads: &[f64]) -> String {
    let loads: String = loads.iter().enumerate().map(|(i, x)| format!("(load l{i} root/tr/o (torque 0 0 {x}N*mm))\n")).collect();
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (body pinion (shape (subtract (extrude-z (involute-gear-2d 20 1 20 0) -4 4) (cylinder-z 2 20))) (attr density 7.85g/cm3))
        (body rack (shape (max (extrude-z (involute-rack-2d 1 20 0) -4 4) (slab-x -100 100) (- -4 y))) (attr density 7.85g/cm3))
        (assembly (train (a 0))
          (instance m pinion (at (move 0 10 0)) (turn z a) (effort-limits -1000N*mm 1000N*mm))
          (instance r rack (at) (slide x (* (/ (* pi 20) 360) a)))
          (instance o pinion (at (move 40 10 0)) (turn z a))
          (relate m r (rack-mesh 20 1 20 0 {m_e}))
          (relate o r (rack-mesh 20 1 20 0 {o_e})))
        (assembly root (instance tr (train (* 90 (/ t 1s)))))
        {loads}
        (require tooth (value (max (nth (tension root/tr/m root/tr/r) 0) (nth (tension root/tr/m root/tr/r) 1)) > -1e9N))
        (def rm (reaction root/tr/m))
        (require rx (value (nth rm 0) > -1e9N))"#
    )
}
