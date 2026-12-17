use super::super::{claims_at_moment, model, reacting};
use super::{any_source_pushes, overdetermined_holder};
use ink_lang::claims::Status;

const IDENT: [f64; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

fn assert_cart_mass_band(src: &str, t: f64, ctx: &str) -> (f64, f64) {
    let mut m = reacting(src, &["root/sys/cart"], true).unwrap();
    let base = m.at_once(t);
    assert!(base.coupling.is_none(), "{ctx}: {:?}", base.coupling);
    let r = m.reactions.iter().position(|r| r.path == "root/sys/cart").unwrap();
    let band = base.mass_reach(r, &IDENT)[0];
    let mut rx_up = 0.0f64;
    for (j, by) in (0..m.mass_source_count()).flat_map(|j| [(j, 1.0), (j, -1.0)]) {
        m.move_source(j, by);
        let moved = m.at_once(t);
        m.move_source(j, -by);
        for a in 0..2 {
            let d = (moved.effort[a] - base.effort[a]).abs();
            assert!(d <= base.mass[a], "{ctx} source {j} at {by}: effort {a} moved {d} past {}", base.mass[a]);
        }
        let d = moved.reactions[r].force[0] - base.reactions[r].force[0];
        assert!(d.abs() <= band, "{ctx} source {j} at {by}: the carriage's reaction moved {d} past {band}");
        rx_up = rx_up.max(d);
    }
    (base.reactions[r].force[0], rx_up)
}

fn stepped(t0: &str) -> String {
    stepped_with(t0, "0 0 0", 0.0)
}

fn stepped_with(t0: &str, g: &str, itq: f64) -> String {
    format!(
        r#"(import "std") (gravity {g}) (t-span 0 1s)
(body cart (shape (box 40 30 10)) (attr density 2.7g/cm3))
(body pul10 (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body pul20 (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
(body clamp (shape (box 10 10 6)) (attr density 2.7g/cm3))
(assembly stepped
  (instance a pul10)
  (instance b pul20 (at (move 0 0 10))))
(assembly (sys (s 0))
  (instance clamp clamp (at (move -205 -10 0)))
  (instance p1 pul20 (at (move -200 0 10)) (turn z (rad->deg (/ (* -3 s) 20))) (effort-limits -1e9N*mm 1e9N*mm))
  (instance cart cart (at (move 0 0 -20)) (slide x s) (effort-limits -1e9N 1e9N))
  (instance idler stepped (at (move 0 0 20) (frame-of cart)) (turn z (rad->deg (/ (neg s) 10))))
  (instance out pul10 (at (move 0 80 20) (frame-of cart)) (turn z (rad->deg (/ (neg s) 10))))
  (relate clamp idler/a (belt-span (vec (vec -200 -10 0) (vec s -10 0)) {t0} 0.7))
  (relate idler/b p1 (belt-span (vec (vec s 20 10) (vec -200 20 10)) {t0} 0.7))
  (relate idler/a out (belt-drive 10 10 50N 0.5)))
(assembly root (instance sys (sys (* 100 (/ t 1s)))))
(load drag root/sys/out (torque 0 0 1000N*mm))
(load itq root/sys/idler (torque 0 0 {itq}N*mm))
(require cart_rx (value (nth (reaction root/sys/cart) 0) < 460N))
(require p1_mz (value (nth (reaction root/sys/p1) 5) > -50N*mm))"#
    )
}

#[test]
fn a_stepped_pulleys_gains_follow_the_line_taking_its_lift() {
    let m = model(&stepped("(held 50N)")).at_once(0.25);
    assert!(m.coupling.is_none(), "{:?}", m.coupling);
    assert!((m.tensions[0] - 300.0).abs() < 1e-9 && (m.tensions[1] - 50.0).abs() < 1e-9, "{:?}", m.tensions);
    let cart = &m.sites[1];
    assert!(cart.gain.iter().all(|g| (g.1 + 0.1).abs() < 1e-9) && !cart.gain.is_empty(), "{:?}", cart.gain);
    assert!((cart.total + 350.0).abs() < 1e-9, "{}", cart.total);
    assert!(m.mass.iter().all(|x| *x < 1e-6), "{:?}", m.mass);
    let claim = claims_at_moment(&stepped("(held 50N)"), 0.25).into_iter().find(|x| x.0 == "cart_rx").expect("the cart's claim");
    assert!((claim.3 - 500.0).abs() < 1e-9, "{claim:?}");
    assert_eq!(claim.1, Status::Fails, "{claim:?}");
    let m = model(&stepped("50N"));
    for t in [0.1, 0.2, 0.25, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8] {
        let m = m.at_once(t);
        assert!(m.coupling.is_none(), "{t}: {:?}", m.coupling);
        assert!((m.tensions[0] - 200.0).abs() < 1e-9 && m.tensions[1].abs() < 1e-9, "{t}: {:?}", m.tensions);
        assert!(m.sites[2].total.abs() < 1e-9, "{t}: the drum's site: {:?}", m.sites[2]);
    }
}

/// By hand: the frictions slacken the drum's span, so the carriage's reaction is 2000 / 7 N.
#[test]
fn a_span_the_frictions_slacken_carries_nothing() {
    for t0 in ["50.001N", "60N"] {
        let src = stepped(t0).replace("< 460N", "< 270N");
        let m = model(&src).at_once(0.25);
        assert!(m.coupling.is_none(), "{t0}: {:?}", m.coupling);
        assert!((m.tensions[0] - 200.0).abs() < 1e-9 && m.tensions[1].abs() < 1e-9, "{t0}: {:?}", m.tensions);
        assert!(m.sites[2].total.abs() < 1e-9, "{t0}: the drum's site: {:?}", m.sites[2]);
        assert!(m.mass.iter().all(|x| *x < 1e-9), "{t0}: {:?}", m.mass);
        let claims = claims_at_moment(&src, 0.25);
        let of = |n: &str| claims.iter().find(|x| x.0 == n).cloned().unwrap_or_else(|| panic!("no claim {n}: {claims:?}"));
        let rx = of("cart_rx");
        assert!((rx.3 - 2000.0 / 7.0).abs() < 1e-9 && rx.1 == Status::Fails, "{t0}: {rx:?}");
        let mz = of("p1_mz");
        assert!(mz.3.abs() < 1e-3 && mz.1 == Status::Holds, "{t0}: {mz:?}");
    }
    let src = stepped_with("60N", "-9.81m/s2 0 0", 0.0).replace("< 460N", "< 286N");
    let m = model(&src).at_once(0.25);
    assert!(m.tensions[1].abs() < 1e-9 && m.sites[2].total.abs() < 1e-9, "{:?} {:?}", m.tensions, m.sites[2]);
    let rx = claims_at_moment(&src, 0.25).into_iter().find(|x| x.0 == "cart_rx").expect("the cart's claim");
    assert!(rx.3 > 286.3 && rx.1 == Status::Fails, "{rx:?}");
}

/// By hand: the carriage's reaction is (2000 + 1500 + torque) / 7 N.
#[test]
fn a_tensioner_the_frictions_move_to_another_span_is_read_there() {
    let at = |itq: f64| {
        let src = stepped_with("(held 50N)", "0 0 0", itq).replace("< 460N", "< 250N");
        let m = model(&src).at_once(0.25);
        assert!(m.coupling.is_none(), "{itq}: {:?}", m.coupling);
        let rx = claims_at_moment(&src, 0.25).into_iter().find(|x| x.0 == "cart_rx").expect("the cart's claim");
        (m, rx)
    };
    let (tie, _) = at(-1500.0);
    let (one, _) = at(-1501.0);
    let (more, _) = at(-1600.0);
    let per = one.effort[1] - tie.effort[1];
    assert!((132.0..133.0).contains(&one.effort[1]) && per.abs() < 0.2, "{:?} {:?}", tie.effort, one.effort);
    assert!((more.effort[1] - tie.effort[1] - 100.0 * per).abs() < 1e-9, "{:?} {:?} {:?}", tie.effort, one.effort, more.effort);
    for itq in [-1501.0, -1600.0] {
        let (m, rx) = at(itq);
        assert!((m.tensions[1] - 50.0).abs() < 1e-9 && m.tensions[0] > 50.0, "{itq}: {:?}", m.tensions);
        assert!((rx.3 - (2000.0 + 1500.0 + itq) / 7.0).abs() < 1e-9 && rx.1 == Status::Fails, "{itq}: {rx:?}");
        assert!(m.mass.iter().all(|x| *x < 1e-9), "{itq}: {:?}", m.mass);
    }
}

#[test]
fn a_span_the_masses_may_push_before_its_friction_leaves_its_effort_unbounded() {
    let src = |e: f64, trim: f64| {
        format!(
            r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
(body drum (shape (cylinder-z 10 10)) (attr density 7.85g/cm3))
(body pulley (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body pinion (shape (gear 20)) (attr density 7.85g/cm3))
(body wheel (shape (gear 40)) (attr density 7.85g/cm3))
(body lump (shape (move (cylinder-z 17 30) 60 0 0)) (attr density 20g/cm3))
(assembly shaft (instance p pulley) (instance g pinion (at (move 0 0 20))) (instance l lump (at (move 0 0 40))))
(assembly (train (a 0))
  (instance d drum (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance i shaft (at (move 100 0 0)) (turn z a))
  (instance o wheel (at (move 160 0 20)) (turn z (mesh-turn 20 40 0 a)))
  (relate d i/p (belt-span (vec (vec 0 10 0) (vec 100 10 0)) 0N 0.9))
  (relate i/g o (gear-mesh 20 40 2 20 0 {e})))
(assembly root (instance tr (train (* 360 (/ t 1s)))))
(load drag root/tr/o (torque 0 0 1000N*mm))
(load tune root/tr/i (torque 0 0 {trim:.17e}N*mm))"#
        )
    };
    let lossless = |trim: f64| model(&src(1.0, trim)).at_once(0.0).tensions[0];
    let (t0, t1) = (lossless(0.0), lossless(1.0));
    let trim = (1e-5 - t0) / (t1 - t0);
    assert!((lossless(trim) - 1e-5).abs() < 1e-9, "{} at {trim}", lossless(trim));
    let src = src(0.5, trim);
    let mut m = model(&src);
    let base = m.at_once(0.0);
    assert!(base.coupling.is_none() && base.tensions[0] > 10.0, "{:?} {:?}", base.coupling, base.tensions);
    assert!(any_source_pushes(&mut m, 0.0), "a measure within its bounds pushes the span");
    assert_eq!(base.mass[0], f64::INFINITY);
    let claim = claims_at_moment(&src, 0.0).into_iter().find(|x| x.0 == "effort-limits:root/tr/d").expect("the drum's claim");
    assert_eq!(claim.1, Status::Unknown, "{claim:?}");
}

fn stepped_lump(eff: &str, itq: f64, drag: Option<f64>) -> String {
    let (out, rel, load) = match drag {
        Some(d) => (
            "  (instance out pul10 (at (move 0 80 20) (frame-of cart)) (turn z (rad->deg (/ (neg s) 10))))\n",
            "  (relate idler/a out (belt-drive 10 10 50N 0.5))\n",
            format!("(load drag root/sys/out (torque 0 0 {d}N*mm))\n"),
        ),
        None => ("", "", String::new()),
    };
    format!(
        r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 1s)
(body cart (shape (box 40 30 10)) (attr density 2.7g/cm3))
(body pul10 (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body pul20 (shape (cylinder-z 20 6)) (attr density 2.7g/cm3))
(body clamp (shape (box 10 10 6)) (attr density 2.7g/cm3))
(body lump (shape (move (box 30 30 30) 60 0 0)) (attr density 20g/cm3))
(assembly stepped
  (instance a pul10)
  (instance b pul20 (at (move 0 0 10)))
  (instance l lump (at (move 0 0 30))))
(assembly (sys (s 0))
  (instance clamp clamp (at (move -205 -10 0)))
  (instance p1 pul20 (at (move -200 0 10)) (turn z (rad->deg (/ (* -3 s) 20))) (effort-limits -10N*mm 10N*mm))
  (instance cart cart (at (move 0 0 -20)) (slide x s) (effort-limits -10N 10N))
  (instance idler stepped (at (move 0 0 20) (frame-of cart)) (turn z (rad->deg (/ (neg s) 10))))
{out}  (relate clamp idler/a (belt-span (vec (vec -200 -10 0) (vec s -10 0)) (held 50N) {eff}))
  (relate idler/b p1 (belt-span (vec (vec s 20 10) (vec -200 20 10)) (held 50N) {eff}))
{rel})
(assembly root (instance sys (sys (* 100 (/ t 1s)))))
{load}(load itq root/sys/idler (torque 0 0 {itq}N*mm))
(require cart_rx (value (nth (reaction root/sys/cart) 0) < 145N))"#
    )
}

#[test]
fn a_tensioners_switch_moves_no_friction_by_a_step() {
    let t = 0.25;
    for (eff, drag, sw, tie) in [
        ("0.7", None, -968.924404, -754.638691),
        ("0.2", None, -2754.638671, -754.638691),
        ("0.7", Some(0.0), -1129.638689, -754.638691),
        ("0.7", Some(10.0), -1149.638689, -774.638691),
        ("0.7", Some(1000.0), -3129.638687, -2754.638691),
    ] {
        for at in [sw, tie] {
            let read = |itq: f64| model(&stepped_lump(eff, itq, drag)).at_once(t);
            let (below, above) = (read(at - 1e-4), read(at + 1e-4));
            let step = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
            let totals = |m: &crate::model::Moment| m.sites.iter().map(|s| s.total).collect::<Vec<_>>();
            assert!(step(&below.effort, &above.effort) < 1e-3, "{eff} {drag:?} {at}: {:?} {:?}", below.effort, above.effort);
            assert!(step(&totals(&below), &totals(&above)) < 1e-3, "{eff} {drag:?} {at}: {:?} {:?}", totals(&below), totals(&above));
            for itq in [at - 1.0, at - 1e-4, at, at + 1e-4, at + 1.0] {
                assert_cart_mass_band(&stepped_lump(eff, itq, drag), t, &format!("{eff} {drag:?} {itq}"));
            }
        }
    }
}

#[test]
fn a_tensioners_switch_decides_its_claims_on_the_frictions_read_there() {
    let of = |src: &str, name: &str| claims_at_moment(src, 0.25).into_iter().find(|x| x.0 == name).unwrap_or_else(|| panic!("no claim {name}"));
    let one = stepped_lump("0.2", -2754.6287, None);
    let p1 = of(&one, "effort-limits:root/sys/p1");
    assert_eq!(p1.1, Status::Fails, "{p1:?}");
    let rx = of(&one, "cart_rx");
    assert!(rx.1 == Status::Fails && (rx.3 - 902.6).abs() < 0.1, "{rx:?}");
    let rx = of(&stepped_lump("0.7", -3129.6287, Some(1000.0)), "cart_rx");
    assert!(rx.1 == Status::Fails && (rx.3 - 153.49).abs() < 0.01, "{rx:?}");
}

#[test]
fn a_reactions_band_holds_what_the_masses_move_a_friction_by() {
    let src = r#"(import "std") (gravity 0 0 -9.81m/s2) (t-span 0 1s)
(body rotor (shape (cylinder-z 4 30)) (attr density 7.85g/cm3))
(body small (shape (cylinder-z 10 6)) (attr density 2.7g/cm3))
(body lump (shape (move (box 30 30 30) 60 0 0)) (attr density 20g/cm3))
(assembly motor (instance rotor rotor) (instance pulley small (at (move 0 0 40))))
(assembly (spindle (a 0)) (instance pulley small (at (move 0 0 40))) (instance l lump (at (move 0 0 60)) (turn z (neg a))))
(assembly (drive (a 0))
  (instance m motor (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance s (spindle a) (at (move 100 0 0)) (turn z a))
  (relate m/pulley s/pulley (belt-drive 10 10 50N 0.5)))
(assembly root (instance d (drive (* 360 (/ t 1s) (/ t 1s)))))"#;
    let mut m = model(src);
    for t in [0.1, 0.3, 0.45, 0.7] {
        let base = m.at_once(t);
        assert!(base.coupling.is_none(), "{t}: {:?}", base.coupling);
        for (j, by) in (0..m.mass_source_count()).flat_map(|j| [(j, 1.0), (j, -1.0)]) {
            m.move_source(j, by);
            let moved = m.at_once(t);
            m.move_source(j, -by);
            for (r, (a, b)) in base.reactions.iter().zip(&moved.reactions).enumerate() {
                let band = base.mass_reach(r, &IDENT);
                let size = a.force.iter().chain(&a.moment).fold(0.0f64, |m, x| m.max(x.abs()));
                let moves = (0..3).flat_map(|k| [b.force[k] - a.force[k], b.moment[k] - a.moment[k]]);
                let bands = (0..3).flat_map(|k| [band[k], band[3 + k]]);
                for (i, (d, band)) in moves.zip(bands).enumerate() {
                    assert!(d.abs() <= band + 1e-12 * size, "{t} source {j} at {by}: reaction {r}'s {} {} moved {d} past {band}", ["force", "moment"][i % 2], i / 2);
                }
            }
            for (l, (a, b)) in base.tensions.iter().zip(&moved.tensions).enumerate() {
                assert!((b - a).abs() <= base.mass_t[l] + 1e-12 * a.abs(), "{t} source {j} at {by}: line {l} moved {} past {}", b - a, base.mass_t[l]);
            }
        }
    }
}

fn equal_lump(t0: &str, drag: f64, itq: f64) -> String {
    stepped_lump("0.7", itq, Some(drag))
        .replace("(instance b pul20 (at (move 0 0 10)))", "(instance b pul10 (at (move 0 0 10)))")
        .replace("(instance p1 pul20 (at (move -200 0 10)) (turn z (rad->deg (/ (* -3 s) 20)))", "(instance p1 pul20 (at (move -200 -10 10)) (turn z (rad->deg (/ (* -2 s) 20)))")
        .replace("(vec (vec s 20 10) (vec -200 20 10))", "(vec (vec s 10 10) (vec -200 10 10))")
        .replace("(held 50N)", &format!("(held {t0})"))
}

#[test]
fn a_held_lift_is_taken_by_its_largest_piece_at_a_high_pretension() {
    let t = 0.25;
    for (t0, drag, tie) in [("1e9N", 10.0, -264.638690), ("1e11N", 1000.0, -1254.638539)] {
        let read = |itq: f64| model(&equal_lump(t0, drag, itq)).at_once(t);
        let (below, above) = (read(tie - 1e-3), read(tie + 1e-3));
        let step = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        let totals = |m: &crate::model::Moment| m.sites.iter().map(|s| s.total).collect::<Vec<_>>();
        assert!(step(&below.effort, &above.effort) < 1e-2, "{t0}: {:?} {:?}", below.effort, above.effort);
        assert!(step(&totals(&below), &totals(&above)) < 1e-2, "{t0}: {:?} {:?}", totals(&below), totals(&above));
        let src = equal_lump(t0, drag, tie - 0.01);
        let (base_fx, rx_up) = assert_cart_mass_band(&src, t, t0);
        let limit = base_fx + 0.5 * rx_up;
        let rx = claims_at_moment(&src.replace("< 145N", &format!("< {limit:.6}N")), t).into_iter().find(|x| x.0 == "cart_rx").unwrap();
        assert_ne!(rx.1, Status::Holds, "{t0}: {rx:?} at {limit} moved up {rx_up}");
    }
}

#[test]
fn a_driven_carriages_shared_friction_on_a_carrier_leaves_its_tensions_unbounded() {
    let src = r#"(import "std") (gravity 0 -9.81m/s2 0) (t-span 0 0.2s)
(def R (/ 40 pi))
(body cart (shape (box 60 30 10)) (attr density 1.27g/cm3))
(body plate (shape (box 40 20 4)) (attr density 2.7g/cm3))
(body disc (shape (cylinder-z 12 10)) (attr density 2.7g/cm3))
(body clamp (shape (box 10 10 10)) (attr density 2.7g/cm3))
(assembly (block (s 200))
  (instance cart cart (at (move 0 (* -2 R) -20)) (slide x s) (effort-limits -1e9N 1e9N))
  (instance carrier plate (at (move 0 0 10) (frame-of cart)) (slide x 0))
  (instance rotor disc (at) (turn z (rad->deg (/ (* 2 s) R))) (effort-limits -1e9N*mm 1e9N*mm))
  (instance end disc (at (move 600 0 0)) (turn z (rad->deg (/ (* 2 s) R))))
  (instance il disc (at (move -10 0 10) (frame-of carrier)) (turn z (rad->deg (/ (neg s) R))))
  (instance ir disc (at (move 10 0 10) (frame-of carrier)) (turn z (rad->deg (/ (neg s) R))))
  (instance lc clamp (at (move -100 (* -3 R) 0)))
  (instance rc clamp (at (move 700 (* -3 R) 0)))
  (relate rotor end (belt-span (vec (vec 0 R 0) (vec 600 R 0)) 50N 0.8))
  (relate end ir (belt-span (vec (vec 600 (neg R) 0) (vec (+ s 10) (neg R) 0)) 50N 0.8))
  (relate ir rc (belt-span (vec (vec (+ s 10) (* -3 R) 0) (vec 700 (* -3 R) 0)) 50N 0.8))
  (relate lc il (belt-span (vec (vec -100 (* -3 R) 0) (vec (- s 10) (* -3 R) 0)) 50N 0.8))
  (relate il rotor (belt-span (vec (vec (- s 10) (neg R) 0) (vec 0 (neg R) 0)) 50N 0.8)))
(assembly root (instance b (block (+ 100 (* 3000 (/ t 1s) (/ t 1s))))))
(load drag root/b/cart (force -20N 0 0))
(require span_t (value (nth (tension root/b/rotor root/b/end) 0) < 200N))"#;
    let t = 0.05;
    let at = model(src).at_once(t);
    assert!(at.coupling.is_none(), "{:?}", at.coupling);
    assert!(at.mass.iter().all(|v| v.is_infinite()), "{:?}", at.mass);
    assert!(!at.mass_t.is_empty() && at.mass_t.iter().all(|v| v.is_infinite()), "{:?}", at.mass_t);
    let span = claims_at_moment(src, t).into_iter().find(|x| x.0 == "span_t").expect("the span's claim");
    assert!(at.tensions[0] < 100.0, "{:?}", at.tensions);
    assert_eq!(span.1, Status::Unknown, "{span:?}");
}

/// A unit-efficiency belt into a holder on a passive axial slide whose 10 N thrust nothing meets: the belt loses nothing,
/// but its motor's effort rests on a balance of the train that does not hold, and is refused. A lossy belt alongside, on
/// its own joints, stays settled.
#[test]
fn a_unit_efficiency_belt_into_an_unmet_passive_balance_refuses_its_motor_and_leaves_another_train_settled() {
    let other_def = r#"(assembly (other (a 0))
  (instance m motor (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
  (instance s spindle (at (move 100 0 0)) (turn z (* 0.5 a)))
  (relate m/pulley s/pulley (belt-drive 10 20 40N 0.9)))"#;
    let src = overdetermined_holder("1", other_def, "(instance e (other (* 500 (/ t 1s) (/ t 1s))) (at (move 0 300 0)))", "(load drag root/e/s (torque 0 0 100N*mm))");
    let m = model(&src);
    let actuator = |path: &str| m.actuators.iter().position(|a| a.path == path).unwrap_or_else(|| panic!("{path}"));
    let (unit, lossy) = (actuator("root/d/m"), actuator("root/e/m"));
    let now = m.at_once(0.25);
    assert!(now.coupling.is_none(), "an unmet balance on one train is not the whole mechanism's: {:?}", now.coupling);
    for refusal in [m.refusal(unit, &now), m.refusal_lossless(unit, &now)] {
        let why = refusal.expect("the belt's motor effort rests on the unmet axial balance");
        assert!(why.contains("not met"), "{why}");
    }
    assert_eq!(m.refusal(lossy, &now), None, "the independent train is settled");
    assert_eq!(m.refusal_lossless(lossy, &now), None, "the independent train is settled");
    // Solved alone, the lossy train's effort is the same.
    let alone = src.replace("  (instance d (drive (* 180 (sin (* 360deg/s t)))))\n", "").replace("(load axial root/d/h/s (force 0 0 (* 10N (sin (* 360deg/s t)))))\n", "");
    assert_ne!(alone, src);
    let by_itself = model(&alone);
    let then = by_itself.at_once(0.25);
    assert_eq!(by_itself.refusal(0, &then), None);
    let (with, without) = (now.effort[lossy], then.effort[0]);
    assert!(without != 0.0 && (with - without).abs() <= 1e-9 * without.abs(), "{with} alone {without}");
}
