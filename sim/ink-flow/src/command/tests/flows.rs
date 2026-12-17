//! Flows run end to end (most on a GPU): their bands, and claims decided on them.

use super::*;

pub(super) fn cube(across: f64, speed: f64, steps: &str) -> String {
    let l = across;
    format!(
        "(import \"std\")\n(def cube (box {l} {l} {l}))\n(flow wind (shape (subtract (move (box {} {} {}) {} 0 0) cube)) (fluid air) (res 1){steps}\n  \
             (faces (x (free {speed}mm/s 0 0)) (y (free {speed}mm/s 0 0)) (z (free {speed}mm/s 0 0))))",
        14.0 * l,
        6.0 * l,
        6.0 * l,
        3.0 * l
    )
}

fn band_of(src: &str) -> (J, ink_lang::Doc, ink_core::eval::Ctx) {
    band_at(src, &[])
}

/// `band_of`, `ink flow` given `args` as well (`--res 1`).
fn band_at(src: &str, args: &[&str]) -> (J, ink_lang::Doc, ink_core::eval::Ctx) {
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let load = || ink_lang::Doc::load_str_in(&REGISTRY, src, "test", std::path::Path::new("."), &[]).unwrap();
    let doc = load();
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut session = ModelView::new(load(), ctx.clone());
    let words: Vec<String> = ["flow", "test"].iter().chain(args).map(|w| w.to_string()).collect();
    let out = cmd_flow(&mut session, &Args::parse(&words)).unwrap();
    (out, doc, ctx)
}

/// examples/pipe.ink (its flow alone) on cells of 1 mm, 2 per radius:
/// cells of 4 mm close the bore, so `ink flow` runs its placements at
/// 1.41 mm instead, and the band's grid part is from three cell sizes,
/// covering the bore's pressure drop on cells of 0.0625 mm (605.1 Pa;
/// Hagen-Poiseuille 605). On an RTX 3080: 752.8 Pa, -350 to 1856 (from
/// 1 and 2 mm alone, 3 |x - x2| made it +-2625%), in 4 s.
#[test]
fn a_bore_whose_four_times_cells_close_it_is_banded_from_three_sizes() {
    let src: String = include_str!("../../../../examples/pipe.ink").lines().filter(|l| !l.starts_with("(body")).map(|l| format!("{l}\n")).collect();
    let (out, ..) = band_at(&src, &["--res", "1"]);
    let b = &out["band"];
    let r = b["rows"].as_array().unwrap().iter().find(|r| r["of"] == "results.pressure_drop_mpa").unwrap_or_else(|| panic!("{b}"));
    eprintln!("{r}");
    assert_eq!(r["grid"]["cells_mm"], json!([1.0, std::f64::consts::SQRT_2, 2.0]), "{b}");
    let (lo, hi) = (r["low"].as_f64().unwrap(), r["high"].as_f64().unwrap());
    assert!(lo <= 6.051e-4 && 6.051e-4 <= hi && (hi - lo) / 2.0 < 2.0 * r["mean"].as_f64().unwrap(), "{b}");
    assert!(b["incomplete"].as_str().unwrap().contains("for want of four times it"), "{b}");
}

/// A cube 8 cells across in a free stream at Reynolds 100 (steady): the
/// drag `ink flow` answers comes with a band from four placements and
/// each at twice the cell size, which covers its drag at placements it did
/// not run.
#[test]
fn a_cubes_band_covers_its_drag_at_placements_it_did_not_run() {
    let (out, mut doc, ctx) = band_of(&cube(8.0, 187.5, ""));
    let b = &out["band"];
    let r = b["rows"].as_array().unwrap().iter().find(|r| r["of"] == "results.force_on_solid_n.x").unwrap_or_else(|| panic!("{b}"));
    let (lo, hi) = (r["low"].as_f64().unwrap(), r["high"].as_f64().unwrap());
    let seen: Vec<f64> = r["placement"]["values"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    assert!(seen.len() == 4 && seen.iter().any(|v| *v != seen[0]) && b.get("incomplete").is_none(), "the lattice did not move: {b}");
    for shift in [[0.5; 3], [0.25; 3], [0.125, 0.875, 0.375]] {
        let sol = crate::run_with(&mut doc, &ctx, "wind", None, None, shift, false, &mut |_| true).unwrap();
        let fx = sol.report.force[0];
        eprintln!("shift {shift:?}: {fx:.4e} N, band {lo:.4e} to {hi:.4e} (seen {seen:?})");
        assert!(lo <= fx && fx <= hi, "shift {shift:?}: {fx} outside {lo}..{hi}: {r}");
    }
}

/// Claims on the cube's `drag` (Reynolds 100, 8 across, steady) are
/// answered on its band: under 1 N holds, over 1 N fails, under a value
/// inside its band is unknown, naming what dominates; a flow with one
/// port gives no `pressure-drop`.
#[test]
fn a_claim_on_a_flows_drag_holds_only_across_its_band() {
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let src = format!("{}\n(require light (drag wind < 1N))\n(require heavy (drag wind > 1N))\n(require near (drag wind < 2.1e-6N))", cube(8.0, 187.5, ""));
    let doc = ink_lang::Doc::load_str_in(&REGISTRY, &src, "test", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut v = ModelView::new(doc, ctx);
    let answers = ink_lang::claims::run_asserts(&mut v, None, false, ink_lang::claims::ClaimOptions::default()).unwrap().asserts;
    use ink_lang::claims::Status::*;
    let status: Vec<_> = answers.iter().map(|a| a.check.status).collect();
    let near = &answers[2].check;
    eprintln!("{near:?}");
    assert_eq!(status, [Holds, Fails, Unknown], "{answers:?}");
    assert!(
        // (undecided because its band straddles the bound: the kernel's
        // words for it are its own, and its tests')
        matches!(&near.evidence, ink_lang::claims::Evidence::Metric { measured, undecided: Some(_), .. }
            if measured.band.as_ref().is_some_and(|b| b.low < 2.1e-6 && 2.1e-6 < b.high)),
        "{near:?}"
    );
    // its answer's band is the one it was decided on: the placements'
    // and the grid's parts, its low and high widened by the grid error
    // (it gave the placements' part alone)
    let j = ink_lang::answer::check_json(near, &[]);
    let (b, e) = (&j["band"], j["grid_error"].as_f64().unwrap_or_else(|| panic!("{j}")));
    let ink_lang::claims::Evidence::Metric { measured, .. } = &near.evidence else { unreachable!() };
    let m = measured.band.as_ref().unwrap();
    assert!(
        b["half_widths"]["grid"].as_f64().is_some_and(|g| g >= e)
            && (b["low"].as_f64().unwrap() - (m.low - e)).abs() < 1e-12
            && (b["high"].as_f64().unwrap() - (m.high + e)).abs() < 1e-12,
        "{b}"
    );
    let e =
        ink_lang::Doc::load_str_in(&REGISTRY, &format!("{}\n(require p (pressure-drop wind < 1))", cube(8.0, 187.5, "")), "test", std::path::Path::new("."), &[]).err().unwrap();
    assert!(e.message.contains("does not give 'pressure-drop'"), "{e:?}");
}

/// examples/pipe.ink with claims on its largest speed: oil through a
/// bore 4 mm across at 2 mL/s, 8 cells per radius (0.25 mm), steady.
fn pipe_with(claims: &str) -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/pipe.ink");
    format!("{}\n{claims}", std::fs::read_to_string(path).unwrap())
}

/// Claims on the pipe's `max-speed` are answered on its band, as drag's
/// are: Hagen-Poiseuille puts it on the axis at 2 Q / (pi r^2), 318.3
/// mm/s; the placements read 317.6 to 319.7, their means on cells of
/// 0.25, 0.5 and 1 mm 318.9, 323.8 and 333.9 (2026-11-28, RTX 3080).
/// Under 400 mm/s holds, over it fails; under 319, inside the
/// placements' spread, is unknown; and so is under 325, above the
/// placements' band but inside the grid's error, which coarser cells
/// drifting up give: the placements alone would have held it.
#[test]
fn a_claim_on_a_flows_largest_speed_holds_only_across_its_band() {
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let src = pipe_with(
        "(require slow (max-speed feed < 400mm/s))\n(require fast (max-speed feed > 400mm/s))\n\
             (require placed (max-speed feed < 319mm/s))\n(require drifting (max-speed feed < 325mm/s))",
    );
    let doc = ink_lang::Doc::load_str_in(&REGISTRY, &src, "test", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut v = ModelView::new(doc, ctx);
    let answers = ink_lang::claims::run_asserts(&mut v, None, false, ink_lang::claims::ClaimOptions::default()).unwrap().asserts;
    use ink_lang::claims::Status::*;
    let status: Vec<_> = answers.iter().map(|a| a.check.status).collect();
    for a in &answers {
        eprintln!("{}: {:?} {}", a.name, a.check.status, ink_lang::answer::check_json(&a.check, &[])["band"]);
    }
    assert_eq!(status, [Holds, Fails, Unknown, Unknown], "{answers:?}");
    // each is undecided where its band, the placements' widened by the
    // grid error, holds its bound; the drifting one's placements' part
    // alone lies under it, and Hagen-Poiseuille's speed inside
    for (a, bound) in answers[2..].iter().zip([319.0, 325.0]) {
        let ink_lang::claims::Evidence::Metric { measured, undecided: Some(_), .. } = &a.check.evidence else { panic!("{}: {:?}", a.name, a.check) };
        let placed = measured.band.as_ref().unwrap();
        let j = ink_lang::answer::check_json(&a.check, &[]);
        let (low, high) = (j["band"]["low"].as_f64().unwrap(), j["band"]["high"].as_f64().unwrap());
        assert!(low < 318.3 && 318.3 < high && low < bound && bound < high, "{}: {j}", a.name);
        if bound == 325.0 {
            assert!(placed.high < bound, "the placements' part alone holds it: {placed:?}");
        }
    }
}

/// The pipe's largest speed decides nothing without its band, or where
/// its flow did not settle: run at one placement it has no value (its
/// band not measured), and stopped 200 steps in, a claim that holds on
/// the settled flow is unknown, saying it was still changing.
#[test]
fn a_largest_speed_without_its_band_or_a_settled_flow_decides_nothing() {
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let mut doc = ink_lang::Doc::load_str_in(&REGISTRY, &pipe_with(""), "test", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let (sol, out, band) = banded(&mut doc, &ctx, "feed", Some(0.5), None, 1, false, true).unwrap();
    assert!(sol.failure().is_none() && out["band"].is_null() && band.is_none(), "{out}");
    let m = ink_lang::Outcome::metric(&crate::forms::SolvedFlow(sol, band), "max-speed").unwrap();
    assert!(m.value.as_ref().is_err_and(|e| e.contains("one placement")) && m.band.is_none(), "{m:?}");

    let src = pipe_with("(require slow (max-speed feed < 400mm/s))").replace("(res 0.25))", "(res 0.25) (steps 200))");
    let mut doc = ink_lang::Doc::load_str_in(&REGISTRY, &src, "test", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    // (its own metric says it was still changing, not that an unsteady
    // flow's oscillations alias: a claim puts the kernel's `failure`
    // over it, but the metric read alone says the same)
    let (sol, _, band) = banded(&mut doc, &ctx, "feed", None, None, 1, false, true).unwrap();
    let m = ink_lang::Outcome::metric(&crate::forms::SolvedFlow(sol, band), "max-speed").unwrap();
    assert!(m.value.as_ref().is_err_and(|e| e.contains("still changing") && !e.contains("alias")), "{m:?}");
    let mut v = ModelView::new(doc, ctx);
    let answers = ink_lang::claims::run_asserts(&mut v, None, false, ink_lang::claims::ClaimOptions::default()).unwrap().asserts;
    let c = &answers[0].check;
    assert!(
        c.status == ink_lang::claims::Status::Unknown
            && matches!(&c.evidence, ink_lang::claims::Evidence::Metric { measured, .. }
                if measured.value.as_ref().is_err_and(|e| e.contains("still changing") && !e.contains("alias"))),
        "{c:?}"
    );
}

/// A size one placement answered at has no mean, in `ink flow`'s band
/// as in a claim's grid: the grid of each size is the flow run at its
/// placements alone and read by `forms::SolvedFlow::metric_of`, which
/// has no value without a band, and a band takes two. Means 10, 9 and 6
/// with 4, 4 and 1 placements answering read 8.75 to 11.25 by `ink
/// flow`, its 4h mean taken as known exactly, where a claim's 4h grid
/// read nothing and its ladder went finer. One run
/// of the pipe gives the solve each grid's band is put on.
#[test]
fn a_size_one_placement_answered_at_is_no_mean_to_ink_flow_or_a_claim() {
    use ink_lang::{Outcome, Package};
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let mut doc = ink_lang::Doc::load_str_in(&REGISTRY, &pipe_with(""), "test", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let (sol, ..) = banded(&mut doc, &ctx, "feed", Some(0.5), None, 1, false, true).unwrap();
    assert!(sol.failure().is_none(), "{:?}", sol.failure());
    let mut flow = crate::forms::SolvedFlow(sol, None);
    let key = [Metric::PressureDrop];
    let none = [None, None, None, None];
    let at = |m: f64, gave: usize| -> Members {
        [m - 0.02, m + 0.02, m - 0.01, m + 0.01]
            .iter()
            .enumerate()
            .map(|(k, x)| if k < gave { Ok(Member { numbers: Vec::new(), metrics: vec![(Metric::PressureDrop, *x)] }) } else { Err("not steady".into()) })
            .collect()
    };
    for gave in [[4, 4, 1], [4, 1, 4], [1, 4, 4], [4, 4, 2], [4, 2, 4], [2, 4, 4], [4, 4, 4]] {
        let means = [10.0, 9.0, 6.0];
        let stated = super::super::band(&[], &key, &[at(means[0], gave[0]), at(means[1], gave[1]), at(means[2], gave[2]), Vec::new()], 1.0, 1.0, true, &none, None);
        let row = stated.metric(&key[0]).unwrap();
        let grids: Vec<ink_lang::Measured> = (0..3)
            .map(|l| {
                flow.1 = Some(super::super::band(&[], &key, &[at(means[l], gave[l]), Vec::new(), Vec::new(), Vec::new()], 1.0, 1.0, false, &none, None));
                flow.metric("pressure-drop").unwrap()
            })
            .collect();
        let read = grids.iter().all(|g| g.value.is_ok());
        assert_eq!(row.half.is_some(), read, "{gave:?}: {:?} by `ink flow`, {:?} a claim's", row.grid, grids.iter().map(|g| &g.value).collect::<Vec<_>>());
        if read {
            let (e, how) = crate::Flow.metric_grid_error("pressure-drop", [&grids[0], &grids[1], &grids[2]]).unwrap();
            let g = row.grid.unwrap();
            assert!(g.0 == e && g.1 == how && row.half == Some(row.placement.unwrap() + e), "{gave:?}: {g:?} by `ink flow`, {e} ({how}) a claim's");
        } else {
            assert!(row.half.is_none() && row.grid.is_none() && stated.incomplete.is_some(), "{gave:?}: {:?} {:?}", row.grid, stated.incomplete);
        }
    }
}

/// The example manifold's ports are slices 0.5 mm deep at its passages'
/// ends, thinner than its band's coarser cells (0.8 and 1.6 mm): its
/// lattice set up at each of its placements and each cell size of its
/// band (geometry only, no GPU), every port touches the fluid, and the
/// fluid joins them all as it does at the answer's. (A port held only
/// the nodes inside its region: at 0.8 mm two placements lost a port,
/// at 1.6 mm all four.)
#[test]
fn the_manifolds_ports_touch_its_fluid_at_every_placement_and_cell_size() {
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../examples/manifold.ink");
    let src = std::fs::read_to_string(path).unwrap();
    let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.."));
    let mut doc = ink_lang::Doc::load_str_in(&REGISTRY, &src, "manifold", root, &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let base = crate::preflight(&mut doc, &ctx, "split", None, shift(0)).unwrap().1;
    let mut bad = vec![];
    for level in 0..3u32 {
        for k in 0..PLACEMENTS {
            let got = crate::preflight(&mut doc, &ctx, "split", Some(0.4 * (1u32 << level) as f64), shift(k)).map(|p| p.1);
            eprintln!("{} mm, placement {}: {got:?}", 0.4 * (1u32 << level) as f64, k + 1);
            if got.as_ref() != Ok(&base) {
                bad.push((level, k, got));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// A claim on a flow's field is not decided: the field is one placement
/// of the lattice, with no band (a claim on a metric holds only across
/// its band). Oil through a bore, its speed far under the bound
/// everywhere: the claim is unknown, saying why, where it held on the one
/// placement's samples; the field itself still reads. So is a claim on a
/// grid baked or redistanced from it, or baked from that bake: the
/// refusal is the grid's own (they held).
#[test]
fn a_claim_on_a_flows_field_is_not_decided_without_a_band() {
    static REGISTRY: ink_lang::Registry = ink_lang::Registry::new(&[&crate::Flow]);
    let src = "(import \"std\")
(flow p (shape (max (- (len2 y z) 2) (- (abs x) 4))) (fluid oil) (res 0.5) (inlet in (region (+ x 3.5)) (pressure 20Pa)) (outlet out (region (- 3.5 x))))
(def fast (- (study-field p speed) 1000000))
(require safe (subset (probe 0 0 0) fast))
(def baked (grid-bake (max (box 2 2 2) fast) (res 0.5)))
(require baked-safe (subset (probe 0 0 0) baked))
(def redist (redistance (max (box 2 2 2) fast) (res 0.5)))
(require redist-safe (subset (probe 0 0 0) redist))
(def again (grid-bake (max (box 2 2 2) baked) (res 0.5)))
(require again-safe (subset (probe 0 0 0) again))";
    let doc = ink_lang::Doc::load_str_in(&REGISTRY, src, "test", std::path::Path::new("."), &[]).unwrap_or_else(|e| panic!("{e:?}"));
    let ctx = doc.ctx(&[], 0.0).unwrap();
    let mut v = ModelView::new(doc, ctx);
    let answers = ink_lang::claims::run_asserts(&mut v, None, false, ink_lang::claims::ClaimOptions::default()).unwrap().asserts;
    assert_eq!(answers.len(), 4);
    for a in &answers {
        let c = &a.check;
        eprintln!("{}: {:?}", a.name, c.status);
        assert!(
            c.status == ink_lang::claims::Status::Unknown
                && matches!(&c.evidence, ink_lang::claims::Evidence::Unsolved(e) if e.message.contains("first placement") && e.message.contains("pressure-drop")),
            "{}: {c:?}",
            a.name
        );
    }
}

/// The cube 16 cells across at Reynolds 1000, its wake unsteady, whose
/// Cd follows where the lattice sits among the cells: its band is
/// measured from every placement and the runs at twice and four times
/// the cell size, and covers that spread. At 80,000 steps every run is
/// stationary (`stats::Window::stationary`; the slowest by about
/// 69,000): the placements read Cd 0.999, 0.865, 1.144 and 0.836, the
/// band 0.961 +- 1.005 (the placements' part 0.503, the grid's no
/// less), 44 minutes on an RTX 3080 (2026-11-26). At 20,000 steps
/// no run was stationary and no band was measured; with MSER-5's cut
/// alone deciding, whether a run counted followed the check its steps
/// ran out at.
#[test]
#[ignore = "44 minutes on an RTX 3080 (passes): run when the averaging or the band changes"]
fn the_cube_whose_drag_follows_its_placement_has_a_band_that_covers_it() {
    // Cd's dynamic pressure times area: air at 937.5 mm/s on 16 x 16 mm
    let qa = 0.5 * 1.204 * 0.9375f64.powi(2) * 16e-3f64.powi(2);
    let (out, ..) = band_of(&cube(16.0, 937.5, " (steps 80000)"));
    let b = &out["band"];
    eprintln!("{}", serde_json::to_string_pretty(b).unwrap());
    let r = b["rows"].as_array().unwrap().iter().find(|r| r["of"] == "results.force_on_solid_n.x").unwrap_or_else(|| panic!("{b}"));
    let seen = r["placement"]["values"].as_array().map_or(0, |v| v.iter().filter(|v| v.is_f64()).count());
    let (Some(lo), Some(hi)) = (r["low"].as_f64(), r["high"].as_f64()) else { panic!("no band measured: {}", b["incomplete"]) };
    assert!(seen == 4 && b.get("incomplete").is_none(), "measured from {seen} placements of 4: {b}");
    assert!(lo / qa <= 0.840 && 1.178 <= hi / qa, "Cd band {} to {}", lo / qa, hi / qa);
}
