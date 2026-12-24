use super::*;
use ink_ext as ink;

fn pressed_by_a_clamp(shape: &str, fix: &str, region: &str) -> sim::Solution {
    let src = format!(
        "(body b (shape {shape}))
(study s (shape (shape-of b)) (elastic (E 1MPa) (nu 0))
  (fix floor {fix}) (load side (pressure 0.001MPa) (region {region})))"
    );
    solve(&src, "s", 0.3)
}

#[test]
fn a_load_on_material_a_clamp_holds_still_moves_nothing() {
    let bar = |fix: &str, load: &str, region: &str| {
        let src = format!(
            "(body b (shape (move (box 10 2 2) 5 0.13 -0.07)))
(study s (shape (shape-of b)) (elastic (E 1MPa) (nu 0))
  (fix wall {fix}) (load push {load} (region {region})))"
        );
        solve(&src, "s", 0.5)
    };
    for load in ["(force 0 0 1N)", "(torque 1N*mm 0 0)"] {
        let moved = bar("(- x 0.8)", load, "(max (- 0.8 x) (- x 1.4))").max_nodal().unwrap().value;
        for (fix, region) in [("(- x 0.8)", "(- x 0.6)"), ("(- x 0.62)", "(- x 0.6)")] {
            let s = bar(fix, load, region);
            let r = &s.report;
            let balance = |a: [f64; 3], b: [f64; 3]| (0..3).all(|d| (a[d] + b[d]).abs() < 1e-9);
            assert!(s.max_nodal().unwrap().value < 1e-12 * moved, "{load} over {region}, held over {fix}: moved {}", s.max_nodal().unwrap().value);
            assert!(
                balance(r.applied[0].1, r.reactions[0].1) && balance(r.applied_moments[0], r.reaction_moments[0]),
                "{load}: {:?} applied, {:?} the clamp's",
                r.applied,
                r.reactions
            );
        }
    }
    let push = |fix: &str, total: f64, region: &str| bar(fix, &format!("(force 0 0 {total}N)"), region).max_nodal().unwrap().value;
    for (fix, from, at, share) in [("(- x 0.8)", 0.3, 0.8, 0.6 / 1.1), ("(- x 0.62)", 0.6, 0.62, 0.78 / 0.8)] {
        let (across, off) = (push(fix, 1.0, &format!("(max (- {from} x) (- x 1.4))")), push(fix, share, &format!("(max (- {at} x) (- x 1.4))")));
        assert!((across / off - 1.0).abs() < 2e-7, "held over {fix}: {across} pushed from x {from}, {off} from {at}");
    }
}

#[test]
fn a_source_varying_in_time_over_a_band_held_at_a_temperature_heats_nothing() {
    let src = "(body bar (shape (move (box 3 1 1) 1.5 0 0)))
(study s (shape (shape-of bar)) (heat (k 0.5W/m/K) (density 2000kg/m3) (capacity 900J/kg/K))
  (temperature cold (- x 0.1) 20degC) (source q (power (* 0.01W (/ t 1s))) (region (- x 0.05)))
  (transient (duration 10s) (steps 10) (initial 20degC)))";
    let s = solve(src, "s", 0.3);
    let (hottest, taken) = (s.max_nodal().unwrap().value, s.report.reactions[0].1[0]);
    assert!((hottest - 20.0).abs() < 1e-9 && (taken / -0.1 - 1.0).abs() < 1e-9, "{hottest} C at most, the hold takes {taken} W");
}

#[test]
fn a_pressure_on_a_clamps_face_moves_nothing() {
    let block = "(move (box 3 3 3) 1.5 0 1.5)";
    let holed = |at: &str| format!("(subtract (move (box 3 3 3) {at}) (move (cylinder-y 0.3 4) 0.75 0 2.25))");
    let cases = [
        (block.to_string(), "(- z 0.05)", "(- 2.999 x)"),
        (block.to_string(), "(- z 0.1)", "(- 2.999 x)"),
        (holed("1.5 0 1.5"), "(- z 0.05)", "(- 2.999 x)"),
        (holed("1.5 0 1.5"), "(- z 0.1)", "(- 2.999 x)"),
        (holed("1.5137 0.0211 1.5"), "(- z 0.1)", "(- 3.012 x)"),
        (holed("1.5 0 1.5"), "(- (+ z (* 0.1 y)) 0.2)", "(- 2.999 x)"),
        (holed("1.5 0 1.5"), "(- (+ z (* 0.1 y y)) 0.2)", "(- 2.999 x)"),
        ("(move (cylinder-z 1.5 3) 0 0 1.5)".to_string(), "(- z 0.1)", "(- 0.5 x)"),
    ];
    for (shape, fix, side) in &cases {
        let (all, off) = (pressed_by_a_clamp(shape, fix, side), pressed_by_a_clamp(shape, fix, &format!("(max {side} (neg {fix}))")));
        let (a, o) = (all.max_nodal().unwrap().value, off.max_nodal().unwrap().value);
        assert!((a / o - 1.0).abs() < 1e-8, "{shape} held over {fix}: {a} pressed over {side}, {o} off the clamp");
        for s in [&all, &off] {
            assert!(imbalance(s) < 1e-9 && moment_imbalance(s) < 1e-9, "{shape} held over {fix}: out of balance {} {}", imbalance(s), moment_imbalance(s));
        }
    }
    for (shape, fix, side) in [&cases[5], &cases[7]] {
        let on = pressed_by_a_clamp(shape, fix, &format!("(max {side} {fix})"));
        let (applied, reaction) = (on.report.applied[0].1, on.report.reactions[0].1);
        let size = |v: [f64; 3]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
        let moved = on.max_nodal().unwrap().value;
        assert!(moved < 1e-15, "{shape} pressed on its clamp {fix} moved {moved}");
        assert!(size(applied) > 0.0 && size(std::array::from_fn(|d| applied[d] + reaction[d])) < 1e-12 * size(applied), "{applied:?} applied, {reaction:?} the clamp's");
        assert!(moment_imbalance(&on) < 1e-9, "{shape} on its clamp: its moments out of balance {}", moment_imbalance(&on));
    }
    let holed_shape = holed("1.5 0 1.5");
    for fixes in
        ["(fix fyz (- z 0.1) (dofs y z) (support)) (fix fx (- z 0.1) (dofs x) (support))", "(fix fx (- z 0.1) (dofs x) (support)) (fix fyz (- z 0.1) (dofs y z) (support))"]
    {
        let run = |region: &str| {
            let src = format!(
                "(body b (shape {holed_shape}))
(study s (shape (shape-of b)) (elastic (E 1MPa) (nu 0))
  {fixes} (load side (pressure 0.001MPa) (region {region})))"
            );
            solve(&src, "s", 0.3)
        };
        let (all, off, on) = (run("(- 2.999 x)"), run("(max (- 2.999 x) (- 0.1 z))"), run("(max (- 2.999 x) (- z 0.1))"));
        let (a, o) = (all.max_nodal().unwrap().value, off.max_nodal().unwrap().value);
        assert!((a / o - 1.0).abs() < 1e-8, "split clamp {fixes}: {a} whole, {o} off");
        assert!(on.max_nodal().unwrap().value < 1e-15, "split clamp {fixes} pressed on clamp moved {}", on.max_nodal().unwrap().value);
        for s in [&all, &off, &on] {
            assert!(imbalance(s) < 1e-9 && moment_imbalance(s) < 1e-9, "split clamp out of balance {} {}", imbalance(s), moment_imbalance(s));
        }
    }
    let bar_split = "(body b (shape (move (box 10 2 2) 5 0 0)))
(study s (shape (shape-of b)) (elastic (E 1MPa) (nu 0))
  (fix fx (- x 0.8) (dofs x) (support))
  (fix fy (- x 0.8) (dofs y) (support))
  (fix fz (- x 0.8) (dofs z) (support))
  (load top (pressure 0.001MPa) (region (max (- x 0.8) (- 0.999 z)))))";
    let bar_sol = solve(bar_split, "s", 0.5);
    assert!(bar_sol.max_nodal().unwrap().value < 1e-15, "split bar clamp moved {}", bar_sol.max_nodal().unwrap().value);
    assert!(imbalance(&bar_sol) < 1e-9 && moment_imbalance(&bar_sol) < 1e-9);
}

#[test]
fn a_hold_slab_within_one_sample_beside_a_sliver_reads_exactly_or_is_refused_with_no_face_inside() {
    let src = "(def bar (move (box 20 4 4) 10 0 0))
(study s (shape bar) (elastic (E 1000MPa) (nu 0))
  (fix wall (- (abs (- x 0.07)) 0.04))
  (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))) (res 0.5))
(require d (max-displacement s < 1000mm))";
    let v = solve(src, "s", 0.5).max_nodal().unwrap().value;
    assert!((v / 0.1989 - 1.0).abs() < 1e-3, "{v} against 0.1989");
    // On 1 and 2 mm grids, [0.03, 0.11] holds no sample centre (0.125 and 0.25) but does hold a face
    // between samples: the cell is a piece on each side of it, exact, and nothing slips.
    for h in [1.0, 2.0] {
        let v = solve(src, "s", h).max_nodal().unwrap().value;
        assert!((v / 0.1989 - 1.0).abs() < 1e-6, "h={h}: {v} against 0.1989");
    }
    let claim = checks(src).remove(0).1;
    let (vc, lo, hi) = claim_band(&claim).unwrap_or_else(|e| panic!("{e} ({claim:?})"));
    assert!(claim.status == ink::claims::Status::Holds && lo <= 0.1989 && 0.1989 <= hi, "{vc} in [{lo}, {hi}] against 0.1989");
    // A slightly wider slab [0.03, 0.27] still holds no sample centre on the 2 mm grid (first centre at 0.25? No, [0.03, 0.23] has first centre at 0.25 > 0.23)
    // and settles cleanly across grids with truth 0.1977 inside its band.
    let wider = src.replace("(- (abs (- x 0.07)) 0.04)", "(- (abs (- x 0.13)) 0.10)");
    let ck = checks(&wider).remove(0).1;
    let (vw, lo, hi) = claim_band(&ck).unwrap_or_else(|e| panic!("wider slab: {e} ({ck:?})"));
    assert!(ck.status == ink::claims::Status::Holds && lo <= 0.1977 && 0.1977 <= hi, "wider slab: {vw} in [{lo}, {hi}] against 0.1977");
    // Between two sample faces of the finest cells (0.0625 and 0.078125), nothing parts it.
    let thin = src.replace("(- (abs (- x 0.07)) 0.04)", "(- (abs (- x 0.0703)) 0.0075)");
    let e = solve_err(&thin, Some(0.5));
    assert!(e.contains("extend the hold to the face"), "{e}");
}

#[test]
fn a_hold_a_millionth_thick_at_an_end_face_holds_and_one_off_the_part_is_refused() {
    let bar = |wall: &str| {
        format!(
            "(import \"std\")
(body b (shape (move (box 20 2 2) 23.37 0.21 -0.13)))
(study s (shape (shape-of b)) (elastic (E 1000MPa) (nu 0))
  (fix wall {wall}) (load tip (pressure -10MPa) (region (face b (normal 1 0 0)))))"
        )
    };
    let tip = |wall: &str| solve(&bar(wall), "s", 0.5).max_nodal().unwrap().value;
    let (thin, thick) = (tip("(- x 13.370001)"), tip("(- x 13.38)"));
    assert!((thin / thick / (19.999999 / 19.99) - 1.0).abs() < 1e-3, "{thin} {thick}");
    let e = try_solve(&bar("(- x 12)"), "s", Some(0.5)).err().expect("refused");
    assert!(format!("{e:?}").contains("touches no material"), "{e:?}");
}

#[test]
fn a_lip_a_hair_thick_beyond_a_holds_face_is_a_lip() {
    for (k, gap) in [(1.0, "1e-10"), (1000.0, "1e-5")] {
        let src = format!(
            "(def plate (move (box {} {} {}) {} 0 {}))
(study s (shape plate) (elastic (E 200000MPa) (nu 0.3))
  (fix base (max (- x {}) (- z (- {} {gap}))))
  (load top (pressure 0.00001MPa) (region (max (- x {}) (- {} z))))
  (load tip (force 0 0 -0.01N) (region (- {} x))))",
            6.0 * k,
            2.0 * k,
            0.2 * k,
            3.0 * k,
            0.1 * k,
            k,
            0.2 * k,
            k,
            0.15 * k,
            5.5 * k
        );
        let sol = try_solve(&src, "s", Some(0.5 * k)).unwrap();
        assert!(!sol.report.incomplete.is_empty(), "gap {gap}: {:?}", sol.report.warnings);
    }
}

/// The free material fixes hold whole, as their note says (mm^3).
fn held_free(warnings: &[String]) -> f64 {
    warnings.iter().find_map(|w| w.split("also hold ").nth(1)?.split(" mm^3").next()?.parse().ok()).unwrap_or(0.0)
}

/// A 0.2 mm plate on 0.5 mm cells, `k` mm wide, held by `fixes` near x = 0, pushed at its tip, and `extra`.
fn hairline_plate(shape: &str, k: f64, fixes: &str, extra: &str) -> sim::Solution {
    let shape = shape.replace("PLATE", &format!("(max (move (box {} {k} 1) {} 0 0.5) (- z 0.2))", 3.0 * k, 1.5 * k));
    let src = format!(
        "(def plate {shape})
(study s (shape plate) (elastic (E 200000MPa) (nu 0.3))
  {fixes} (load tip (force 0 0 -0.01N) (region (- {} x))) {extra})",
        3.0 * k - 0.5
    );
    try_solve(&src, "s", Some(0.5)).unwrap()
}

const HAIRLINE: &str = "(max (- x 1) (- z (- 0.2 1e-5)))";

#[test]
fn a_hold_a_hair_short_of_the_parts_face_reads_as_held_to_it() {
    // The lip's material is under the floor of its cells: held with its fix, it reads as the plate held
    // over x < 1 alone (it read 0.11% stiff in 584 iterations for 52, 0.04% in 909 for 110 at 6 x 2 mm)
    // and is still said.
    for k in [1.0, 2.0] {
        let plate = |wall: &str| {
            let sol = hairline_plate("PLATE", k, &format!("(fix base {wall})"), "");
            assert!(sol.report.converged, "{k}: {:?}", sol.report);
            (sol.max_nodal().unwrap().value, sol.report.iterations, sol.report.warnings)
        };
        let (alone, lip) = (plate("(- x 1)"), plate(HAIRLINE));
        assert!((lip.0 / alone.0 - 1.0).abs() <= 1e-5 && lip.1 <= alone.1 + 5, "{k}: {lip:?} against {alone:?}");
        assert!(lip.2.iter().any(|w| w.contains("1.000e-5 mm thick")), "{k}: {:?}", lip.2);
        assert!((held_free(&lip.2) / (1e-5 * k) - 1.0).abs() < 1e-3, "{k}: {:?}", lip.2);
    }
}

#[test]
fn a_load_or_source_within_a_hairline_lip_held_with_its_fix_is_unsettled() {
    let on = "(region (max (- x 0.9) (- 0.19999 z)))";
    let sol = hairline_plate("PLATE", 1.0, &format!("(fix base {HAIRLINE})"), &format!("(load on (force 0 0 -0.001N) {on})"));
    assert!(sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains("load 'on'")), "{:?}", sol.report);
    let src = format!(
        "(def plate (max (move (box 3 1 1) 1.5 0 0.5) (- z 0.2)))
(study s (shape plate) (heat (k 1W/m/K))
  (temperature base {HAIRLINE} 20degC) (source tip (power 0.01W) (region (- 2.5 x))) (source on (power 0.001W) {on}))"
    );
    let sol = solve(&src, "s", 0.5);
    assert!(sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains("source 'on'")), "{:?}", sol.report);
}

#[test]
fn a_hairline_lip_is_held_whole_only_by_a_fix_on_every_axis_and_only_where_it_is_all_that_is_free() {
    // Held on z alone, the lip keeps its x and y stiffness where free material beside it carries it: the row
    // of its cells at the hold's edge (6.25e-7 mm^3) stays free.
    let held = |dofs: &str| {
        let sol = hairline_plate("PLATE", 1.0, &format!("(fix base {HAIRLINE}{dofs}) (fix side (- x 0.3) (dofs x y) (support))"), "");
        assert!(sol.report.converged, "{dofs}: {:?}", sol.report);
        held_free(&sol.report.warnings)
    };
    let (whole, roller) = (held(""), held(" (dofs z) (support)"));
    assert!(roller + 5e-7 < whole, "{roller} against {whole}");
    // A fin 1 um thick and 0.01 mm tall on the lip in the edge row is free material no trace's depth
    // accounts for: that row keeps its lip free and the fin is not held (both 6.25e-7 mm^3 and more).
    let fin = hairline_plate("(min PLATE (move (box 0.001 1 0.01) 0.97 0 0.205))", 1.0, &format!("(fix base {HAIRLINE})"), "");
    let held = held_free(&fin.report.warnings);
    assert!(fin.report.converged && held > 0.5e-5 && held + 5e-7 < 1e-5, "{:?}", fin.report.warnings);
}

// The hold's edge row is cut to 0.0625 mm cells whose traces run on a 1/128 mm lattice in x and y: the
// features below sit between its lines, in the cell over (0.9375..1, 0..0.0625).
const BETWEEN_TRACES: &str = "(move (box 0.002 0.004 1) 0.949 0.004 0.5)";

#[test]
fn a_load_or_source_between_a_held_lips_traces_is_unsettled() {
    // A region a few microns across, between the traces, still reaches the lip held with its fix (with a slice
    // of the free plate, for the samples a region needs).
    let on = format!("(region (min (max {BETWEEN_TRACES} (- 0.19999 z)) (move (box 0.1 2 2) 2.4 0 0)))");
    let sol = hairline_plate("PLATE", 1.0, &format!("(fix base {HAIRLINE})"), &format!("(load on (force 0 0 -0.001N) {on})"));
    assert!(sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains("load 'on'")), "{:?}", sol.report);
    let src = format!(
        "(def plate (max (move (box 3 1 1) 1.5 0 0.5) (- z 0.2)))
(study s (shape plate) (heat (k 1W/m/K))
  (temperature base {HAIRLINE} 20degC) (source tip (power 0.01W) (region (- 2.5 x))) (source on (power 0.001W) {on}))"
    );
    let sol = solve(&src, "s", 0.5);
    assert!(sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains("source 'on'")), "{:?}", sol.report);
    // A pressure there, on the lip's face, as well.
    let sol = hairline_plate("PLATE", 1.0, &format!("(fix base {HAIRLINE})"), &format!("(load on (pressure 1MPa) {on})"));
    assert!(sol.report.incomplete.iter().any(|e| matches!(e, ink_sim::Incomplete::Held(_)) && e.reason(&sol.report).contains("load 'on'")), "{:?}", sol.report);
}

#[test]
fn a_lip_with_part_past_it_anywhere_in_its_cell_is_not_held_whole() {
    // Held whole, the edge row's cell over (0.9375..1, 0..0.0625) holds 0.0625^2 x 1e-5 = 3.9e-8 mm^3. A post
    // between the traces, or a cap on it a hair past the lip's face (within twice its depth, over the traces),
    // is part past the lip in that cell: it keeps its penalty and the free material held drops by its lip.
    let held = |shape: &str| {
        let sol = hairline_plate(shape, 1.0, &format!("(fix base {HAIRLINE})"), "");
        assert!(sol.report.converged, "{shape}: {:?}", sol.report);
        held_free(&sol.report.warnings)
    };
    let whole = held("PLATE");
    let post = |top: &str| format!("(max {BETWEEN_TRACES} (- z {top}))");
    let cap = format!("(min {} (max (move (box 0.05 0.05 1) 0.96875 0.03125 0.5) (- z 0.200006) (- 0.200003 z)))", post("0.200006"));
    for feature in [post("0.21"), cap] {
        let with = held(&format!("(min PLATE {feature})"));
        assert!(with + 3e-8 < whole, "{feature}: {with} against {whole}");
    }
    // A cap 1 um thick over that cell's middle (z 0.1875..0.25), clear of the lip by 0.025 mm and joined to
    // the plate beyond the hold, is no face closing the lip, though bisecting along a trace lands on it: the
    // air under it is. The cell keeps its penalty, holding what the joint alone holds (9.922e-6 if absorbed).
    let joint = "(move (box 0.02 0.1 0.0255) 1.01 0.03 0.21275)";
    let (alone, capped) = (held(&format!("(min PLATE {joint})")), held(&format!("(min PLATE {joint} (move (box 0.1 0.1 0.001) 0.97 0.03 0.225))")));
    assert!(capped < alone + 1e-8, "{capped} against {alone}");
}

#[test]
fn a_holds_face_on_the_parts_own_is_no_edge() {
    for top in ["0.2", "0.2137", "(+ 0.2 (* 0.05 y))"] {
        let plate = |wall: &str| {
            let src = format!(
                "(def plate (max (move (box 3 1 1) 1.5 0 0.5) (- z {top})))
(study s (shape plate) (elastic (E 200000MPa) (nu 0.3))
  (fix base {wall}) (load tip (force 0 0 -0.01N) (region (- 2.5 x))))"
            );
            let sol = solve(&src, "s", 0.5);
            (sol.max_nodal().unwrap().value, sol.report.iterations, sol.report.warnings)
        };
        let (alone, flush) = (plate("(- x 1)"), plate(&format!("(max (- x 1) (- z {top}))")));
        assert!((flush.0 / alone.0 - 1.0).abs() < 1e-4 && flush.1 == alone.1 && flush.2 == alone.2, "top {top}: {flush:?} against {alone:?}");
    }
    let rod = |wall: &str| {
        let src = format!(
            "(def rod (max (move (box 4 2 2) 2 0 0) (- (len2 y z) 0.3)))
(study s (shape rod) (elastic (E 200000MPa) (nu 0.3))
  (fix base {wall}) (load tip (force 0 0 -0.01N) (region (- 3.5 x))))"
        );
        let sol = solve(&src, "s", 0.5);
        (sol.max_nodal().unwrap().value, sol.report.iterations, sol.report.warnings)
    };
    let (alone, flush) = (rod("(- x 1)"), rod("(max (- x 1) (- (len2 y z) 0.3))"));
    assert!((flush.0 / alone.0 - 1.0).abs() < 3e-4 && flush.1 <= alone.1 && flush.2 == alone.2, "{flush:?} against {alone:?}");
}

#[test]
fn a_hold_edge_holds_at_any_tilt_offset_or_curve() {
    let tip = |wall: &str, res: f64| solve(&held_bar(wall), "s", res).max_nodal().unwrap().value;
    let level = tip("(- x 0.998)", 0.5);
    for t in [1e-12, 1e-10, 1e-8, 1e-6, 1e-4] {
        let v = tip(&format!("(- (+ x (* {t} y)) 0.998)"), 0.5);
        assert!((v / level - 1.0).abs() < 1e-3, "tilt {t}: {v} against {level}");
    }
    for (o, fine) in [(0.9, 0.248573), (1.05, 0.242746), (1.1, 0.240809), (1.2, 0.23701), (1.3, 0.233248), (1.4, 0.229526)] {
        let v = tip(&format!("(- x {o})"), 0.5);
        assert!((v / fine - 1.0).abs() < 5e-3, "offset {o}: {v} against {fine}");
    }
    let r: Vec<f64> = [0.5, 0.25].iter().map(|&h| tip("(- (len2 x z) 1.37)", h)).collect();
    assert!((r[0] / 0.239735 - 1.0).abs() < 3e-3 && (r[1] / 0.239735 - 1.0).abs() < 1e-3 && r[0] < r[1], "{r:?}");
}

/// Every hold, or (everyday) each side with one of its ends (each end with some side), the holds of other forms all,
/// and one hold on finer cells.
fn regions_traced(every: bool) {
    let area = |wall: &str, res: f64| {
        let src = format!(
            "(def bar (move (box 4 4 4) 2 0 0))\n(study s (shape bar) (elastic (E 1000MPa) (nu 0)) (fix wall {wall}) (load tip (pressure -10MPa) (region (face bar (normal 1 0 0)))))"
        );
        solve(&src, "s", res).report.held_edge
    };
    let mut cases: Vec<(String, f64)> = Vec::new();
    for side in [0.25, 0.35, 0.45, 0.7, 1.1] {
        for end in [1.2 - 1e-6, 1.2 + 1e-6, 1.3] {
            cases.push((format!("(max (- x {end}) (- y {side}) (- z {side}))"), 2.0 * end * (2.0 + side) + (2.0 + side) * (2.0 + side)));
        }
    }
    cases.push(("(max (- (abs (- x 2)) 0.7) (- (abs y) 0.35) (- (abs z) 0.45))".into(), 5.74));
    cases.push(("(max (- (abs (- x 2)) 0.7) (- (abs (- y 0.05)) 0.35) (- (abs z) 0.45))".into(), 5.74));
    cases.push(("(min (- x 0.7) (max (- x 1.3) (- y 0.35)))".into(), 18.4));
    for side in [1.0 / 3.0, 0.46] {
        for end in [1.2 - 1e-6, 1.2 + 1e-6, 1.23] {
            cases.push((format!("(max (- x {end}) (- y {side}) (- z {side}))"), 2.0 * end * (2.0 + side) + (2.0 + side) * (2.0 + side)));
        }
    }
    cases.push(("(max (- (abs (- x 2)) 0.7) (- (abs y) 0.3333333333333333) (- (abs z) 0.45))".into(), 2.0 * (1.4 / 1.5 + 1.4 * 0.9 + 0.9 / 1.5)));
    cases.push(("(min (- x 0.71) (max (- x 1.33) (- y 0.37)))".into(), 4.0 * (1.63 + 0.62 + 2.37)));
    for (i, (wall, exact)) in cases.iter().enumerate() {
        if !(every || i >= 15 || (i / 3 + i % 3).is_multiple_of(3)) {
            continue;
        }
        let a = area(wall, 0.2);
        assert!((a / exact - 1.0).abs() < 1e-5, "{wall} on 0.2 mm cells: {a} mm^2 traced of {exact}");
    }
    for &k in if every { &[8, 10, 15, 16][..] } else { &[8][..] } {
        let (wall, exact) = &cases[k];
        let a = area(wall, 0.1);
        assert!((a / exact - 1.0).abs() < 1e-5, "{wall} on 0.1 mm cells: {a} mm^2 traced of {exact}");
    }
}

#[test]
fn a_regions_faces_are_traced_whole_where_they_meet() {
    regions_traced(false);
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_regions_faces_are_traced_whole_where_they_meet_at_every_side_and_end() {
    regions_traced(true);
}

#[test]
fn a_face_held_again_inside_a_clamp_holds_nothing_more() {
    let tip = |extra: &str| {
        let src = format!(
            "(def bar (move (box 20 2 2) 10 0 0))\n{}",
            held_bar("(- x 0.3)").replace("(shape (move (box 20 2 2) 10 0 0))", "(shape bar)").replace("(load tip", &format!("{extra} (load tip"))
        );
        solve(&src, "s", 0.5).max_nodal().unwrap().value
    };
    let alone = tip("");
    for extra in ["(fix face (face bar (normal -1 0 0)))", "(fix face (face bar (normal -1 0 0)) (dofs y))"] {
        let v = tip(extra);
        assert!((v / alone - 1.0).abs() < 1e-9, "{extra}: {v} against {alone}");
    }
}

#[test]
fn a_hold_region_reaching_no_material_is_refused_on_every_grid() {
    for res in [1.0, 0.5] {
        let e = solve_err(&held_bar("(- x -0.005)"), Some(res));
        assert!(e.contains("touches no material"), "res {res}: {e}");
    }
    assert!(solve(&held_bar("(- x 0.0001)"), "s", 1.0).max_nodal().unwrap().value < 0.3);
    let src = "(import \"std\")\n(study s (shape (move (box 20 1.9 2) 10 -0.05 0)) (elastic (E 68900MPa) (nu 0.33))
  (fix wall (- x 0.3)) (fix ghost (max (- x 0.3) (- 0.95 y))) (load tip (force 0 0 -10N) (region (- 19.5 x))))";
    let e = solve_err(src, Some(0.5));
    assert!(e.contains("fix 'ghost' touches no material"), "{e}");
    for (extra, other) in [("(fix moved (- x 0.3) (dofs y) (move 0 0.5 0))", "moved"), ("(fix face (face bar (normal -1 0 0)) (move 1 0 0))", "face")] {
        let src = format!(
            "(import \"std\")\n(def bar (move (box 20 2 2) 10 0 0))\n{}",
            held_bar("(- x 0.3)").replace("(shape (move (box 20 2 2) 10 0 0))", "(shape bar)").replace("(load tip", &format!("{extra} (load tip"))
        );
        let e = solve_err(&src, Some(0.5));
        assert!(e.contains("contradict") && e.contains("'wall'") && e.contains(&format!("'{other}'")), "{extra}: {e}");
    }
}

#[test]
fn a_roller_at_a_corner_holds_its_own_face() {
    let column = |floor: &str| {
        format!(
            "(def c (move (box 4 4 20) 2 2 10))
(study s (shape c) (elastic (E 2000MPa) (nu 0) (yield 200MPa))
  (fix base (- z 0.5)) (fix top (- 19.99 z) (dofs z) (move 0 0 -0.001)) {floor} (res 1))"
        )
    };
    for floor in ["(- y 0.01)", "(- y 0.5)", "(- y 2)", "(- (* y y) 0.01)"] {
        for res in [4.0, 2.0, 1.0, 0.5] {
            let s = solve(&column(&format!("(fix floor {floor} (dofs normal) (support))")), "s", res);
            let r = &s.report.reactions;
            assert!((r[0].1[2] / 1.6418 - 1.0).abs() < 0.002 && r[2].1.iter().all(|v| v.abs() < 1e-6), "{floor} at {res}: {r:?}");
            assert!(res > 1.0 || s.report.warnings.iter().any(|w| w.contains("contact 'floor' leaves") && w.contains("('top')")), "{floor} at {res}: {:?}", s.report.warnings);
        }
    }
    let pad = "(fix pad (max (- 19 z) (- (sqrt (+ (* (- x 2) (- x 2)) (* (- y 2) (- y 2)))) 0.8)) (dofs normal) (support))";
    for (floor, a, b) in [
        ("(fix lid (- 19.99 z) (dofs normal) (support))", "lid", "top"),
        ("(fix floor (- y 0.01) (dofs normal) (support)) (fix push (- y 0.01) (dofs y) (move 0 0.001 0))", "floor", "push"),
        (pad, "pad", "top"),
        ("(fix floor (- (* y y) 0.01) (dofs normal) (support)) (fix push (- y 0.01) (dofs y) (move 0 0.001 0))", "floor", "push"),
        ("(fix lid (- (abs (- z 20)) 0.01) (dofs normal) (support))", "lid", "top"),
        ("(fix lid -1 (dofs normal) (support))", "lid", "top"),
    ] {
        for res in [4.0, 1.0, 0.5] {
            let e = solve_err(&column(floor), Some(res));
            assert!(e.contains("contradict") && e.contains(&format!("'{a}'")) && e.contains(&format!("'{b}'")), "{floor} at {res}: {e}");
        }
    }
    let (c, sn) = (1f64.to_radians().cos(), 1f64.to_radians().sin());
    let (yy, zz) = (format!("(+ (* y {c}) (* z {sn}))"), format!("(- (* z {c}) (* y {sn}))"));
    let turned = |floor: &str| {
        format!(
            "(def c (max (- (abs (- x 2)) 2) (- (abs (- {yy} 2)) 2) (- (abs (- {zz} 9.6)) 10)))
(study s (shape c) (elastic (E 2000MPa) (nu 0) (yield 200MPa))
  (fix base (- {zz} 0.1)) (fix top (- 19.59 {zz}) (dofs z) (move 0 0 -0.001)) {floor} (res 1))"
        )
    };
    let corner = solve(&turned(&format!("(fix floor (- {yy} 0.01) (dofs normal) (support))")), "s", 1.0).report.reactions;
    let short = solve(&turned(&format!("(fix floor (max (- {yy} 0.01) (- {zz} 19.1)) (dofs normal) (support))")), "s", 1.0).report.reactions;
    for (a, b) in corner.iter().zip(&short) {
        assert!((0..3).all(|d| (a.1[d] - b.1[d]).abs() < 1e-4 * 1.6418), "{corner:?} against {short:?}");
    }
}

#[test]
fn a_roller_at_a_corner_under_thin_sliver_cells_is_not_dropped() {
    let (c, sn) = (1f64.to_radians().cos(), 1f64.to_radians().sin());
    let (yy, zz) = (format!("(+ (* y {c}) (* z {sn}))"), format!("(- (* z {c}) (* y {sn}))"));
    let column = |base: f64| {
        format!(
            "(def c (max (- (abs (- x 2)) 2) (- (abs (- {yy} 2)) 2) (- (abs (- {zz} 10)) 10)))
(study s (shape c) (elastic (E 2000MPa) (nu 0) (yield 200MPa))
  (fix base (- {zz} {base})) (fix top (- 19.99 {zz}) (dofs z) (move 0 0 -0.001)) (fix floor (- {yy} 0.01) (dofs normal) (support)) (res 1))"
        )
    };
    let base_z = solve(&column(0.5), "s", 1.0).report.reactions.iter().find(|r| r.0 == "base").unwrap().1[2];
    assert!((base_z - 1.6418).abs() < 0.01 * 1.6418, "base z reaction {base_z} vs 1.6418");
    let s = solve(&column(0.1), "s", 1.0);
    let want = 2000.0 * 16.0 * 0.001 / (19.99 - 0.1);
    let r = &s.report.reactions;
    assert!((r[1].1[2] / -want - 1.0).abs() < 0.001 && imbalance(&s) < 1e-7, "{r:?} against {want} N");
    assert!((s.report.volume - 320.0).abs() < 1e-8 && s.report.sliver_volume < 1e-9);
}

#[test]
fn a_contact_on_a_sloped_face_another_holds_in_part_holds_the_rest() {
    let wedge = |seat: &str| {
        format!(
            "(def w (max (box 10 10 10) (* 0.70710678 (- (+ x z) 3))))
(study s (shape w) (elastic (E 2000MPa) (nu 0.3))
  (fix base (+ z 4.5)) (fix zhold (- 2.99 (+ x z)) (dofs z)) {seat}
  (load push (force 0 0 -50N) (region (+ x 4.5))))"
        )
    };
    let contact = solve(&wedge("(fix seat (face w (normal 1 0 1)) (dofs normal) (support))"), "s", 0.5).report;
    let face = solve(&wedge("(fix seat (face w (normal 1 0 1)) (dofs x))"), "s", 0.5).report;
    assert!((contact.energy / face.energy - 1.0).abs() < 1e-9, "{} against {}", contact.energy, face.energy);
    for (a, b) in contact.reactions.iter().zip(&face.reactions) {
        assert!((0..3).all(|d| (a.1[d] - b.1[d]).abs() < 1e-7 * 50.0), "{:?} against {:?}", contact.reactions, face.reactions);
    }
}

#[test]
fn a_hold_through_cells_its_edge_cuts_holds_only_its_material() {
    // CalculiX C3D10 converged tip deflection: 0.26455 mm.
    for (res, within) in [(0.5, 0.006), (0.25, 0.0025)] {
        let s = solve(&turned_cantilever(false), "s", res);
        let tip = s.max_nodal().unwrap().value;
        assert!((tip / 0.26455 - 1.0).abs() < within, "{res}: tip {tip} mm against CalculiX's 0.26455");
        assert!(imbalance(&s) < 1e-6);
    }
    // CalculiX C3D10: 4238.4 / 4259.2 / 4270.2 Hz on 0.5 / 0.25 / 0.125 mm tets → ~4282 Hz extrapolated.
    let f = solve(&turned_cantilever(true), "s", 0.5).report.modes[0].0;
    assert!((f / 4282.0 - 1.0).abs() < 0.003, "{f} Hz");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_hold_through_cells_its_edge_cuts_reads_calculix_on_fine_cells() {
    let tip = solve(&turned_cantilever(false), "s", 0.125).max_nodal().unwrap().value;
    assert!((tip / 0.26455 - 1.0).abs() < 0.0005, "tip {tip} mm");
}

#[test]
fn a_hold_whose_edge_grazes_the_grid_holds_as_well_at_any_offset() {
    let bar = |at: f64| {
        format!(
            "(body b (shape (move (box 20 2 2) 10 0 0)))
(study s (shape (shape-of b)) (elastic (E 68900MPa) (nu 0.33))
  (fix wall (- x {at})) (load tip (force 0 0 -10N) (region (- 19.5 x))))"
        )
    };
    let aligned = solve(&bar(1.0), "s", 0.5);
    for d in [0.5, 0.99, 1.0 - 1e-6] {
        let s = solve(&bar(1.0 + d * 0.5), "s", 0.5);
        let want = aligned.max_nodal().unwrap().value * ((19.0 - d * 0.5) / 19.0f64).powi(3);
        let got = s.max_nodal().unwrap().value;
        assert!((got / want - 1.0).abs() < 0.003, "{d} of a cell: {got} against {want}");
        assert!(s.report.iterations <= 2 * aligned.report.iterations + 5, "{d} of a cell: {} iterations, {} aligned", s.report.iterations, aligned.report.iterations);
    }
}
