use super::*;

mod flows;
mod grids;

/// A piece's force marked not settled (`ink_lbm::RIDING_CUT`) takes no
/// band: it read as a number like any other, banded with no mark.
#[test]
fn a_force_not_settled_takes_no_band() {
    let out = serde_json::json!({"drag_n": 1.5, "forces": [
        {"name": "rail", "force_n": [0.5, 0.25, 0.125], "settled": false, "why": "its walls ride"},
        {"name": "block", "force_n": [1.5, 0.75, 0.375]}]});
    let mut v = Vec::new();
    numbers(&out, "results", &mut v);
    let paths: Vec<&str> = v.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(paths, ["results.drag_n", "results.forces.block.force_n.x", "results.forces.block.force_n.y", "results.forces.block.force_n.z"]);
}

#[test]
fn a_summary_does_not_supply_a_later_probes_field_means() {
    let src = "(import \"std\")
(flow p (shape (max (- (len2 y z) 10) (- (abs x) 20))) (fluid water) (res 1) (steps 33600)
  (inlet in (region (+ x 18)) (speed 250mm/s)) (outlet out (region (- 18 x))))";
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let load = || ink_lang::Doc::load_str_in(&REGISTRY, src, "test", std::path::Path::new("."), &[]).unwrap();
    // Reference solves do not enter the command session's cache.
    // The every-step source is independently replayed in ink-lbm.
    let mut doc = load();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let sampled = crate::run_with(&mut doc, &ctx, "p", None, None, [0.0; 3], false, &mut |_| true).unwrap();
    let full = crate::run(&mut doc, &ctx, "p", None).unwrap();
    assert!(matches!(full.report.regime, Regime::Unsteady { fields, .. } if fields > 0.0));
    assert!(full.rms_speed.is_some(), "no every-step averaging window");
    // Probe where a reused sample-time field would be observably wrong.
    let (id, separation) = full
        .velocity
        .iter()
        .zip(&sampled.velocity)
        .enumerate()
        .filter(|(_, (a, _))| a[0].is_finite())
        .map(|(i, (a, b))| (i, ink_core::v3::norm(ink_core::v3::sub(*a, *b))))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    assert!(separation > 1e-3, "the two mean sources must differ: {separation}");
    let [nx, ny, _] = full.dims;
    let cell = [id % nx, id / nx % ny, id / (nx * ny)];
    let point: ink_core::V3 = std::array::from_fn(|k| full.origin[k] + (cell[k] as f64 + 0.5) * full.h);

    let mut session = ModelView::new(load(), ctx);
    // (one placement: the band's runs are not what this asks)
    let mut args = Args::parse(&["flow".into(), "test".into(), "--placements".into(), "1".into()]);
    let summary = cmd_flow(&mut session, &args).unwrap();
    assert_eq!(summary["results"]["max_speed_mm_s"], n(sampled.report.max_speed));
    assert!(summary["results"]["max_speed_basis"].as_str().unwrap().contains("sample-time"));
    args.opts.insert("points".into(), vec![json!(point).to_string()]);
    let probed = cmd_flow(&mut session, &args).unwrap();
    // Probes are a {columns, rows} table.
    let cell = |k: &str| {
        let col = probed["probes"]["columns"].as_array().unwrap().iter().position(|c| c == k).unwrap_or_else(|| panic!("no column {k}: {probed}"));
        probed["probes"]["rows"][0][col].clone()
    };
    assert_eq!(cell("velocity_mm_s"), v3(full.velocity[id]));
    assert_eq!(cell("pressure_mpa"), n(full.pressure[id]));
    assert!(probed["results"]["max_speed_basis"].as_str().unwrap().contains("every-step"));
    eprintln!("summary then probe: mean sources differ by {separation:.6} mm/s at {point:?}");
}

/// A flow 1000 steps (0.1 s) from its next check with 0.5 s left goes
/// on: its answer takes 0.1 s (the guessed reserve kept 1 s and 1 us a
/// cell, and it stopped); with 0.15 s left it stops.
#[test]
fn a_flow_stops_for_its_answers_reads() {
    let p = Progress {
        dims: [100, 120, 100],
        h: 1.0,
        res: 1.0,
        lattice: None,
        adapter: "",
        fluid_cells: 0,
        steps: 1000,
        next_check: 2000,
        interval: 1000,
        retimes: 0,
        history: &[],
        tol: 1e-3,
        setup_seconds: 0.0,
        seconds: 0.0,
        answer_seconds: 0.1,
    };
    let of = "the call's time limit";
    assert_eq!(deadline_stop(&p, 0.5, Some(1e-4), of), None);
    assert!(deadline_stop(&p, 0.15, Some(1e-4), of).is_some_and(|w| w.contains("its next check")));
    assert!(deadline_stop(&p, 0.05, None, of).is_some_and(|w| w.ends_with("the call's time limit")));
}

/// A run of a band takes its share of the time left by its cost, so a
/// slow one cannot take the runs' after it; with too little left for
/// them all, room for a run like it; never more than is left.
#[test]
fn a_bands_run_takes_its_share() {
    // three placements of 10 s and their coarse runs left, 120 s
    let rest = 3.0 * (10.0 + 10.0 / 16.0 + 10.0 / 256.0);
    assert!((share(120.0, 10.0, rest) - 120.0 * 10.0 / rest).abs() < 1e-9 && share(120.0, 10.0, rest) < 40.0);
    assert_eq!(share(20.0, 10.0, rest), 12.5);
    assert_eq!(share(11.0, 10.0, rest), 11.0);
}

/// A run at twice the cell size that failed at once (its port touched
/// no fluid) leaves the next one's cost a sixteenth of the first
/// placement's: it had made the next ones' shares a second, and they
/// stopped there.
#[test]
fn a_run_that_gave_no_answer_sets_no_cost() {
    let mut c = Costs([Some(160.0), None, None, None]);
    assert_eq!((c.of(1), c.of(2), c.of(THIRD)), (10.0, 0.625, 40.0));
    c.ran(1, 0.01, false);
    assert_eq!(c.of(1), 10.0);
    c.ran(1, 4.0, true);
    c.ran(1, 3.0, true);
    assert_eq!((c.of(1), c.of(2)), (4.0, 0.25));
}

fn progress(history: &[(usize, f64)]) -> Progress<'_> {
    Progress {
        dims: [10; 3],
        h: 1.0,
        res: 1.0,
        lattice: None,
        adapter: "",
        fluid_cells: 0,
        steps: history.last().map_or(0, |c| c.0),
        next_check: history.last().map_or(0, |c| c.0) + 1000,
        interval: 1000,
        retimes: 0,
        history,
        tol: 1e-4,
        setup_seconds: 0.0,
        seconds: 0.0,
        answer_seconds: 0.0,
    }
}

/// A flow whose change halves every check, 1.5e-3 at step 5000, is
/// steady (under 1e-4) near step 9000: with 0.5 s left at 1e-4 s a step
/// it goes on; with 0.3 s it stops now, saying where its trend makes it
/// steady. Changes that do not all fall make no trend: it goes on to
/// the limit (it may yet settle, or be averaged).
#[test]
fn a_flow_its_trend_makes_steady_past_its_limit_stops() {
    let falling: Vec<(usize, f64)> = (1..=5).map(|k| (1000 * k, 4.8e-2 / 2f64.powi(k as i32))).collect();
    let p = progress(&falling);
    assert_eq!(steady_by(&p).map(|t| t.0), Some(9000));
    let of = "the call's time limit";
    assert_eq!(deadline_stop(&p, 0.5, Some(1e-4), of), None);
    let why = deadline_stop(&p, 0.3, Some(1e-4), of).unwrap();
    assert!(why.contains("steady near step 9000") && why.contains("An estimate"), "{why}");
    let level: Vec<(usize, f64)> = [3e-3, 2e-3, 2.5e-3, 1e-3, 9e-4].iter().enumerate().map(|(k, c)| (1000 * (k + 1), *c)).collect();
    assert!(steady_by(&progress(&level)).is_none());
    assert_eq!(deadline_stop(&progress(&level), 0.3, Some(1e-4), of), None);
    assert!(steady_by(&progress(&falling[..4])).is_none(), "four checks are no trend");
}

/// A drag of `cd` per placement, as `member` gives one.
fn drags(cd: &[f64]) -> Vec<Result<Vec<(String, f64)>, String>> {
    cd.iter().map(|c| Ok(vec![("results.force_on_solid_n.x".to_string(), *c)])).collect()
}

/// A band as `ink flow` states it (`super::band`), of the numbers at
/// `paths` from what each run gave of them.
fn rows(paths: &[(String, f64)], runs: &[Vec<Result<Vec<(String, f64)>, String>>; 4], h: f64, coarser: bool, dropped: &[Option<String>; 4], cut: Option<String>) -> J {
    let paths: Vec<String> = paths.iter().map(|p| p.0.clone()).collect();
    let runs = runs.clone().map(|ms| ms.into_iter().map(|m| m.map(|numbers| Member { numbers, metrics: Vec::new() })).collect());
    super::band(&paths, &[], &runs, h, h, coarser, dropped, cut).json()
}

/// A band from its placements (`fine`) and runs at twice the cell size
/// (`coarse`), four times it reading as twice does.
fn band(fine: &[Result<Vec<(String, f64)>, String>], coarse: &[Result<Vec<(String, f64)>, String>], h: f64, cut: Option<String>) -> J {
    let row = [("results.force_on_solid_n.x".to_string(), f64::NAN)];
    rows(&row, &[fine.to_vec(), coarse.to_vec(), coarse.to_vec(), Vec::new()], h, true, &[None, None, None, None], cut)
}

/// A placement that answered without a number (a flow not steady there
/// has no largest speed, `member`) leaves the others no sample: no mean,
/// saying which, while a number each gave keeps its band.
#[test]
fn a_number_some_placements_lack_has_no_band() {
    let paths = [("results.drag_n".to_string(), f64::NAN), ("results.max_speed_mm_s".to_string(), f64::NAN)];
    let both = |d: f64, v: f64| Ok(vec![(paths[0].0.clone(), d), (paths[1].0.clone(), v)]);
    let fine = vec![both(1.0, 300.0), Ok(vec![(paths[0].0.clone(), 1.1)]), both(0.9, 310.0)];
    let coarse = vec![both(1.05, 305.0), both(1.05, 305.0)];
    let b = rows(&paths, &[fine, coarse.clone(), coarse, Vec::new()], 1.0, true, &[None, None, None, None], None);
    let rows = b["rows"].as_array().unwrap();
    assert!(rows[0]["low"].is_number() && rows[0]["lacking"].is_null(), "{b}");
    let lacking = rows[1]["lacking"].as_str().unwrap_or_default();
    assert!(rows[1]["mean"].is_null() && rows[1]["low"].is_null() && lacking.starts_with("placement 2 (shift"), "{b}");
    assert!(b["incomplete"].is_null(), "the drag's band stands: {b}");
}

fn row(b: &J) -> (f64, f64) {
    let r = &b["rows"][0];
    (r["low"].as_f64().unwrap_or(f64::NAN), r["high"].as_f64().unwrap_or(f64::NAN))
}

/// A number's band from its placements (`fine`) and a mean each at
/// twice and four times the cell, two placements alike (known exactly).
fn three(fine: &[f64], x2: f64, x4: f64) -> J {
    rows(&[("results.force_on_solid_n.x".to_string(), f64::NAN)], &[drags(fine), drags(&[x2; 2]), drags(&[x4; 2]), Vec::new()], 1.0, true, &[None, None, None, None], None)
}

/// A number's band from its placements on cells of h, 2h and 4h.
fn sizes(fine: &[f64], twice: &[f64], four: &[f64]) -> J {
    rows(&[("results.force_on_solid_n.x".to_string(), f64::NAN)], &[drags(fine), drags(twice), drags(four), Vec::new()], 1.0, true, &[None, None, None, None], None)
}

/// A cube 16 cells across at Reynolds 1000 read Cd 1.066 / 1.178 / 0.840
/// moved 0 / 0.25 / 0.5 of a cell. Its band from the three covers them;
/// from the first two, it covers the third, which it did not see (their
/// range would not). One placement, or none or one at twice the cell
/// size, is no band: low and high null, saying why.
#[test]
fn a_band_covers_placements_it_did_not_see() {
    let coarse = drags(&[1.02; 2]);
    let (lo, hi) = row(&band(&drags(&[1.066, 1.178, 0.840]), &coarse, 1.0, None));
    assert!(lo <= 0.840 && 1.178 <= hi, "{lo} {hi}");
    let (lo, hi) = row(&band(&drags(&[1.066, 1.178]), &coarse, 1.0, None));
    assert!(lo <= 0.840 && 1.178 <= hi, "{lo} {hi}");
    let one = band(&drags(&[1.066]), &coarse, 1.0, None);
    assert!(one["rows"][0]["low"].is_null() && one["incomplete"].as_str().unwrap().contains("placement: not measured"), "{one}");
    for twice in [vec![Err("diverged".into())], vec![Err("diverged".into()), Ok(vec![("results.force_on_solid_n.x".to_string(), 1.02)])]] {
        let flat = band(&drags(&[1.066, 1.178, 0.840]), &twice, 1.0, None);
        let why = flat["incomplete"].as_str().unwrap();
        assert!(flat["rows"][0]["high"].is_null() && why.contains("grid: not measured") && why.contains("diverged"), "{flat}");
    }
    let none = band(&[Err("not steady".into())], &[Err("not steady".into())], 1.0, None);
    assert!(none["rows"][0]["of"] == "results.force_on_solid_n.x" && none["rows"][0]["mean"].is_null() && none["rows"][0]["low"].is_null(), "{none}");
    // two coarser means alike while the finest leaves them (zero noise)
    // is moving apart: no band
    let b = band(&drags(&[1.0, 1.0]), &drags(&[1.2, 1.2]), 1.0, None);
    assert!(b["rows"][0]["low"].is_null() && b["rows"][0]["high"].is_null(), "{b}");
    // converging at order 1 (1.0, 1.2, 1.6): 1.25 |x - x2| = 0.25
    let b = sizes(&[1.0, 1.0], &[1.2, 1.2], &[1.6, 1.6]);
    assert!((row(&b).1 - 1.25).abs() < 1e-6 && (row(&b).0 - 0.75).abs() < 1e-6 && b["rows"][0]["dominant"] == "grid", "{b}");
    // (its placements at twice and four times the size 1.3 and 1.1: their
    // mean is known to 12.706 sd / sqrt 2, 1.27, and does not resolve a
    // difference of 0.2 from the finest's, known exactly: 1.25 times that)
    let b = band(&drags(&[1.0, 1.0]), &drags(&[1.3, 1.1]), 1.0, None);
    let known = T95[0] * 0.02f64.sqrt() / 2f64.sqrt();
    assert!(b["rows"][0]["grid"]["how"] == ALIKE && (row(&b).1 - (1.0 + 1.25 * known)).abs() < 1e-6 && (row(&b).0 - (1.0 - 1.25 * known)).abs() < 1e-6, "{b}");
}

/// A band states the cells its grid part was read on, each size's
/// finest (`cells_mm`), and the `res` its sizes are sized from: a flow
/// asked on 1 mm that took a level of its own, of 0.5 mm, states 0.5, 1
/// and 2 mm and names its runs by their `res`.
#[test]
fn a_band_states_each_sizes_finest_cells() {
    let paths = vec!["results.drag_n".to_string()];
    let at = |v: f64| -> Members {
        vec![Ok(Member { numbers: vec![(paths[0].clone(), v)], metrics: Vec::new() }), Ok(Member { numbers: vec![(paths[0].clone(), v + 0.01)], metrics: Vec::new() })]
    };
    let mut runs = [at(1.0), at(1.1), at(1.3), Vec::new()];
    runs[1].push(Err("it failed".into()));
    let b = super::band(&paths, &[], &runs, 1.0, 0.5, true, &[None, None, None, None], None).json();
    assert_eq!(b["res"], json!(1.0), "{b}");
    assert_eq!(b["rows"][0]["grid"]["cells_mm"], json!([0.5, 1.0, 2.0]), "{b}");
    assert!(b["incomplete"].as_str().unwrap().contains("at 2 mm cells gave no answer: it failed"), "{b}");
}

/// Zero-noise grids that oscillate, move apart, or converge at order <= 2
/// match `grid_error` (`1.25 |x - x2|` floor for p >= 1, `3 max(|d1|, |d2|)`
/// for oscillating, none for moving apart).
#[test]
fn grids_not_past_the_order_keep_their_index() {
    for (x2, x4) in [(1.1, 0.95), (1.1, 1.15), (1.1, 1.4), (1.1, 1.1 + 0.1 * 4.0)] {
        let b = three(&[1.0, 1.0], x2, x4);
        let (e, how) = ink_lang::claims::grid_error(1.0, x2, Some(x4), 0.0);
        let g = &b["rows"][0]["grid"];
        assert!(g["how"] == how && (g["half_width"].as_f64().map_or(e.is_infinite(), |v| (v - e).abs() < 1e-6)), "{x2} {x4}: {b}");
    }
    // r = sqrt(2) resolved oscillation matches 3 * max(|d1|, |d2|) = 6.0 (not 5x inflated)
    let (e, how) = super::three(100.0, 102.0, 100.0, [0.1, 0.1, 0.1], false);
    assert!(how == "three grids oscillating" && (e - 6.0).abs() < 1e-9, "{e} {how}");
}

/// A cell size dropped before its runs (`rung`) says why: dropped at
/// four times the cells, the grid's part is from h, 1.41h and 2h, and
/// said so; at twice, it is not measured, and low and high are null.
#[test]
fn a_cell_size_dropped_before_its_steps_is_said() {
    let row = [("results.force_on_solid_n.x".to_string(), f64::NAN)];
    let fine = drags(&[1.066, 1.178, 0.840]);
    let four = Some("placement 2 at 4 mm cells is refused before a step: port 'out' touches no fluid".to_string());
    let b = rows(&row, &[fine.clone(), drags(&[1.02; 3]), Vec::new(), drags(&[1.04; 3])], 1.0, true, &[None, None, four.clone(), None], None);
    let why = b["incomplete"].as_str().unwrap();
    assert!(b["rows"][0]["low"].is_number() && why.contains("touches no fluid") && why.contains("1.41 times the cell size (1.4142 mm)"), "{b}");
    assert_eq!(b["rows"][0]["grid"]["cells_mm"], json!([1.0, std::f64::consts::SQRT_2, 2.0]), "{b}");
    let b = rows(&row, &[fine, Vec::new(), Vec::new(), Vec::new()], 1.0, true, &[None, four.clone(), four, None], None);
    assert!(b["rows"][0]["low"].is_null() && b["incomplete"].as_str().unwrap().contains("grid: not measured"), "{b}");
}

/// 4h's runs set aside for 1.41h's, one 4h run that answered without a
/// number is not among the grid's: h, 1.41h and 2h each gave it, and it
/// is banded from them.
#[test]
fn a_set_aside_four_times_run_lacking_a_number_leaves_its_band() {
    let row = [("results.force_on_solid_n.x".to_string(), f64::NAN)];
    let lone = vec![Ok(Vec::new()), Err("not steady".into()), Err("not steady".into()), Err("not steady".into())];
    let b = rows(&row, &[drags(&[1.0, 1.01, 0.99, 1.0]), drags(&[0.9, 0.91, 0.89, 0.9]), lone, drags(&[0.97, 0.98, 0.96, 0.97])], 1.0, true, &[None, None, None, None], None);
    let r = &b["rows"][0];
    assert!(r["low"].is_number() && r.get("lacking").is_none(), "{b}");
    assert_eq!(r["grid"]["cells_mm"], json!([1.0, std::f64::consts::SQRT_2, 2.0]), "{b}");
    assert!(b["incomplete"].as_str().unwrap().contains("for want of four times it"), "{b}");
}

/// Two cell sizes show no order, nor whether the means converge: a mean
/// moving away as the cells shrink and one closing in get no grid part,
/// not 3 |x - x2| (the two-grid index of an assumed first order, which
/// gave both the same), so low and high are null and `incomplete` says
/// why.
#[test]
fn two_cell_sizes_alone_set_no_grid_part() {
    let row = [("results.force_on_solid_n.x".to_string(), f64::NAN)];
    for x2 in [0.9, 1.1] {
        let b = rows(&row, &[drags(&[1.0, 1.01, 0.99]), drags(&[x2; 2]), Vec::new(), Vec::new()], 1.0, true, &[None, None, None, None], None);
        let r = &b["rows"][0];
        assert!(r["grid"].is_null() && r["low"].is_null() && r["high"].is_null() && r["dominant"].is_null(), "{b}");
        assert!(r["placement"]["half_width"].is_number(), "{b}");
        assert!(b["incomplete"].as_str().unwrap().contains("two cell sizes show neither an order nor that the means converge"), "{b}");
    }
}

/// examples/pipe.ink at 2 cells per radius (cells of 1 mm; 4 mm cells
/// close the bore): its pressure drop (MPa) on h, 1.41h and 2h, and its
/// placements' half-widths on h and 1.41h, measured on an RTX 3080. The
/// placements on 1.41h scatter by 1.6e-3 about a mean 5.1e-4 from h's:
/// the two are alike within what they resolve (7.4e-4), the grid's part
/// 1.25 times that (+-122% of the mean), and the band covers 605.1 Pa,
/// the bore's on cells of 0.0625 mm (32 per radius); from h and 2h, 3
/// |x - x2| was +-2600%. (Read as three sizes converging, as it was
/// against h's placements' half-width alone: +-85% from the grids.)
#[test]
fn a_bore_whose_four_times_cells_close_it_takes_a_third_size_between() {
    let (x, xr, x2, p, pr) = (7.527826535e-4, 1.26431186e-3, 7.278950328e-3, 1.829412736e-4, 1.636067196e-3);
    let known = [known_to(p, PLACEMENTS), 0.0, 0.0, known_to(pr, PLACEMENTS)];
    let (g, how, cells, _) = grid_part(1.0, x, x2, None, Some(xr), known).unwrap();
    assert!(how == ALIKE && cells[1] == std::f64::consts::SQRT_2, "{how} {cells:?}");
    assert!((x - p - g..=x + p + g).contains(&6.051e-4) && (p + g) / x < 1.5, "+-{:.0}%", 100.0 * (p + g) / x);
    // (its means known closer, their difference is resolved: the index)
    let (g, how, ..) = grid_part(1.0, x, x2, None, Some(xr), [known[0], 0.0, 0.0, known[0]]).unwrap();
    assert!(how == "three grids converging" && (x - p - g..=x + p + g).contains(&6.051e-4) && (p + g) / x < 1.2, "{how}: +-{:.0}%", 100.0 * (p + g) / x);
    assert!(grid_part(1.0, x, x2, None, None, known).is_none());
}

/// A side branch 0.6 mm across, on cells of 0.25 mm and twice and four
/// times that: on 1 mm cells no node lies in it, so its outlet touches
/// no fluid, and the band's runs there are dropped before a step,
/// saying so, where they would have been refused one by one (or, with
/// the branch's nodes cut off from the rest, solved a different flow).
#[test]
fn a_passage_the_coarser_cells_close_drops_them_before_a_step() {
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let src = "(import \"std\")
(def main (max (- (len2 y z) 1.5) (- (abs x) 6)))
(def side (max (- (len2 x z) 0.3) (- y 6) (neg y)))
(flow p (shape (min main side)) (fluid water) (res 0.25)
  (inlet in (region (+ x 5.5)) (flow-rate 100mm3/s)) (outlet out (region (- 5.5 x))) (outlet tap (region (- 5.5 y)))) ";
    let mut doc = ink_lang::Doc::load_str_in(&REGISTRY, src, "test", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let h = crate::preflight(&mut doc, &ctx, "p", None, [0.0; 3]).unwrap().0;
    let mut base = None;
    let dropped: Vec<Option<String>> = (0..3).map(|l| rung(&mut doc, &ctx, "p", h, l, PLACEMENTS, &mut base)).collect();
    eprintln!("{dropped:?}");
    assert!(dropped[0].is_none(), "{dropped:?}");
    assert!(dropped[2].as_ref().is_some_and(|w| w.contains("at 1 mm cells") && w.contains("tap")), "{dropped:?}");
}

/// A periodic face states its period; with two periodic axes a res
/// that divides one and not the other is refused naming cells that
/// divide both (it named one that divided the first alone); a flow's
/// own (res r) is the nearest cell that makes each period four cells
/// or a multiple of four, so its band's and claims' cells of twice and
/// four times it set up (a claim stepped down to cells of a quarter of
/// its own, 617 s against 16, where 6 mm on cells of 2 left 4 mm out).
#[test]
fn a_periodic_flow_takes_cells_its_periods_are_whole_multiples_of() {
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let load = |faces: &str, res: &str| {
        let src = format!(
            "(import \"std\")\n(flow p (shape (max (- 5 (len2 x (- y 20))) (- (abs (- x 50)) 75) (neg y) (- y 40) (- (abs z) 3))) (fluid air) {res}\n  (faces (x (free 60mm/s 0 0)) {faces}))"
        );
        ink_lang::Doc::load_str_in(&REGISTRY, &src, "test", std::path::Path::new("."), &[])
    };
    let e = load("(y (free 60mm/s 0 0)) (z periodic)", "").err().expect("refused");
    assert!(e.message.contains("states its period"), "{e:?}");
    // periods 40 and 6 mm: 0.8 divides 40, not 6
    let mut doc = load("(y (periodic 40)) (z (periodic 6))", "").unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let e = crate::preflight(&mut doc, &ctx, "p", Some(0.8), shift(0)).expect_err("refused");
    assert!(e.contains("0.666667") && e.contains("1.000000"), "{e}");
    // its own res 2 on 6 mm: 1.5 (4 cells), and 3 and 6 set up
    let mut doc = load("(y (free 60mm/s 0 0)) (z (periodic 6))", "(res 2)").unwrap();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let (h, _) = crate::preflight(&mut doc, &ctx, "p", None, shift(0)).unwrap();
    assert!((h - 1.5).abs() < 1e-9, "{h}");
    for k in [2.0, 4.0] {
        crate::preflight(&mut doc, &ctx, "p", Some(k * h), shift(0)).unwrap_or_else(|e| panic!("{e}"));
    }
}

/// Placements are spread over the cell: 0 first, none repeated.
#[test]
fn placements_are_spread_over_the_cell() {
    assert_eq!(shift(0), [0.0; 3]);
    let s: Vec<[f64; 3]> = (0..8).map(shift).collect();
    assert!(s.iter().flatten().all(|v| (0.0..1.0).contains(v)));
    assert!((1..8).all(|k| (0..k).all(|j| s[j].iter().zip(&s[k]).any(|(a, b)| (a - b).abs() > 0.05))), "{s:?}");
}
