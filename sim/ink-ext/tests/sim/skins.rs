use super::*;
use ink_ext as ink;

fn missed_on(res: f64, shape: &str, fix: &str, tip: &str) -> bool {
    let src = format!("(import \"std\")\n(study s (shape {shape}) (elastic (E 200000MPa) (nu 0.3)) (fix root {fix}) (load tip (force 0 0 -0.01N) (region {tip})) (res {res}))");
    let (mut d, ctx) = doc_ctx(&src);
    let r = sim::run_study(&mut d, &ctx, "s", Some(res), 1e-6).unwrap().0.report;
    r.incomplete.iter().any(|e| e.reason(&r).contains("samples missed"))
}

#[test]
fn material_past_a_seen_faces_band_is_found_and_a_plain_parts_faces_are_not() {
    let s = 0.0625;
    let missed = |shape: &str, fix: &str, tip: &str| missed_on(0.25, shape, fix, tip);
    let rods = |z: f64, t: f64, x: f64, l: f64, n: usize| -> String {
        let r: Vec<String> = (1..n).map(|k| format!("(sqrt (max 0 (move (box {l} {t} {t}) {x} {} {z})))", 0.25 * k as f64)).collect();
        format!("(min {})", r.join(" "))
    };
    let beam = |u: f64, extra: &str| format!("(min (move (box 4 2 4.5) -2 1 {c}) (move (box 20 2 0.5) 10 1 {c}) (move (box 0.5 2 1.6) 19.75 1 {}) {extra})", u - 0.3, c = u + 0.25);
    let under = |u: f64, g: f64, t: f64| rods(u - g - t / 2.0, t, 9.7, 20.4, 8);
    let on_beam = |shape: &str| missed(shape, "(- x -3.99)", "(- 19.9 x)");
    for shape in [
        beam(0.0, &rods(-0.5 * s, 0.0003, 9.7, 20.4, 8)),
        beam(0.1, &rods(0.1 - s, 0.002, 9.7, 20.4, 8)),
        beam(0.17, &under(0.17, 0.01, 0.003)),
        format!("(rotate-x {} 7)", beam(0.1, &under(0.1, 0.01, 0.003))),
    ] {
        assert!(on_beam(&shape), "not found: {shape}");
    }
    for shape in [beam(0.1, ""), beam(0.17, ""), format!("(rotate-x {} 7)", beam(0.1, "")), format!("(rotate-y {} 3)", beam(0.1, ""))] {
        assert!(!on_beam(&shape), "found: {shape}");
    }
    let plate = "(min (move (box 1 1 4.5) -0.5 0.5 0.0875) (move (box 2 1 0.012) 1 0.5 0.0935) (move (box 0.5 1 1.6) 1.75 0.5 0.0875))";
    assert!(missed(&format!("(min {plate} {})", rods(0.0875 - 0.0175, 0.015, 0.95, 2.3, 4)), "(- x -0.99)", "(- 1.9 x)"), "past a plate's far face: not found");
    assert!(!missed(plate, "(- x -0.99)", "(- 1.9 x)"), "the plate: found");
    let bar = "(min (move (box 4 2 4.5) -2 0 0.07) (move (cylinder-x 0.5 20) 10 0 0.07) (move (box 0.5 1 1.6) 19.75 0 -0.63))";
    assert!(on_beam(&format!("(min {bar} (sqrt (max 0 (move (box 20.4 0.002 0.002) 9.7 0 -0.441))))")), "under the bar: not found");
    assert!(!on_beam(bar), "the bar: found");
    let bracket = "(min (move (box 10 2 1) 5.1 1 0.6) (move (box 1 2 6) 0.6 1 3.1) (max (move (box 0.1 2 0.1) 1.15 1 1.15) (neg (move (cylinder-y 0.1 4) 1.2 1 1.2))))";
    assert!(!missed(bracket, "(- z 0.3)", "(- z 5.5)"), "the bracket: found");
    let wedge = |extra: &str| {
        format!(
            "(min (move (box 1 1 4.5) -0.5 0.5 0.0875) (move (box 0.5 1 1.6) 1.75 0.5 0.0875) (max (move (box 2 1 1) 1 0.5 0.0875) (- z 0.0995) (/ (- (+ 0.085 (* 0.57735 (- y 0.46875))) z) 1.1547)) {extra})"
        )
    };
    assert!(missed(&wedge("(sqrt (max 0 (move (box 2.5 0.008 0.008) 0.75 0.4888 0.087)))"), "(- x -0.99)", "(- 1.9 x)"), "under the wedge: not found");
    assert!(!missed(&wedge(""), "(- x -0.99)", "(- 1.9 x)"), "the wedge: found");
    let edge = |extra: &str| format!("(min (move (box 4 1.6 4.5) -2 0.5 0.35) (move (box 20 1.2 0.5) 10 0.5 0.35) (move (box 0.5 1.6 0.9) 19.75 0.5 0.35) {extra})");
    assert!(on_beam(&edge("(sqrt (max 0 (move (box 20.4 0.012 0.012) 9.7 1.11 0.11)))")), "beside the edge: not found");
    assert!(!on_beam(&edge("")), "the edge: found");
    let on_bar = |shape: &str| missed(shape, "(- x -1.49)", "(- 5.9 x)");
    let bar = |y: f64, z: f64, extra: &str| {
        format!("(min (move (box 1.5 1.6 4.5) -0.75 {cy} {cz}) (move (box 6 1.2 0.5) 3 {cy} {cz}) (move (box 0.5 1.6 0.9) 5.75 {cy} {cz}) {extra})", cy = y - 0.6, cz = z + 0.25)
    };
    assert!(on_bar(&bar(1.103125, 0.09375, "(sqrt (max 0 (move (box 6.4 0.017875 0.02725) 2.7 1.1160625 0.111375)))")), "a rod's corner on the samples' lines: not found");
    assert!(!on_bar(&bar(1.103125, 0.09375, "")), "that bar: found");
    assert!(on_bar(&bar(1.09375, 0.09375, "(sqrt (max 0 (move (box 6.4 0.012 0.012) 2.7 1.10375 0.11175)))")), "beside an edge through a sample's centre: not found");
    assert!(!on_bar(&bar(1.09375, 0.09375, "")), "that bar: found");
    let d_bar = |extra: &str| format!("(min (move (box 1.5 1.4 4.5) -0.75 0 0.2) (max (move (cylinder-x 0.5 6) 3 0 0) (- -0.279 z)) (move (box 0.5 1.4 1.2) 5.75 0 0.1) {extra})");
    assert!(on_bar(&d_bar("(sqrt (max 0 (move (box 6.4 0.012 0.012) 2.7 0.42908 -0.27380)))")), "beside a curve's edge with a flat: not found");
    assert!(!on_bar(&d_bar("")), "the D bar: found");
    assert!(on_bar(&bar(1.0625, 0.109375, "(sqrt (max 0 (move (box 6.4 0.008 0.008) 2.7 1.0695 0.117375)))")), "beside a side face on the samples' lines: not found");
    assert!(!on_bar(&bar(1.0625, 0.109375, "")), "that bar: found");
    let skins = |w: f64, t: f64, at: f64, rod: bool| {
        let r: Vec<String> = (1..8)
            .map(|k| {
                let y = 0.25 * k as f64;
                let skin = format!("(sqrt (max 0 (move (box 20.4 {w} {t}) 9.7 {} {})))", y + at, -t / 2.0);
                if rod { format!("{skin} (sqrt (max 0 (move (box 20.4 0.002 0.002) 9.7 {} -0.01)))", y + 0.0115) } else { skin }
            })
            .collect();
        format!("(min {})", r.join(" "))
    };
    assert!(on_beam(&beam(0.0, &skins(0.01, 0.02, 0.0, false))), "skins 0.01 x 0.02 mm: not found");
    assert!(on_beam(&beam(0.0, &skins(0.004, 0.0045, 0.003, true))), "beside a skin: not found");
    assert!(!on_beam(&beam(0.0, &skins(0.004, 0.0045, 0.003, false))), "the skins: found");
    let slit = "(move (subtract (move (box 6 4 4) 3 0 0) (move (box 0.4 8 3.9) 2.1 0 0.05)) 0 0 0.09)";
    assert!(!missed_on(0.5, slit, "(- x 1)", "(- 5 x)"), "the slit bar: found");
}

/// Every skin at each face's height, or (everyday) the thinnest and thickest of each form at the first.
fn joined_skins(every: bool) {
    let beam = |u: f64, extra: &str| format!("(min (move (box 4 2 4.5) -2 1 {c}) (move (box 20 2 0.5) 10 1 {c}) (move (box 0.5 2 1.6) 19.75 1 {}) {extra})", u - 0.3, c = u + 0.25);
    let skin = |steep: bool, u: f64, t: f64| {
        let b = format!("(move (box 20.4 1.9 {t}) 9.7 1 {})", u - t / 2.0);
        if steep { format!("(* 1000 {b})") } else { format!("(sqrt (max 0 {b}))") }
    };
    for steep in [false, true] {
        let src = format!(
            "(def beam {})
(study s (shape beam) (elastic (E 200000MPa) (nu 0.3))
  (fix root (- x -3.99)) (load tip (force 0 0 -0.01N) (region (- 19.9 x))) (res 0.25))
(require c (max-displacement s > 0.006002mm))",
            beam(0.0, &skin(steep, 0.0, 0.03))
        );
        let c = checks(&src).remove(0).1;
        assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "steep {steep}: {c:?}");
    }
    let on_beam = |shape: &str| missed_on(0.25, shape, "(- x -3.99)", "(- 19.9 x)");
    for u in [0.0, 0.005] {
        for (steep, t) in [(false, 0.01), (false, 0.02), (false, 0.03), (false, 0.05), (true, 0.01), (true, 0.02), (true, 0.03)] {
            if !every && (u != 0.0 || ![(false, 0.01), (false, 0.05), (true, 0.01), (true, 0.03)].contains(&(steep, t))) {
                continue;
            }
            assert!(on_beam(&beam(u, &skin(steep, u, t))), "a skin of {t} mm, steep {steep}, face at {u}: not found");
        }
    }
    assert!(on_beam(&beam(0.0, &skin(false, 0.0, 0.004))), "a skin within the widest band: not found");
    assert!(on_beam(&beam(0.1, &skin(false, 0.1, 0.007))), "a sample's centre held at 0: not found");
}

#[test]
fn a_joined_skin_past_the_band_is_not_decided_as_the_bare_beam() {
    joined_skins(false);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_joined_skin_past_the_band_is_not_decided_as_the_bare_beam_at_every_thickness_and_height() {
    joined_skins(true);
}

/// Every bar and skin, or (everyday) a bar of each width, under the thinner plain skin and the thicker steep one.
fn narrow_face_skins(every: bool) {
    let src = "(def bar (min (move (box 20 0.25 0.5) 10 0.25 0.25) (sqrt (max 0 (move (box 19.8 0.25 0.02) 10 0.25 -0.01)))))
(study s (shape bar) (elastic (E 200000MPa) (nu 0))
  (fix root (- x 0.1)) (load tip (force 10N 0 0) (region (- 19.9 x))) (res 0.25))
(require c (max-displacement s < 0.01mm))";
    let c = checks(src).remove(0).1;
    assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "{c:?}");
    let on_bar = |shape: &str| missed_on(0.25, shape, "(- x 0.1)", "(- 19.9 x)");
    for (i, (w, y)) in [(0.25, 0.25), (0.25, 0.125), (0.25, 0.27), (0.375, 0.1875), (0.375, 0.21), (0.5, 0.25), (0.5, 0.29)].into_iter().enumerate() {
        if !(every || [0, 4, 6].contains(&i)) {
            continue;
        }
        let bar = format!("(move (box 20 {w} 0.5) 10 {y} 0.25)");
        assert!(!on_bar(&bar), "a bar {w} mm wide at {y}: found");
        for (steep, t) in [(false, 0.0115), (false, 0.02), (true, 0.0115), (true, 0.02)] {
            if !(every || steep == (t == 0.02)) {
                continue;
            }
            let b = format!("(move (box 19.8 {w} {t}) 10 {y} {})", -t / 2.0);
            let skin = if steep { format!("(* 1000 {b})") } else { format!("(sqrt (max 0 {b}))") };
            assert!(on_bar(&format!("(min {bar} {skin})")), "a skin of {t} mm, steep {steep}, under a bar {w} mm wide at {y}: not found");
        }
    }
    let beam = |extra: &str| format!("(min (move (box 4 2 4.5) -2 1 0.25) (move (box 20 2 0.5) 10 1 0.25) (move (box 0.5 2 1.6) 19.75 1 -0.05) {extra})");
    let on_beam = |shape: &str| missed_on(0.25, shape, "(- x -3.99)", "(- 19.9 x)");
    assert!(on_beam(&beam("(* 1000 (move (box 19 0.0115 0.5) 9.75 -0.00575 0.25))")), "a skin on a beam's side: not found");
    assert!(!on_beam(&beam("")), "the beam: found");
}

#[test]
fn a_skin_under_a_narrow_face_is_not_decided_as_the_bare_bar() {
    narrow_face_skins(false);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_skin_under_a_narrow_face_is_not_decided_as_the_bare_bar_at_every_width_place_and_thickness() {
    narrow_face_skins(true);
}

#[test]
fn a_flush_seam_through_the_samples_centres_is_not_material_the_samples_missed() {
    let rib = "(move (min (move (box 6 3 0.75) 3 1.5 0.375) (move (box 6 0.5 1.5) 3 1.5 1.5)) 0 0 0.09375)";
    assert!(!missed_on(0.25, rib, "(- x 0.1)", "(- 5.9 x)"), "a rib on a plate: found");
    let boss = "(min (move (box 60 40 12.5) 30 20 6.25) (move (cylinder-z 8 20) 30 20 22.5))";
    assert!(!missed_on(4.0, boss, "(- x 1)", "(- 59 x)"), "a boss on a base: found");
}

#[test]
fn a_turned_narrow_bar_with_a_skin_past_the_band_is_flagged() {
    let shape = "(move (rotate-z (min (move (box 8 0.25 0.5) 4 0.375 0.2631) (sqrt (max 0 (move (box 7.8 0.25 0.02) 4 0.375 0.0031)))) 30) 0.3 1.7 1.3)";
    let fix = "(move (rotate-z (- x 0.1) 30) 0.3 1.7 1.3)";
    let tip = "(move (rotate-z (- 7.9 x) 30) 0.3 1.7 1.3)";
    assert!(missed_on(0.25, shape, fix, tip), "turned narrow bar with 0.02 mm held skin: not found");
    for (w, t, steep) in [(0.25, 0.0115, false), (0.25, 0.0115, true), (0.375, 0.02, true)] {
        let b = format!("(move (box 7.8 {w} {t}) 4 {y} {z})", y = 0.125 + w / 2.0, z = 0.0131 - t / 2.0);
        let skin = if steep { format!("(* 1000 {b})") } else { format!("(sqrt (max 0 {b}))") };
        let shape = format!("(move (rotate-z (min (move (box 8 {w} 0.5) 4 {y} 0.2631) {skin}) 30) 0.3 1.7 1.3)", y = 0.125 + w / 2.0);
        assert!(missed_on(0.25, &shape, fix, tip), "a skin {t} mm under a bar {w} mm wide, steep {steep}: not found");
    }
}

#[test]
fn a_joined_skin_within_the_widest_band_is_not_decided_as_the_bare_bar() {
    let src = "(def bar (min (move (box 20 2 0.5) 10 1 0.25) (* 1000 (move (box 19.8 1.9 0.0075) 10 1 -0.00375))))
(study s (shape bar) (elastic (E 200000MPa) (nu 0))
  (fix root (- x 0.1)) (load tip (force 100N 0 0) (region (- 19.9 x))) (res 0.25))
(require c (max-displacement s < 0.012mm))";
    let c = checks(src).remove(0).1;
    assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "{c:?}");
    let on_bar = |shape: &str, fix: &str, tip: &str| missed_on(0.25, shape, fix, tip);
    let turn = |f: &str, rz: f64, rx: f64| format!("(move (rotate-x (rotate-z {f} {rz}) {rx}) 0.3 1.7 1.3)");
    for (t, steep) in [(0.004, false), (0.004, true), (0.0075, false), (0.0075, true)] {
        let bar = |u: f64| {
            let b = format!("(move (box 7.8 1.9 {t}) 4 1 {})", u - t / 2.0);
            let skin = if steep { format!("(* 1000 {b})") } else { format!("(sqrt (max 0 {b}))") };
            format!("(min (move (box 8 2 0.5) 4 1 {}) {skin})", u + 0.25)
        };
        for u in [0.0, 0.005, 0.03] {
            assert!(on_bar(&bar(u), "(- x 0.1)", "(- 7.9 x)"), "a skin {t} mm, steep {steep}, face at {u}: not found");
        }
        for (rz, rx) in [(30.0, 0.0), (0.0, 30.0)] {
            let found = on_bar(&turn(&bar(0.0), rz, rx), &turn("(- x 0.1)", rz, rx), &turn("(- 7.9 x)", rz, rx));
            assert!(found, "a skin {t} mm, steep {steep}, turned {rz} about z and {rx} about x: not found");
        }
    }
}

#[test]
fn a_skin_turned_a_little_or_narrower_than_the_face_is_found() {
    let beam = |extra: &str| format!("(min (move (box 4 2 4.5) -2 1 0.254) (move (box 20 2 0.5) 10 1 0.254) (move (box 0.5 2 1.6) 19.75 1 -0.296) {extra})");
    let on_beam = |shape: &str| missed_on(0.25, shape, "(- x -3.99)", "(- 19.9 x)");
    let turned = "(* 1000 (max (- (abs (- x 10)) 9.9) (max (- (abs (- y 1.0)) 0.5) (max (- z 0.004) (- (+ -0.0035 (* 0.005 (- y 0.5))) z)))))";
    assert!(on_beam(&beam(turned)), "a skin turned a third of a degree: not found");
    for (w, t) in [(0.5, 0.00625), (0.5, 0.004), (0.25, 0.00625)] {
        assert!(on_beam(&beam(&format!("(* 1000 (move (box 19.8 {w} {t}) 10 1 {}))", 0.004 - t / 2.0))), "a skin {w} mm wide, {t} mm thick: not found");
    }
}

#[test]
fn a_skin_thinner_than_a_curved_faces_band_is_not_decided_as_the_bare_bar() {
    let src = "(def bar (min (move (box 20 2 0.5) 10 1 0.25) (* 1000 (move (box 19.8 1.9 0.0019) 10 1 -0.00095))))
(study s (shape bar) (elastic (E 200000MPa) (nu 0))
  (fix root (- x 0.1)) (load tip (force 100N 0 0) (region (- 19.9 x))) (res 0.25))
(require c (max-displacement s < 0.0103mm))";
    let c = checks(src).remove(0).1;
    assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "wrong YES on a skin under a curved face's band: {c:?}");
    let on_bar = |shape: &str| missed_on(0.25, shape, "(- x 0.1)", "(- 19.9 x)");
    for u in [0.0, 0.03] {
        let bar = format!("(min (move (box 20 2 0.5) 10 1 {}) (* 1000 (move (box 19.8 1.9 0.0005) 10 1 {})))", u + 0.25, u - 0.00025);
        assert!(on_bar(&bar), "a skin 0.0005 mm, its face at {u}: not found");
    }
    for bar in
        ["(move (box 20 2 0.5) 10 1 0.25)", "(move (box 20 2 0.5) 10 1 0.28)", "(rotate-x (move (box 20 0.125 0.5) 10 0 0.25) 30)", "(move (rounded-box 20 2 0.5 0.05) 10 0 0.25)"]
    {
        assert!(!on_bar(bar), "found: {bar}");
    }
    let turned = |f: &str| format!("(rotate-z {f} 20)");
    assert!(!missed_on(0.25, &turned("(move (box 20 2 0.5) 10 0 0.25)"), &turned("(- x 0.1)"), &turned("(- 19.9 x)")), "the bar turned about z: found");
}

fn sagging_bar(r: f64, t: f64, turn: Option<(f64, f64)>) -> [String; 3] {
    let w = format!("(+ z (/ (* (- y 1) (- y 1)) {}))", 2.0 * r);
    let bar = format!("(max (move (box 20 2 0.6) 10 1 0.2) (neg {w}))");
    let shape = if t > 0.0 { format!("(min {bar} (* 1000 (max (move (box 19.8 1.9 1) 10 1 0) {w} (- (neg {w}) {t}))))") } else { bar };
    [shape.as_str(), "(- x 0.1)", "(- 19.9 x)"].map(|f| match turn {
        Some((rx, rz)) => format!("(move (rotate-x (rotate-z {f} {rz}) {rx}) 0.3 1.7 1.3)"),
        None => f.to_string(),
    })
}

#[test]
fn a_skin_under_a_curved_faces_band_is_not_decided_as_the_bare_bar() {
    let [bar, fix, tip] = sagging_bar(1000.0, 0.0019, None);
    let src = format!(
        "(study s (shape {bar}) (elastic (E 200000MPa) (nu 0))
  (fix root {fix}) (load tip (force 100N 0 0) (region {tip})) (res 0.25))
(require c (max-displacement s < 0.0103mm))"
    );
    let c = checks(&src).remove(0).1;
    assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "wrong YES on a skin under a curved face's band: {c:?}");
    for r in [1000.0, 100.0, 20.0] {
        let [bar, fix, tip] = sagging_bar(r, 0.0, None);
        assert!(!missed_on(0.25, &bar, &fix, &tip), "found: a bar sagging at radius {r}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_skin_under_a_curved_face_is_found_at_any_radius_and_turn() {
    for turn in [(0.0, 0.0), (7.0, 0.0), (0.0, 20.0)] {
        for r in [1000.0, 100.0, 20.0] {
            for t in [0.0019, 0.0005, 0.0] {
                if t == 0.0005 && r != 1000.0 {
                    continue;
                }
                let [bar, fix, tip] = sagging_bar(r, t, Some(turn));
                assert_eq!(missed_on(0.25, &bar, &fix, &tip), t > 0.0, "a skin of {t} mm under a bar sagging at radius {r}, turned {turn:?} about x and z");
            }
        }
    }
}

#[test]
fn a_skin_within_the_widest_band_under_a_narrow_face_is_not_decided_as_the_bare_bar() {
    let src = "(def bar (min (move (box 20 0.25 0.5) 10 0.25 0.25) (* 1000 (move (box 19.8 0.25 0.0075) 10 0.25 -0.00375))))
(study s (shape bar) (elastic (E 200000MPa) (nu 0))
  (fix root (- x 0.1)) (load tip (force 10N 0 0) (region (- 19.9 x))) (res 0.25))
(require c (max-displacement s < 0.01mm))";
    let c = checks(src).remove(0).1;
    assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "skin within the widest band under a narrow face: {c:?}");
}

#[test]
fn a_skin_overlapping_its_bar_is_not_counted_as_the_bare_bar() {
    let bar = "(move (box 8 0.25 0.5) 4 0.25 0.27)";
    let on_bar = |shape: &str| missed_on(0.25, shape, "(- x 0.1)", "(- 7.9 x)");
    for z in [0.02, 0.0205] {
        let skin = format!("(* 1000 (move (box 7.8 0.25 0.002) 4 0.25 {z}))");
        assert!(on_bar(&format!("(min {bar} {skin})")), "skin centered at z = {z}");
    }
    let buried = "(* 1000 (move (box 7.8 0.25 0.0145) 4 0.25 0.03))";
    assert!(!on_bar(&format!("(min {bar} {buried})")));
}

#[test]
fn a_missed_skin_on_a_four_cell_bar_is_reported() {
    let bar = "(move (box 1 0.25 0.5) 0.5 0.25 0.25)";
    let skin = "(* 1000 (move (box 0.8 0.25 0.0075) 0.5 0.25 -0.00375))";
    let on_bar = |shape: &str| missed_on(0.25, shape, "(- x 0.1)", "(- 0.9 x)");
    assert!(!on_bar(bar));
    assert!(on_bar(&format!("(min {bar} {skin})")));
}

#[test]
fn a_subsample_strip_at_an_edge_is_not_counted_as_the_bare_bar() {
    let bar = "(move (box 8 0.25 0.5) 4 0.25 0.28)";
    let on_bar = |shape: &str| missed_on(0.25, shape, "(- x 0.1)", "(- 7.9 x)");
    assert!(!on_bar(bar));
    for (t, z) in [(0.004, 0.028), (0.0075, 0.02625)] {
        let skin = format!("(* 1000 (move (box 7.8 0.005 {t}) 4 0.1315 {z}))");
        assert!(on_bar(&format!("(min {bar} {skin})")), "strip thickness {t} mm");
    }
    let buried = "(* 1000 (move (box 7.8 0.005 0.004) 4 0.129 0.032))";
    assert!(!on_bar(&format!("(min {bar} {buried})")));
}

#[test]
fn a_skin_under_a_tight_curve_is_not_counted_as_the_bare_bar() {
    for t in [0.0, 0.0005] {
        let [shape, fix, tip] = sagging_bar(5.0, t, None);
        assert_eq!(missed_on(0.25, &shape, &fix, &tip), t > 0.0, "skin thickness {t} mm");
    }
}

#[test]
fn splitting_a_cell_cannot_silently_lose_its_skin() {
    let bar = "(move (box 8 0.25 0.5) 4 0.25 0.295)";
    let skin = "(move (box 7.8 0.25 0.015) 4 0.25 0.0375)";
    let on_bar = |shape: &str| missed_on(0.25, shape, "(- x 0.1)", "(- 7.9 x)");
    assert!(!on_bar(bar));
    assert!(on_bar(&format!("(min {bar} {skin})")));
    let tab = "(move (box 1 0.25 0.5) 0.5 0.25 0.75)";
    assert!(!on_bar(&format!("(min {bar} {tab})")));
    assert!(on_bar(&format!("(min {bar} (min {skin} {tab}))")));
}

#[test]
fn a_wedge_skin_with_nonparallel_faces_is_not_counted_as_the_bare_bar() {
    let bar = "(move (box 8 2 0.5) 4 0.25 0.254)";
    let on_bar = |shape: &str| missed_on(0.25, shape, "(- x 0.1)", "(- 7.9 x)");
    assert!(!on_bar(bar));
    for slope in [0.02, 0.025, 0.05] {
        let skin = format!("(* 1000 (max (move (box 7.8 0.2 1) 4 0.25 0) (- z 0.004) (- (- 0.004 (* {slope} (- y 0.15))) z)))");
        assert!(on_bar(&format!("(min {bar} {skin})")), "slope {slope}");
    }
}

#[test]
fn a_film_hidden_by_slivers_on_a_graded_field_is_not_settled() {
    let study = |e: &str| {
        format!(
            "(def part (move (box 20 10 2) 10 0 0))
(study pull (shape part) (elastic (E (* 1MPa {e})) (nu 0))
 (fix root (- x 0.1)) (load end (force 1000N 0 0) (region (- 19 x))) (res 2))
(require strong (max-stress pull < 110MPa (excluding support-margin buckling)))"
        )
    };
    let smooth = "(max 600 (min 2000 (- 2000 (* 700 y))))";
    let with_film = "(select (max (- 0.070 y) (- y 0.083)) 2680 (select (max (- 0.003 y) (- y 0.029)) 1070 (select (max (- 0.157 y) (- y 0.189)) 1910 (max 600 (min 2000 (- 2000 (* 700 y)))))))";
    let c = checks(&study(with_film)).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Unknown, "hidden jump film: {c:?}");
    let c = checks(&study(smooth)).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Holds, "smooth graded bar: {c:?}");
    let finite = "(max (min 2667.4 (- 2667.4 (* 20063.8 (- (abs (- y 0.0396591)) 0.00301139)))) (min (max 1590.86 (+ 1590.86 (* 20063.8 (- (abs (- y 0.219162)) 0.00534251)))) (max 600 (min 2000 (- 2000 (* 700 y))))))";
    let s = solve(&study(finite), "pull", 2.0);
    assert!(s.report.material_left.is_some(), "hidden film on finite slopes: {:?}", s.report.warnings);
}

#[test]
fn a_stiff_skin_against_an_outer_face_is_not_settled() {
    let study = |e: &str| {
        format!(
            "(def part (move (box 20 8 4) 10 0 0))
(study pull (shape part) (elastic (E (* 1MPa {e})) (nu 0))
 (fix root (- x 0.1)) (load end (force 1600N 0 0) (region (- 19 x))) (res 2))
(require strong (max-stress pull < 60MPa (excluding support-margin buckling)))"
        )
    };
    let skin = "(max 2000 (min 2600 (- 2000 (* 4800 (+ y 3.875)))))";
    let c = checks(&study(skin)).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Unknown, "outer-face stiff skin: {c:?}");
    let s = solve(&study(skin), "pull", 2.0);
    assert!(s.report.material_left.is_some(), "outer-face stiff skin material_left: {:?}", s.report.warnings);
    let skin_with_dip = "(min (max 2000 (min 2600 (- 2000 (* 4800 (+ y 3.875))))) (+ 1400 (* 4800 (abs (+ y 3.625)))))";
    let c = checks(&study(skin_with_dip)).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Unknown, "outer-face stiff skin with inward dip: {c:?}");
    let s = solve(&study(skin_with_dip), "pull", 2.0);
    assert!(s.report.material_left.is_some(), "outer-face stiff skin + dip material_left: {:?}", s.report.warnings);
    let smooth_face = "(- 2080 (* 20 y))";
    let s = solve(&study(smooth_face), "pull", 2.0);
    assert!(s.report.material_left.is_none(), "smooth graded bar to outer face left material: {:?}", s.report.warnings);
    let c = checks(&study(smooth_face)).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Holds, "smooth graded bar to outer face: {c:?}");
}
