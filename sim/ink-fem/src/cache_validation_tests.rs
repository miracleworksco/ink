use super::*;
use crate::cached::{Cached, REPORTS, cached_landing, cached_solution};
use crate::report::{HeldIssue, Subject};

fn tiny_setup(load_name: &str, fix_name: &str) -> (Setup, Ctx) {
    use ink_core::graph::{Graph, NodeId, UnOp, Var};
    let mut g = Graph::new();
    let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
    let less = |g: &mut Graph, a: NodeId, k: f64| {
        let a = g.un(UnOp::Abs, a);
        let k = g.constant(k);
        g.sub(a, k)
    };
    let (bx, by, bz) = (less(&mut g, x, 2.0), less(&mut g, y, 1.0), less(&mut g, z, 1.0));
    let m = g.max(bx, by);
    let shape = g.max(m, bz);
    let one = g.constant(1.0);
    let left = g.add(x, one);
    let right = g.sub(one, x);
    let e = g.constant(1000.0);
    let t = |n: NodeId| Arc::new(Tape::new(&g, n));
    let setup = Setup {
        physics: Physics::Elastic { nu: 0.0 },
        shape: t(shape),
        coef: t(e),
        coef_const: Some(1000.0),
        nu: None,
        strength: None,
        body: None,
        fixes: vec![Fix {
            boundary: Boundary::Unspecified,
            name: fix_name.into(),
            region: RegionSel::Field(t(left)),
            dofs: [true; 3],
            value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
            film: None,
            normal: false,
            free: vec![],
            rigid: false,
        }],
        loads: vec![Load { name: load_name.into(), region: RegionSel::Field(t(right)), total: [0.0, 0.0, -1.0], total_t: None, pressure: None, torque: None }],
        lo: [-2.0, -1.0, -1.0],
        hi: [2.0, 1.0, 1.0],
        h: 1.0,
        pressure_grid: 1.0,
        tol: 1e-8,
        support_margin: 1.0,
        modes: 0,
        density: None,
        transient: None,
        split_as: None,
        both_ways: false,
    };
    (setup, Ctx::new(0.0, vec![]))
}

/// What a study's cells are sampled from, each to change alone: a bar with a bore, its faces off the
/// grid's planes (cut cells, each with a field of its own), held past one end and pushed at the other.
#[derive(Clone, Copy)]
pub(crate) struct Bar {
    pub(crate) half: f64,
    pub(crate) h: f64,
    pub(crate) e: f64,
    pub(crate) held_past: f64,
    pub(crate) push: f64,
    /// A fin thinner than a cell on its end: cells split to the floor.
    pub(crate) fin: bool,
    /// Stiffer above z = 0.1, a plane inside its cells.
    pub(crate) layered: bool,
}

impl Bar {
    pub(crate) const BORED: Bar = Bar { half: 1.8, h: 0.5, e: 1000.0, held_past: 1.0, push: -1.0, fin: false, layered: false };

    /// A slab across the bar to refine.
    pub(crate) fn slab() -> Refinement {
        use ink_core::graph::{Graph, UnOp, Var};
        let mut g = Graph::new();
        let (x, at, half) = (g.var(Var::X), g.constant(0.8), g.constant(0.02));
        let from = g.sub(x, at);
        let off = g.un(UnOp::Abs, from);
        let slab = g.sub(off, half);
        Refinement { region: Arc::new(Tape::new(&g, slab)), res: 0.2 }
    }

    pub(crate) fn setup(self) -> (Setup, Ctx) {
        use ink_core::graph::{Graph, NodeId, UnOp, Var};
        let mut g = Graph::new();
        let (x, y, z) = (g.var(Var::X), g.var(Var::Y), g.var(Var::Z));
        let slab = |g: &mut Graph, a: NodeId, at: f64, half: f64| {
            let at = g.constant(at);
            let from = g.sub(a, at);
            let off = g.un(UnOp::Abs, from);
            let half = g.constant(half);
            g.sub(off, half)
        };
        let block = |g: &mut Graph, at: f64, half: [f64; 3]| {
            let (bx, by, bz) = (slab(g, x, at, half[0]), slab(g, y, 0.0, half[1]), slab(g, z, 0.0, half[2]));
            let m = g.max(bx, by);
            g.max(m, bz)
        };
        let mut shape = block(&mut g, 0.0, [self.half, 0.9, 0.7]);
        let (x2, y2) = (g.un(UnOp::Square, x), g.un(UnOp::Square, y));
        let r2 = g.add(x2, y2);
        let (r, bore) = (g.un(UnOp::Sqrt, r2), g.constant(0.35));
        let hole = g.sub(bore, r);
        shape = g.max(shape, hole);
        let mut reach = self.half;
        if self.fin {
            let fin = block(&mut g, self.half + 0.4, [0.4, 0.06, 0.7]);
            shape = g.min(shape, fin);
            reach += 0.8;
        }
        let past = g.constant(self.held_past);
        let held = g.add(x, past);
        let pushed = g.sub(past, x);
        let soft = g.constant(self.e);
        let coef = if self.layered {
            let (level, stiff) = (g.constant(0.1), g.constant(3.0 * self.e));
            let below = g.sub(z, level);
            g.select(below, soft, stiff)
        } else {
            soft
        };
        let t = |n: NodeId| Arc::new(Tape::new(&g, n));
        let setup = Setup {
            physics: Physics::Elastic { nu: 0.3 },
            shape: t(shape),
            coef: t(coef),
            coef_const: (!self.layered).then_some(self.e),
            nu: None,
            strength: None,
            body: None,
            fixes: vec![Fix {
                boundary: Boundary::Unspecified,
                name: "wall".into(),
                region: RegionSel::Field(t(held)),
                dofs: [true; 3],
                value: [Held::Number(0.0), Held::Number(0.0), Held::Number(0.0)],
                film: None,
                normal: false,
                free: vec![],
                rigid: false,
            }],
            loads: vec![Load { name: "push".into(), region: RegionSel::Field(t(pushed)), total: [0.0, 0.0, self.push], total_t: None, pressure: None, torque: None }],
            lo: [-self.half, -0.9, -0.7],
            hi: [reach, 0.9, 0.7],
            h: self.h,
            pressure_grid: self.h,
            tol: 1e-8,
            support_margin: 1.0,
            modes: 0,
            density: None,
            transient: None,
            split_as: None,
            both_ways: false,
        };
        (setup, Ctx::new(0.0, vec![]))
    }
}

/// `test` (ignored, of this module) alone in a process with a cache of its own, the cache on.
fn alone_with_a_cache(test: &str) {
    alone_with_a_cache_and(test, &[]);
}

fn alone_with_a_cache_and(test: &str, env: &[(&str, &str)]) {
    let dir = std::env::temp_dir().join(format!("ink-fem-{test}-{}", std::process::id()));
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("cache_validation_tests::{test}"), "--ignored"])
        .env("XDG_CACHE_HOME", &dir)
        .env_remove("INK_NO_CACHE")
        .envs(env.iter().copied())
        .output()
        .unwrap();
    _ = std::fs::remove_dir_all(&dir);
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
}

/// How many entries the cache holds of `kind`.
fn entries(kind: &str) -> usize {
    let dir = std::path::PathBuf::from(std::env::var_os("XDG_CACHE_HOME").unwrap()).join("ink").join(kind);
    std::fs::read_dir(dir).map_or(0, |d| d.filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().ends_with(".json.z")).count())
}

fn sampled() -> usize {
    crate::solve::sampling::TIMES.load(std::sync::atomic::Ordering::Relaxed)
}

#[test]
fn cells_distinguish_shape_and_material_even_on_the_same_grid() {
    let bar = Bar { layered: true, ..Bar::BORED };
    let (mut setup, ctx) = bar.setup();
    let key = |s: &Setup| SetupRef::from(s).cells_mem_key(&ctx).unwrap();
    let first = key(&setup);
    // Change only the tape, leaving both the grid bounds and the constant shortcuts alone.
    setup.shape = Bar { half: 1.7, ..bar }.setup().0.shape;
    assert_ne!(first, key(&setup));
    setup.shape = bar.setup().0.shape;
    setup.coef = Bar { e: 2000.0, ..bar }.setup().0.coef;
    assert_ne!(first, key(&setup));
}

/// A solve whole (its fields, cells, report and all), its timings and whether it was cached apart.
fn as_solved(mut sol: Solution) -> String {
    (sol.report.cached, sol.report.setup_ms, sol.report.solve_ms) = (false, 0.0, 0.0);
    let r = &mut sol.report;
    [&mut r.buckle, &mut r.modeled_buckle, &mut r.buckle_reversed].into_iter().flatten().for_each(|b| b.ms = 0.0);
    serde_json::to_string(&sol).unwrap()
}

/// `sol` is the cold solve to the bit.
fn alike(sol: Solution, cold: Solution, what: &str) {
    let (sol, cold) = (as_solved(sol), as_solved(cold));
    assert!(sol == cold, "{what} is not the cold solve, {}", parting(&sol, &cold));
}

/// Where two solves part, for a failed comparison's message.
fn parting(a: &str, b: &str) -> String {
    let at = a.bytes().zip(b.bytes()).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
    let near = |s: &str| s.get(at.saturating_sub(200)..(at + 100).min(s.len())).unwrap_or("").to_string();
    format!("at {at} of {} and {}:\n{}\n{}", a.len(), b.len(), near(a), near(b))
}

#[test]
fn a_solve_starts_from_the_cells_its_setup_kept_and_answers_as_a_cold_solve() {
    alone_with_a_cache("the_cells_a_setup_kept_serve_its_solve");
}

#[test]
#[ignore = "run by a_solve_starts_from_the_cells_its_setup_kept_and_answers_as_a_cold_solve, in a cache of its own"]
fn the_cells_a_setup_kept_serve_its_solve() {
    for refinements in [vec![], vec![Bar::slab()]] {
        let refined = !refinements.is_empty();
        let (kept_before, sampled_before) = (entries("cells"), sampled());
        let study = |bar: Bar| {
            let (setup, ctx) = bar.setup();
            (setup.with_refinements(if refined { vec![Bar::slab()] } else { vec![] }), ctx)
        };
        let (setup, ctx) = study(Bar::BORED);
        // The setup samples the cells and keeps them: its loads are landed, nothing of it is solved.
        let landing = set_up_cached(&setup, &ctx).unwrap();
        assert_eq!((sampled() - sampled_before, entries("cells") - kept_before), (1, 1));
        assert!(!landing.report.cached && landing.report.reactions.is_empty() && !landing.report.applied.is_empty());
        assert!(solved_report(&setup, &ctx).is_none() && (refined || entries("studies") + entries(REPORTS) == 0), "a setup alone left a solve");
        // Its solve samples none, and is the cold solve to the bit: fields, cells, reactions, report.
        let sol = solve_cached_checked(&setup, &ctx).unwrap();
        assert_eq!(sampled() - sampled_before, 1, "a solve after its setup sampled the cells again");
        assert!(!sol.report.cached && sol.report.settled() && sol.report.reactions.len() == 1 && sol.report.reactions[0].1[2].abs() > 0.5, "{:?}", sol.report.reactions);
        assert!(sol.report.cells_refined > 0 || !refined);
        let cold = solve_checked(&setup, &ctx).unwrap();
        assert_eq!(sampled() - sampled_before, 2, "a solve with no cache samples its cells");
        alike(sol.clone(), cold, "a solve from its setup's cells");
        // The setup is still a setup: served as it was landed, with no reaction; the solve's are its own.
        let again = set_up_cached(&setup, &ctx).unwrap();
        assert!(again.report.cached && again.report.reactions.is_empty());
        assert_eq!(as_set_up(again), as_set_up(landing));
        assert_eq!(solved_report(&setup, &ctx).map(|r| r.reactions), Some(sol.report.reactions.clone()));

        // A different load needs its own landing, reactions and solution, but no new cells.
        let (loaded, ctx) = study(Bar { push: -2.0, ..Bar::BORED });
        let (kept, before) = (entries("cells"), sampled());
        let landing = set_up_cached(&loaded, &ctx).unwrap();
        assert!(!landing.report.cached && solved_report(&loaded, &ctx).is_none());
        let changed = solve_cached_checked(&loaded, &ctx).unwrap();
        assert!(!changed.report.cached);
        assert_eq!((entries("cells"), sampled()), (kept, before), "a load edit sampled the cells again");
        assert_eq!(as_set_up(landing), as_set_up(set_up(&loaded, &ctx).unwrap()));
        alike(changed, solve_checked(&loaded, &ctx).unwrap(), "a changed load");

        // What the cells sample, changed after the setup: sampled anew, never the setup's cells.
        let changed = [
            ("a shape dimension", Bar { half: 1.7, ..Bar::BORED }),
            ("the cell size", Bar { h: 0.4, ..Bar::BORED }),
            ("the material", Bar { e: 2000.0, ..Bar::BORED }),
            ("a material's layers", Bar { layered: true, ..Bar::BORED }),
            ("a hold", Bar { held_past: 0.6, ..Bar::BORED }),
        ];
        for (what, bar) in changed {
            let (setup, ctx) = study(bar);
            let (kept, before) = (entries("cells"), sampled());
            let sol = solve_cached_checked(&setup, &ctx).unwrap();
            assert_eq!((sampled() - before, entries("cells") - kept), (1, 1), "{what} changed, and its solve did not sample its own cells");
            assert!(!sol.report.cached);
            alike(sol, solve_checked(&setup, &ctx).unwrap(), what);
        }
        // More or fewer refinements are other cells.
        let (plain, ctx) = Bar::BORED.setup();
        let other = plain.with_refinements(if refined { vec![] } else { vec![Bar::slab(), Bar::slab()] });
        let (kept, before) = (entries("cells"), sampled());
        set_up_cached(&other, &ctx).unwrap();
        assert_eq!((sampled() - before, entries("cells") - kept), (if refined { 0 } else { 1 }, if refined { 0 } else { 1 }), "refined {refined}");

        // The tolerance is not the cells' (`cached::cells_key`): another's solve, and its setup, start
        // from them and answer as cold ones do.
        let (mut tight, ctx) = study(Bar::BORED);
        tight.tol = 1e-10;
        let (kept, before) = (entries("cells"), sampled());
        let landing = set_up_cached(&tight, &ctx).unwrap();
        let sol = solve_cached_checked(&tight, &ctx).unwrap();
        assert_eq!((sampled() - before, entries("cells") - kept), (0, 0), "another tolerance sampled the cells again");
        assert!(!landing.report.cached && !sol.report.cached && sol.report.settled() && sol.report.residual <= 1e-10);
        assert_eq!(as_set_up(landing), as_set_up(set_up(&tight, &ctx).unwrap()));
        alike(sol, solve_checked(&tight, &ctx).unwrap(), "a solve to another tolerance from the setup's cells");
    }
}

#[test]
fn a_setup_on_one_of_rayons_threads_does_not_wait_on_the_pool_to_keep_its_cells() {
    // One worker: the setup runs on it, so nothing its cells' writer asks of the pool is ever run.
    alone_with_a_cache_and("cells_are_kept_from_the_pools_only_thread", &[("RAYON_NUM_THREADS", "1")]);
}

#[test]
#[ignore = "run by a_setup_on_one_of_rayons_threads_does_not_wait_on_the_pool_to_keep_its_cells, in a cache of its own"]
fn cells_are_kept_from_the_pools_only_thread() {
    assert_eq!(rayon::current_num_threads(), 1);
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (setup, ctx) = Bar::BORED.setup();
        // As claims are solved side by side: on the pool's own threads.
        let kept: Vec<bool> = [(); 2].par_iter().map(|_| set_up_cached(&setup, &ctx).is_ok()).collect();
        _ = done.send(kept);
    });
    let kept = wait.recv_timeout(std::time::Duration::from_secs(120)).expect("a setup on the pool's only thread waits for its cells' writer, which waits for the pool");
    assert_eq!((kept, entries("cells")), (vec![true, true], 1));
}

#[test]
fn cells_a_time_limit_cut_short_are_not_kept() {
    alone_with_a_cache("a_stop_while_the_cells_are_sampled_keeps_none");
}

#[test]
#[ignore = "run by cells_a_time_limit_cut_short_are_not_kept, in a cache of its own"]
fn a_stop_while_the_cells_are_sampled_keeps_none() {
    use crate::solve::sampling::THEN;
    let (setup, ctx) = Bar::BORED.setup();
    // The limit passes while the cells are sampled (those left are skipped: the cells are partial), and
    // again with the limit reset before they would be kept, as `ink mcp`'s next call resets it.
    let passes: [fn(); 2] = [ink_kernel::stop::now, || {
        ink_kernel::stop::now();
        ink_kernel::stop::reset();
    }];
    for pass in passes {
        *THEN.lock().unwrap() = Some(pass);
        assert!(set_up_cached(&setup, &ctx).is_err_and(|e| e.is_stopped()));
        ink_kernel::stop::reset();
        *THEN.lock().unwrap() = Some(pass);
        assert!(solve_cached_checked(&setup, &ctx).is_err_and(|e| e.is_stopped()));
        ink_kernel::stop::reset();
        assert_eq!(entries("cells") + entries("cell-batches") + entries("setups") + entries("studies"), 0, "a stopped setup left an entry");
    }
    *THEN.lock().unwrap() = None;
    // So the solve after samples its own, and answers as a cold one.
    let before = sampled();
    let sol = solve_cached_checked(&setup, &ctx).unwrap();
    assert_eq!((sampled() - before, entries("cells")), (1, 1));
    alike(sol, solve_checked(&setup, &ctx).unwrap(), "the solve after a stopped one");
}

#[test]
fn malformed_cached_ordinals_miss_cleanly() {
    let (orig, ctx) = tiny_setup("old_load", "old_fix");
    let (renamed, _) = tiny_setup("new_load", "new_fix");
    let sol = solve_checked(&orig, &ctx).unwrap();
    let landing = set_up(&orig, &ctx).unwrap();

    let cached: Cached = serde_json::from_slice(&serde_json::to_vec(&Cached { tol: orig.tol, solution: sol.clone() }).unwrap()).unwrap();
    let served = cached_solution(cached, &renamed, 42).expect("valid cached solution hits");
    assert!(served.report.cached);
    assert_eq!(served.report.applied[0].0, "new_load");
    assert_eq!(served.report.reactions[0].0, "new_fix");

    let back_landing: Landing = serde_json::from_slice(&serde_json::to_vec(&landing).unwrap()).unwrap();
    let served_landing = cached_landing(back_landing, &renamed).expect("valid cached landing hits");
    assert!(served_landing.report.cached);
    assert_eq!(served_landing.report.applied[0].0, "new_load");

    let mut bad_sol = sol;
    bad_sol.report.incomplete.push(Incomplete::Held(HeldIssue::AbsorbedSlivers { fix: 9, volume: 0.1, cells: 1, at: [0.0; 3] }));
    let bad_cached: Cached = serde_json::from_slice(&serde_json::to_vec(&Cached { tol: orig.tol, solution: bad_sol }).unwrap()).unwrap();
    assert!(cached_solution(bad_cached, &renamed, 42).is_none());

    let mut bad_landing = landing;
    bad_landing.report.surface_measures.push(SurfaceMeasure { name: "x".into(), kind: "load".into(), subject: Some(Subject::Load(9)), ..Default::default() });
    let bad_landing: Landing = serde_json::from_slice(&serde_json::to_vec(&bad_landing).unwrap()).unwrap();
    assert!(cached_landing(bad_landing, &renamed).is_none());
}

fn as_set_up(mut l: Landing) -> String {
    (l.report.cached, l.report.setup_ms) = (false, 0.0);
    serde_json::to_string(&l).unwrap()
}

#[test]
fn a_solve_keeps_its_setup_as_set_up_gives_it() {
    let (mut setup, ctx) = tiny_setup("load", "wall");
    let RegionSel::Field(held) = &setup.fixes[0].region else { unreachable!() };
    setup.loads[0].region = RegionSel::Field(held.clone());
    let mut kept = None;
    crate::solve::solve_from((&setup).into(), &ctx, Some(&mut |l| kept = Some(l)), None).unwrap();
    let cold = set_up(&setup, &ctx).unwrap();
    assert!(!cold.report.warnings.is_empty());
    assert_eq!(as_set_up(kept.expect("a solve keeps its setup")), as_set_up(cold));
}

#[test]
fn a_cached_solve_leaves_its_setup() {
    for off in [false, true] {
        let dir = std::env::temp_dir().join(format!("ink-fem-setup-{}-{off}", std::process::id()));
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", "cache_validation_tests::setup_served_after_solve", "--ignored"]).env("XDG_CACHE_HOME", &dir);
        if off {
            child.env("INK_NO_CACHE", "1");
        } else {
            child.env_remove("INK_NO_CACHE");
        }
        let out = child.output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(dir.join("ink/setups").exists(), !off);
        _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
#[ignore = "run by a_cached_solve_leaves_its_setup, in a cache of its own"]
fn setup_served_after_solve() {
    use std::sync::atomic::Ordering::Relaxed;
    let (setup, ctx) = tiny_setup("load", "wall");
    let cold = set_up(&setup, &ctx).unwrap();
    solve_cached_checked(&setup, &ctx).unwrap();
    let (hits, misses) = (cache::HITS.load(Relaxed), cache::MISSES.load(Relaxed));
    let after = set_up_cached(&setup, &ctx).unwrap();
    let kept = std::env::var_os("INK_NO_CACHE").is_none();
    assert_eq!(after.report.cached, kept);
    assert_eq!((cache::HITS.load(Relaxed) - hits, cache::MISSES.load(Relaxed) - misses), if kept { (1, 0) } else { (0, 1) });
    assert_eq!(as_set_up(after), as_set_up(cold));
    let solved = solve_cached_checked(&setup, &ctx).unwrap();
    let report = solved_report(&setup, &ctx);
    assert_eq!(report.is_some(), kept);
    if let Some(r) = report {
        assert!(r.cached && !r.reactions.is_empty());
        assert_eq!((r.reactions, r.reaction_moments, r.fix_footprints), (solved.report.reactions, solved.report.reaction_moments, solved.report.fix_footprints));
    }
    // A solve whose report the cache pruned leaves one again when it is served.
    if kept {
        let dir = std::path::PathBuf::from(std::env::var_os("XDG_CACHE_HOME").unwrap()).join("ink").join(REPORTS);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(solved_report(&setup, &ctx).is_none());
        assert!(solve_cached_checked(&setup, &ctx).unwrap().report.cached);
        assert!(solved_report(&setup, &ctx).is_some());
        // Valid JSON of another shape is rebuilt when the solve is served, not left to block the fast path.
        let (k, _) = SetupRef::from(&setup).key(&ctx).unwrap();
        cache::store(REPORTS, k, &serde_json::json!({"tol": "wrong"}));
        assert!(solved_report(&setup, &ctx).is_none());
        assert!(solve_cached_checked(&setup, &ctx).unwrap().report.cached);
        assert!(solved_report(&setup, &ctx).is_some());
    }
    // Only the stored solve's own tolerance: another integrates pressure otherwise.
    let mut setup = setup;
    for scale in [0.1, 100.0] {
        setup.tol *= scale;
        assert!(solved_report(&setup, &ctx).is_none(), "another tol (x{scale}) is not served the stored solve's reactions");
    }
}

#[test]
fn local_refinement_intersects_cells_and_preserves_comparison_depth() {
    let (setup, ctx) = tiny_setup("load", "wall");
    let mut g = ink_core::graph::Graph::new();
    let x = g.var(ink_core::graph::Var::X);
    let x0 = g.constant(0.3);
    let width = g.constant(0.02);
    let dx = g.sub(x, x0);
    let d = g.un(ink_core::graph::UnOp::Abs, dx);
    let slab = g.sub(d, width);
    let region = Arc::new(Tape::new(&g, slab));
    let mut setup = setup.with_refinements(vec![Refinement { region: region.clone(), res: 0.4 }, Refinement { region, res: 0.01 }]);
    let sol = solve_checked(&setup, &ctx).unwrap();
    assert!(sol.report.converged, "{:?}", sol.report.failure);
    assert_eq!(sol.cell_size_at([0.3, 0.1, 0.1]), Some(0.125));
    assert_eq!(sol.cell_size_at([1.75, 0.1, 0.1]), Some(1.0));
    setup.refinements.pop();
    assert_eq!(solve_checked(&setup, &ctx).unwrap().cell_size_at([0.3, 0.1, 0.1]), Some(0.25));
    setup.h = 2.0;
    setup.split_as = Some(1.0);
    let landing = set_up(&setup, &ctx).unwrap();
    assert_eq!(landing.report.refine_depth, 2);
}

#[test]
fn a_solve_past_the_time_limit_stops_and_stores_nothing() {
    // Re-runs itself alone, in a cache of its own: the deadline is process-wide.
    const CHILD: &str = "INK_FEM_TEST_STOPPED_SOLVE";
    if std::env::var_os(CHILD).is_none() {
        let dir = std::env::temp_dir().join(format!("ink-fem-stopped-{}", std::process::id()));
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "cache_validation_tests::a_solve_past_the_time_limit_stops_and_stores_nothing"])
            .env(CHILD, "1")
            .env("XDG_CACHE_HOME", &dir)
            .env_remove("INK_NO_CACHE")
            .output()
            .unwrap();
        _ = std::fs::remove_dir_all(&dir);
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}{}", String::from_utf8_lossy(&out.stderr));
        return;
    }
    let (setup, ctx) = tiny_setup("push", "wall");
    // Mid-solve: classified, assembled and its supports freed, the limit passes and the CG breaks
    // off; the solve is stopped, not failed for an unconverged residual.
    let mut solves = 0;
    let stopped = solve_redesigned(&setup, &ctx, &mut |a| {
        ink_kernel::stop::at(1.0);
        solves += 1;
        a.solve(&vec![1.0; a.cells()], 1e-8).map(|_| ())
    });
    assert_eq!(solves, 1);
    assert_eq!(stopped.err(), Some(SolveError::Stopped.to_string()));
    // Past the limit before it starts: stopped, and neither the solve nor its setup is stored.
    assert!(solve_cached_checked(&setup, &ctx).is_err_and(|e| e.is_stopped()));
    assert!(set_up_cached(&setup, &ctx).is_err_and(|e| e.is_stopped()));
    ink_kernel::stop::reset();
    let landing = set_up_cached(&setup, &ctx).unwrap();
    assert!(!landing.report.cached, "a stopped set-up was stored");
    let sol = solve_cached_checked(&setup, &ctx).unwrap();
    assert!(!sol.report.cached && sol.report.settled(), "a stopped solve was stored: {:?}", sol.report);
}
