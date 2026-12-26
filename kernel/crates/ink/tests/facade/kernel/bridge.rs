use super::*;

fn check_bridge(shape: &str, accuracy: f64) -> ink::claims::Status {
    bridge_along(shape, accuracy, 1.0, 0.8, None)
}

fn unbridged_along_x(shape: &str, accuracy: f64, h: f64, step: f64) {
    assert_eq!(bridge_along(shape, accuracy, h, step, None), ink::claims::Status::Unknown, "{shape}");
    assert_eq!(bridge_along(shape, accuracy, h, step, Some((1.0, 0.0))), ink::claims::Status::Fails, "{shape}");
}

fn bridge_along(shape: &str, accuracy: f64, h: f64, step: f64, along: Option<(f64, f64)>) -> ink::claims::Status {
    let check = match along {
        None => format!("(unbridged part 0 45 {h} 10 {step})"),
        Some((dx, dy)) => format!("(unbridged-along part 0 45 {h} 10 {step} {dx} {dy})"),
    };
    bridge_claim(shape, accuracy, &check)
}

fn bridge_check(shape: &str, accuracy: f64, check: &str) -> ink::claims::Check {
    let check = check_doc(&format!("{shape} (require bridge (empty {check}) (accuracy {accuracy}))")).asserts.remove(0).check;
    if check.status == ink::claims::Status::Holds {
        assert!(matches!(check.held, Some(ink::claims::Held::Outright | ink::claims::Held::ToAccuracy { .. })), "{:?}", check.held);
    }
    check
}

fn bridge_claim(shape: &str, accuracy: f64, check: &str) -> ink::claims::Status {
    bridge_check(shape, accuracy, check).status
}

#[test]
fn unbridged_contact() {
    let shape = "(def walls (min (move (box 2 12 4.85) -5 0 2.425) (move (box 2 12 4.85) 5 0 2.425)))
        (def part (min walls (move (box 12 12 0.12) 0 0 5.06)))";
    unbridged_along_x(shape, 0.005, 1.0, 0.8);
}

#[test]
fn unbridged_tilted() {
    for (half, fails) in [(0.25, 0.0125), (0.875, 0.025)] {
        let shape = format!(
            "(def slot (max (slab-x -9 9) (- (abs (- z (+ 12 (* x (tan (deg->rad 40)))))) {half})))
            (def part (subtract (move (box 24 2 24) 0 0 12) slot))"
        );
        for along in [(1.0, 0.0), (0.0, 1.0)] {
            assert_eq!(bridge_along(&shape, fails, 1.0, 0.8, Some(along)), ink::claims::Status::Fails, "{half} {along:?}");
        }
        if half == 0.25 {
            assert_eq!(bridge_along(&shape, 0.025, 1.0, 0.8, Some((1.0, 0.0))), ink::claims::Status::Fails);
        }
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_tilted_steep_roof_is_no_failure() {
    for angle in [45, 50, 60] {
        let shape = format!(
            "(def slot (max (slab-x -6 6) (- (abs (- z (+ 12 (* x (tan (deg->rad {angle})))))) 0.25)))
            (def part (subtract (move (box 24 2 24) 0 0 12) slot))"
        );
        assert_ne!(bridge_along(&shape, 0.025, 1.0, 0.8, Some((1.0, 0.0))), ink::claims::Status::Fails, "{angle}");
    }
}

#[test]
fn unbridged_along_reads_every_direction_for_a_failure() {
    let cone = "(def part (max (slab-z 0 6) (- (len2 x y) (+ 4 z))))";
    assert_eq!(bridge_along(cone, 0.005, 1.0, 0.8, Some((1.0, 0.0))), ink::claims::Status::Holds);
    let wall = "(def u (+ (* x (cos (deg->rad 22.5))) (* y (sin (deg->rad 22.5)))))
        (def v (- (* y (cos (deg->rad 22.5))) (* x (sin (deg->rad 22.5)))))
        (def part (max (slab-z 0 3) (- (abs v) 2) (- u z) (- z u 1.5)))";
    assert_eq!(bridge_along(wall, 0.01, 2.0, 0.8, Some((1.0, 0.0))), ink::claims::Status::Holds);
    let hole = "(def part (subtract (move (box 14 12 8) 0 0 4) (min (move (cylinder-y 3 20) 0 0 4) (move (box 6 20 4) 0 0 2))))";
    assert_eq!(bridge_along(hole, 0.05, 1.0, 0.8, Some((1.0, 0.0))), ink::claims::Status::Fails);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_oblique_slot() {
    let shape = "(def slot (max (slab-x -9 9) (- (abs (- z (+ 12 (* x (tan (deg->rad 33)))))) 0.06)))
        (def part (rotate-z (subtract (move (box 24 3 24) 0 0 12) slot) 23))";
    assert_eq!(check_bridge(shape, 0.025), ink::claims::Status::Unknown);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_thin_roof() {
    let shape = "(def walls (min (move (box 2 12 4.98) -5 0 2.49) (move (box 2 12 4.98) 5 0 2.49)))
        (def part (min walls (move (box 12 12 0.04) 0 0 5.02)))";
    assert_eq!(check_bridge(shape, 0.005), ink::claims::Status::Unknown);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_strip_between_walls() {
    let shape = "(def walls (min (move (box 2 22 8) -1.3 0 4) (move (box 2 22 8) 1.3 0 4)))
        (def part (min walls (move (box 0.4 20 0.8) 0 0 5.4) (move (box 3 1 6) 0 -10 3)))";
    assert_eq!(check_bridge(shape, 0.05), ink::claims::Status::Unknown);
    assert_eq!(bridge_along(shape, 0.05, 1.0, 0.8, Some((0.0, 1.0))), ink::claims::Status::Fails);
}

#[test]
fn unbridged_bottom_chamfer() {
    let shape = "(def part (max (move (box 12 12 6) 0 0 3) (- (abs x) (+ 5 z))))";
    assert_eq!(check_bridge(shape, 0.05), ink::claims::Status::Holds);
}

#[test]
fn unbridged_chamfer_past_angle() {
    let tiny = "(def part (max (move (box 12 12 6) 0 0 3) (- (abs x) (+ 5 (* 1.001 z)))))";
    assert_eq!(check_bridge(tiny, 0.05), ink::claims::Status::Holds);
    let steep = "(def part (max (move (box 16 12 6) 0 0 3) (- (abs x) (+ 5 (* (tan (deg->rad 49)) z)))))";
    unbridged_along_x(steep, 0.05, 1.0, 0.8);
    let deg46 = "(def part (max (move (box 16 12 6) 0 0 3) (- (abs x) (+ 5 (* (tan (deg->rad 46)) z)))))";
    unbridged_along_x(deg46, 0.01, 1.0, 0.8);
}

#[test]
fn unbridged_round_hole() {
    let shape = "(def part (subtract (move (box 10 6 10) 0 0 5) (move (cylinder-y 1.5 10) 0 0 5)))";
    assert_eq!(check_bridge(shape, 0.05), ink::claims::Status::Unknown);
}

#[test]
fn unbridged_short_shallow_slot() {
    let shape = "(def part (subtract (move (box 16 12 8) 0 0 4) (move (box 8 20 0.5) 0 0 4)))";
    assert_eq!(check_bridge(shape, 0.05), ink::claims::Status::Holds);
}

#[test]
fn unbridged_overlapping_union() {
    let shape = "(def part (min (move (box 2 12 5.1) -5 0 2.55) (move (box 2 12 5.1) 5 0 2.55) (move (box 12 12 0.8) 0 0 5.4)))";
    assert_eq!(check_bridge(shape, 0.05), ink::claims::Status::Holds);
}

#[test]
fn unbridged_flush_union() {
    let shape = "(def part (min (move (box 2 12 5) -5 0 2.5) (move (box 2 12 5) 5 0 2.5) (move (box 12 12 0.8) 0 0 5.4)))";
    assert_eq!(check_bridge(shape, 0.05), ink::claims::Status::Holds);
    assert_eq!(check_bridge(shape, 1e-5), ink::claims::Status::Holds);
    let touching = "(def part (min (move (box 2 12 5) -5 0 2.5) (move (box 2 12 5) 5 0 2.5) (move (box 12 12 1) 0 0 5.5)))";
    assert_eq!(check_bridge(touching, 0.05), ink::claims::Status::Holds);
    let gapped = "(def part (min (move (box 2 12 5) -5 0 2.5) (move (box 2 12 5) 5 0 2.5) (move (box 12 12 0.8) 0 0 5.55)))";
    unbridged_along_x(gapped, 0.05, 1.0, 0.8);
}

#[test]
fn unbridged_scaled_flush_union() {
    let part = |bottom: &str| {
        format!(
            "(def part (min (move (box 2 12 5) -5 0 2.5) (move (box 2 12 5) 5 0 2.5)
                (max (slab-x -6 6) (slab-y -6 6) (- (* 2 {bottom}) (* 2 z)) (- z 6))))"
        )
    };
    assert_eq!(check_bridge(&part("5"), 0.05), ink::claims::Status::Holds);
    assert_eq!(check_bridge(&part("5.000000000000001"), 0.05), ink::claims::Status::Holds);
    unbridged_along_x(&part("5.15"), 0.05, 1.0, 0.8);
}

#[test]
fn unbridged_hanging_fins() {
    let shape = "(def fin (max (- (* (tan (deg->rad 80)) (abs x)) (- z 2)) (- (abs y) 6) (- z 5.2)))
        (def part (min (move (box 20 12 0.8) 0 0 5.4) (move (box 2 12 6) -10 0 3) (move fin -2 0 0) (move fin 6 0 0) (move fin 9.8 0 0)))";
    assert_eq!(check_bridge(shape, 0.15), ink::claims::Status::Unknown);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_sliced_bearing() {
    let beam = "(def beam (min (move (box 2 12 5.1) -5 0 2.55) (move (box 2 12 5.1) 5 0 2.55) (move (box 12 12 0.8) 0 0 5.4)))";
    let wide_cut = format!("{beam} (def part (subtract beam (move (box 3 14 0.15) 5 0 4.999)))");
    unbridged_along_x(&wide_cut, 0.05, 1.0, 0.8);
    let micron_cut = format!("{beam} (def part (subtract beam (move (box 3 14 0.001) 5 0 4.999)))");
    assert_eq!(check_bridge(&micron_cut, 0.05), ink::claims::Status::Holds);
    assert_eq!(bridge_along(&micron_cut, 0.0003, 1.0, 0.8, Some((1.0, 0.0))), ink::claims::Status::Fails);
}

#[test]
fn unbridged_zero_seam_in_bearings() {
    let beam = "(def beam (min (move (box 2 12 5.1) -5 0 2.55) (move (box 2 12 5.1) 5 0 2.55) (move (box 12 12 0.8) 0 0 5.4)))";
    let zero_seam = format!("{beam} (def part (max beam (neg (abs (- z 4.999)))))");
    assert_eq!(check_bridge(&zero_seam, 0.05), ink::claims::Status::Holds);
    let real_gap = format!("{beam} (def part (max beam (- 0.075 (abs (- z 4.999)))))");
    unbridged_along_x(&real_gap, 0.05, 1.0, 0.8);
}

fn teardrop_hole(angle: u32) -> String {
    format!(
        "(def rc (cos (deg->rad {angle})))
        (def rs (sin (deg->rad {angle})))
        (def hz (- z 10))
        (def drop (min (- (len2 x hz) 1.5) (max (+ (* rs x) (* rc (- hz (/ 1.5 rc)))) (+ (* (neg rs) x) (* rc (- hz (/ 1.5 rc)))) (- (* 1.5 rc) hz))))
        (def part (subtract (move (box 18 6 20) 0 0 10) drop))"
    )
}

#[test]
fn unbridged_teardrop_hole() {
    assert_eq!(check_bridge(&teardrop_hole(50), 0.05), ink::claims::Status::Holds);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_teardrop_past_angle() {
    let part = teardrop_hole(35);
    assert_ne!(check_bridge(&part, 0.05), ink::claims::Status::Holds);
    unbridged_along_x(&part, 0.005, 1.0, 0.8);
}

#[test]
fn unbridged_floating_block() {
    let shape = "(def part (move (box 24 16 3) 0 0 6.5))";
    assert_eq!(check_bridge(shape, 0.5), ink::claims::Status::Unknown);
    unbridged_along_x(shape, 0.05, 1.0, 0.8);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_cone_undersides() {
    let cone = |angle: u32| format!("(def part (max (slab-z 0 12) (- (len2 x y) (+ 8 (* z (tan (deg->rad {angle})))))))");
    assert_eq!(check_bridge(&cone(40), 0.05), ink::claims::Status::Holds);
    unbridged_along_x(&cone(50), 0.005, 1.0, 0.8);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_rounded_undersides() {
    let fillet = "(def part (max (slab-z 0 12) (slab-y -4 4) (- (abs x) (+ 5 (sqrt (- 100 (square (max 0 (- 6 z)))))))))";
    assert_eq!(check_bridge(fillet, 0.05), ink::claims::Status::Holds);
    unbridged_along_x("(def part (move (sphere 15) 0 0 15))", 0.05, 1.0, 0.8);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_round_flank_witnesses() {
    for (radius, accuracy) in [(4, 0.005), (15, 0.05)] {
        let size = 2 * radius + 12;
        let z = size / 2;
        let part = format!("(def part (subtract (move (box {size} 6 {size}) 0 0 {z}) (move (cylinder-y {radius} 12) 0 0 {z})))");
        unbridged_along_x(&part, accuracy, 1.0, 0.8);
    }
}

#[test]
fn unbridged_bed_band() {
    let groove = "(def part (subtract (move (box 28 12 5) 0 0 2.5) (box 1 16 0.4)))";
    assert_eq!(check_bridge(groove, 0.05), ink::claims::Status::Holds);
    assert_eq!(check_bridge("(def part (move (box 24 12 0.125) 0 0 0.1875))", 0.005), ink::claims::Status::Unknown);
}

#[test]
fn unbridged_bed_film() {
    let part = "(def part (move (box 24 16 3) 0 0 1.501))";
    assert_eq!(check_bridge(part, 0.15), ink::claims::Status::Holds);
    unbridged_along_x(part, 0.0003, 1.0, 0.8);
}

#[test]
fn unbridged_low_ledge() {
    let part = "(def part (min (move (box 24 4 1) 0 0 0.502) (move (box 3 4 2) -10.5 0 1)))";
    assert_eq!(check_bridge(part, 0.05), ink::claims::Status::Holds);
    unbridged_along_x(part, 0.0005, 1.0, 0.8);
}

#[test]
fn unbridged_thin_plate_at_short_height() {
    let part = "(def part (move (box 24 12 0.125) 0 0 0.1875))";
    unbridged_along_x(part, 0.005, 0.1, 0.8);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_shelf_joint() {
    for (width, y, expected) in [(5.125, 4.4375, ink::claims::Status::Holds), (5.0, 4.5, ink::claims::Status::Holds), (4.875, 4.5625, ink::claims::Status::Unknown)] {
        let part = format!(
            "(def wall (move (box 40 4 30) 0 0 15))
            (def shelf (max (move (box 16 {width} 9) -10 {y} 25.5) (- (* (sin (deg->rad 50)) (- y 2)) (* (cos (deg->rad 50)) (- z 22)))))
            (def part (min wall shelf))"
        );
        assert_eq!(check_bridge(&part, 0.05), expected);
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_rectangular_bearing_edges() {
    use ink::claims::Status::Holds;
    let narrow = "(def part (min (move (box 2 10 5.125) -5 0 2.5625) (move (box 2 10 5.125) 5 0 2.5625) (move (box 12 12 1) 0 0 5.5)))";
    unbridged_along_x(narrow, 0.05, 1.0, 0.8);
    for (width, centre, roof) in [(1.0, 4.5, 10.0), (2.0, 5.015625, 12.03125)] {
        let part = format!("(def part (min (move (box {width} 12 5.125) -{centre} 0 2.5625) (move (box {width} 12 5.125) {centre} 0 2.5625) (move (box {roof} 12 1) 0 0 5.5)))");
        assert_eq!(bridge_along(&part, 0.05, 1.0, 1.0, None), Holds, "{width}");
    }
    let too_thin = "(def part (min (move (box 0.8 12 5.125) -4.4 0 2.5625) (move (box 0.8 12 5.125) 4.4 0 2.5625) (move (box 9.6 12 1) 0 0 5.5)))";
    unbridged_along_x(too_thin, 0.05, 1.0, 1.0);
}

#[test]
fn unbridged_roof_on_bridged_rib() {
    let part = "(def walls (min (move (box 2 12 5.125) -4.5 0 2.5625) (move (box 2 12 5.125) 4.5 0 2.5625)))
        (def rib (move (box 11 12 1.25) 0 0 5.625))
        (def part (min walls rib (move (box 11 12 1) 0 0 6.5)))";
    assert_eq!(check_bridge(part, 0.05), ink::claims::Status::Holds);
}

#[test]
fn unbridged_slanted_channel() {
    let part = format!("(def part {})", slanted_channel(8.0));
    unbridged_along_x(&part, 0.05, 1.0, 0.8);
    assert_eq!(bridge_along(&part, 0.2, 1.0, 0.8, Some((1.0, -1.0))), ink::claims::Status::Holds);
    assert!(bridge_holds(&part, "(unbridged-along part 0 45 1 10 0.8 1 -1)"));
}

fn slanted_channel(width: f64) -> String {
    let half = width / 2.0;
    format!("(subtract (move (box 34 34 8) 0 0 4) (max (- (abs (* 0.7071067811865476 (- y x))) {half}) (- (abs (* 0.7071067811865476 (+ x y))) 10) (- z 4)))")
}

fn closed_channels(width: f64, at: &[f64]) -> String {
    let half = width / 2.0;
    let air: String = at.iter().map(|x| format!(" (max (- (abs (- x {x})) {half}) (- (abs y) 10) (- z 4))")).collect();
    format!("(subtract (move (box 34 34 8) 0 0 4) (min{air}))")
}

fn bridge_holds(part: &str, check: &str) -> bool {
    bridge_claim(part, 0.05, check) == ink::claims::Status::Holds
}

/// Every run reads each kind of turned case at every other angle it is turned to: kind k at the angles whose place in
/// the list has k's parity, so each angle is read by half the kinds, and at 17°, 30°, 45° and 63° each kind is read
/// once short of the diagonal and once at or past it. Every oblique direction takes one path through the bridge check
/// (only x and y have their own); the slow set reads the other half, so every pair is still read.
fn every_run(kind: usize, angle: usize) -> bool {
    (kind + angle).is_multiple_of(2)
}

fn slanted_bearings(turned_to: impl Fn(usize, usize) -> bool, unturned: bool) {
    use ink::claims::Status::Holds;
    if unturned {
        assert_eq!(check_bridge(&format!("(def part {})", slanted_channel(2.0)), 0.05), Holds);
    }
    for (i, angle) in [17.0f64, 30.0, 45.0, 63.0].into_iter().enumerate() {
        let turned = |shape: String| format!("(def part (rotate-z {shape} {angle}))");
        if turned_to(0, i) {
            assert_eq!(check_bridge(&turned(closed_channels(2.0, &[0.0])), 0.05), Holds, "{angle}");
        }
        let (c, s) = (angle.to_radians().cos(), angle.to_radians().sin());
        let across = format!("(unbridged-along part 0 45 1 10 0.8 {c} {s})");
        if turned_to(1, i) {
            assert!(bridge_holds(&turned(closed_channels(8.0, &[0.0])), &across), "{angle}");
        }
        if turned_to(2, i) {
            assert!(bridge_holds(&turned(closed_channels(2.0, &[0.0, 5.0])), "(unbridged part 0 45 1 10 0.8)"), "{angle}");
        }
    }
}

#[test]
fn unbridged_slanted_bearings() {
    slanted_bearings(every_run, true);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_slanted_bearings_at_every_angle() {
    slanted_bearings(|k, a| !every_run(k, a), false);
}

fn turned_everyday(kind: usize, angle: usize, cardinal: bool) -> bool {
    cardinal || every_run(kind, angle)
}

fn turned_along_its_turn(turned_to: impl Fn(usize, usize, bool) -> bool, unturned: bool) {
    let slot = "(subtract (move (box 16 12 8) 0 0 4) (move (box 8 20 5) 0 0 2.5))";
    let boxes = "(min (move (box 2 12 5.125) -5 0 2.5625) (move (box 2 12 5.125) 5 0 2.5625) (move (box 12 12 1) 0 0 5.5))";
    for (i, angle) in [0.0f64, 15.0, 30.0, 45.0, 67.3, 90.0, 135.0, 200.0, -30.0].into_iter().enumerate() {
        let cardinal = angle == 0.0 || angle == 90.0;
        let along = format!("(unbridged-along part 0 45 1 10 0.8 (nth (sin-cos-deg {angle}) 1) (nth (sin-cos-deg {angle}) 0))");
        for (k, shape) in [slot, boxes, "(subtract (move (box 16 12 8) 0 0 4) (move (box 8.7 20 5) 0 0 2.5))"].into_iter().enumerate() {
            if turned_to(k, i, cardinal) {
                assert!(bridge_holds(&format!("(def part (rotate-z {shape} {angle}))"), &along), "{angle} {shape}");
            }
        }
        if turned_to(3, i, cardinal) {
            assert!(bridge_holds(&format!("(def part (move (rotate-z {slot} {angle}) 3.3 -1.7 0))"), &along), "{angle}");
        }
    }
    for (i, angle) in [17.0f64, 30.0, 45.0, 67.3].into_iter().enumerate() {
        let (c, s) = (angle.to_radians().cos(), angle.to_radians().sin());
        let along = format!("(unbridged-along part 0 45 1 10 0.8 {c} {s})");
        for (k, shape) in [slot, boxes].into_iter().enumerate() {
            if turned_to(k, i, false) {
                assert_eq!(bridge_claim(&format!("(def part (rotate-z {shape} {angle}))"), 0.05, &along), ink::claims::Status::Holds, "{angle} {shape}");
            }
        }
    }
    if !unturned {
        return;
    }
    for shape in [
        "(min (max (- (abs (- (* 10 x) y)) 60) (- (abs (- (+ x (* 10 y)) 62)) 18) (slab-z 0 5.125)) (max (- (abs (- (* 10 x) y)) 60) (- (abs (- (+ x (* 10 y)) -62)) 18) (slab-z 0 5.125)) (max (- (- (* 10 x) y) 60) (- (- y (* 10 x)) 60) (- (abs (+ x (* 10 y))) 80) (slab-z 5 6)))",
        "(subtract (max (- (abs (- (* 10 x) y)) 60) (- (abs (+ x (* 10 y))) 80) (slab-z 0 6)) (max (- (abs (+ x (* 10 y))) 44) (slab-z -1 5)))",
    ] {
        assert_eq!(bridge_claim(&format!("(def part {shape})"), 0.05, "(unbridged-along part 0 45 1 10 0.8 1 10)"), ink::claims::Status::Holds, "{shape}");
    }
}

#[test]
fn unbridged_turned_along_its_turn() {
    turned_along_its_turn(turned_everyday, true);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_turned_along_its_turn_at_every_angle() {
    turned_along_its_turn(|k, a, c| !turned_everyday(k, a, c), false);
}

fn slanted_never_holds(turned_to: impl Fn(usize, usize) -> bool, unturned: bool) {
    let along = |dx: f64, dy: f64| format!("(unbridged-along part 0 45 1 10 0.8 {dx} {dy})");
    let every = "(unbridged part 0 45 1 10 0.8)".to_string();
    let slot = "(subtract (move (box 16 12 8) 0 0 4) (move (box 8 20 5) 0 0 2.5))";
    let wall = |w: f64, l: f64, x: f64| format!("(move (box {w} {l} 5.125) {x} 0 2.5625)");
    let roof = "(move (box 12 12 1) 0 0 5.5)";
    let mut cases = vec![];
    if unturned {
        cases.extend([
            (slanted_channel(12.0), along(1.0, -1.0)),
            (slanted_channel(10.2), along(1.0, -1.0)),
            (slanted_channel(8.0), along(1.0, 0.0)),
            (slanted_channel(8.0), every.clone()),
            (slanted_channel(4.0), along(1.0, 1.0)),
            (format!("(subtract {} (move (rotate-z (box 0.6 0.6 5) 45) 3 3 6.5))", slanted_channel(2.0)), every.clone()),
            (
                "(min (subtract (move (box 34 34 4) 0 0 2) (max (- (abs (* 0.7071067811865476 (- y x))) 1) (- (abs (* 0.7071067811865476 (+ x y))) 10))) (move (box 34 34 3) 0 0 5.6))"
                    .to_string(),
                every.clone(),
            ),
        ]);
    }
    for (i, angle) in [17.0f64, 30.0, 45.0, 63.0].into_iter().enumerate() {
        let (c, s) = (angle.to_radians().cos(), angle.to_radians().sin());
        let turned = |shape: &str| format!("(rotate-z {shape} {angle})");
        let exact = |a: f64, across: bool| match across {
            false => format!("(unbridged-along part 0 45 1 10 0.8 (nth (sin-cos-deg {a}) 1) (nth (sin-cos-deg {a}) 0))"),
            true => format!("(unbridged-along part 0 45 1 10 0.8 (neg (nth (sin-cos-deg {a}) 0)) (nth (sin-cos-deg {a}) 1))"),
        };
        let walls = format!("{} {}", wall(2.0, 12.0, -5.0), wall(2.0, 12.0, 5.0));
        let kinds = [
            (turned(&closed_channels(12.0, &[0.0])), along(c, s)),
            (turned(&closed_channels(8.0, &[0.0])), along(-s, c)),
            (turned(slot), every.clone()),
            (turned(slot), along(-s, c)),
            (turned("(min (move (box 2 12 4.85) -5 0 2.425) (move (box 2 12 4.85) 5 0 2.425) (move (box 12 12 0.12) 0 0 5.06))"), along(c, s)),
            (turned(&format!("(min {} {} {roof})", wall(2.0, 10.0, -5.0), wall(2.0, 10.0, 5.0))), along(c, s)),
            (turned(&format!("(subtract (min {} {} {roof}) (move (box 3 14 0.15) 5 0 5.0))", wall(2.0, 12.0, -5.0), wall(2.0, 12.0, 5.0))), along(c, s)),
            (turned(&format!("(min {} (move (box 16 12 1) 2 0 5.5))", wall(2.0, 12.0, -5.0))), along(c, s)),
            (turned("(move (box 24 16 3) 0 0 6.5)"), along(c, s)),
            (turned("(subtract (move (box 24 2 24) 0 0 12) (max (slab-x -9 9) (- (abs (- z (+ 12 (* x (tan (deg->rad 40)))))) 0.25)))"), every.clone()),
            (turned("(subtract (move (box 16 12 8) 0 0 4) (move (box 10.2 20 5) 0 0 2.5))"), exact(angle, false)),
            (turned(slot), exact(angle, true)),
            (turned(slot), exact(angle + 1.0, false)),
            (turned(&format!("(min {walls} (move (box 12 12.3 1) 0 0 5.5))")), exact(angle, false)),
            (turned(&format!("(min {} (move {} 0 0.3 0) {roof})", wall(2.0, 12.0, -5.0), wall(2.0, 12.0, 5.0))), exact(angle, false)),
            (format!("(min {} (rotate-z {roof} {}))", turned(&format!("(min {walls})")), angle + 2.0), exact(angle, false)),
            (turned(&format!("(min {} {roof})", wall(2.0, 12.0, -5.0))), exact(angle, false)),
            (turned(&format!("(min {walls} {roof})")), exact(angle, true)),
            (turned(&format!("(subtract {slot} (move (box 0.6 0.6 5) 0 5.8 6.5))")), exact(angle, false)),
        ];
        cases.extend(kinds.into_iter().enumerate().filter(|(k, _)| turned_to(*k, i)).map(|(_, case)| case));
    }
    for (shape, check) in &cases {
        let part = format!("(def part {shape})");
        assert!(!bridge_holds(&part, check), "{part} {check}");
    }
    if unturned {
        for width in [10.2, 12.0] {
            assert_eq!(bridge_along(&format!("(def part {})", slanted_channel(width)), 0.05, 1.0, 0.8, Some((1.0, -1.0))), ink::claims::Status::Fails, "{width}");
        }
    }
}

/// Keep the 45° walls / 47° roof mismatch everyday: it is the only roof-misalignment case on the
/// diagonal where sine and cosine of the bearing turn are equal.
fn never_holds_everyday(kind: usize, angle: usize) -> bool {
    (kind == 15 && angle == 2) || every_run(kind, angle)
}

#[test]
fn unbridged_slanted_never_holds_past_tolerance() {
    slanted_never_holds(never_holds_everyday, true);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: owed for a change to the bridge check (std's unbridged) or to the bounds it reads")]
fn unbridged_slanted_never_holds_past_tolerance_at_every_angle() {
    slanted_never_holds(|k, a| !never_holds_everyday(k, a), false);
}

#[test]
fn unbridged_along_does_not_pass_by_an_unasked_axis() {
    use ink::claims::Status::{Fails, Holds};
    let part = "(def part (min (move (box 2 12 5.125) -5 0 2.5625) (move (box 2 12 5.125) 5 0 2.5625) (move (box 12 12 1) 0 0 5.5)))";
    assert_eq!(bridge_along(part, 0.05, 1.0, 0.8, Some((1.0, 0.0))), Holds);
    assert_eq!(bridge_along(part, 0.05, 1.0, 0.8, Some((0.0, 1.0))), Fails);
    assert_ne!(bridge_along(part, 0.05, 1.0, 0.8, Some((1.0, 1.0))), Holds);
}

#[test]
fn a_polygon_built_within_its_allowance_carries_it() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let d = doc("(def slot (max (polygon (vec (vec 0 0 0) (vec 100 0 1) (vec 100 40 0) (vec 0 40 1))) (- (abs z) 1)))
        (require near-edge (subset (probe 50 39.9999999 0) slot))
        (require fits-barely (subset (move (box 40 39.9999999 1) 50 20 0) slot) (accuracy 2e-6))
        (require fits (subset (move (box 40 39.9999999 1) 50 20 0) slot))
        (require clear-out (subset (probe 50 41 0) slot))");
    let width = 100.0 * 1e-9 * (100f64.powi(2) + 40f64.powi(2)).sqrt();
    assert!(d.allowances.len() == 1 && (d.allowances[0].1 - width).abs() < 1e-12 * width, "{:?}", d.allowances);
    let mut v = default_view(d);
    let result = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let held: Vec<(Status, bool)> = result.asserts.iter().map(|a| (a.check.status, a.check.accuracy.is_some())).collect();
    assert_eq!(
        held,
        [(Status::Unknown, false), (Status::Unknown, false), (Status::Holds, true), (Status::Fails, true)],
        "{:?}",
        result.asserts.iter().map(|a| &a.check).collect::<Vec<_>>()
    );
    let why = format!("{:?}", result.asserts[0].check.evidence);
    assert!(why.contains("built within an allowance") && !why.contains("from its own measure"), "{why}");
}

#[test]
fn drafted_and_rounded_polygons_settle_range_touches_and_overlaps_soundly() {
    use ink::claims::{ClaimOptions, Status, run_asserts};
    let d = doc(r#"
        (def w (polygon (vec (vec -2 0) (vec 2 0) (vec 1.5 4) (vec -1.5 4)) 1 0 10))
        (def wc (max w (slab-z 0 10)))
        (def y5 (* -5 (tan (/ pi 180))))
        (def d-touch-z0 (move (box 1 1 2) 0 2 -1))
        (def d-touch-side (move (box 1 2 0.01) 0 (- y5 1) 5))
        (def d-over (move (box 2 2 2) 0 2 5))
        (def d-far (move (box 2 2 2) 20 20 5))
        (def d-barely-over (move (box 2 2 0.01) 0 (- y5 0.9999999) 5))

        (require drafted-slope-holds (range (diff w z) -1 -0.0087 (max (- (abs w) 0.02) (slab-z 1 9))))
        (require drafted-slope-fails (range (diff w z) 0.01 1 (max (- (abs w) 0.02) (slab-z 1 9))))
        (require drafted-touches-z0 (touches wc d-touch-z0))
        (require drafted-touches-side (touches wc d-touch-side))
        (require drafted-touches-apart (touches wc d-far))
        (require drafted-touches-overlaps (touches wc d-over))
        (require drafted-overlaps-holds (overlaps wc d-over))
        (require drafted-overlaps-fails (overlaps wc d-far))
        (require drafted-overlaps-straddles (overlaps wc d-barely-over))

        (def slot (max (polygon (vec (vec 0 0 0) (vec 100 0 1) (vec 100 40 0) (vec 0 40 1))) (- (abs z) 5)))
        (def r-touch-arc (move (box 10 10 4) 125 20 0))
        (def r-over-arc (move (box 10 10 4) 124 20 0))
        (def r-barely-over-arc (move (box 10 10 4) 124.9999999 20 0))
        (def r-clear-arc (move (box 10 10 4) 126 20 0))

        (require rounded-range-holds (range (diff slot z) -1.1 1.1 (max (- (abs slot) 0.02) (slab-z -4 4))))
        (require rounded-range-fails (range (diff slot z) 0.5 1.5 (max (- (abs slot) 0.02) (slab-z -4 4))))
        (require rounded-touches-arc (touches slot r-touch-arc))
        (require rounded-touches-tight-straddles (touches slot r-touch-arc) (accuracy 1e-7))
        (require rounded-touches-apart (touches slot r-clear-arc))
        (require rounded-touches-overlaps (touches slot r-over-arc))
        (require rounded-overlaps-holds (overlaps slot r-over-arc))
        (require rounded-overlaps-fails (overlaps slot r-clear-arc))
        (require rounded-overlaps-straddles (overlaps slot r-barely-over-arc))
    "#);
    assert!(!d.allowances.is_empty(), "expected polygon allowances to be present");
    let mut v = default_view(d);
    let result = run_asserts(&mut v, None, false, ClaimOptions::default()).unwrap();
    let got: Vec<(&str, Status)> = result.asserts.iter().map(|a| (a.name.as_str(), a.check.status)).collect();
    assert_eq!(
        got,
        vec![
            ("drafted-slope-holds", Status::Holds),
            ("drafted-slope-fails", Status::Fails),
            ("drafted-touches-z0", Status::Holds),
            ("drafted-touches-side", Status::Holds),
            ("drafted-touches-apart", Status::Fails),
            ("drafted-touches-overlaps", Status::Fails),
            ("drafted-overlaps-holds", Status::Holds),
            ("drafted-overlaps-fails", Status::Fails),
            ("drafted-overlaps-straddles", Status::Unknown),
            ("rounded-range-holds", Status::Holds),
            ("rounded-range-fails", Status::Fails),
            ("rounded-touches-arc", Status::Holds),
            ("rounded-touches-tight-straddles", Status::Unknown),
            ("rounded-touches-apart", Status::Fails),
            ("rounded-touches-overlaps", Status::Fails),
            ("rounded-overlaps-holds", Status::Holds),
            ("rounded-overlaps-fails", Status::Fails),
            ("rounded-overlaps-straddles", Status::Unknown),
        ],
        "{:?}",
        result.asserts.iter().map(|a| (&a.name, &a.check)).collect::<Vec<_>>()
    );
}

#[test]
fn unbridged_bounds_are_only_read_by_empty() {
    for (source, message) in [
        ("(require forged (empty (print-overhang (box 1 1 1) 0 1 1)))", "unknown function 'print-overhang'"),
        ("(require forged (empty (print-bridge (box 1 1 1) 0 1 1 10 0.8 (vec (vec 1 0)) 1)))", "unknown function 'print-bridge'"),
        ("(body false-solid (shape (unbridged (box 10 10 10) 0 45 1 10 0.8)))", "got a region bounded for empty"),
    ] {
        let model = format!("(import \"std\") {source}");
        let error = ink::load_str(&model, "test", Path::new(ROOT)).err().expect("invalid use of bridge region");
        assert!(error.message.contains(message), "{source}: {error:?}");
    }
}

#[test]
fn unbridged_tolerance_stackup_thresholds() {
    use ink::claims::{
        Held,
        Status::{Fails, Holds},
    };
    let on_bed = bridge_check("(def part (move (box 10 10 2) 0 0 1))", 0.05, "(overhangs part 0 45 1)");
    assert_eq!(on_bed.status, Holds);
    assert_eq!(on_bed.held, Some(Held::Outright));
    let extruded = bridge_check("(def part (extrude-z (rect-2d 12 12) 0 2))", 0.05, "(overhangs part 0 45 1)");
    assert_eq!(extruded.status, Holds);
    assert_eq!(extruded.held, Some(Held::Outright));
    let bed_bridge = bridge_check("(def part (move (box 10 10 2) 0 0 1))", 0.05, "(unbridged part 0 45 1 10 0.8)");
    assert_eq!(bed_bridge.status, Holds);
    assert_eq!(bed_bridge.held, Some(Held::Outright));

    let stacked = |gap: f64| format!("(def part (min (move (box 10 10 2) 0 0 1) (move (box 10 10 1) 0 0 {})))", 2.5 + gap);
    let c_gap = bridge_check(&stacked(0.02), 0.05, "(overhangs part 0 45 1)");
    assert_eq!(c_gap.status, Holds);
    assert!(matches!(c_gap.held, Some(Held::ToAccuracy { .. })), "{:?}", c_gap.held);
    assert_eq!(bridge_claim(&stacked(0.15), 0.05, "(overhangs part 0 45 1)"), Fails);
    assert_eq!(bridge_claim(&stacked(0.002), 0.0005, "(overhangs part 0 45 1)"), Fails);

    let span_tunnel = |w: f64| format!("(def part (subtract (move (box {} 12 8) 0 0 4) (move (box {w} 20 5) 0 0 2.5)))", w + 8.0);
    let c_span = bridge_check(&span_tunnel(10.02), 0.05, "(unbridged-along part 0 45 1 10 0.8 1 0)");
    assert_eq!(c_span.status, Holds);
    assert!(matches!(c_span.held, Some(Held::ToAccuracy { .. })), "{:?}", c_span.held);
    assert_eq!(bridge_along(&span_tunnel(10.15), 0.05, 1.0, 0.8, Some((1.0, 0.0))), Fails);
    assert_eq!(bridge_along(&span_tunnel(10.02), 0.005, 1.0, 0.8, Some((1.0, 0.0))), Fails);
}

#[test]
fn printability_bed_subset_ranged_and_height_validation() {
    use ink::claims::{
        Evidence, Held,
        Status::{Fails, Holds, Unknown},
    };
    for expr in [
        "(require bad (empty (overhangs (box 4 4 2) (* 100 x) 45 1)))",
        "(require bad (empty (overhangs (box 4 4 2) (max 0 (- 1.5 (* 30 (max 0 (- (abs x) 0.02))))) 45 1)))",
        "(require bad (empty (unbridged (box 4 4 2) (+ y z) 45 1 10 0.8)))",
        "(require bad (empty (unbridged-along (box 4 4 2) x 45 1 10 0.8 1 0)))",
    ] {
        let model = format!("(import \"std\") {expr}");
        let err = ink::load_str(&model, "test", Path::new(ROOT)).err().expect("spatial z0 must be rejected");
        assert!(err.message.contains("bed height must not depend on position"), "{expr}: {err:?}");
    }
    {
        let r = check_doc(
            "(def z-bed (ranged 0.8 1.2))
             (def blk (move (box 6 6 2) 0 0 2))
             (require bed-ranged-ok (empty (overhangs (move (box 6 6 4) 0 0 2.5) z-bed 45 1)))
             (require bed-ranged-fail (empty (overhangs blk z-bed 45 1)))
             (require bed-t-ok (empty (overhangs (move (box 6 6 4) 0 0 (+ 2 (* 1mm/s t))) (* 1mm/s t) 45 1)))",
        );
        assert_eq!(r.asserts[0].check.status, Holds);
        assert_eq!(r.asserts[1].check.status, Fails);
        assert_eq!(r.asserts[2].check.status, Holds);
    }

    {
        let r = check_doc(
            "(def floater (move (box 4 4 1) 0 0 5))
             (require zero-target (subset (overhangs floater 0 45 1) 0))
             (require all-space (subset (overhangs floater 0 45 1) -1))
             (require self-target (subset (overhangs floater 0 45 1) floater))",
        );
        assert_eq!(r.asserts[0].check.status, Fails, "{:?}", r.asserts[0].check);
        assert_eq!(r.asserts[1].check.status, Holds, "{:?}", r.asserts[1].check);
        assert_eq!(r.asserts[1].check.held, Some(Held::Outright));
        assert_eq!(r.asserts[2].check.status, Holds, "{:?}", r.asserts[2].check);
        assert_eq!(r.asserts[2].check.held, Some(Held::Outright));
    }

    {
        let r = check_doc(
            "(def max-span (ranged 7 10))
             (def tunnel (subtract (move (box 16 12 8) 0 0 4) (move (box 8 20 5) 0 0 2.5)))
             (require span-range-fails (empty (unbridged-along tunnel 0 45 1 max-span 0.8 1 0)))",
        );
        assert_eq!(r.asserts[0].check.status, Fails, "{:?}", r.asserts[0].check);
    }

    for h_expr in ["0.05", "0.02"] {
        let r = check_doc(&format!("(require too-short (empty (overhangs (move (box 6 6 2) 0 0 1) 0 45 {h_expr})) (accuracy 0.05))"));
        assert_eq!(r.asserts[0].check.status, Unknown, "h={h_expr}: {:?}", r.asserts[0].check);
        match &r.asserts[0].check.evidence {
            Evidence::NotCovered(why) => assert!(why.contains("lookdown height h") && why.contains("accuracy"), "{why}"),
            other => panic!("expected Evidence::NotCovered for h={h_expr}, got {other:?}"),
        }
    }
    let r = check_doc("(require spatial-h (empty (overhangs (move (box 6 6 2) 0 0 1) 0 45 (+ 1 z))) (accuracy 0.05))");
    assert_eq!(r.asserts[0].check.status, Holds, "{:?}", r.asserts[0].check);
    let r = check_doc(
        "(def p (ranged -1 1))
             (require ranged-h (empty (overhangs (move (box 6 6 2) 0 0 1) 0 45 (- (+ 1.5 (* p p)) (* 2 p)))) (accuracy 0.05))",
    );
    assert_eq!(r.asserts[0].check.status, Holds, "{:?}", r.asserts[0].check);
    let r = check_doc(
        "(def h (ranged 0.02 1))
             (require below-bed-short-h (empty (overhangs (move (box 6 6 2) 0 0 -2) 0 45 h)) (accuracy 0.05))",
    );
    assert_eq!(r.asserts[0].check.status, Unknown, "{:?}", r.asserts[0].check);
}

#[test]
fn unbridged_micron_scale_invariance() {
    use ink::claims::Status::{Fails, Holds};
    let good = "(def part (subtract (move (box 12um 10um 6um) 0 0 3um) (move (box 8um 16um 4um) 0 0 2um)))";
    assert_eq!(bridge_claim(good, 0.0002, "(unbridged part 0 45 2um 10um 1um)"), Holds);
    let wide = "(def part (subtract (move (box 15um 10um 6um) 0 0 3um) (move (box 11um 16um 4um) 0 0 2um)))";
    assert_eq!(bridge_claim(wide, 0.0002, "(unbridged-along part 0 45 2um 10um 1um 1 0)"), Fails);
    let gapped = "(def part (min (move (box 10um 10um 3um) 0 0 1.5um) (move (box 10um 10um 2um) 0 0 4.6um)))";
    assert_eq!(bridge_claim(gapped, 0.0002, "(overhangs part 0 45 2um)"), Fails);
}
