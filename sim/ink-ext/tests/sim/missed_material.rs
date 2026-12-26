use super::*;
use ink_ext as ink;

#[test]
fn material_the_samples_miss_beside_a_part_is_not_settled_and_a_plain_part_is() {
    let part = |extra: &str| {
        format!(
            "(def bar (box 10 4 4))
(def posts (min (move (box 1 1 1.4) -4.5 0 2.6) (move (box 1 1 1.4) 4.5 0 2.6)))
(def body (min bar posts {extra}))
(study s (shape body) (elastic (E 10000MPa) (nu 0) (density 1000kg/m3)) (fix wall (+ x 4.5)) (load pull (force 10N 0 0) (region (- x 4.5))) (res 1))
(require stiff (max-displacement s < 1))"
        )
    };
    for web in ["(move (box 10 1 0.001) 0 0 3.2)", "(move (box 10 4 0.005) 0 0 3.2)", "(sqrt (max 0 (move (box 9 0.02 0.02) 0 0 3.25)))"] {
        let c = checks(&part(web)).remove(0).1;
        assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "{web}: {c:?}");
    }
    let c = checks(&part("")).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Holds, "{c:?}");
}

/// A hole whose cutter is as tall as its plate (or a slit ending flush with a face) has `f == 0`
/// across its mouth with air on both sides. It settles to the same answer as an overshooting
/// cutter, while an under-tall cutter that leaves a real thin skin (e.g. 0.005 mm or 0.0005 mm)
/// stays refused.
#[test]
fn a_hole_or_slit_cut_flush_with_its_face_settles_while_an_undertall_skin_is_refused() {
    let plate = |cutter: f64| {
        format!(
            "(def plate (max (box 40 20 6) (neg (move (cylinder-z 4 {cutter}) 8 0 0))))
(study s (shape plate) (elastic (E 68900MPa) (nu 0.33)) (fix wall (+ x 19)) (load tip (force 0 0 -100N) (region (- 19 x))) (res 1))
(require stiff (max-displacement s < 1))"
        )
    };
    let flush = checks(&plate(6.0)).remove(0).1;
    let over = checks(&plate(10.0)).remove(0).1;
    assert_eq!(flush.status, ink::claims::Status::Holds, "flush hole must settle: {flush:?}");
    assert_eq!(over.status, ink::claims::Status::Holds, "overshoot hole must settle: {over:?}");
    // Adversarial: under-tall cutters leaving 0.005 mm or 0.0005 mm real skins must NOT settle.
    for cutter in [5.99, 5.999] {
        let thin = checks(&plate(cutter)).remove(0).1;
        assert_eq!(thin.status, ink::claims::Status::Unknown, "under-tall cutter {cutter} must stay refused: {thin:?}");
    }

    // Flush slits on 0.25 mm cells (both exact dyadic and decimal-shifted by 0.09) settle
    // without reporting missed material in the mouth, while a 0.005 mm skin across the mouth stays refused.
    let slit_dyadic = "(def p (subtract (box 6 4 4) (move (box 0.4 8 3.75) 0 0 0.125)))
(study s (shape p) (elastic (E 68900MPa) (nu 0.33)) (fix wall (+ x 2)) (load tip (force 0 0 -10N) (region (- 2 x))) (res 0.25))
(require stiff (max-displacement s < 1))";
    let c = checks(slit_dyadic).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Holds, "dyadic flush slit must settle: {c:?}");

    let slit_shifted = "(def p (move (subtract (move (box 6 4 4) 3 0 0) (move (box 0.4 8 3.9) 2.1 0 0.05)) 0 0 0.09))
(study s (shape p) (elastic (E 68900MPa) (nu 0.33)) (fix wall (- x 1)) (load tip (force 0 0 -1N) (region (- 5 x))) (res 0.25))";
    // As binary inputs, 1.95 + 0.05 falls short of 2 by exactly 3 * 2^-56.
    // Keep the actual film as a negative control and construct the flush offset
    // by exact subtraction so both faces meet in the shared shifted coordinate.
    let film = solve(slit_shifted, "s", 0.25);
    assert!(film.report.incomplete.iter().any(|e| e.reason(&film.report).contains("samples missed")), "sub-ulp film went unreported");
    let flush = slit_shifted.replace("0 0.05)", "0 (- 2 1.95))");
    let sol = solve(&flush, "s", 0.25);
    assert!(sol.report.incomplete.is_empty(), "shifted flush slit must not report missed material: {:?}", sol.report.incomplete);

    // Adversarial: 0.005 mm skin left at the slit's mouth (3.895 instead of 3.9) must still be flagged.
    let slit_skin = "(def p (move (subtract (move (box 6 4 4) 3 0 0) (move (box 0.4 8 3.895) 2.1 0 0.0475)) 0 0 0.09))
(study s (shape p) (elastic (E 68900MPa) (nu 0.33)) (fix wall (- x 1)) (load tip (force 0 0 -1N) (region (- 5 x))) (res 0.25))";
    let sol_skin = solve(slit_skin, "s", 0.25);
    assert!(
        sol_skin.report.incomplete.iter().any(|e| e.reason(&sol_skin.report).contains("samples missed")) || sol_skin.report.thin_left.is_some(),
        "real 0.005 mm skin at slit mouth must still be caught: incomplete={:?}, thin_left={:?}",
        sol_skin.report.incomplete,
        sol_skin.report.thin_left,
    );
}

#[test]
fn material_the_samples_miss_beside_a_face_they_see_is_not_settled_however_near() {
    let beam = |extra: &str| {
        let rods = |zs: &[f64]| {
            let r: Vec<String> = zs.iter().flat_map(|z| (1..8).map(move |k| format!("(sqrt (max 0 (move (box 20.4 0.03 0.03) 9.7 {} {z})))", 0.25 * k as f64))).collect();
            format!("(min {})", r.join(" "))
        };
        let extra = match extra {
            "rows" => rods(&[-0.25, -0.5, -0.75, -1.0]),
            "near" => rods(&[-0.0775]),
            "web" => "(sqrt (max 0 (move (box 19 0.02 0.8) 9.5 1 -0.4)))".to_string(),
            _ => String::new(),
        };
        format!(
            "(def block (move (box 4 2 4.5) -2 1 0.25))
(def beam (move (box 20 2 0.5) 10 1 0.25))
(def tab (move (box 0.5 2 1.6) 19.75 1 -0.3))
(study s (shape (min block beam tab {extra})) (elastic (E 200000MPa) (nu 0.3)) (fix root (- x -3.99)) (load tip (force 0 0 -0.01N) (region (- 19.9 x))) (res 0.25))
(require stiff (max-displacement s < 0.005))"
        )
    };
    for extra in ["rows", "near", "web"] {
        let c = checks(&beam(extra)).remove(0).1;
        assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "{extra}: {c:?}");
    }
    let c = checks(&beam("")).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Fails, "{c:?}");
    let s = 0.0625_f64;
    let rods_above: Vec<String> = (1..8).map(|k| format!("(sqrt (max 0 (move (box 20.4 0.03 0.03) 9.7 {} {})))", 0.25 * k as f64, 0.4 * s)).collect();
    let thin_plate = format!(
        "(def block (move (box 4 2 4.5) -2 1 0.25))
(def plate (move (box 20 2 {}) 10 1 {}))
(def tab (move (box 0.5 2 1.6) 19.75 1 0.25))
(study s (shape (min block plate tab (min {}))) (elastic (E 200000MPa) (nu 0.3)) (fix root (- x -3.99)) (load tip (force 0 0 0.01N) (region (- 19.9 x))) (res 0.25))
(require stiff (max-displacement s < 1))",
        0.8 * s,
        -0.45 * s,
        rods_above.join(" ")
    );
    let c = checks(&thin_plate).remove(0).1;
    assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "thin plate: {c:?}");
}

#[test]
fn a_foil_the_cells_drop_as_slivers_is_not_settled_and_a_faces_own_skin_is() {
    let beam = |foil: &str| {
        let foils: Vec<String> = [-0.25, -0.5, -0.75, -1.0].iter().map(|z| format!("(move (box 20.4 1.8 {foil}) 9.7 1 {z})")).collect();
        let extra = if foil.is_empty() { String::new() } else { format!("(min {})", foils.join(" ")) };
        format!(
            "(def block (move (box 4 2 4.5) -2 1 0.25))
(def beam (move (box 20 2 0.5) 10 1 0.25))
(def tab (move (box 0.5 2 1.6) 19.75 1 -0.3))
(study s (shape (min block beam tab {extra})) (elastic (E 200000MPa) (nu 0.3)) (fix root (- x -3.99)) (load tip (force 0 0 0.01N) (region (- 19.9 x))) (res 0.25))
(require stiff (max-displacement s < 0.005))"
        )
    };
    for foil in ["0.002", "0.001"] {
        let c = checks(&beam(foil)).remove(0).1;
        assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("drops as a sliver"), "{foil}: {c:?}");
    }
    let c = checks(&beam("")).remove(0).1;
    assert_eq!(c.status, ink::claims::Status::Fails, "{c:?}");
    for fix in ["(fix wall (- x 1.5))", "(fix top (- z 0.9))"] {
        let src = format!(
            "(def bar (max (- (abs (- x 10)) 10) (- (abs y) 1) (- z 1.0001) (- -1 z)))
(study s (shape bar) (elastic (E 1000MPa) (nu 0)) {fix} (load tip (pressure -10MPa) (region (- 19.999 x))) (res 0.5))
(require stiff (max-displacement s < 1))"
        );
        let r = solve(&src, "s", 0.5).report;
        let sheet = 20.0 * 2.0 * 1e-4;
        assert!(
            ((r.volume - 80.0) / sheet - 1.0).abs() < 1e-6 && r.sliver_volume < 1e-6 * sheet && r.incomplete.is_empty(),
            "{fix}: {} mm^3 total with {} mm^3 dropped, {:?}",
            r.volume,
            r.sliver_volume,
            r.incomplete.iter().map(|e| e.reason(&r)).collect::<Vec<_>>()
        );
        if fix.contains("wall") {
            let c = checks(&src).remove(0).1;
            assert_eq!(c.status, ink::claims::Status::Holds, "{c:?}");
        }
    }
}

fn fork(long: f64, tie: Option<(f64, f64, f64, Option<f64>)>, dy: f64, tilt: f64) -> String {
    let turned = |f: String| if tilt == 0.0 { f } else { format!("(rotate-z {f} {tilt})") };
    let tie = tie.map(|(over, thick, z, reach)| {
        let (lo, hi) = (reach.map_or(-0.225, |r| 0.125 - r) + dy, 0.225 + dy);
        format!("(move (box {over} {} {thick}) {} {} {z})", hi - lo, long - 0.5 * over, 0.5 * (lo + hi))
    });
    slotted(long, 0.25, tie.as_deref(), dy, &turned)
}

fn slotted(long: f64, slot: f64, tie: Option<&str>, dy: f64, turned: &dyn Fn(String) -> String) -> String {
    let (tied, with) = tie.map_or((String::new(), ""), |t| (format!("(def tie {t})\n"), " tie"));
    format!(
        "(def root (move (box 4 {} 2) -2 {dy} 0))
(def a (move (box {long} 4 2) {mid} {} 0))
(def b (move (box {long} 4 2) {mid} {} 0))
{tied}(study s (shape {}) (elastic (E 200000MPa) (nu 0.3)) (fix wall {}) (load tip (force 0 1N 0) (region {})) (res 1))",
        8.0 + slot,
        2.0 + 0.5 * slot + dy,
        -2.0 - 0.5 * slot + dy,
        turned(format!("(min root a b{with})")),
        turned("(- x -3.5)".into()),
        turned(format!("(max (- {} x) (- {dy} y))", long - 0.5)),
        mid = 0.5 * long,
    )
}

fn said(src: &str) -> (f64, Vec<String>) {
    let sol = solve(src, "s", 1.0);
    (sol.max_nodal().unwrap().value, sol.report.incomplete.iter().map(|e| e.reason(&sol.report)).collect())
}

fn missed_tie(why: &[String]) -> bool {
    why.iter().any(|w| w.contains("samples missed") && w.contains("places apart"))
}

fn tied(slot: f64, tie: &str, dy: f64) -> String {
    slotted(10.0, slot, Some(tie), dy, &|f| f)
}

fn foil(slot: f64, over: f64, z: f64, dy: f64, short: f64) -> String {
    let (lo, hi) = (if short > 0.0 { short - 0.5 * slot } else { -0.5 * slot - 0.1 } + dy, 0.5 * slot + 0.1 + dy);
    format!("(move (box {over} {} 0.002) {} {} {z})", hi - lo, 10.0 - 0.5 * over, 0.5 * (lo + hi))
}

fn fork_reads(tie: Option<(f64, f64, f64, Option<f64>)>, dy: f64, tilt: f64) -> (f64, Vec<String>) {
    let sol = solve(&fork(10.0, tie, dy, tilt), "s", 1.0);
    (sol.max_nodal().unwrap().value, sol.report.incomplete.iter().map(|e| e.reason(&sol.report)).filter(|w| w.contains("sliver")).collect())
}

fn tie_dropped(why: &[String]) -> bool {
    why.iter().any(|w| w.contains("drops as a sliver") && w.contains("2 places apart"))
}

#[test]
fn a_foil_of_slivers_tying_a_slot_narrower_than_a_cell_is_not_settled() {
    let (untied, why) = fork_reads(None, 0.0, 0.0);
    assert!(why.is_empty(), "untied: {why:?}");
    for over in [1.0, 2.0, 3.0, 4.0] {
        let (read, why) = fork_reads(Some((over, 0.002, 0.0, None)), 0.0, 0.0);
        assert!((read / untied - 1.0).abs() < 1e-3 && tie_dropped(&why), "tied over {over} mm: {read}, as untied {untied}, {why:?}");
    }
    let (kept, why) = fork_reads(Some((2.0, 0.008, 0.0, None)), 0.0, 0.0);
    assert!(kept < 0.6 * untied && why.is_empty(), "kept: {kept} for {untied}, {why:?}");
    let (read, why) = fork_reads(Some((4.0, 0.002, 0.0, Some(0.125))), 0.0, 0.0);
    assert!((read / untied - 1.0).abs() < 1e-3 && why.is_empty(), "on one tine: {read} for {untied}, {why:?}");
    let (_, why) = fork_reads(Some((0.02, 0.002, 0.0, None)), 0.0, 0.0);
    assert!(tie_dropped(&why), "0.02 mm ribbon tie: {why:?}");
    let rot_x = "(def root (move (box 4 8.25 2) -2 0 0))
(def a (move (box 10 4 2) 5 2.125 0))
(def b (move (box 10 4 2) 5 -2.125 0))
(def tie (move (box 2 0.45 0.002) 9 0 0))
(study s (shape (rotate-x (min root a b tie) 3)) (elastic (E 200000MPa) (nu 0.3))
  (fix wall (rotate-x (- x -3.5) 3))
  (load tip (force 0 1N 0) (region (rotate-x (max (- 9.5 x) (- 0 y)) 3))) (res 1))";
    let sol = solve(rot_x, "s", 1.0);
    let why: Vec<String> = sol.report.incomplete.iter().map(|e| e.reason(&sol.report)).filter(|w| w.contains("sliver")).collect();
    assert!(tie_dropped(&why), "3-deg rotate-x tie: {why:?}");
}

#[test]
fn a_foil_tying_a_narrow_slot_is_not_settled_off_the_cells_planes() {
    for (dy, over) in [(0.03, 1.0), (0.0625, 4.0)] {
        let (untied, why) = fork_reads(None, dy, 0.0);
        assert!(why.is_empty(), "untied, {dy} off: {why:?}");
        let (read, why) = fork_reads(Some((over, 0.002, 0.0, None)), dy, 0.0);
        assert!((read / untied - 1.0).abs() < 1e-3 && tie_dropped(&why), "tied over {over} mm, {dy} off: {read}, as untied {untied}, {why:?}");
        let (read, why) = fork_reads(Some((over, 0.002, 0.0, Some(0.125))), dy, 0.0);
        assert!((read / untied - 1.0).abs() < 1e-3 && why.is_empty(), "on one tine, {dy} off: {read} for {untied}, {why:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_foil_tying_a_narrow_slot_is_not_settled_turned_across_the_cells() {
    let (_, why) = fork_reads(Some((2.0, 0.002, 0.0, None)), 0.0, 3.0);
    assert!(tie_dropped(&why), "tied: {why:?}");
    let (_, why) = fork_reads(Some((2.0, 0.002, 0.0, Some(0.125))), 0.0, 3.0);
    assert!(why.is_empty(), "on one tine: {why:?}");
}

#[test]
fn a_foil_the_samples_miss_tying_a_narrow_slot_is_not_settled() {
    let sol = solve(&fork(40.0, Some((2.0, 0.002, 0.31, None)), 0.0, 0.0), "s", 1.0);
    assert!(sol.report.incomplete.iter().any(|e| e.reason(&sol.report).contains("2 places apart")));
    let (read, why) = said(&fork(40.0, Some((2.0, 0.002, 0.3, None)), 0.0, 0.0));
    assert!((read - 0.011317).abs() < 2e-6 && missed_tie(&why), "read {read}, {why:?}");
    let (bare, why) = said(&slotted(10.0, 0.25, None, 0.0, &|f| f));
    assert!(why.is_empty(), "untied: {why:?}");
    for (dy, z) in [(0.0, 0.075), (0.03, 0.3)] {
        let (read, why) = said(&tied(0.25, &foil(0.25, 2.0, z, dy, 0.0), dy));
        assert!((read / bare - 1.0).abs() < 0.01 && missed_tie(&why), "{dy} off, at z {z}: read {read} for {bare}, {why:?}");
    }
    // Between the foil and the wall it runs into lies a corner's air, 0.014 mm across, and no gap to stop at.
    let (_, why) = said(&tied(0.25, &foil(0.25, 1.0, 0.3, 0.2, 0.0), 0.2));
    assert!(missed_tie(&why), "0.2 off: {why:?}");
    // Beside a true hairline, a saw cut through the tine the foil runs into: the slot's sides are parted, and the foil told.
    for from in [0.325, 0.35] {
        let cut = format!("(max (min root a b tie) (- 0 (box-bounds 9.645 9.647 {from} 5 -1.1 1.1)))");
        let src = tied(0.25, &foil(0.25, 1.0, 0.3, 0.2, 0.0), 0.2);
        assert!(src.contains("(min root a b tie)"), "{src}");
        let (read, why) = said(&format!("(import \"std\")\n{}", src.replace("(min root a b tie)", &cut)));
        assert!((read / 0.0002685 - 1.0).abs() < 0.01 && missed_tie(&why), "cut from {from}: {read}, {why:?}");
    }
}

#[test]
fn a_foil_the_samples_miss_tying_a_slot_by_its_root_is_not_settled() {
    for (dy, long) in [(0.0, 0.875), (0.0, 0.75), (0.125, 0.75), (0.25, 0.5), (0.5, 0.5)] {
        let (_, why) = said(&tied(0.25, &format!("(move (box {long} 0.45 0.002) {} {dy} 0.3)", 0.5 * long), dy));
        assert!(missed_tie(&why), "the first {long} mm from the root, {dy} off: {why:?}");
    }
}

#[test]
fn a_rod_under_the_walks_floor_tying_a_slot_is_not_settled() {
    let (_, why) = said(&tied(0.25, "(sqrt (max 0 (move (rotate-x (box 0.001 0.45 0.001) 20) 9 0 0.3)))", 0.0));
    assert!(why.iter().any(|w| w.contains("places apart")), "{why:?}");
}

#[test]
fn a_foil_the_samples_miss_on_one_face_of_a_slot_is_that_faces_own() {
    for (short, z, dy) in [(0.125, 0.3, 0.0), (0.01, 0.075, 0.0), (0.05, 0.3, 0.1)] {
        let (_, why) = said(&tied(0.25, &foil(0.25, 2.0, z, dy, short), dy));
        assert!(why.is_empty(), "{short} mm short of tine b at z {z}, {dy} off: {why:?}");
    }
}

#[test]
fn a_foil_the_samples_miss_tying_a_wider_slot_or_tilted_is_not_settled() {
    let (_, why) = said(&slotted(10.0, 0.5, None, 0.0, &|f| f));
    assert!(why.is_empty(), "a slot of 0.5, untied: {why:?}");
    let (_, why) = said(&tied(0.5, &foil(0.5, 2.0, 0.075, 0.0, 0.0), 0.0));
    assert!(missed_tie(&why), "a slot of 0.5, tied: {why:?}");
    let (_, why) = said(&tied(0.5, &foil(0.5, 2.0, 0.075, 0.0, 0.1), 0.0));
    assert!(why.is_empty(), "a slot of 0.5, a foil on one face: {why:?}");
    let (_, why) = said(&tied(0.25, "(move (rotate-x (box 2 0.45 0.002) 3) 9 0 0.3)", 0.0));
    assert!(missed_tie(&why), "the foil turned about x: {why:?}");
}

#[test]
fn a_tilted_foil_across_a_shifted_slot_is_not_settled() {
    for dy in [0.125, 0.625] {
        for turn in [2.0, 2.5, -3.0] {
            let (_, why) = said(&tied(0.25, &format!("(move (rotate-x (box 2 0.45 0.002) {turn}) 9 {dy} 0.3)"), dy));
            assert!(missed_tie(&why) || tie_dropped(&why), "{turn} degrees, {dy} off: {why:?}");
        }
    }
    for (wide, z, turn) in [(0.05, 0.3, 2.5), (0.15, 0.3, 2.5), (2.0, 0.55, 2.5), (2.0, 0.26, 3.0), (2.0, 0.36, -3.0)] {
        let (_, why) = said(&tied(0.25, &format!("(move (rotate-x (box {wide} 0.45 0.002) {turn}) {} 0.125 {z})", 10.0 - 0.5 * wide), 0.125));
        assert!(missed_tie(&why) || tie_dropped(&why), "{wide} mm wide at z {z}, {turn} degrees: {why:?}");
    }
    for side in [1.0, -1.0] {
        let (_, why) = said(&tied(0.25, &format!("(move (rotate-x (box 2 0.2125 0.002) 3) 9 {} 0.3)", 0.125 + side * 0.13125), 0.125));
        assert!(why.is_empty(), "from the face on side {side}: {why:?}");
    }
}

#[test]
fn a_ribbon_the_samples_miss_between_the_planes_through_them_is_not_settled() {
    let (_, why) = said(&tied(0.25, "(move (box 0.02 0.45 0.002) 9.99 0 0.3)", 0.0));
    assert!(missed_tie(&why), "the ribbon: {why:?}");
    let (_, why) = said(&tied(0.25, "(move (box 0.02 0.225 0.002) 9.99 0.1125 0.3)", 0.0));
    assert!(why.is_empty(), "the ribbon on one face: {why:?}");
}

#[test]
fn a_ribbon_across_a_slot_a_sample_wide_that_its_split_cells_miss_is_not_settled() {
    for dy in [0.125, 0.375, 0.625, 0.875] {
        for wide in [0.03, 0.05, 0.08] {
            let (_, why) = said(&tied(0.25, &format!("(move (box {wide} 0.45 0.002) {} {dy} 0.3)", 9.0 - 0.5 * wide), dy));
            assert!(missed_tie(&why), "{wide} mm wide, {dy} off: {why:?}");
        }
    }
    let (_, why) = said(&tied(0.25, "(move (box 0.05 0.225 0.002) 8.975 0.2375 0.3)", 0.125));
    assert!(why.is_empty(), "on one face: {why:?}");
}

#[test]
fn a_speck_found_first_in_a_cell_hides_no_tie_in_it() {
    let speck = "(sqrt (max 0 (move (box 0.05 0.05 0.05) 9.125 0.06 0.6)))";
    let (_, why) = said(&tied(0.25, speck, 0.0));
    assert!(why.is_empty(), "the speck: {why:?}");
    let (_, why) = said(&tied(0.25, &format!("(min {speck} (move (box 0.02 0.45 0.002) 9.99 0 0.3))"), 0.0));
    assert!(missed_tie(&why), "the speck and the ribbon: {why:?}");
}

#[test]
fn a_speck_or_a_second_foil_past_a_foil_hides_no_tie() {
    let speck = "(sqrt (max 0 (move (box 0.025 0.025 0.025) 9.99 0 0.28)))";
    let (_, why) = said(&tied(0.25, &format!("(min {speck} (move (box 0.02 0.45 0.002) 9.99 0 0.3))"), 0.0));
    assert!(missed_tie(&why), "the speck and the ribbon: {why:?}");
    let (_, why) = said(&tied(0.25, &format!("(min {} {})", foil(0.25, 2.0, 0.075, 0.0, 0.0), foil(0.25, 2.0, 0.105, 0.0, 0.0)), 0.0));
    assert!(missed_tie(&why), "two foils 0.03 mm apart: {why:?}");
}

#[test]
fn a_foil_the_samples_miss_tying_a_slot_from_its_root_is_not_settled() {
    for over in [6.0, 1.0] {
        let (_, why) = said(&tied(0.25, &format!("(move (box {} 0.45 0.002) {} 0 0.3)", over + 0.2, 0.5 * over - 0.1), 0.0));
        assert!(missed_tie(&why), "from the root over {over} mm: {why:?}");
    }
    let (_, why) = said(&tied(0.25, "(move (box 0.325 0.45 0.002) -0.0375 0 0.3)", 0.0));
    assert!(why.is_empty(), "from the root over 0.125 mm: {why:?}");
}

#[test]
fn a_foil_the_samples_miss_from_the_root_of_a_slot_on_the_cells_planes_is_not_settled() {
    let (_, why) = said(&slotted(10.0, 0.25, None, 0.125, &|f| f));
    assert!(why.is_empty(), "untied: {why:?}");
    for (long, over) in [(10.0, 2.5), (3.0, 2.75)] {
        let tie = format!("(move (box {} 0.45 0.002) {} 0.125 0.3)", over + 0.2, 0.5 * over - 0.1);
        let (_, why) = said(&slotted(long, 0.25, Some(&tie), 0.125, &|f| f));
        assert!(missed_tie(&why), "tines {long} mm long, from the root over {over} mm: {why:?}");
    }
}

#[test]
fn a_foil_the_samples_miss_beside_another_or_bent_is_followed_as_one() {
    let (lo, hi, over) = (0.225, -0.225, "2");
    let bent = format!(
        "(min (move (box {over} {} 0.002) 9 {} 0.3) (move (box {over} 0.002 0.302) 9 0.06 0.45) (move (box {over} {} 0.002) 9 {} 0.6))",
        lo - 0.06,
        0.5 * (lo + 0.06),
        0.06 - hi,
        0.5 * (0.06 + hi)
    );
    let beside = format!("(min {} {})", foil(0.25, 2.0, 0.30078, 0.0, 0.05), foil(0.25, 2.0, 0.3046875, 0.0, 0.0));
    for tie in [bent, beside] {
        let mut told = Vec::new();
        for threads in [1, 2, 4] {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
            told.push(pool.install(|| said(&tied(0.25, &tie, 0.0)).1));
        }
        assert!(missed_tie(&told[0]) && told.iter().all(|w| *w == told[0]), "{tie}: {told:?}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_foil_the_samples_miss_tying_a_slot_is_told_at_every_height() {
    for dy in [0.0, 0.0625] {
        let (bare, why) = said(&slotted(10.0, 0.25, None, dy, &|f| f));
        assert!(why.is_empty(), "untied, {dy} off: {why:?}");
        for k in 0..40 {
            let z = -0.975 + 0.05 * k as f64;
            let (read, why) = said(&tied(0.25, &foil(0.25, 2.0, z, dy, 0.0), dy));
            let told = why.iter().any(|w| w.contains("2 places apart"));
            assert!(told || read < 0.7 * bare && why.is_empty(), "{dy} off, at z {z}: read {read} for {bare}, {why:?}");
        }
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_foil_the_samples_miss_tying_a_slot_is_told_whatever_its_width_length_or_turn() {
    let level = |f: String| f;
    let told =
        |why: &[String]| why.iter().any(|w| (w.contains("samples missed") || w.contains("drops as a sliver")) && (w.contains("places apart") || w.contains("more than a tip's")));
    for slot in [0.25, 0.3, 0.4, 0.5] {
        for dy in [0.0, 0.03, 0.1, 0.2] {
            let (_, why) = said(&slotted(10.0, slot, None, dy, &level));
            assert!(why.is_empty(), "a slot of {slot}, {dy} off, untied: {why:?}");
            for z in [0.075, 0.3] {
                for over in [1.0, 2.0, 4.0] {
                    let (_, why) = said(&tied(slot, &foil(slot, over, z, dy, 0.0), dy));
                    assert!(told(&why), "a slot of {slot}, {dy} off, tied over {over} mm at z {z}: {why:?}");
                }
                for short in [0.1, 0.5 * slot] {
                    let (_, why) = said(&tied(slot, &foil(slot, 2.0, z, dy, short), dy));
                    assert!(!why.iter().any(|w| w.contains("samples missed")), "a slot of {slot}, {dy} off, a foil {short} mm short at z {z}: {why:?}");
                }
            }
        }
    }
    for turn in ["rotate-x (box 2 0.45 0.002) 3", "rotate-x (box 2 0.45 0.002) -3", "rotate-z (box 2 0.45 0.002) 10", "rotate-z (box 0.02 0.5 0.002) 20"] {
        for z in [0.075, 0.3] {
            let (_, why) = said(&tied(0.25, &format!("(move ({turn}) 9 0 {z})"), 0.0));
            assert!(told(&why), "the foil turned ({turn}) at z {z}: {why:?}");
        }
    }
    let about_x = |f: String| format!("(rotate-x {f} 3)");
    let (_, why) = said(&slotted(10.0, 0.25, None, 0.0, &about_x));
    assert!(why.is_empty(), "turned 3 degrees about x, untied: {why:?}");
    let (_, why) = said(&slotted(10.0, 0.25, Some("(move (box 2 0.45 0.002) 9 0 0.3)"), 0.0, &about_x));
    assert!(missed_tie(&why), "turned 3 degrees about x, tied: {why:?}");
    for (back, z) in [(0.0, 0.075), (0.0, 0.3), (0.11, 0.3), (1.0, 0.075)] {
        let ribbon = |wide: f64, y: f64| format!("(move (box 0.02 {wide} 0.002) {} {y} {z})", 9.99 - back);
        let (_, why) = said(&tied(0.25, &ribbon(0.45, 0.0), 0.0));
        assert!(told(&why), "a ribbon {back} mm from the tips at z {z}: {why:?}");
        let (_, why) = said(&tied(0.25, &ribbon(0.225, 0.1125), 0.0));
        assert!(why.is_empty(), "a ribbon on one face, {back} mm from the tips at z {z}: {why:?}");
    }
}

#[test]
fn material_the_samples_miss_within_a_seen_faces_own_sample_box_is_not_settled() {
    let rods: Vec<String> = (1..8).map(|k| format!("(sqrt (max 0 (move (box 20.4 0.03 0.03) 9.7 {} 0.07875)))", 0.25 * k as f64)).collect();
    let src = format!(
        "(def block (move (box 4 2 4.5) -2 1 0.35))
(def beam (move (box 20 2 0.5) 10 1 0.35))
(def tab (move (box 0.5 2 1.6) 19.75 1 -0.2))
(study s (shape (min block beam tab (min {}))) (elastic (E 200000MPa) (nu 0.3)) (fix root (- x -3.99)) (load tip (force 0 0 -0.01N) (region (- 19.9 x))) (res 0.25))
(require stiff (max-displacement s < 0.005))",
        rods.join(" ")
    );
    let c = checks(&src).remove(0).1;
    assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "{c:?}");
}

#[test]
fn material_the_samples_miss_beside_an_edge_in_its_sample_box_is_not_settled() {
    let rods = [
        "(sqrt (max 0 (move (box 20.4 0.012 0.012) 9.7 1.055 0.11)))",
        "(sqrt (max 0 (move (box 20.4 0.012 0.012) 9.7 1.055 0.59)))",
        "(sqrt (max 0 (move (box 20.4 0.012 0.012) 9.7 -0.055 0.11)))",
        "(sqrt (max 0 (move (box 20.4 0.012 0.012) 9.7 -0.055 0.59)))",
    ]
    .join(" ");
    let src = format!(
        "(def block (move (box 4 1.49 4.5) -2 0.5 0.35))
(def beam (move (box 20 1.09 0.5) 10 0.5 0.35))
(def tab (move (box 0.5 1.49 0.9) 19.75 0.5 0.35))
(study s (shape (min block beam tab {rods})) (elastic (E 200000MPa) (nu 0.3)) (fix root (- x -3.99)) (load tip (force 0 0 -0.01N) (region (- 19.9 x))) (res 0.25))
(require stiff (max-displacement s < 0.01))"
    );
    let c = checks(&src).remove(0).1;
    assert!(c.status == ink::claims::Status::Unknown && format!("{c:?}").contains("samples missed"), "{c:?}");
}
