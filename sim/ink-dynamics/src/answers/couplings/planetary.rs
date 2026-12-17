use super::super::{READ, claims_at_moment, model, near, values_at};
use super::frictions_do_their_loss;
use ink_lang::claims::Status;

fn planetary(e: f64, sun: &str, ring: &str, carrier: &str, planet: &str, load: f64) -> String {
    let reactions: String = ["s", "r", "k"]
        .iter()
        .flat_map(|p| (0..6).map(move |i| format!("(require {p}{i} (value (nth (reaction root/g/{p} (at)) {i}) > -1e9{}))\n", if i < 3 { "N" } else { "N*mm" })))
        .collect();
    format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
        (body sun (shape (gear 20)) (attr density 1e-7g/mm3))
        (body planet (shape (gear 20)) (attr density 1e-7g/mm3))
        (body ring (shape (max (extrude-z (involute-gear-2d -60 2 20 0) -5 5) (cylinder-z 70 10))) (attr density 1e-7g/mm3))
        (body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density 1e-7g/mm3))
        (assembly (pg (a 0))
          (instance s sun (at) {sun})
          (instance r ring (at) {ring})
          (instance k arm (at) (turn z {carrier}))
          (instance p planet (at (move 40 0 0) (frame-of k)) (turn z (mesh-turn 20 20 0 {planet})))
          (relate s p (gear-mesh 20 20 2 20 0 {e}))
          (relate p r (gear-mesh 20 -60 2 20 0 {e})))
        (assembly root (instance g (pg (* 360 (/ t 1s)))))
        (load drag root/g/k (torque 0 0 {load}N*mm))
        {reactions}"#
    )
}

fn planetary_balances(of: &impl Fn(&str) -> f64, src: &str, load: f64) {
    for i in 0..6 {
        let sum: f64 = ["s", "r", "k"].iter().map(|p| of(&format!("{p}{i}"))).sum::<f64>() + if i == 5 { load } else { 0.0 };
        near(sum, 0.0, 1e-5, &format!("the reactions and the load, number {i}"));
    }
    frictions_do_their_loss(src, 0.25);
}

/// Everyday at one efficiency, driving and driven back; the slow set at each of three.
fn sun_driven(effs: &[f64]) {
    for &e in effs {
        for (load, sun) in [(-1000.0, 1000.0 / (1.0 + 3.0 * e * e)), (1000.0, -1000.0 / (1.0 + 3.0 / (e * e)))] {
            let src = planetary(e, "(turn z a) (effort-limits -5000N*mm 5000N*mm)", "", "(/ a 4)", "(* 0.75 a)", load);
            let c = claims_at_moment(&src, 0.25);
            let eff = c.iter().find(|x| x.0 == "effort-limits:root/g/s").unwrap();
            assert_eq!(eff.1, Status::Holds, "{e} {load}: {eff:?}");
            near(5000.0 - eff.3, sun.abs(), READ * sun.abs(), "the sun's effort: E^2 through the train in the carrier's frame");
            let of = values_at(&src, 0.25);
            near(of("s5"), sun, 1e-9, "the sun's reaction about its axis, its effort");
            near(of("r5"), -load - sun, 1e-9, "the ring's, the rest");
            near(of("k5"), 0.0, 1e-9, "the passive carrier's, nothing");
            let w = std::f64::consts::PI / 180.0;
            let lost = sun * 360.0 * w + load * 90.0 * w;
            let passes = sun.abs() * 270.0 * w;
            near(lost, (1.0 - e * e) * if load < 0.0 { passes } else { passes / (e * e) }, 1e-9, "what is lost in the world, of what passes in the carrier's frame");
            planetary_balances(&of, &src, load);
        }
    }
}

#[test]
fn a_planetary_trains_meshes_lose_in_series_in_its_carriers_frame() {
    sun_driven(&[0.85]);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_planetary_trains_meshes_lose_in_series_in_its_carriers_frame_at_every_efficiency() {
    sun_driven(&[0.98, 0.85, 0.7]);
}

fn ring_driven(effs: &[f64]) {
    for &e in effs {
        for (load, ring) in [(-1000.0, 3000.0 / (3.0 + e * e)), (1000.0, -3000.0 * e * e / (1.0 + 3.0 * e * e))] {
            let src = planetary(e, "", "(turn z a) (effort-limits -5000N*mm 5000N*mm)", "(* 0.75 a)", "(* -0.75 a)", load);
            let c = claims_at_moment(&src, 0.25);
            let eff = c.iter().find(|x| x.0 == "effort-limits:root/g/r").unwrap();
            assert_eq!(eff.1, Status::Holds, "{e} {load}: {eff:?}");
            near(5000.0 - eff.3, ring.abs(), READ * ring.abs(), "the ring's effort: E^2 through the train in the carrier's frame");
            let of = values_at(&src, 0.25);
            near(of("r5"), ring, 1e-9, "the ring's reaction about its axis, its effort");
            near(of("s5"), -load - ring, 1e-9, "the sun's, the rest");
            planetary_balances(&of, &src, load);
        }
    }
}

#[test]
fn a_planetary_trains_ring_drives_its_carrier_round_a_held_sun() {
    ring_driven(&[0.85]);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_planetary_trains_ring_drives_its_carrier_round_a_held_sun_at_either_efficiency() {
    ring_driven(&[0.98, 0.85]);
}

/// By hand: 1000 / 4 / (0.98 x 0.9) = 283.447 N mm driving, 1000 / 4 x 0.98 x 0.9 = 220.5 driven back.
#[test]
fn two_meshes_in_series_multiply() {
    let src = |load: f64| {
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
            (body pinion (shape (gear 20)) (attr density 1e-7g/mm3))
            (body wheel (shape (gear 40)) (attr density 1e-7g/mm3))
            (assembly idle (instance w wheel) (instance p pinion (at (move 0 0 20))))
            (assembly (train (a 0))
              (instance m pinion (at) (turn z a) (effort-limits -5000N*mm 5000N*mm))
              (instance i idle (at (move 60 0 0)) (turn z (mesh-turn 20 40 0 a)))
              (instance o wheel (at (move 60 60 20)) (turn z (mesh-turn 20 40 90 (mesh-turn 20 40 0 a))))
              (relate m i/w (gear-mesh 20 40 2 20 0 0.98))
              (relate i/p o (gear-mesh 20 40 2 20 0 0.9)))
            (assembly root (instance g (train (* 360 (/ t 1s)))))
            (load drag root/g/o (torque 0 0 {load}N*mm))"#
        )
    };
    for (load, motor) in [(-1000.0, 250.0 / (0.98 * 0.9)), (1000.0, 250.0 * 0.98 * 0.9)] {
        let c = claims_at_moment(&src(load), 0.25);
        let eff = c.iter().find(|x| x.0 == "effort-limits:root/g/m").unwrap();
        assert_eq!(eff.1, Status::Holds, "{load}: {eff:?}");
        near(5000.0 - eff.3, motor, READ * motor.abs(), "the motor's effort, the stages' efficiencies multiplied");
        frictions_do_their_loss(&src(load), 0.25);
    }
}

/// By hand (Willis): T_r = 3 E^2 T_s where the sun gives power, 3 T_s / E^2 where the ring does; T_k = -(T_s + T_r).
fn planetary_chain(stages: &[(char, char, char)], e: f64, tail: Option<f64>, limit: &str, load: f64) -> (String, f64) {
    let at = |c: char| "srk".find(c).unwrap();
    let mut speeds: Vec<[f64; 3]> = Vec::new();
    let mut input = 1.0;
    for &(held, inp, out) in stages {
        let mut w = [f64::NAN; 3];
        (w[at(held)], w[at(inp)]) = (0.0, input);
        let rest = 3 - at(held) - at(inp);
        w[rest] = match rest {
            0 => 4.0 * w[2] - 3.0 * w[1],
            1 => (4.0 * w[2] - w[0]) / 3.0,
            _ => (w[0] + 3.0 * w[1]) / 4.0,
        };
        input = w[at(out)];
        speeds.push(w);
    }
    let mut parts = String::new();
    for (i, (&(held, inp, _), w)) in stages.iter().zip(&speeds).enumerate() {
        let n = i + 1;
        for (c, body) in [('s', "sun"), ('r', "ring"), ('k', "arm")] {
            let (place, joint) = match () {
                _ if c == inp && i > 0 => (format!("(at (move 0 0 30) (frame-of {}{i}))", stages[i - 1].2), String::new()),
                _ if c == held => (format!("(at (move 0 0 {}))", 30 * i), String::new()),
                _ if c == inp => (format!("(at (move 0 0 {}))", 30 * i), format!("(turn z a) (effort-limits {limit})")),
                _ => (format!("(at (move 0 0 {}))", 30 * i), format!("(turn z (* {} a))", w[at(c)])),
            };
            parts += &format!("(instance {c}{n} {body} {place} {joint})\n");
        }
        parts += &format!("(instance p{n} planet (at (move 40 0 0) (frame-of k{n})) (turn z (mesh-turn 20 20 0 (* {} a))))\n", w[0] - w[2]);
        parts += &format!("(relate s{n} p{n} (gear-mesh 20 20 2 20 0 {e})) (relate p{n} r{n} (gear-mesh 20 -60 2 20 0 {e}))\n");
    }
    let n = stages.len();
    let (last, out) = (format!("{}{n}", stages[n - 1].2), speeds[n - 1][at(stages[n - 1].2)]);
    let mut on = last.clone();
    if let Some(et) = tail {
        parts += &format!("(instance tp pinion (at (move 0 0 30) (frame-of {last})))\n");
        parts += &format!("(instance tw wheel (at (move 60 0 {})) (turn z (mesh-turn 20 40 0 (* {out} a))))\n", 30 * n);
        parts += &format!("(relate tp tw (gear-mesh 20 40 2 20 0 {et}))\n");
        on = "tw".into();
    }
    let src = format!(
        r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
        (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
        (body sun (shape (gear 20)) (attr density 1e-7g/mm3))
        (body planet (shape (gear 20)) (attr density 1e-7g/mm3))
        (body pinion (shape (gear 20)) (attr density 1e-7g/mm3))
        (body wheel (shape (gear 40)) (attr density 1e-7g/mm3))
        (body ring (shape (max (extrude-z (involute-gear-2d -60 2 20 0) -5 5) (cylinder-z 70 10))) (attr density 1e-7g/mm3))
        (body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density 1e-7g/mm3))
        (assembly (pg (a 0))
        {parts})
        (assembly root (instance g (pg (* 360 (/ t 1s)))))
        (load drag root/g/{on} (torque 0 0 {load}N*mm))"#
    );
    let mut held = match tail {
        Some(et) if load * -out > 0.0 => -et * load / 2.0,
        Some(et) => -load / (2.0 * et),
        None => load,
    };
    let mut effort = 0.0;
    for (&(_, inp, out), w) in stages.iter().zip(&speeds).rev() {
        let torques = |sigma: f64| -> [f64; 3] {
            let q = 3.0 * e.powf(sigma);
            let ts = match out {
                's' => held,
                'r' => held / q,
                _ => -held / (1.0 + q),
            };
            [ts, q * ts, -(1.0 + q) * ts]
        };
        let t = [2.0, -2.0]
            .into_iter()
            .find_map(|sigma| {
                let t = torques(sigma);
                ((sigma > 0.0) == (t[0] * (w[0] - w[2]) > 0.0)).then_some(t)
            })
            .expect("one way power passes");
        effort = t["srk".find(inp).unwrap()];
        held = -effort;
    }
    (src, effort)
}

#[test]
fn two_planetary_trains_in_series_multiply() {
    for e in [0.98f64, 0.85, 0.6, 0.3] {
        for load in [-1000.0, 1000.0] {
            let want = if load < 0.0 { 1000.0 / (1.0 + 3.0 * e * e).powi(2) } else { -1000.0 / (1.0 + 3.0 / (e * e)).powi(2) };
            let src = |limit: &str| planetary_chain(&[('r', 's', 'k'); 2], e, None, limit, load);
            near(src("").1, want, 1e-12 * want.abs(), "Willis's, stage by stage");
            let m = model(&src("-5000N*mm 5000N*mm").0).at(0.25);
            near(m.effort[0], want, 1e-9 * (1000.0 + want.abs()), &format!("{e} {load}: the first sun's effort"));
            assert_eq!(m.loss_bound[0], 0.0, "{e} {load}");
            let limit = if want < 0.0 { format!("{}N*mm 5000N*mm", want / 2.0) } else { format!("-5000N*mm {}N*mm", want / 2.0) };
            let c = claims_at_moment(&src(&limit).0, 0.25);
            let eff = c.iter().find(|x| x.0 == "effort-limits:root/g/s1").unwrap();
            assert_eq!(eff.1, Status::Fails, "{e} {load}, {want} against {limit}: {eff:?}");
        }
    }
}

#[test]
fn a_carrier_driving_two_planetary_trains_multiplies() {
    let chain = [('r', 'k', 's'), ('r', 's', 'k')];
    for e in [0.98f64, 0.85, 0.6, 0.3] {
        for (tail, load) in [(None, -1000.0), (None, 1000.0), (Some(0.95), 1000.0), (Some(0.95), -1000.0)] {
            let src = |limit: &str| planetary_chain(&chain, e, tail, limit, load);
            let want = src("").1;
            if tail.is_none() && load < 0.0 {
                near(want, 1000.0 * (1.0 + 3.0 / (e * e)) / (1.0 + 3.0 * e * e), 1e-9 * want, "Willis's, stage by stage");
            }
            let m = model(&src("-1e7N*mm 1e7N*mm").0).at(0.25);
            near(m.effort[0], want, 1e-9 * (1000.0 + want.abs()), &format!("{e} {tail:?} {load}: the first carrier's effort"));
            assert_eq!(m.loss_bound[0], 0.0, "{e} {tail:?} {load}");
        }
    }
    for (e, tail, load, limit, holds) in [
        (0.6, None, -1000.0, "4902N*mm 1e7N*mm", Status::Fails),
        (0.3, None, -1000.0, "43020N*mm 1e7N*mm", Status::Fails),
        (0.3, Some(0.95), 1000.0, "21879N*mm 1e7N*mm", Status::Fails),
        (0.6, None, -1000.0, "4400N*mm 4600N*mm", Status::Holds),
    ] {
        let c = claims_at_moment(&planetary_chain(&chain, e, tail, limit, load).0, 0.25);
        let eff = c.iter().find(|x| x.0 == "effort-limits:root/g/k1").unwrap();
        assert_eq!(eff.1, holds, "{e} {tail:?} {load} against {limit}: {eff:?}");
    }
    frictions_do_their_loss(&planetary_chain(&chain, 0.6, Some(0.95), "-1e7N*mm 1e7N*mm", 1000.0).0, 0.25);
}

#[test]
fn every_planetary_chain_multiplies_as_willis_s() {
    let ways = [('r', 's', 'k'), ('r', 'k', 's'), ('s', 'r', 'k'), ('s', 'k', 'r'), ('k', 's', 'r'), ('k', 'r', 's')];
    let mut chains: Vec<Vec<(char, char, char)>> = ways.iter().map(|w| vec![*w]).collect();
    chains.extend(ways.iter().flat_map(|a| ways.iter().map(move |b| vec![*a, *b])));
    chains.extend((0..6).map(|i| vec![ways[i], ways[(i + 1) % 6], ways[(i + 3) % 6]]));
    for chain in &chains {
        for tail in [None, Some(0.95)] {
            for e in [0.98, 0.3] {
                for load in [-1000.0, 1000.0] {
                    let (src, want) = planetary_chain(chain, e, tail, "-1e9N*mm 1e9N*mm", load);
                    let m = model(&src).at(0.25);
                    near(m.effort[0], want, 1e-9 * (1000.0 + want.abs()), &format!("{chain:?} {tail:?} {e} {load}"));
                    assert_eq!(m.loss_bound[0], 0.0, "{chain:?} {tail:?} {e} {load}");
                }
            }
        }
    }
}

/// Willis's method by hand for one carrier: each mesh passes E of what its giving body gives.
fn willis(w: &[f64], coax: &[bool], meshes: &[(usize, usize, f64)], given: &[Option<f64>], carrier: f64) -> Vec<f64> {
    let nm = meshes.len();
    let mut found = Vec::new();
    for way in 0..1u32 << nm {
        let c: Vec<f64> = meshes.iter().enumerate().map(|(m, &(x, y, e))| if way >> m & 1 == 1 { -e * w[x] / w[y] } else { -w[x] / (e * w[y]) }).collect();
        let on = |b: usize| -> Vec<f64> {
            (0..nm)
                .map(|m| {
                    if meshes[m].0 == b {
                        1.0
                    } else if meshes[m].1 == b {
                        c[m]
                    } else {
                        0.0
                    }
                })
                .collect()
        };
        let mut rows: Vec<Vec<f64>> = Vec::new();
        let mut rhs = Vec::new();
        for (b, t) in given.iter().enumerate() {
            if let Some(t) = t {
                rows.push(on(b).iter().map(|v| -v).collect());
                rhs.push(*t);
            }
        }
        rows.push((0..nm).map(|m| (0..w.len()).filter(|&b| coax[b]).map(|b| on(b)[m]).sum()).collect());
        rhs.push(carrier);
        let Some(lu) = crate::simulate::linalg::Lu::of(rows) else { continue };
        let tau = lu.solve(&rhs);
        let passes = (0..nm).all(|m| if way >> m & 1 == 1 { tau[m] * w[meshes[m].0] <= 0.0 } else { c[m] * tau[m] * w[meshes[m].1] <= 0.0 });
        if passes {
            found.push((0..w.len()).map(|b| -on(b).iter().zip(&tau).map(|(p, q)| p * q).sum::<f64>()).collect::<Vec<f64>>());
        }
    }
    assert_eq!(found.len(), 1, "one way power passes: {found:?}");
    found.remove(0)
}

#[test]
fn a_wolfrom_train_and_a_stepped_planet_multiply_as_willis_s() {
    let src = |wolfrom: bool, e: f64, load: f64| {
        let (held, output, on) = if wolfrom { ("(instance r1 ring60 (at)) (relate p/a r1 (gear-mesh 20 -60 2 20 0 {e}))", "(turn z (* (/ 1 58) a))", "r2") } else { ("", "", "k") };
        let carrier = if wolfrom { "(* 0.25 a)" } else { "(* (/ 18 76) a)" };
        format!(
            r#"(import "std") (gravity 0 0 0) (t-span 0 1s)
            (fn gear (z) (subtract (extrude-z (involute-gear-2d z 2 20 0) -5 5) (cylinder-z 4 20)))
            (body sun (shape (gear 20)) (attr density 1e-7g/mm3))
            (body big (shape (gear 20)) (attr density 1e-7g/mm3))
            (body small (shape (gear 18)) (attr density 1e-7g/mm3))
            (body ring60 (shape (max (extrude-z (involute-gear-2d -60 2 20 0) -5 5) (cylinder-z 70 10))) (attr density 1e-7g/mm3))
            (body ring58 (shape (max (extrude-z (involute-gear-2d -58 2 20 0) -5 5) (cylinder-z 70 10))) (attr density 1e-7g/mm3))
            (body arm (shape (move (box 60 8 4) 20 0 -10)) (attr density 1e-7g/mm3))
            (assembly stepped (instance a big) (instance b small (at (move 0 0 12))))
            (assembly (pg (a 0))
              (instance s sun (at) (turn z a) (effort-limits -1e9N*mm 1e9N*mm))
              (instance k arm (at) (turn z {carrier}))
              (instance p stepped (at (move 40 0 0) (frame-of k)) (turn z (mesh-turn 20 20 0 (- a {carrier}))))
              (instance r2 ring58 (at (move 0 0 12)) {output})
              (relate s p/a (gear-mesh 20 20 2 20 0 {e}))
              (relate p/b r2 (gear-mesh 18 -58 2 20 0 {e}))
              {held})
            (assembly root (instance g (pg (* 360 (/ t 1s)))))
            (load drag root/g/{on} (torque 0 0 {load}N*mm))"#,
            held = held.replace("{e}", &e.to_string())
        )
    };
    for wolfrom in [true, false] {
        for e in [0.98, 0.95, 0.85, 0.6] {
            for load in [-1000.0, 1000.0] {
                let want = if wolfrom {
                    willis(&[1.0, -1.0, -1.0 / 3.0, -18.0 / 58.0], &[true, false, true, true], &[(0, 1, e), (1, 2, e), (1, 3, e)], &[None, Some(0.0), None, Some(load)], 0.0)[0]
                } else {
                    willis(&[1.0, -1.0, -18.0 / 58.0], &[true, false, true], &[(0, 1, e), (1, 2, e)], &[None, Some(0.0), None], load)[0]
                };
                let m = model(&src(wolfrom, e, load)).at(0.25);
                near(m.effort[0], want, 1e-9 * (1000.0 + want.abs()), &format!("{wolfrom} {e} {load}: the sun's effort"));
                assert_eq!(m.loss_bound[0], 0.0, "{wolfrom} {e} {load}");
            }
        }
    }
}
