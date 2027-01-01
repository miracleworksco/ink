use super::*;
use ink_ext as ink;

#[test]
fn cantilever_converges_to_beam_theory() {
    let src = "(body beam (shape (box 100 10 10)))
      (study tip (shape (shape-of beam)) (elastic (E 1000MPa) (nu 0))
        (fix wall (+ x 48)) (load tip (force 0 0 -10N) (region (- 48 x))))";
    let coarse = solve(src, "tip", 2.0).max_nodal().unwrap().value;
    let fine = solve(src, "tip", 1.0).max_nodal().unwrap().value;
    assert!((fine - 3.73).abs() / 3.73 < 0.01, "fine {fine}");
    assert!((coarse - 3.73).abs() / 3.73 < 0.005 && (coarse - fine).abs() < 2e-3 * fine, "coarse {coarse}, fine {fine}");
}

#[test]
fn every_surface_point_moves_with_its_neighbours() {
    let src = "(body rod (shape (cylinder-x 4.3 100)))
      (study tip (shape (shape-of rod)) (elastic (E 1000MPa) (nu 0.3))
        (fix wall (+ x 48)) (load tip (force 0 0 -10N) (region (- 48 x))))";
    let s = solve(src, "tip", 1.0);
    let (mut d, ctx) = doc_ctx(src);
    let it = d.items("rod").unwrap().remove(0);
    let f = d.placed_field(&it);
    let f = d.clip_reach(f, &ctx).0;
    let m = ink::mesh::mesh(&std::sync::Arc::new(ink::tape::Tape::new(&d.g, f)), &ctx, [-51.0, -5.0, -5.0], [51.0, 5.0, 5.0], 0.5);
    // A taken sliver is a cell of its own: no point of the surface lies outside the cells.
    let u: Vec<Vec<f64>> = m.verts.iter().map(|&p| s.value_at(p).unwrap_or_else(|| panic!("{p:?} lies in no cell"))).collect();
    let peak = s.max_nodal().unwrap().value;
    let jump = m
        .tris
        .iter()
        .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
        .map(|(a, b)| (0..3).map(|k| (u[a as usize][k] - u[b as usize][k]).abs()).fold(0.0, f64::max))
        .fold(0.0, f64::max);
    assert!(jump < 0.02 * peak, "neighbouring surface points move {jump} apart, against {peak} at most");
}

#[test]
fn a_slot_narrower_than_a_cell_parts_its_sides() {
    let src = "(body beam (shape (max (box 100 10 10) (neg (max (- (abs z) 0.3) (neg x))))))
      (study tip (shape (shape-of beam)) (elastic (E 1000MPa) (nu 0))
        (fix wall (+ x 49.5)) (load tip (force 0 0 -10N) (region (- 49 x))))";
    let s = solve(src, "tip", 1.0);
    let (upper, lower) = (-s.value_at([49.5, 0.0, 2.5]).unwrap()[2], -s.value_at([49.5, 0.0, -2.5]).unwrap()[2]);
    assert!((upper - 5.757).abs() < 0.03 * 5.757 && (lower - 5.757).abs() < 0.03 * 5.757, "tip {upper} {lower} vs 5.757");
    assert!(s.value_at([-10.0, 0.0, 0.0]).is_some());
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_cut_flush_with_a_face_leaves_no_film_across_its_mouth() {
    let src = "(body beam (shape (max (box 100 10 10) (neg (max (- (abs z) 0.3) (neg x) (- x 50))))))
      (study tip (shape (shape-of beam)) (elastic (E 1000MPa) (nu 0))
        (fix wall (+ x 49.5)) (load tip (force 0 0 -10N) (region (- 49 x))))";
    let s = solve(src, "tip", 0.7);
    let (upper, lower) = (-s.value_at([49.5, 0.0, 2.5]).unwrap()[2], -s.value_at([49.5, 0.0, -2.5]).unwrap()[2]);
    assert!((upper - 5.757).abs() < 0.03 * 5.757 && (lower - 5.757).abs() < 0.03 * 5.757, "tip {upper} {lower} vs 5.757");
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn rotated_part_gives_the_same_answer() {
    let src = "(body bar (shape (rotate-z (rotate-y (box 100 10 10) 25) 40)))
      (study pull (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0))
        (fix wall (+ (rotate-z (rotate-y x 25) 40) 49.5))
        (load pull (force 694.2N 582.5N -422.6N) (region (- 49 (rotate-z (rotate-y x 25) 40)))))";
    let s = solve(src, "pull", 1.0);
    let (_, vm, _) = s.field_at([0.0, 0.0, 0.0]).unwrap();
    assert!((vm - 10.0).abs() < 0.25, "stress in rotated bar {vm}");
    assert!(imbalance(&s) < 1e-6);
}

#[test]
fn a_tilted_bar_in_plain_tension_reads_its_stress_in_the_cells_its_faces_cut() {
    let turned = |f: &str| format!("(rotate-z (rotate-y {f} 25) 40)");
    let src = format!(
        "(body bar (shape {}))
      (study pull (shape (shape-of bar)) (elastic (E 200000MPa) (nu 0.3))
        (fix wall {}) (load pull (force 111.09N 93.21N -67.62N) (region {})))",
        turned("(box 24 4 4)"),
        turned("(+ x 11.5)"),
        turned("(- 11.5 x)")
    );
    let s = solve(&src, "pull", 0.5);
    let (sy, cy) = 25f64.to_radians().sin_cos();
    let (sz, cz) = 40f64.to_radians().sin_cos();
    let place = |p: [f64; 3]| {
        let q = [cy * p[0] + sy * p[2], p[1], cy * p[2] - sy * p[0]];
        [cz * q[0] - sz * q[1], sz * q[0] + cz * q[1], q[2]]
    };
    let (mut read, mut cut, mut low, mut high) = (0, 0, 0.0f64, 0.0f64);
    for i in 0..41 {
        for j in 0..15 {
            let (x, t) = (-5.0 + 0.25 * f64::from(i), -1.75 + 0.25 * f64::from(j));
            for p in [[x, 1.95, t], [x, -1.95, t], [x, t, 1.95], [x, t, -1.95]] {
                let Some((_, vm, frac)) = s.field_at_point(place(p)) else { continue };
                read += 1;
                cut += usize::from(frac < 1.0);
                (low, high) = (low.min(vm - 10.0), high.max(vm - 10.0));
            }
        }
    }
    assert!(cut > 1000, "{cut} of {read} points in cut cells");
    assert!(read == 2460 && low > -0.15 && high < 0.15, "{read} of 2460 points under the bar's faces lie in a cell, reading {low} to {high} MPa from its 10");
}

#[test]
fn faces_at_multiples_of_the_cell_size_cut_no_cells() {
    for (dx, full, cut) in [(0.0, 64, 0), (0.25, 56, 16)] {
        let src = format!(
            "(body b (shape (move (box 8 2 4) {dx} 0 0)))
          (study s (shape (shape-of b)) (elastic (E 1000MPa) (nu 0.3))
            (fix wall (+ x 3)) (load tip (force 0 0 -1N) (region (- 3 x))))"
        );
        let r = solve(&src, "s", 1.0).report;
        assert_eq!((r.cells_full, r.cells_cut), (full, cut), "moved {dx}");
    }
}

#[test]
fn thermal_boundaries_do_not_exclude_heat_flux_cells() {
    for boundary in ["(convection air -1 (coefficient 10W/m2/K) (ambient 25degC))", "(temperature cold (+ x 3.5) 25degC)"] {
        let src = format!(
            "(body plate (shape (box 8 8 2)))
          (study hot (shape (shape-of plate)) (heat (k 20W/m/K))
            {boundary} (source chip (power 1W) (region (- 2 x))))"
        );
        let s = solve(&src, "hot", 1.0);
        assert!(s.max_cell_scalar().unwrap().value > 0.0);
        assert!(s.cell_scalar_percentiles(&[0.5, 0.9, 0.99]).is_ok());
        assert!(s.max_near_supports().is_none());
    }
}

#[test]
fn heat_conducts_linearly() {
    let src = "(body rod (shape (box 100 10 10)))
      (study hot (shape (shape-of rod)) (heat (k 0.2W/m/K))
        (temperature cold (+ x 49.5) 0) (temperature warm (- 49.5 x) 100degC))";
    let s = solve(src, "hot", 1.0);
    for x in [-30.0, 0.0, 25.0] {
        let t = s.value_at([x, 1.0, -2.0]).unwrap()[0];
        let want = 100.0 * (x + 49.5) / 99.0;
        assert!((t - want).abs() < 0.3, "T({x}) = {t}, want {want}");
    }
    let flow = 0.2e-3 * 100.0 * 100.0 / 99.0;
    let r = &s.report.reactions;
    assert!((r[0].1[0] + flow).abs() / flow < 0.02, "heat out {:?} vs {flow}", r[0].1);
    assert!((r[1].1[0] - flow).abs() / flow < 0.02, "heat in {:?} vs {flow}", r[1].1);
}

#[test]
fn floating_pieces_are_dropped_not_fatal() {
    let src = "(body two (shape (min (box 20 10 10) (move (sphere 3) 40 0 0))))
      (study s (shape (shape-of two)) (elastic (E 1000MPa) (nu 0.3))
        (fix wall (+ x 9.5)) (load push (force 0 0 -1N) (region (- 9 x))))";
    let s = solve(src, "s", 1.0);
    assert!(s.report.dropped_volume > 100.0, "sphere should be dropped: {:?}", s.report.dropped_volume);
}

#[test]
fn named_face_supports_and_loads() {
    let src = "(body bar (shape (box 100 10 10)))
      (study pull (shape (shape-of bar)) (elastic (E 1000MPa) (nu 0))
        (fix wall (face bar (normal -1 0 0) (depth 0.5)))
        (load pull (force 1000N 0 0) (region (face bar (normal 1 0 0) (depth 1)))))";
    let s = solve(src, "pull", 1.0);
    let (_, vm, _) = s.field_at([0.0, 0.0, 0.0]).unwrap();
    assert!((vm - 10.0).abs() < 0.15, "stress {vm}");
    assert!(imbalance(&s) < 1e-6);
    assert!((s.report.reactions[0].1[0] + 1000.0).abs() < 1e-6);
}

#[test]
fn cantilever_natural_frequency() {
    // Euler-Bernoulli first cantilever mode: 823.6 Hz (L = 99.5 mm).
    let src = "(body beam (shape (box 100 10 10)) (attr density 7.85g/cm3))
      (study vib (shape (shape-of beam)) (elastic (E 200000MPa) (nu 0.3) (density (by-body beam density)))
        (fix wall (+ x 49.5)) (modes 2))";
    let bare = src.replace("(by-body beam density)", "7850");
    let e = format!("{:?}", load(&bare).err().expect("7850 g/mm^3 refused"));
    assert!(words(&e).contains(&"7850"), "{e}");
    let s = solve(src, "vib", 1.5);
    let f: Vec<f64> = s.report.modes.iter().map(|m| m.0).collect();
    assert!((f[0] - 823.6).abs() / 823.6 < 0.04, "first mode {f:?}");
    assert!((f[1] - f[0]).abs() / f[0] < 0.01, "square section: a degenerate pair {f:?}");
    assert!((s.report.mass_kg - 0.0785).abs() < 0.0005, "mass {}", s.report.mass_kg);
    for (_, m) in &s.report.modes {
        assert!(m[1] + m[2] > 0.3 && m[4] + m[5] > 0.2 && m[3] < 0.01, "fractions {m:?}");
    }
    let m2 = s.mode(2).unwrap();
    let tip = m2.value_at([49.0, 0.0, 0.0]).unwrap();
    assert!((tip[1].hypot(tip[2]) - 1.0).abs() < 0.1, "mode 2 tip {tip:?}");
    assert!(s.mode(3).is_none());
}

fn steel_bar(rest: &str, modes: usize) -> String {
    format!(
        "(body bar (shape (box 200 10 10)))
(study s (shape (shape-of bar)) (elastic (E 200000MPa) (nu 0.3) (density 7.85g/cm3)) {rest} (modes {modes}))"
    )
}

#[test]
fn a_free_part_has_its_elastic_modes() {
    // Timoshenko free-free beam modes (k = 10(1+nu)/(12+11nu)).
    let s = solve(&steel_bar("", 9), "s", 1.0);
    let f = hz(&s);
    for (k, want, within) in [(0, 1285.0, 0.003), (1, 1285.0, 0.003), (2, 3486.0, 0.003), (3, 3486.0, 0.003), (4, 6676.0, 0.003), (5, 6676.0, 0.003), (6, 7188.0, 0.01)] {
        assert!((f[k] / want - 1.0).abs() < within, "mode {}: {f:?} against {want}", k + 1);
    }
    assert!(s.report.modes.iter().all(|m| m.1.iter().all(|v| *v < 1e-6)), "{:?}", s.report.modes);
    assert!(s.report.warnings.iter().any(|w| w.contains("nothing holds the part") && w.contains("6 rigid motions, at 0 Hz, left out of the modes")), "{:?}", s.report.warnings);
    assert!((hz(&solve(&steel_bar("", 2), "s", 2.0))[0] / f[0] - 1.0).abs() < 0.002);
}

#[test]
fn a_partly_held_part_has_its_free_motions_left_out() {
    // Timoshenko simply supported beam modes: 575.6, 2274 Hz (L = 199 mm).
    let rollers = "(fix left (+ x 99) (dofs z) (pivot (at -99.5 0 0) (axis 0 1 0))) (fix right (- 99 x) (dofs z) (pivot (at 99.5 0 0) (axis 0 1 0)))";
    let s = solve(&steel_bar(rollers, 4), "s", 1.0);
    let (f, free) = (hz(&s), hz(&solve(&steel_bar("", 4), "s", 1.0)));
    assert!((f[0] / 575.6 - 1.0).abs() < 0.003 && (f[2] / 2274.0 - 1.0).abs() < 0.003, "{f:?}");
    assert!((f[1] / free[0] - 1.0).abs() < 1e-4 && (f[3] / free[2] - 1.0).abs() < 1e-4, "{f:?} against {free:?}");
    assert!((s.report.modes[0].1[2] - 0.81).abs() < 0.02, "{:?}", s.report.modes[0]);
    assert!(s.report.warnings.iter().any(|w| w.contains("3 rigid motions")), "{:?}", s.report.warnings);
}

#[test]
fn each_free_piece_keeps_its_own_modes() {
    let two = |rest: &str, modes: usize| {
        format!(
            "(body a (shape (box 200 10 10))) (body b (shape (move (box 100 10 10) 0 30 0))) (assembly ab (instance a a) (instance b b))
(study s (shape (shape-of ab)) (elastic (E 200000MPa) (nu 0.3) (density 7.85g/cm3)) {rest} (modes {modes}))"
        )
    };
    let short = hz(&solve("(body b (shape (box 100 10 10))) (study s (shape (shape-of b)) (elastic (E 200000MPa) (nu 0.3) (density 7.85g/cm3)) (modes 2))", "s", 1.0));
    let long = hz(&solve(&steel_bar("", 4), "s", 1.0));
    let s = solve(&two("", 6), "s", 1.0);
    let f = hz(&s);
    let near = |a: f64, b: f64| (a / b - 1.0).abs() < 1e-4;
    assert!(near(f[0], long[0]) && near(f[2], long[2]) && near(f[4], short[0]) && near(f[5], short[1]), "{f:?}: {long:?} and {short:?}");
    assert!(s.report.warnings.iter().any(|w| w.contains("12 rigid motions")), "{:?}", s.report.warnings);
    let s = solve(&two("(fix wall (+ x 99.5))", 4), "s", 1.0);
    let f = hz(&s);
    assert!((f[0] / 204.9 - 1.0).abs() < 0.005, "{f:?}");
    assert!(!f.iter().any(|&v| near(v, short[0])), "{f:?}: the free bar's {short:?}");
    assert!(s.report.dropped_cells > 0 && s.report.rigid_modes == 0, "{:?}", s.report.warnings);
}

#[test]
fn many_modes_of_free_pieces_keep_clear_of_their_rigid_motions() {
    let src = "(body a (shape (box 200 10 10))) (body b (shape (move (box 20 10 10) 0 30 0))) (assembly ab (instance a a) (instance b b))
(study s (shape (shape-of ab)) (elastic (E 200000MPa) (nu 0.3) (density 7.85g/cm3)) (modes 12))";
    let s = solve(src, "s", 2.0);
    let f = hz(&s);
    assert_eq!(f.len(), 12);
    assert!(f.iter().all(|&v| v > 1000.0), "{f:?}");
    assert!(s.report.modes.iter().all(|m| m.1.iter().all(|v| *v < 1e-6)), "{:?}", s.report.modes);
    let alone = hz(&solve(&steel_bar("", 2), "s", 2.0));
    assert!((f[0] / alone[0] - 1.0).abs() < 1e-4, "{f:?} against {alone:?}");
    assert_eq!(s.report.rigid_modes, 12);
}

#[test]
fn a_free_ring_rings_as_a_ring() {
    // Cells of 0.8 mm, five through the 4 mm wall: on 1 mm, four, the worst mode reads 2.3% high
    // (1.4% on 0.8, 0.4% on 0.5).
    let src = "(study s (shape (- (max (abs (- (sqrt (+ (* x x) (* y y))) 50)) (abs z)) 2)) (elastic (E 200000MPa) (nu 0.3) (density 7.85g/cm3)) (modes 4))";
    let f = hz(&solve(src, "s", 0.8));
    for (k, want) in [(0, 945.7), (1, 945.7), (2, 995.6), (3, 995.6)] {
        assert!((f[k] / want - 1.0).abs() < 0.02, "mode {}: {f:?} against {want}", k + 1);
    }
}

#[test]
fn studies_read_numbers_in_their_units() {
    let a = solve(BAR, "pull", 2.0).max_nodal().unwrap().value;
    let b = solve(&BAR.replace("(E 1000MPa)", "(E 1GPa)").replace("(force 1000N 0 0)", "(force 1kN 0 0)"), "pull", 2.0).max_nodal().unwrap().value;
    assert_eq!(a, b);
    let hot = |t: &str| solve(&HOT_BAR.replace("120degC", t), "hot", 2.0).max_nodal().unwrap().value;
    let (c, f) = (hot("120degC"), hot("248degF"));
    assert!((c - f).abs() < 1e-9 * c, "{c} {f}");
    let named = BAR.replace("(force 1000N 0 0)", "(force (neg p) 0 0)");
    for (src, from, to, says) in [
        (BAR, "(force 1000N 0 0)", "(force 1000psi 0 0)", "force psi"),
        (named.as_str(), "(body bar", "(param p 50psi)\n(body bar", "psi 50psi"),
        (BAR, "(force 1000N 0 0)", "(force 0 0 (let ((p 50psi)) p))", "force 50psi"),
        (BAR, "(E 1000MPa)", "(E (- 1000N 1N))", "E"),
        (BAR, "(fix wall", "(gravity 0 0 -9.81lbf) (fix wall", "gravity"),
        (HOT_BAR, "120degC)", "120lbf)", "temperature"),
        (BAR, "(body bar (shape (box 100 10 10)))", "(body bar (shape (box 100 10 10)) (attr density 2in))", "density"),
        (BAR, "(force 1000N 0 0) (region (- 49 x))))", "(force 1000N 0 0) (region (- 49 x))))\n(require a (max-stress pull < 10mm))", "max-stress"),
        (HOT_BAR, "120degC))", "120degC))\n(require a (max-temperature hot < 130degC) (accuracy 1degF))", "degF"),
        (HOT_BAR, "(body bar", "(param w 10 (tol -1K 1K))\n(body bar", "K"),
        (HOT_BAR, "120degC))", "120degC))\n(require a (max-temperature hot < 130degC) (accuracy (+ 1degC 1degF)))", "degF"),
        (HOT_BAR, "120degC))", "120degC))\n(require a (max-temperature hot < 130degC) (accuracy (+ 1degF 1degC)))", "degF"),
    ] {
        let bad = src.replace(from, to);
        assert_ne!(bad, src, "{to}");
        let e = format!("{:?}", load(&bad).err().unwrap_or_else(|| panic!("{to} refused")));
        assert!(says.split(' ').all(|w| words(&e).contains(&w)), "{to}: {e}");
    }
}

const HOT_BAR: &str = "(body bar (shape (box 100 10 10)))
  (study hot (shape (shape-of bar)) (heat (k 50W/m/K))
    (temperature left (+ x 49.5) 120degC) (temperature right (- 49.5 x) 120degC))";

#[test]
fn tiny_slivers_preserve_the_cantilevers_lowest_modes() {
    let aluminum = "(E 68900MPa) (nu 0.33) (density 2700kg/m3)";
    let steel = "(E 200000MPa) (nu 0.3) (density 7850kg/m3)";
    let bar = |[x, y, z]: [f64; 3], material: &str, wall: f64, modes: usize| {
        format!(
            "(def bar (move (box {x} {y} {z}) {} {} {}))
(study s (shape bar) (elastic {material}) (fix wall (- x {wall})) (modes {modes}) (res 0.5))",
            x / 2.0,
            y / 2.0,
            z / 2.0
        )
    };
    let mut failures = Vec::new();
    for (kind, aligned, extended, material, wall, modes) in [
        ("edge", [20.0, 2.0, 2.0], [20.0, 2.00005, 2.00005], aluminum, 1.4, 3),
        ("thick edge", [10.0, 4.0, 4.0], [10.0, 4.00005, 4.00005], steel, 1.4, 1),
        ("corner", [10.0, 2.0, 2.0], [10.0005, 2.0005, 2.0005], steel, 0.4, 3),
        ("face", [20.0, 2.0, 2.0], [20.0, 2.0, 2.000000001], aluminum, 1.4, 3),
    ] {
        let expected = hz(&solve(&bar(aligned, material, wall, modes), "s", 0.5));
        let src = bar(extended, material, wall, modes);
        let got = try_solve(&src, "s", Some(0.5)).unwrap();
        let actual = hz(&got);
        if !got.report.converged || actual.len() != modes || actual.iter().zip(&expected).any(|(a, b)| (a / b - 1.0).abs() > 0.002) {
            failures.push(format!("{kind}: {actual:?} Hz vs {expected:?} Hz (converged: {})", got.report.converged));
        }
        if modes == 1 {
            let status = checks(&format!("{src}\n(require f (min-frequency s > 30000Hz))"))[0].1.status;
            if status != ink::claims::Status::Holds {
                failures.push(format!("30 kHz requirement: {status:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn tiny_slivers_preserve_transient_heat() {
    let bar = |height: f64, steps: usize, source: &str| {
        format!(
            "(def bar (move (box 10 2 {height}) 5 1 {}))
(study s (shape bar) (heat (k 100W/m/K) (density 7850kg/m3) (capacity 500J/kg/K))
  (temperature cold (- x 1.4) 20degC) (transient (initial 20degC) (duration 2s) (steps {steps})) {source})",
            height / 2.0
        )
    };
    let mut failures = Vec::new();
    for res in [0.5, 0.25] {
        for (height, steps, source) in [(2.00000008, 1, ""), (2.00000001, 10, "(source heat (power 10W) (region (- 9.5 x)))")] {
            let expected = solve(&bar(2.0, steps, source), "s", res);
            let got = try_solve(&bar(height, steps, source), "s", Some(res)).unwrap();
            let temperatures = |s: &sim::Solution| [2.0, 5.0, 9.75].map(|x| s.value_at([x, 1.0, 1.0]).unwrap()[0]);
            let want = if steps == 1 { [20.0; 3] } else { temperatures(&expected) };
            let actual = temperatures(&got);
            let tolerance = if steps == 1 { 1e-7 } else { 0.01 };
            if !got.report.converged || actual.iter().zip(want).any(|(a, b)| (a - b).abs() > tolerance) {
                failures.push(format!("height {height}, res {res}: {actual:?} °C vs {want:?} °C (residual {})", got.report.residual));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn transient_heat_matches_the_series_solution() {
    let src = "(body bar (shape (move (box 100 10 10) 50 0 0)))
(study warm (shape (shape-of bar)) (heat (k 0.2W/m/K) (density 1000kg/m3) (capacity 1000J/kg/K))
  (temperature hot (- x 0.5) 100degC) (transient (duration 10000s) (steps 100) (initial 20degC)))";
    let s = solve(src, "warm", 2.0);
    let (a, l, t) = (0.2, 99.75, 10000.0);
    for x in [50.0, 99.0] {
        let xs = x - 0.25;
        let series: f64 = (0..200)
            .map(|n| {
                let k = (2 * n + 1) as f64 * std::f64::consts::PI / (2.0 * l);
                4.0 / ((2 * n + 1) as f64 * std::f64::consts::PI) * (k * xs).sin() * (-k * k * a * t).exp()
            })
            .sum();
        let want = 100.0 + (20.0 - 100.0) * series;
        let got = s.value_at([x, 0.0, 0.0]).unwrap()[0];
        assert!((got - want).abs() < 0.02 * (want - 20.0), "T({x}) = {got}, series {want}");
    }
}

#[test]
fn convecting_fin_matches_fin_theory() {
    let src = "(body rod (shape (move (box 100 10 10) 50 0 0)))
(study fin (shape (shape-of rod)) (heat (k 20W/m/K))
  (temperature base (- x 0.5) 100degC)
  (convection air (- 0.5 x) (coefficient 10W/m2/K) (ambient 20degC)))";
    let s = solve(src, "fin", 0.5);
    let (k, hc, a, l): (f64, f64, f64, f64) = (20.0, 10.0, 0.01, 0.0995);
    let (p, area) = (4.0 * a, a * a);
    let m = (hc * p / (k * area)).sqrt();
    let r = hc / (m * k);
    let theta = |x: f64| ((m * (l - x)).cosh() + r * (m * (l - x)).sinh()) / ((m * l).cosh() + r * (m * l).sinh());
    let q = (hc * p * k * area).sqrt() * 80.0 * ((m * l).sinh() + r * (m * l).cosh()) / ((m * l).cosh() + r * (m * l).sinh());
    for x in [25.0, 50.0, 99.5] {
        let want = 20.0 + 80.0 * theta((x - 0.5) / 1000.0);
        let got = s.value_at([x, 0.0, 0.0]).unwrap()[0];
        assert!((got - want).abs() < 0.6, "T({x}) = {got}, fin theory {want}");
    }
    let removed = -s.report.reactions.iter().find(|r| r.0 == "air").unwrap().1[0];
    assert!((removed - q).abs() < 0.015 * q, "convected {removed} W, fin theory {q} W");
}

#[test]
fn pressure_on_a_bore_keeps_the_full_projected_area() {
    let tube = "(extrude-z (ring-2d 10 16) -8 8)";
    let study = |shape: &str, r: f64, band: &str| {
        format!(
            "(study s (shape {shape}) (elastic (E 200000MPa) (nu 0.3))
           (fix root (+ z 7))
           (load bore (pressure 1MPa) (region (max (- (len2 x y) {r}) {band} (neg x) (neg y)))) (res 1))"
        )
    };
    // An 8 mm tall quarter of the bore projects to 10 x 8 mm² along each axis.
    for shape in [tube, "(subtract (box 36 36 16) (hole-cutter 10 20))"] {
        let f = solve(&study(shape, 10.000001, "(- (abs z) 4)"), "s", 1.0).report.applied[0].1;
        assert!((f[0] - 80.0).abs() < 0.4 && (f[1] - 80.0).abs() < 0.4, "{f:?}");
        assert!(study_error(&study(shape, 9.999999, "(- (abs z) 4)")).contains("touches none"));
    }
    // The coarse cut misses this band completely. Each projected area is 10 x 0.002 mm².
    let strip = solve(&study(tube, 10.000001, "(- (abs (- z 0.119)) 0.001)"), "s", 1.0);
    let f = strip.report.applied[0].1;
    assert!((f[0] - 0.02).abs() < 0.001 && (f[1] - 0.02).abs() < 0.001, "{f:?}");
}

#[test]
fn pressure_on_a_bore_sized_by_diameter() {
    let study = |gap: f64| {
        format!(
            "(param dia 6)
           (study s (shape (subtract (box 12 12 6) (hole-cutter (/ dia 2) 5)))
             (elastic (E 200000MPa) (nu 0.3)) (fix root (+ z 2))
             (load bore (pressure 1MPa) (region (max (- (len2 x y) (+ (/ dia 2) {gap})) (- (abs z) 1) (neg x) (neg y)))) (res 0.5))"
        )
    };
    let f = solve(&study(0.000001), "s", 0.5).report.applied[0].1;
    assert!((f[0] - 6.0).abs() < 0.03 && (f[1] - 6.0).abs() < 0.03, "{f:?}");
    assert!(study_error(&study(-0.000001)).contains("touches none"));
}

#[test]
fn convection_on_a_union_only_cools_the_selected_walls() {
    let study = |other: &str, region: &str| {
        format!(
            "(study s (shape (min (extrude-z (ring-2d 10 16) -8 8) {other}))
           (heat (k 167W/m/K)) (temperature held -1 100degC)
           (convection air {region} (coefficient 25W/m2/K) (ambient 0)) (res 1))"
        )
    };
    let slab = "(move (box 4 8 16) 22 0 0)";
    // Include the mixed facets at both rims.
    assert!(study_error(&study(slab, "(- (len2 x y) 9.999999)")).contains("touches none"));
    // A mask clear of the bore can still cool a post inside it.
    for (other, limit, radius) in [(slab, 10.000001, 10.0), ("(cylinder-z 5 16)", 9.999999, 5.0)] {
        let quarter = format!("(max (- (len2 x y) {limit}) (- (abs z) 4) (neg x) (neg y))");
        let s = solve(&study(other, &quarter), "s", 1.0);
        let want = 25e-6 * 100.0 * 0.25 * std::f64::consts::TAU * radius * 8.0;
        let removed = -s.report.reactions[1].1[0];
        assert!((removed / want - 1.0).abs() < 0.005, "{removed} vs {want} W");
    }
}

#[test]
fn convection_on_a_curved_wall_preserves_trims_between_samples() {
    let pin = |region: &str| {
        format!(
            "(study s (shape (cylinder-z 1.5 10)) (heat (k 167W/m/K)) (temperature held -1 100degC)
           (convection air {region} (coefficient 25W/m2/K) (ambient 0)) (res 0.5))"
        )
    };
    // The reaction at fixed temperature measures the assembled area independently of the footprint.
    for (region, length) in [("(- 1.499999 (len2 x y))", 10.0), ("(max (- 1.499999 (len2 x y)) (- (abs (- z 0.119)) 0.01))", 0.02)] {
        let s = solve(&pin(region), "s", 0.5);
        let want = 3.0 * std::f64::consts::PI * length;
        let area = s.report.fix_footprints[1].as_ref().unwrap().area;
        let removed = -s.report.reactions[1].1[0];
        assert!((area / want - 1.0).abs() < 0.005, "{area} vs {want}");
        assert!((removed / (25e-6 * 100.0 * want) - 1.0).abs() < 0.005, "{removed} W");
    }
    assert!(study_error(&pin("(- 1.500001 (len2 x y))")).contains("touches none"));
}

#[test]
fn a_narrow_band_at_a_rim_takes_its_whole_load() {
    // A quarter of a bore's last 0.08 mm, narrower than the facets that end there: in a drilled hole,
    // in the same hole drawn as an offset wall, and under a factor that hides its wall.
    let within = |r: f64, floor: f64| format!("(max (- (len2 x y) {r}) (- {floor} z) (neg x) (neg y))");
    for shape in [
        "(subtract (box 6 6 4) (hole-cutter 1.5 5))",
        "(max (box 6 6 4) (neg (- (- (len2 x y) 2) -0.5)))",
        "(* (max (box 6 6 4) (- 1.5 (len2 x y))) (+ 1 (* 0.001 (+ (* x x) (* z z)))))",
    ] {
        let push = |at: String| format!("(study s (shape {shape}) (elastic (E 200000MPa) (nu 0.3)) (fix root (+ z 1.5)) (load bore (pressure 1MPa) (region {at})) (res 0.25))");
        let cool = |at: String| {
            format!("(study s (shape {shape}) (heat (k 167W/m/K)) (temperature held (+ z 1.5) 100degC) (convection air {at} (coefficient 25W/m2/K) (ambient 0)) (res 0.25))")
        };
        let f = solve(&push(within(1.500001, 1.92)), "s", 0.25).report.applied[0].1;
        assert!((f[0] / 0.12 - 1.0).abs() < 0.02 && (f[1] / 0.12 - 1.0).abs() < 0.02 && f[2].abs() < 0.002, "{f:?}");
        let removed = -solve(&cool(within(1.500001, 1.92)), "s", 0.25).report.reactions[1].1[0];
        let want = 25e-6 * 100.0 * 0.25 * std::f64::consts::TAU * 1.5 * 0.08;
        assert!((removed / want - 1.0).abs() < 0.02, "{removed} vs {want} W");
        // Past the rim, or clear of the wall by a hair, there is only air.
        for (r, floor) in [(1.500001, 2.000001), (1.499999, 1.92)] {
            for study in [push(within(r, floor)), cool(within(r, floor))] {
                assert!(study_error(&study).contains("touches none"));
            }
        }
    }
}

#[test]
fn a_patch_starting_where_a_flat_face_rounds_over_takes_its_whole_load() {
    // The first 0.02 mm down a radius of 0.8 mm along an 8 mm edge. Pressure integrates
    // to the projected areas. A film sees the arc itself, from the tangent point.
    let turn = |f: &str| format!("(move (rotate-y {f} 55) 0.137 -0.211 0.093)");
    let bar = turn("(max (- (abs x) 5) (- (abs y) 5) (- (abs z) 4) (- (len2 (max 0 (- x 4.2)) (max 0 (- z 3.2))) 0.8))");
    let patch = turn("(max (- 3.98 z) (- 4.2000001 x) (- (abs y) 4))");
    let push = format!("(study s (shape {bar}) (elastic (E 200000MPa) (nu 0.3)) (fix root {}) (load q (pressure 1MPa) (region {patch})))", turn("(+ z 3)"));
    let f = solve(&push, "s", 1.5).report.applied[0].1;
    let (s, c) = 55f64.to_radians().sin_cos();
    let x = 8.0 * 0.02;
    let z = 8.0 * (0.8f64.powi(2) - 0.78f64.powi(2)).sqrt();
    assert!((f[0] + c * x + s * z).hypot(f[2] - s * x + c * z) < 0.01 * x.hypot(z), "{f:?}");
    let cool = format!("(study s (shape {bar}) (heat (k 167W/m/K)) (temperature held -1 100degC) (convection q {patch} (coefficient 25W/m2/K) (ambient 0)))");
    let area = -solve(&cool, "s", 1.5).report.reactions[1].1[0] / (25e-6 * 100.0);
    let want = 8.0 * 0.8 * (0.78f64 / 0.8).acos();
    assert!((area / want - 1.0).abs() < 0.01, "{area} of {want} mm²");
}

#[test]
fn a_mask_that_joins_or_clamps_takes_all_it_names() {
    let tau = std::f64::consts::TAU;
    let (wall, skin) = ("(- (len2 x y) 2.000001)", "(- (abs (- (len2 x y) 2)) 0.000001)");
    let two = |wall: &str| format!("(min (max {wall} (- (abs (- z 1.1)) 0.05)) (max {wall} (- (abs (- z 2)) 0.05)))");
    let spot = |far: &str| format!("(max (- 2.5 z) (- (max (abs x) (abs y)) 4) (min {far} (- (len2 (- x 0.37) (- y 0.21)) 0.05)))");
    // Two bands of a bore in one load, by its wall and by a skin of it; one under a clamp; and a spot between a
    // facet's samples, which read only the clamp or the level beside it.
    for (shape, mask, area) in [
        ("(max (box 12 12 6) (- 2 (len2 x y)))", two(wall), 2.0 * tau * 2.0 * 0.1),
        ("(max (box 12 12 6) (- 2 (len2 x y)))", two(skin), 2.0 * tau * 2.0 * 0.1),
        ("(max (box 12 12 6) (- 2 (len2 x y)))", format!("(min 0.05 (max {wall} (- (abs (- z 1.1)) 0.05)))"), tau * 2.0 * 0.1),
        ("(box 10 10 6)", spot("0.01"), 0.5 * tau * 0.05 * 0.05),
        ("(box 10 10 6)", spot("(- z 2.97)"), 0.5 * tau * 0.05 * 0.05),
    ] {
        let study =
            format!("(study s (shape {shape}) (heat (k 167W/m/K)) (temperature held (+ z 2.9) 100degC) (convection air {mask} (coefficient 25W/m2/K) (ambient 0)) (res 1))");
        let report = solve(&study, "s", 1.0).report;
        let cooled = -report.reactions[1].1[0] / (25e-6 * 100.0);
        for found in [report.fix_footprints[1].as_ref().unwrap().area, cooled] {
            assert!((found / area - 1.0).abs() < 0.01, "{found} of {area} mm² in {mask}");
        }
    }
}

#[test]
fn a_face_written_with_a_fold_takes_its_load_up_to_its_crease() {
    // One slope of each: a groove and a gable by |x|, a post by |x| + |y|, and a max under a function of it.
    for (shape, region, want) in [
        ("(max (box 12 10 8) (- z (abs x)))", "(max (- (abs x) z 0.000001) (- (abs x) 2) (neg x))", [20.0, 0.0, -20.0]),
        ("(max (box 12 10 8) (- (+ z (* 0.5 (abs x))) 3))", "(max (- 2.999999 (+ z (* 0.5 (abs x)))) (neg x))", [-30.0, 0.0, -60.0]),
        ("(max (- (+ (abs x) (abs y)) 4) (- (abs z) 4))", "(max (- 3.999999 (+ (abs x) (abs y))) (neg x) (neg y))", [-32.0, -32.0, 0.0]),
        ("(- (exp (max (- (abs x) 5) (- (abs y) 4) (- (abs z) 4))) 1)", "(- 3.999999 z)", [0.0, 0.0, -80.0]),
    ] {
        for res in [1.0, 1.6] {
            let study = format!("(study s (shape {shape}) (elastic (E 200000MPa) (nu 0.3)) (fix root (+ z 3)) (load q (pressure 1MPa) (region {region})) (res {res}))");
            let f = solve(&study, "s", res).report.applied[0].1;
            let off = (0..3).map(|k| (f[k] - want[k]).powi(2)).sum::<f64>().sqrt();
            assert!(off < 1e-3 * want.iter().map(|w| w * w).sum::<f64>().sqrt(), "{f:?} for {want:?} on {res} mm cells of {shape}");
        }
    }
}

#[test]
fn a_face_that_steps_takes_its_whole_load_up_to_the_step() {
    let pi = std::f64::consts::PI;
    let top = "(- 2.999999 z)";
    // Heights that jump, by a select each way, a floor, a repeat and a mirror; and a low step no select writes, whose
    // top and foot are as near as an edge is long. On cells that hold the material under all of each.
    for (height, region, want, res) in [
        ("(- z (select (- x 0.13) 3 1))", top, [0.0, 0.0, -61.3], 1.6),
        ("(- z (select (- x 0.13) 1 3))", top, [0.0, 0.0, -58.7], 1.6),
        ("(- z (select (- x 0.13) 3 2.8))", top, [0.0, 0.0, -61.3], 1.6),
        ("(min (- z 2.8) (max (- x 0.13) (- z 3)))", top, [0.0, 0.0, -61.3], 1.6),
        ("(- z (select (- x 0.13) 3 1))", "(max (- (abs (- x 0.13)) 0.000001) (- 1.000001 z))", [-20.0, 0.0, 0.0], 1.6),
        ("(- z (* 1.2 (floor (/ (+ x 0.13) 2.3))))", "(max (- (abs (- z 1.2)) 0.000001) (- 2.17 x))", [0.0, 0.0, -23.0], 1.6),
        ("(- z (select (- (len2 x y) 3.1) 3 1))", top, [0.0, 0.0, -pi * 3.1 * 3.1], 1.6),
        ("(- z (select (- (len2 (- (mod (+ x 6) 4) 2) (- (mod (+ y 6) 4) 2)) 1.3) 3 1))", "(max (- 2.999999 z) (- (abs y) 2))", [0.0, 0.0, -pi * 3.0 * 1.69], 1.6),
        ("(- z (select (- (len2 (- (abs x) 3) y) 1.7) 3 1))", top, [0.0, 0.0, -pi * 2.0 * 1.7 * 1.7], 1.4),
    ] {
        let size = want.iter().map(|w| w * w).sum::<f64>().sqrt();
        let study = |turn: f64, physics: &str| {
            let put = |e: &str| format!("(move (rotate-y {e} {turn}) 0.13 -0.21 0.37)");
            let part = put(&format!("(max (- (abs x) 6) (- (abs y) 5) (- (abs (- z 3)) 7) {height})"));
            format!("(study s (shape {part}) {} (res {res}))", physics.replace("{root}", &put("(+ z 3)")).replace("{region}", &put(region)))
        };
        let film = study(0.0, "(heat (k 167W/m/K)) (temperature held {root} 100degC) (convection air {region} (coefficient 25W/m2/K) (ambient 0))");
        let area = solve(&film, "s", res).report.fix_footprints[1].as_ref().unwrap().area;
        assert!((area / size - 1.0).abs() < 5e-3, "{area} of {size} mm² on {height}");
        let push = study(31.0, "(elastic (E 200000MPa) (nu 0.3)) (fix root {root}) (load q (pressure 1MPa) (region {region}))");
        let f = solve(&push, "s", res).report.applied[0].1;
        let (sin, cos) = 31f64.to_radians().sin_cos();
        let want = [cos * want[0] + sin * want[2], want[1], cos * want[2] - sin * want[0]];
        let off = (0..3).map(|k| (f[k] - want[k]).powi(2)).sum::<f64>().sqrt();
        assert!(off < 5e-3 * size, "{f:?} for {want:?} on {height}");
    }
}

#[test]
fn a_ledge_narrower_than_a_cell_takes_its_load_once() {
    // Between two steps, by selects and by min and max. The points along its two edges ran back over themselves, and the
    // triangles between lay over each other: a film counted both, and a pressure's area did.
    for (wide, picked, turn, tilt, at, res) in [
        (0.3, true, -35.0, 36.0, "0.1 0.2 0.3", 1.4),
        (0.3, false, -58.0, 0.0, "0.13 -0.21 0.37", 1.6),
        (0.6, true, 12.0, -25.0, "-0.4 0.3 0.11", 1.4),
        (0.6, false, 0.0, 0.0, "0.317 -0.21 0.37", 1.8),
    ] {
        let put = |e: &str| format!("(move (rotate-x (rotate-y {e} {turn}) {tilt}) {at})");
        let far = 0.13 + wide;
        let height = if picked {
            format!("(- z (select (- x 0.13) 3 (select (- x {far}) 2.635 2.27)))")
        } else {
            format!("(min (- z 2.27) (max (- z 2.635) (- x {far})) (max (- z 3) (- x 0.13)))")
        };
        let (part, root) = (put(&format!("(max (- (abs x) 6) (- (abs y) 5) (- -4 z) {height})")), put("(+ z 3)"));
        let ledge = put("(- (abs (- z 2.635)) 0.000001)");
        let film =
            format!("(study s (shape {part}) (heat (k 5000W/m/K)) (temperature held {root} 100degC) (convection air {ledge} (coefficient 1W/m2/K) (ambient 0)) (res {res}))");
        let push = format!("(study s (shape {part}) (elastic (E 200000MPa) (nu 0.3)) (fix root {root}) (load q (pressure 1MPa) (region {ledge})) (res {res}))");
        let (film, push) = (solve(&film, "s", res).report, solve(&push, "s", res).report);
        let f = push.applied[0].1;
        for (what, found) in [
            ("film area", film.fix_footprints[1].as_ref().unwrap().area),
            ("heat", -film.reactions[1].1[0] / 1e-4),
            ("pressed area", push.load_footprints[0].as_ref().unwrap().area),
            ("force", f.iter().map(|f| f * f).sum::<f64>().sqrt()),
        ] {
            assert!((found / (10.0 * wide) - 1.0).abs() < 2e-3, "{what} {found} of {} on {res} mm cells of {height}", 10.0 * wide);
        }
    }
}

#[test]
fn a_band_named_by_a_repeat_or_a_mirror_takes_its_whole_load() {
    // By a plain x each band runs along its wall. By a folded one it is as level wherever the fold does not cross it.
    for (hole, holes) in [("(- (len2 (- (mod (+ x 6) 12) 6) (- (mod (+ y 6) 12) 6)) {r})", 9.0), ("(- (len2 (- (abs x) 7) (- (abs y) 7)) {r})", 4.0)] {
        let hole = |r: &str| hole.replace("{r}", r);
        let study = format!(
            "(study s (shape (max (box 36 36 8) (neg {}))) (heat (k 167W/m/K)) (temperature held (+ z 3) 100degC) (convection air (max {} (- (abs (- z 1.13)) 0.04)) (coefficient 25W/m2/K) (ambient 0)) (res 1.7))",
            hole("3"),
            hole("3.000001")
        );
        let report = solve(&study, "s", 1.7).report;
        let area = holes * std::f64::consts::TAU * 3.0 * 0.08;
        let cooled = -report.reactions[1].1[0] / (25e-6 * 100.0);
        for found in [report.fix_footprints[1].as_ref().unwrap().area, cooled] {
            assert!((found / area - 1.0).abs() < 0.002, "{found} of {area} mm² by {}", hole("3"));
        }
    }
}

#[test]
fn a_round_wall_takes_its_load_up_to_the_cuts_beside_it_and_no_rounding_unsettles_it() {
    // Both cuts through the ring run square to its wall, where facets of a coarse mesh lean off it.
    for (high, res) in [(4, 2.0), (8, 1.0)] {
        let study = format!(
            "(study s (shape (max (extrude-z (ring-2d 10 16) (/ {high} -2) (/ {high} 2)) (neg x) (neg y))) (elastic (E 200000MPa) (nu 0.3)) (fix root (+ z (- (/ {high} 2) 1))) (load q (pressure 1MPa) (region (max (- 15.999999 (len2 x y)) (neg x) (neg y)))) (res {res}))"
        );
        let report = solve(&study, "s", res).report;
        let (pressed, wall) = (report.load_footprints[0].as_ref().unwrap().area, 16.0 * std::f64::consts::FRAC_PI_2 * f64::from(high));
        assert!((pressed / wall - 1.0).abs() < 5e-4, "{pressed} of {wall} mm² on {res} mm cells");
        let whys: Vec<String> = report.incomplete.iter().map(|e| e.reason(&report)).collect();
        assert!(!whys.iter().any(|why| why.contains("missed")), "{whys:?}");
    }
}

#[test]
fn a_pressure_drawn_a_hair_past_its_face_leaves_the_mirrors_beside_it_alone() {
    // The hair is on the cuts at y 0 and z 0 as well: a strip of each, a millionth of a mm wide.
    let study = |depth: f64| {
        format!(
            "(study s (shape (max (box 10 4 4) (neg x) (neg y) (neg z))) (elastic (E 1000MPa) (nu 0.3)) (mirror sx x 0) (mirror sy y 0) (mirror sz z 0) (load end (pressure -1MPa) (region (- {depth} x))) (res 0.5))"
        )
    };
    let pulled = solve(&study(4.999999), "s", 0.5).report.applied[0].1;
    assert!((pulled[0] - 4.0).abs() < 1e-4 && pulled[1].abs() < 1e-4 && pulled[2].abs() < 1e-4, "{pulled:?}");
    assert!(study_error(&study(4.99)).contains("loads a symmetry cut"));
}

#[test]
fn an_end_face_on_a_cell_s_own_side_takes_its_whole_load() {
    // 3 mm is five cells of 0.6 mm, less a rounding, and the narrow parts of both split those cells.
    let end = "(- 2.999999 z)";
    let film = format!(
        "(study s (shape (max (- (abs x) 0.15) (- (abs y) 4) (- (abs z) 3))) (heat (k 167W/m/K)) (temperature held (+ z 2.9) 100degC) (convection air {end} (coefficient 25W/m2/K) (ambient 0)) (res 0.6))"
    );
    let cooled = -solve(&film, "s", 0.6).report.reactions[1].1[0] / (25e-6 * 100.0);
    assert!((cooled / 2.4 - 1.0).abs() < 0.002, "{cooled} of 2.4 mm²");
    let cross = "(max (- (abs z) 3) (min (- (len2 x y) 2) (max (- (abs y) 0.5) (- (abs x) 5))))";
    let push = format!("(study s (shape {cross}) (elastic (E 200000MPa) (nu 0.3)) (fix root (+ z 2.9)) (load end (pressure 1MPa) (region {end})) (res 0.6))");
    // A disc of radius 2 and a bar 10 by 1 across it, less what they share.
    let area = 4.0 * std::f64::consts::PI + 10.0 - (8.0 * 0.25f64.asin() + 3.75f64.sqrt());
    let pushed = -solve(&push, "s", 0.6).report.applied[0].1[2];
    assert!((pushed / area - 1.0).abs() < 0.002, "{pushed} of {area} N");
}

#[test]
fn a_film_on_a_strip_far_thinner_than_a_cell_cools_its_exact_area() {
    // The strips of a grille on a flat face: one leaning across the cells, one along them.
    for (u, v, width, res) in [("(- (* 0.8 x) (* 0.6 y))", "(+ (* 0.6 x) (* 0.8 y))", 0.08, 2.0), ("x", "y", 0.05, 1.5)] {
        let strip = format!("(max (- 2.999999 z) (- (abs (- {u} 0.4)) {}) (- (abs {v}) 3))", 0.5 * width);
        let study =
            format!("(study s (shape (box 20 20 6)) (heat (k 167W/m/K)) (temperature held -1 100degC) (convection air {strip} (coefficient 25W/m2/K) (ambient 0)) (res {res}))");
        let report = solve(&study, "s", res).report;
        let area = report.fix_footprints[1].as_ref().unwrap().area;
        let cooled = -report.reactions[1].1[0] / (25e-6 * 100.0);
        for found in [area, cooled] {
            assert!((found / (6.0 * width) - 1.0).abs() < 0.002, "{found} of {} mm²", 6.0 * width);
        }
    }
}

#[test]
fn convection_takes_the_surface_s_area_wherever_the_grid_sits() {
    let (r, l, hc) = (1.5, 20.0, 25e-6);
    let area = 2.0 * std::f64::consts::PI * r * (l + r);
    for (x, y) in [(0.0, 0.0), (0.25, 0.25), (0.1, 0.17)] {
        let src = format!(
            "(body pin (shape (move (cylinder-z {r} {l}) {x} {y} 0)))
(study s (shape (shape-of pin)) (heat (k 167W/m/K))
  (temperature held -1degC 100degC)
  (convection air (face pin) (coefficient 25W/m2/K) (ambient 0)))"
        );
        let s = solve(&src, "s", 0.5);
        let removed = -s.report.reactions.iter().find(|r| r.0 == "air").unwrap().1[0];
        let want = hc * area * 100.0;
        assert!((removed / want - 1.0).abs() < 0.005, "axis at ({x}, {y}): convected {removed} W, h A dT {want} W");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_tip_moved_by_a_pin_takes_the_beam_theory_force() {
    let src = "(body beam (shape (box 100 10 10)))
(study s (shape (shape-of beam)) (elastic (E 1000MPa) (nu 0))
  (fix wall (+ x 48))
  (fix tip (- 49 x) (dofs z) (move 0 0 -1) (pivot (at 49.75 0 0) (axis 0 1 0))))";
    for res in [1.0, 0.5] {
        let s = solve(src, "s", res);
        let r = &s.report.reactions;
        assert!((r[1].1[2] / -2.6599 - 1.0).abs() < 0.002 && (r[0].1[2] / -r[1].1[2] - 1.0).abs() < 2e-4, "res {res}: {r:?}");
        let turn = s.report.free_motions[0].1[0].1;
        assert!((turn / (1.5 / 97.75) - 1.0).abs() < 0.01, "res {res}: turn {turn}");
    }
}

#[test]
#[cfg_attr(not(feature = "slow"), ignore = "slow: ./cpu-test.sh --slow")]
fn a_move_may_be_a_field() {
    let patch = "(study s (shape (box 10 4 4)) (elastic (E 1000MPa) (nu 0.3))
  (fix ends (- 4 (abs x)) (dofs x) (move (* 0.001 x) 0 0)))";
    let s = solve(patch, "s", 1.0);
    let (u, (sigma, _, _)) = (s.value_at([2.0, 1.0, 1.0]).unwrap(), s.field_at_point([0.0, 0.0, 0.0]).unwrap());
    assert!((sigma[0] - 1.0).abs() < 2e-3 && (u[0] / 0.002 - 1.0).abs() < 2e-3 && (u[1] / -0.0003 - 1.0).abs() < 2e-3, "{sigma:?} {u:?}");
    let src = "(body beam (shape (box 100 10 10)))
(study coarse (shape (shape-of beam)) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (+ x 48)) (load tip (force 0 0 -10N) (region (- 48 x))) (res 4))
(study fine (shape (shape-of beam)) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (+ x 48)) (load tip (force 0 0 -10N) (region (- 48 x))))
(study s (shape (max (shape-of beam) (+ x 20))) (elastic (E 1000MPa) (nu 0.3))
  (fix wall (+ x 48))
  (fix cut (- -21 x) (move (study-field coarse displacement-x) (study-field coarse displacement-y) (study-field coarse displacement-z))))";
    let stress = |s: &sim::Solution| s.field_at_point([-40.0, 0.0, 4.0]).unwrap().0[0];
    let (fine, sub, coarse) = (stress(&solve(src, "fine", 1.0)), stress(&solve(src, "s", 1.0)), stress(&solve(src, "coarse", 4.0)));
    assert!((sub / fine - 1.0).abs() < 0.01 && (coarse / fine - 1.0).abs() > 0.04, "sub {sub}, fine {fine}, coarse {coarse}");
}
