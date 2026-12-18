//! Unit tests for opening, progress, cancellation, hot-reload deltas, recent cache, and
//! incremental file-watch reuse.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use ink_agent::viewer_mcp::BuildStatus;
use ink_viewport::ink_open::BodyCache;
use ink_viewport::viewer::watch;

use crate::dto::{BuildProgressDto, EngineEvent};
use crate::engine::Engine;

#[test]
fn a_cold_open_inside_the_budget_shows_exact_geometry_once_and_cancels_stale() {
    let dir = std::env::temp_dir().join(format!("ink-engine-prog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prog.ink");
    std::fs::write(
        &file,
        "(import \"std\")\n(body a (shape (box 10 10 10)))\n(body b (shape (sphere 8)))\n(body c (shape (cylinder-z 4 12)))\n(assembly root (instance a a) (instance b b (at (move 20 0 0))) (instance c c (at (move 40 0 0))))\n",
    )
    .unwrap();

    // A generous budget keeps this an exact-first open even on a busy machine.
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let mut rx = engine.events.subscribe();
    let worker = engine.spawn_open(file.clone(), None, None, None, 120., None).unwrap();
    let mut shown_states = Vec::new();
    let mut building_states = 0usize;
    let deadline = Instant::now() + Duration::from_secs(120);
    while shown_states.is_empty() {
        assert!(Instant::now() < deadline, "cold open never finished");
        let Ok(ev) = rx.try_recv() else {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };
        let EngineEvent::State { state } = ev else { continue };
        assert!(!state.refining, "an open inside the budget needs no preview");
        if matches!(state.build, BuildStatus::Building) {
            building_states += 1;
            assert_eq!(state.bundle_revision, 0, "no bundle (proxy or otherwise) is published while building");
            assert!(state.build_progress.is_some(), "a building state shows its progress");
        } else {
            assert!(matches!(state.build, BuildStatus::Ok { .. }), "unexpected build {:?}", state.build);
            shown_states.push(state);
        }
    }
    worker.join().unwrap();
    assert!(building_states >= 1, "the open is announced as building first");
    let done = &shown_states[0];
    assert_eq!(done.bundle_revision, 1, "the exact scene is the first and only bundle shown");
    assert!(done.build_progress.is_none());
    // Three bodies, each a one-box placeholder if it were a proxy: the fitted scene has more.
    assert!(done.boxes > 3, "expected fitted geometry, got {} boxes", done.boxes);
    {
        let g = engine.inner.lock().unwrap();
        assert!(!g.loading);
        assert!(g.recent.get(&file, None).is_some(), "the scene shown is fitted whole (kept as exact)");
    }
    // Nothing after it bumps the bundle again.
    std::thread::sleep(Duration::from_millis(50));
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::State { state } = ev {
            assert_eq!(state.bundle_revision, 1, "a second bundle was published after the exact one");
            assert!(!state.refining);
        }
    }

    // Supersede an open held in flight (Building broadcast, model not yet read), then join
    // BOTH threads to prove the cancelled worker exited without overwriting `file_b`.
    let file_slow = dir.join("slow.ink");
    let file_b = dir.join("other.ink");
    std::fs::write(
        &file_slow,
        "(import \"std\")\n(body bar1 (shape (box 40 40 80)))\n(body bar2 (shape (sphere 25)))\n(assembly root (instance bar1 bar1) (instance bar2 bar2 (at (move 60 0 0))))\n",
    )
    .unwrap();
    std::fs::write(&file_b, "(import \"std\")\n(body cube (shape (box 6 6 6)))\n(assembly root (instance cube cube))\n").unwrap();

    let engine2 = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let (b_enter, b_release) = (entered.clone(), release.clone());
    let h_slow = engine2.start_open_with_hook(
        file_slow.clone(),
        None,
        Some(Box::new(move || {
            b_enter.wait();
            b_release.wait();
        })),
    );
    entered.wait();
    let slow_cancel = engine2.inner.lock().unwrap().cancel_load.clone().expect("active cancel token");
    {
        let g = engine2.inner.lock().unwrap();
        assert!(g.loading && matches!(g.build, BuildStatus::Building));
        assert_eq!(g.bundle_revision, 0);
    }
    assert!(!slow_cancel.load(Ordering::Relaxed));

    let h_b = engine2.spawn_open(file_b.clone(), None, None, None, 120., None).unwrap();
    assert!(slow_cancel.load(Ordering::Relaxed), "a superseding open cancels the one in flight");
    h_b.join().unwrap();
    let rev_after_b = engine2.inner.lock().unwrap().bundle_revision;
    assert_eq!(rev_after_b, 1);

    release.wait();
    h_slow.join().unwrap();

    let g = engine2.inner.lock().unwrap();
    assert_eq!(g.assembly.file, file_b, "a cancelled open must not overwrite the newer one");
    assert_eq!(g.bundle_revision, rev_after_b, "a cancelled open must not bump bundle_revision");
    assert!(!g.loading);
    assert!(matches!(g.build, BuildStatus::Ok { .. }));
    drop(g);

    // Undoing a syntax error back to the exact last-good bytes must still trigger a watcher reload.
    let good = std::fs::read(&file_b).unwrap();
    std::fs::write(&file_b, "(body broken (shape (unclosed").unwrap();
    engine2.start_open_with_hook(file_b.clone(), None, None).join().unwrap();
    assert!(matches!(engine2.inner.lock().unwrap().build, BuildStatus::Failed { .. }));
    assert_eq!(engine2.inner.lock().unwrap().bundle_revision, rev_after_b, "a failed build shows nothing new");
    std::fs::write(&file_b, &good).unwrap();
    let changed_after_undo = engine2.inner.lock().unwrap().watched.iter().any(|(p, loaded, content)| !watch::is_unchanged(p, *loaded, content));
    assert!(changed_after_undo, "restoring last-good bytes after a failed build must trigger watcher reload");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn restoring_a_missing_family_source_opens_the_first_preview() {
    let dir = std::env::temp_dir().join(format!("ink-engine-repair-{}", uuid::Uuid::new_v4()));
    let parts = dir.join("parts");
    std::fs::create_dir_all(&parts).unwrap();
    let file = dir.join("models/model.ink");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, r#"(import "std") (import "parts/pin.ink") (body root (shape (sphere radius)))"#).unwrap();
    std::fs::write(parts.join("families.json"), r#"{"pins":{"members":{"pin":{"r":3}}}}"#).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file, None);
    assert!(matches!(&engine.inner.lock().unwrap().build, BuildStatus::Failed { message } if message.contains("pins.ink")));
    let generation = engine.inner.lock().unwrap().load_gen;
    engine.poll_background();
    assert_eq!(engine.inner.lock().unwrap().load_gen, generation, "no retry until something changes");

    std::fs::write(parts.join("pins.ink"), r#"(members info) (def radius (get info "r"))"#).unwrap();
    engine.poll_background();
    engine.wait_for_build().await.unwrap();
    assert!(engine.inner.lock().unwrap().shown.is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_reload_of_one_part_is_served_as_a_delta_from_the_revision_before() {
    use axum::extract::State;
    let dir = std::env::temp_dir().join(format!("ink-engine-delta-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("delta.ink");
    let model = |pin: &str| {
        format!(
            "(import \"std\")\n(body plate (shape (box 20 10 4)) (attr color (mix (vec 1 0 0) (vec 0 0 1) (clamp (+ 0.5 (* 0.1 x)) 0 1))))\n(body pin (shape {pin}))\n(body ball (shape (sphere 3)))\n(assembly root (instance plate plate) (instance pin pin (at (move 0 0 6))) (instance ball ball (at (move -8 0 6))))\n"
        )
    };
    std::fs::write(&file, model("(cylinder-z 2 12)")).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let open = |engine: &Engine| {
        let (engine, file) = (engine.clone(), file.clone());
        async move { tokio::task::spawn_blocking(move || engine.open_sync(file, None)).await.unwrap() }
    };
    let get = |engine: &Engine, uri: &str| {
        let (engine, uri) = (engine.clone(), uri.parse().unwrap());
        async move {
            let r = crate::http::handle_bundle(State(engine), uri).await;
            let revision: u64 = r.headers()["x-ink-bundle-revision"].to_str().unwrap().parse().unwrap();
            (axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap(), revision)
        }
    };
    open(&engine).await;
    let rev1 = engine.inner.lock().unwrap().bundle_revision;

    // First edit: rev1 -> rev2
    std::fs::write(&file, model("(cylinder-z 2 14)")).unwrap();
    open(&engine).await;
    let rev2 = engine.inner.lock().unwrap().bundle_revision;
    assert!(rev2 > rev1);

    let (delta12, rev) = get(&engine, &format!("/bundle?base={rev1}")).await;
    assert_eq!((&delta12[..4], rev), (&b"INKD"[..], rev2));
    let (whole2, rev) = get(&engine, "/bundle").await;
    assert_eq!((&whole2[..4], rev), (&b"INKB"[..], rev2));
    assert!(delta12.len() * 2 < whole2.len(), "a delta of {} bytes, the bundle {}", delta12.len(), whole2.len());
    let (_, _, manifest, _) = ink_viewport::bundle::decode(&delta12).unwrap();
    assert_eq!((manifest["base_revision"].as_u64(), manifest["revision"].as_u64()), (Some(rev1), Some(rev2)));
    assert_eq!(manifest["geo_mode"], "append");
    let (stale, _) = get(&engine, &format!("/bundle?base={}", rev1.wrapping_sub(1))).await;
    assert_eq!(stale, whole2, "a stale base takes the whole bundle");

    // Second consecutive edit (without requesting whole bundle in between): rev2 -> rev3
    std::fs::write(&file, model("(cylinder-z 2 16)")).unwrap();
    open(&engine).await;
    let rev3 = engine.inner.lock().unwrap().bundle_revision;
    assert!(rev3 > rev2);
    let (delta23, rev) = get(&engine, &format!("/bundle?base={rev2}")).await;
    assert_eq!((&delta23[..4], rev), (&b"INKD"[..], rev3));
    let (_, _, manifest23, _) = ink_viewport::bundle::decode(&delta23).unwrap();
    assert_eq!((manifest23["base_revision"].as_u64(), manifest23["revision"].as_u64()), (Some(rev2), Some(rev3)));
    assert_eq!(manifest23["geo_mode"], "append");

    // Third edit right after delta-only fetch (verifies zero-copy handoff works on rev3 -> rev4 too).
    std::fs::write(&file, model("(cylinder-z 2 18)")).unwrap();
    open(&engine).await;
    let rev4 = engine.inner.lock().unwrap().bundle_revision;
    assert!(rev4 > rev3);
    let (delta34, rev) = get(&engine, &format!("/bundle?base={rev3}")).await;
    assert_eq!((&delta34[..4], rev), (&b"INKD"[..], rev4));
    let (whole4, rev) = get(&engine, "/bundle").await;
    assert_eq!((&whole4[..4], rev), (&b"INKB"[..], rev4));
    assert!(delta34.len() * 2 < whole4.len());

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_reader_on_this_machine_is_sent_plain_frames_and_deltas_without_the_motion_it_keeps() {
    use axum::extract::State;
    let dir = std::env::temp_dir().join(format!("ink-engine-plain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("moving.ink");
    let model = |pin: &str, travel: u32| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n(body slider (shape (box 4 4 4)))\n(body pin (shape {pin}))\n(assembly root (instance slider slider (at (move (* {travel} (/ t 1s)) 0 0))) (instance pin pin (at (move 0 10 0))))\n"
        )
    };
    std::fs::write(&file, model("(cylinder-z 2 12)", 10)).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let open = |engine: &Engine| {
        let (engine, file) = (engine.clone(), file.clone());
        async move { tokio::task::spawn_blocking(move || engine.open_sync(file, None)).await.unwrap() }
    };
    let get = |engine: &Engine, uri: String| {
        let (engine, uri) = (engine.clone(), uri.parse().unwrap());
        async move {
            let r = crate::http::handle_bundle(State(engine), uri).await;
            let bytes = axum::body::to_bytes(r.into_body(), usize::MAX).await.unwrap();
            let (magic, version, manifest, bin) = ink_viewport::bundle::decode(&bytes).unwrap();
            (magic, version, manifest, bin)
        }
    };
    let revision = |engine: &Engine| engine.inner.lock().unwrap().bundle_revision;
    open(&engine).await;
    let rev1 = revision(&engine);
    let (magic, version, whole1, _) = get(&engine, "/bundle?plain=1".into()).await;
    assert_eq!((&magic, version), (b"INKB", 2), "plain");
    assert!(whole1["motion"]["rigid_groups"].is_array() || !whole1["motion"]["moving_instances"].as_array().unwrap().is_empty(), "{}", whole1["motion"]);

    // The pin edited: the motion as it was, kept.
    std::fs::write(&file, model("(cylinder-z 2 14)", 10)).unwrap();
    open(&engine).await;
    let rev2 = revision(&engine);
    let (magic, version, delta, bin) = get(&engine, format!("/bundle?base={rev1}&plain=1&keep_motion=1")).await;
    assert_eq!((&magic, version), (b"INKD", 1));
    assert_eq!(delta["motion_kept"].as_bool(), Some(true));
    assert_eq!(delta["motion"]["times"], whole1["motion"]["times"]);
    assert_eq!(bin.len(), delta["patch_geo_bytes"].as_u64().unwrap().div_ceil(16) as usize * 16, "the patch alone");
    // (Encoded for that reader: one reading otherwise is sent the bundle.)
    let (magic, version, _, _) = get(&engine, format!("/bundle?base={rev1}")).await;
    assert_eq!((&magic, version), (b"INKB", 3));

    // The slider's travel edited: its motion sent.
    std::fs::write(&file, model("(cylinder-z 2 14)", 20)).unwrap();
    open(&engine).await;
    assert!(revision(&engine) > rev2);
    let (magic, version, delta, moved_bin) = get(&engine, format!("/bundle?base={rev2}&plain=1&keep_motion=1")).await;
    assert_eq!((&magic, version), (b"INKD", 1));
    assert!(delta.get("motion_kept").is_none() && moved_bin.len() > bin.len(), "{} bytes", moved_bin.len());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn build_progress_emits_during_build_and_clears_on_completion_and_failure() {
    let dir = std::env::temp_dir().join(format!("ink-engine-progress-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("multi.ink");
    std::fs::write(
        &file,
        "(import \"std\")\n(body a (shape (box 10 10 10)))\n(body b (shape (sphere 8)))\n(body c (shape (cylinder-z 4 12)))\n(assembly root (instance a a) (instance b b (at (move 20 0 0))) (instance c c (at (move 40 0 0))))\n",
    )
    .unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let idle_json = serde_json::to_value(engine.inner.lock().unwrap().snapshot_dto()).unwrap();
    assert!(idle_json.get("buildProgress").is_none(), "idle state must omit buildProgress: {idle_json}");

    let mut rx = engine.events.subscribe();
    engine.spawn_open(file.clone(), None, None, None, 120., None).unwrap().join().unwrap();
    let phase_rank = |phase: &str| match phase {
        "parsing" => 0u8,
        "compiling" => 1,
        _ => 2,
    };
    let mut phases = Vec::new();
    let mut saw_compiling_complete = false;
    let mut max_rank = 0u8;
    let mut max_done = 0usize;
    let mut last_progress = Some(BuildProgressDto { phase: "unset", done: 0, total: 0, elapsed_ms: 0 });
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::State { state } = ev {
            assert!(!state.refining, "an open inside the budget needs no preview");
            if let Some(p) = &state.build_progress {
                assert!(matches!(state.build, BuildStatus::Building), "progress shows only while building");
                assert_eq!(state.bundle_revision, 0, "no bundle is shown while progress streams");
                assert!(p.phase == "parsing" || p.phase == "compiling", "unexpected phase {}", p.phase);
                assert!(p.done <= p.total || p.total == 0, "done ({}) must not exceed total ({})", p.done, p.total);
                let rank = phase_rank(p.phase);
                assert!(rank >= max_rank, "progress phase jumped backwards: {} after rank {max_rank}", p.phase);
                max_rank = rank;
                if p.phase == "parsing" {
                    assert_eq!(p.total, 0, "parsing phase should stay indeterminate so counters never drop when compiling begins");
                } else if p.total > 0 {
                    assert!(p.done >= max_done, "progress counter jumped backwards: {} < {max_done} in phase {}", p.done, p.phase);
                    max_done = p.done;
                }
                if phases.last() != Some(&p.phase) {
                    phases.push(p.phase);
                }
                if p.phase == "compiling" && p.total == 3 && p.done == 3 {
                    saw_compiling_complete = true;
                }
            }
            last_progress = state.build_progress;
        }
    }
    assert_eq!(phases, ["parsing", "compiling"], "expected parsing then compiling");
    assert!(saw_compiling_complete, "expected compiling progress to reach 3/3");
    assert!(last_progress.is_none(), "buildProgress must clear after completion");
    assert!(engine.inner.lock().unwrap().snapshot_dto().build_progress.is_none());
    assert_eq!(engine.inner.lock().unwrap().bundle_revision, 1);

    // Build failure must also clear buildProgress.
    let engine_full = engine;
    let broken = dir.join("broken.ink");
    std::fs::write(&broken, "(body broken (shape (unclosed").unwrap();
    engine_full.start_open_with_hook(broken, None, None).join().unwrap();
    let final_dto = engine_full.inner.lock().unwrap().snapshot_dto();
    assert!(matches!(final_dto.build, BuildStatus::Failed { .. }));
    assert!(final_dto.build_progress.is_none(), "buildProgress must clear on build failure");
    let final_json = serde_json::to_value(&final_dto).unwrap();
    assert!(final_json.get("buildProgress").is_none(), "failed state must omit buildProgress");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_model_opened_again_unchanged_is_shown_as_it_was_and_an_edit_to_its_part_loads_it() {
    let dir = std::env::temp_dir().join(format!("ink-engine-recent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b, part) = (dir.join("a.ink"), dir.join("b.ink"), dir.join("part.ink"));
    std::fs::write(&part, "(import \"std\")\n(body peg (shape (box 4 4 10)))\n").unwrap();
    std::fs::write(
        &a,
        "(import \"std\")\n(import \"part.ink\" as p)\n(body plate (shape (box 20 20 2)))\n(assembly root (instance plate plate) (instance peg p.peg (at (move 0 0 6))))\n",
    )
    .unwrap();
    std::fs::write(&b, "(import \"std\")\n(body cube (shape (box 6 6 6)))\n(assembly root (instance cube cube))\n").unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let mut rx = engine.events.subscribe();
    let open = |f: &std::path::Path| engine.open_sync(f.to_path_buf(), None);
    let shown = || {
        let g = engine.inner.lock().unwrap();
        assert!(matches!(g.build, BuildStatus::Ok { .. }) && !g.loading);
        (g.assembly.file.clone(), g.assembly.bounds, g.bundle_revision, g.reopened, g.shown.as_ref().unwrap().whole().unwrap())
    };
    open(&a);
    let first = shown();
    assert_eq!(first.3, 0);
    open(&b);
    while rx.try_recv().is_ok() {}
    // Back to a: shown again, unloaded, as a new revision of the same bundle — without a Building flicker.
    open(&a);
    let mut saw_building_on_reopen = false;
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::State { state } = ev
            && matches!(state.build, BuildStatus::Building)
        {
            saw_building_on_reopen = true;
        }
    }
    assert!(!saw_building_on_reopen, "warm reopen from Recent must not flash Building state");
    let again = shown();
    assert_eq!((&again.0, again.1, again.3), (&a, first.1, 1));
    assert!(again.2 > first.2);
    assert_eq!(again.4, first.4);
    // Its part edited (at the same length and time, too): loaded again, showing the edit.
    let tall = |h: &str| std::fs::write(&part, format!("(import \"std\")\n(body peg (shape (box 4 4 {h})))\n")).unwrap();
    for h in ["14", "18"] {
        open(&b);
        let (before, at) = (shown().3, std::fs::metadata(&part).unwrap().modified().unwrap());
        tall(h);
        std::fs::File::options().write(true).open(&part).unwrap().set_modified(at).unwrap();
        open(&a);
        let edited = shown();
        assert_eq!(edited.3, before, "a part edited to {h} is loaded");
        assert!(edited.1.unwrap().1[2] > first.1.unwrap().1[2], "and its edit shown");
        assert_ne!(edited.4, first.4);
    }
    // A target's bundle, asked twice: built once.
    let bundle = engine.target_bundle(&a, "plate").unwrap();
    let before = shown().3;
    assert_eq!(engine.target_bundle(&a, "plate").unwrap(), bundle);
    assert_eq!(engine.inner.lock().unwrap().reopened, before + 1);
    assert_eq!(engine.inner.lock().unwrap().assembly.file, a, "the main scene undisturbed");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The models a profile below runs on, from the environment variable `var`; `None`, said why,
/// when it is unset: these are benchmarks of large assemblies the tree does not ship.
fn profiled(var: &str, what: &str) -> Option<String> {
    let given = std::env::var(var).ok().filter(|v| !v.trim().is_empty());
    if given.is_none() {
        eprintln!("{var} is unset: nothing to profile (set it to {what})");
    }
    given
}

/// Profiles a cold open, its first bundle, idle polls, a warm reopen and two one-line edits
/// (each a reload and its delta) of each model in `INK_ENGINE_PROFILE`: one case a line,
/// `LABEL|MODEL.ink|TEXT|REPLACEMENT`, the edit replacing the model's first TEXT. The project
/// is the folder above the model's own (a catalog's, whose models it scans).
#[tokio::test]
#[ignore = "benchmark: set INK_ENGINE_PROFILE"]
async fn profile_real_assemblies() {
    use axum::extract::State;
    use ink_app_core::catalog;

    let Some(given) = profiled("INK_ENGINE_PROFILE", "lines of LABEL|MODEL.ink|TEXT|REPLACEMENT") else { return };
    let cases: Vec<(&str, PathBuf, &str, &str)> = given
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| match l.trim().splitn(4, '|').collect::<Vec<_>>()[..] {
            [label, model, find, replace] => (label, PathBuf::from(model).canonicalize().unwrap_or_else(|e| panic!("{model}: {e}")), find, replace),
            _ => panic!("INK_ENGINE_PROFILE: {l:?} is not LABEL|MODEL.ink|TEXT|REPLACEMENT"),
        })
        .collect();

    let dummy_dir = std::env::temp_dir().join(format!("ink-engine-prof-dummy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dummy_dir);
    std::fs::create_dir_all(&dummy_dir).unwrap();
    let dummy_file = dummy_dir.join("dummy.ink");
    std::fs::write(&dummy_file, "(import \"std\")\n(body c (shape (box 5 5 5)))\n(assembly root (instance c c))\n").unwrap();

    for (label, orig, find, replace) in cases {
        let temp_copy = orig.parent().unwrap().join(format!("._prof_{label}_{}.ink", std::process::id()));
        let src = std::fs::read_to_string(&orig).unwrap();
        assert!(src.contains(find), "{label}: missing pattern {find}");
        std::fs::write(&temp_copy, &src).unwrap();

        struct Rm(PathBuf);
        impl Drop for Rm {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _rm = Rm(temp_copy.clone());

        let project = orig.parent().unwrap().parent().unwrap().to_path_buf();
        let t_cat = Instant::now();
        let cat_models = catalog::list_project_models(&project);
        let cat_ms = t_cat.elapsed().as_secs_f64() * 1e3;

        // Each case starts cold even when two edits exercise the same assembly.
        let engine = Engine::with_cache(project.clone(), None, Arc::new(BodyCache::with_disk(dummy_dir.join(label))));
        let _sub = engine.events.subscribe();

        // 1. Cold open
        let t0 = Instant::now();
        let e = engine.clone();
        let p = temp_copy.clone();
        tokio::task::spawn_blocking(move || e.open_sync(p, None)).await.unwrap();
        let cold_open_ms = t0.elapsed().as_secs_f64() * 1e3;
        let rev1 = engine.inner.lock().unwrap().bundle_revision;
        let parts = engine.inner.lock().unwrap().assembly.parts.len();
        let watched_n = engine.inner.lock().unwrap().watched.len();

        // 2. First /bundle (whole INKB encode)
        let t1 = Instant::now();
        let r1 = crate::http::handle_bundle(State(engine.clone()), "/bundle".parse().unwrap()).await;
        let b1 = axum::body::to_bytes(r1.into_body(), usize::MAX).await.unwrap();
        let whole_encode_ms = t1.elapsed().as_secs_f64() * 1e3;

        // 3. Idle poll_background
        {
            let mut g = engine.inner.lock().unwrap();
            g.catalog_poll_tick = 0;
        }
        let tp1 = Instant::now();
        engine.poll_background();
        let poll_idle_ms = tp1.elapsed().as_secs_f64() * 1e3;
        {
            let mut g = engine.inner.lock().unwrap();
            g.catalog_poll_tick = 19;
        }
        let tp2 = Instant::now();
        engine.poll_background();
        let poll_cat_ms = tp2.elapsed().as_secs_f64() * 1e3;

        // 4. Switch to dummy, then warm reopen
        let e = engine.clone();
        let d = dummy_file.clone();
        tokio::task::spawn_blocking(move || e.open_sync(d, None)).await.unwrap();

        let t_reopen = Instant::now();
        let e = engine.clone();
        let p = temp_copy.clone();
        tokio::task::spawn_blocking(move || e.open_sync(p, None)).await.unwrap();
        let warm_reopen_ms = t_reopen.elapsed().as_secs_f64() * 1e3;
        let rev2 = engine.inner.lock().unwrap().bundle_revision;
        let reopened_count = engine.inner.lock().unwrap().reopened;

        let t_reopen_bundle = Instant::now();
        let r2 = crate::http::handle_bundle(State(engine.clone()), "/bundle".parse().unwrap()).await;
        let b2 = axum::body::to_bytes(r2.into_body(), usize::MAX).await.unwrap();
        let reopen_bundle_ms = t_reopen_bundle.elapsed().as_secs_f64() * 1e3;

        // 5. Single-line edit -> reload -> INKD delta
        let edited = src.replacen(find, replace, 1);
        assert_ne!(edited, src);
        std::fs::write(&temp_copy, &edited).unwrap();

        let t_edit = Instant::now();
        let e = engine.clone();
        let p = temp_copy.clone();
        tokio::task::spawn_blocking(move || e.open_sync(p, None)).await.unwrap();
        let edit_reload_ms = t_edit.elapsed().as_secs_f64() * 1e3;
        let rev3 = engine.inner.lock().unwrap().bundle_revision;

        let t_delta = Instant::now();
        let r3 = crate::http::handle_bundle(State(engine.clone()), format!("/bundle?base={rev2}").parse().unwrap()).await;
        let b3 = axum::body::to_bytes(r3.into_body(), usize::MAX).await.unwrap();
        let delta_encode_ms = t_delta.elapsed().as_secs_f64() * 1e3;
        let magic3 = std::str::from_utf8(&b3[..4]).unwrap_or("????");

        // 6. Second edit right back to original -> verify consecutive edit delta latency too
        std::fs::write(&temp_copy, &src).unwrap();
        let t_edit2 = Instant::now();
        let e = engine.clone();
        let p = temp_copy.clone();
        tokio::task::spawn_blocking(move || e.open_sync(p, None)).await.unwrap();
        let edit2_reload_ms = t_edit2.elapsed().as_secs_f64() * 1e3;
        let rev4 = engine.inner.lock().unwrap().bundle_revision;

        let t_delta2 = Instant::now();
        let r4 = crate::http::handle_bundle(State(engine.clone()), format!("/bundle?base={rev3}").parse().unwrap()).await;
        let b4 = axum::body::to_bytes(r4.into_body(), usize::MAX).await.unwrap();
        let delta2_encode_ms = t_delta2.elapsed().as_secs_f64() * 1e3;
        let magic4 = std::str::from_utf8(&b4[..4]).unwrap_or("????");

        let t_dto = Instant::now();
        let dto = engine.inner.lock().unwrap().snapshot_dto();
        let dto_json = serde_json::to_vec(&dto).unwrap();
        let dto_ms = t_dto.elapsed().as_secs_f64() * 1e3;

        eprintln!(
            "=== PROFILE {label} (parts={parts}, watched={watched_n}, cat_models={}) ===\n\
             catalog_scan:     {cat_ms:.2} ms\n\
             cold_open:        {cold_open_ms:.2} ms (rev={rev1})\n\
             whole_bundle:     {whole_encode_ms:.2} ms ({:.2} MiB)\n\
             poll_idle:        {poll_idle_ms:.2} ms | poll_catalog: {poll_cat_ms:.2} ms\n\
             warm_reopen:      {warm_reopen_ms:.2} ms (reopened={reopened_count}, rev={rev2}) + bundle={reopen_bundle_ms:.2} ms ({:.2} MiB)\n\
             edit1_reload:     {edit_reload_ms:.2} ms (rev={rev3}) + bundle={delta_encode_ms:.2} ms ({magic3}, {:.1} KiB) => e2e={:.2} ms\n\
             edit2_reload:     {edit2_reload_ms:.2} ms (rev={rev4}) + bundle={delta2_encode_ms:.2} ms ({magic4}, {:.1} KiB) => e2e={:.2} ms\n\
             snapshot_dto:     {dto_ms:.2} ms ({:.1} KiB JSON)",
            cat_models.len(),
            b1.len() as f64 / (1024.0 * 1024.0),
            b2.len() as f64 / (1024.0 * 1024.0),
            b3.len() as f64 / 1024.0,
            edit_reload_ms + delta_encode_ms,
            b4.len() as f64 / 1024.0,
            edit2_reload_ms + delta2_encode_ms,
            dto_json.len() as f64 / 1024.0,
        );
    }

    let _ = std::fs::remove_dir_all(&dummy_dir);
}

#[tokio::test]
async fn inspect_colors_replace_exact_occurrences_and_reset_on_switch() {
    use ink_agent::viewer_mcp::{InspectRequest, ViewerController};
    use serde_json::json;

    let dir = std::env::temp_dir().join(format!("ink-engine-colors-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let model = dir.join("model.ink");
    let other = dir.join("other.ink");
    let source = r#"(import "std")
(body shell (shape (box 4 6 8)))
(assembly motor (instance shell shell))
(assembly arm (instance motor-1 motor) (instance motor-10 motor (at (move 10 0 0))))
(assembly root (instance left arm) (instance right arm (at (move 0 20 0))))"#;
    std::fs::write(&model, source).unwrap();
    std::fs::write(&other, source).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let inspect = |args| engine.inspect(serde_json::from_value::<InspectRequest>(args).unwrap());
    let one = json!({"root/left/motor-1/shell": [0.2, 0.4, 0.8]});
    assert!(inspect(json!({"part_colors": one})).await.is_err());
    engine.open_sync(model.clone(), None);
    let mut rx = engine.events.subscribe();
    let mut colors = || serde_json::to_value(rx.try_recv().unwrap()).unwrap()["state"]["partColors"].clone();
    let pair = json!({"root/left/motor-1/shell": [0.2, 0.4, 0.8], "root/left/motor-10/shell": [1.0, 0.0, 0.0]});
    assert_eq!(inspect(json!({"part_colors": pair})).await.unwrap().colored_parts, 2);
    assert_eq!(colors(), pair);
    assert_eq!(inspect(json!({"part_colors": one})).await.unwrap().colored_parts, 1);
    assert_eq!(colors(), one);
    for invalid in [
        json!({"part_colors": one, "clear_colors": true}),
        json!({"part_colors": {"root/left": [1.1, 0, 0]}}),
        json!({"part_colors": {"root/left": [1, 0, 0], "missing": [1, 0, 0]}, "ghost": true}),
    ] {
        assert!(inspect(invalid).await.is_err());
    }
    let unchanged = inspect(json!({})).await.unwrap();
    assert!(!unchanged.ghosting);
    assert_eq!(colors(), one);
    inspect(json!({"clear_colors": true})).await.unwrap();
    assert_eq!(colors(), json!({}));
    inspect(json!({"part_colors": {"root/left": [1, 0, 0], "root/left/motor-1": [0.2, 0.4, 0.8]}})).await.unwrap();
    assert_eq!(colors(), pair);
    inspect(json!({"part_colors": {}})).await.unwrap();
    assert_eq!(colors(), json!({}));

    inspect(json!({"part_colors": pair, "ghost": true, "keep": ["root/left"]})).await.unwrap();
    std::fs::write(&model, source.replace("motor-10", "motor-20")).unwrap();
    engine.open_sync(model, None);
    let edited = engine.inner.lock().unwrap().snapshot_dto();
    assert_eq!(serde_json::to_value(edited.part_colors).unwrap(), one);
    assert!(edited.ghosting);
    engine.open_sync(other, None);
    let switched = engine.inner.lock().unwrap().snapshot_dto();
    assert!(switched.part_colors.is_empty() && !switched.ghosting && switched.keep_parts.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn brief_lift_survives_placement_sampling() {
    let file = std::env::temp_dir().join(format!("ink-engine-lift-{}.ink", std::process::id()));
    let cache = BodyCache::new();
    for (seconds, peak, height) in [
        (150, 37.5625, 0),
        (150, 37.5, 3),
        (150, 37.4954, 3),
        (150, 37.5625, 3),
        (150, 37.625, 3),
        (150, 1.35, 3),
        (10, 1.35, 3),
        (10, 2.5, 3),
        (10, 0.954915028125263, 3),
        (10, 1.25, 3),
    ] {
        std::fs::write(
            &file,
            format!(
                r#"(import "std")
            (t-span 0 {seconds}s)
            (def u (/ t 1s))
            (def r (max 0 (- 1 (/ (abs (- u {peak})) 0.060))))
            (def ztip (* {height} (* r r) (- 3 (* 2 r))))
            (body tip (shape (box 2 2 2)))
            (assembly root (instance pen tip (at (move (+ 10 u) 20 ztip))))"#
            ),
        )
        .unwrap();
        let loaded = crate::load::load_ink_exact(&file, None, &cache).unwrap();
        let table = loaded.shown.motion().unwrap();
        let z = |t| table.at(t).1[0][11];
        eprintln!("{seconds}s peak {peak}: {} mm in {} frames", z(peak), table.n_frames());
        assert_eq!(z(peak), height as f32);
        assert!(table.n_frames() < 64);
        for ms in -70..=70 {
            let dt = ms as f64 / 1000.;
            let r = (1. - dt.abs() / 0.060).max(0.);
            let expected = height as f64 * r * r * (3. - 2. * r);
            assert!((z(peak + dt) as f64 - expected).abs() < 0.01, "peak {peak}, offset {ms} ms");
        }
    }
    std::fs::remove_file(file).unwrap();
}

/// Measures each bundle a progressive open sends until it settles, for each model in
/// `INK_ENGINE_COLD` (paths, separated as PATH is), and checks the settled one is the direct
/// load's. The project is the model's folder.
#[test]
#[ignore = "release benchmark: set INK_ENGINE_COLD"]
fn cold_first_bundle() {
    let Some(given) = profiled("INK_ENGINE_COLD", "model paths, separated as PATH is") else { return };
    for file in std::env::split_paths(&given) {
        let file = file.canonicalize().unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        let dir = file.parent().unwrap().to_path_buf();
        let name = file.file_stem().unwrap().to_string_lossy().into_owned();
        let engine = Engine::with_cache(dir, None, Arc::new(BodyCache::new()));
        let mut rx = engine.events.subscribe();
        let t = Instant::now();
        let thread = engine.start_open_with_hook(file.clone(), None, None);
        let mut base = 0;
        loop {
            let event = rx.blocking_recv().expect("open events");
            let EngineEvent::State { state } = event else { continue };
            assert!(!matches!(state.build, BuildStatus::Failed { .. }), "{:?}", state.build);
            if state.bundle_revision <= base {
                continue;
            }
            let shown = engine.inner.lock().unwrap().shown.clone().unwrap();
            if shown.revision != state.bundle_revision {
                continue;
            }
            let bytes = match shown.delta_from(base, Default::default()) {
                Some(crate::load::BundleResult::Ready(bytes)) => bytes.unwrap(),
                _ => shown.whole().unwrap(),
            };
            eprintln!(
                "MEASURE {name} rev={} ms={} bytes={} type={} boxes={}",
                shown.revision,
                t.elapsed().as_millis(),
                bytes.len(),
                std::str::from_utf8(&bytes[..4]).unwrap(),
                state.boxes
            );
            base = shown.revision;
            if !state.refining {
                break;
            }
        }
        thread.join().unwrap();
        let exact = crate::load::load_ink_exact(&file, Some("root"), &engine.body_cache).unwrap();
        let g = engine.inner.lock().unwrap();
        let direct = exact.shown.whole().unwrap();
        let progressive = g.shown.as_ref().unwrap().whole().unwrap();
        eprintln!(
            "PARITY {name} sources={} boxes={} bundle={} direct={} progressive={}",
            g.assembly.sources == exact.assembly.sources,
            g.boxes == exact.boxes,
            progressive == direct,
            direct.len(),
            progressive.len()
        );
        assert_eq!(g.assembly.sources, exact.assembly.sources);
        assert_eq!(g.boxes, exact.boxes);
        assert!(progressive == direct);
    }
}

#[test]
fn preview_refines_to_the_direct_fit_and_only_exact_geometry_is_kept() {
    let dir = std::env::temp_dir().join(format!("ink-progressive-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("moving.ink");
    std::fs::write(
        &file,
        r#"(import "std")
        (t-span 5s 6s)
        (body wheel (shape (sphere 8)))
        (assembly root (instance wheel wheel (at (move (* 3 (/ t 1s)) 0 0))))"#,
    )
    .unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let mut rx = engine.events.subscribe();
    let check = engine.clone();
    let after = Box::new(move || {
        let g = check.inner.lock().unwrap();
        assert!(g.refining && g.loading && matches!(g.build, BuildStatus::Building));
        assert_eq!((g.recent.len(), g.boxes), (0, 1));
        assert_eq!(&g.shown.as_ref().unwrap().whole().unwrap()[..4], b"INKB");
    });
    engine.spawn_open(file.clone(), None, None, None, 0., Some(after)).unwrap().join().unwrap();
    let mut revisions = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::State { state } = ev {
            revisions.push((state.bundle_revision, state.refining));
        }
    }
    revisions.dedup();
    assert_eq!(revisions, [(0, false), (1, true), (2, false)]);
    let exact = crate::load::load_ink_exact(&file, None, &BodyCache::new()).unwrap();
    let g = engine.inner.lock().unwrap();
    assert!(matches!(g.build, BuildStatus::Ok { .. }) && !g.loading && !g.refining);
    assert_eq!(g.boxes, exact.boxes);
    assert!(g.boxes > 1);
    assert_eq!(g.t, 5.);
    assert_eq!(g.t, exact.assembly.time_span.0);
    assert!(g.shown.as_ref().unwrap().motion().is_some());
    assert!(g.recent.get(&file, None).unwrap().shown.whole().unwrap() == exact.shown.whole().unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_small_refinement_is_an_append_delta_from_the_preview() {
    let dir = std::env::temp_dir().join(format!("ink-refine-delta-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("wheel.ink");
    let cache = Arc::new(BodyCache::new());
    let model = |pin| {
        format!(
            r#"(import "std")
        (body wheel (shape (torus-z 12 3)))
        (body pin (shape (box 1 1 {pin})))
        (assembly root (instance wheel wheel) (instance pin pin (at (move 22 0 0))))"#
        )
    };
    std::fs::write(&file, model(3)).unwrap();
    crate::load::load_ink_exact(&file, None, &cache).unwrap();
    std::fs::write(&file, model(4)).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, cache);
    engine.spawn_open(file, None, None, None, 0., None).unwrap().join().unwrap();
    let g = engine.inner.lock().unwrap();
    assert_eq!(g.bundle_revision, 2);
    let Some(crate::load::BundleResult::Ready(Ok(bytes))) = g.shown.as_ref().unwrap().delta_from(1, Default::default()) else { panic!("expected preview patch") };
    let (magic, _, manifest, _) = ink_viewport::bundle::decode(&bytes).unwrap();
    assert_eq!(&magic, b"INKD");
    assert_eq!(manifest["geo_mode"], "append");
    assert_eq!(manifest["base_revision"], 1);
    assert_eq!(manifest["revision"], 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn switching_or_editing_during_refinement_supersedes_the_preview() {
    let dir = std::env::temp_dir().join(format!("ink-stop-refine-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for edit in [true, false] {
        let file = dir.join("a.ink");
        let next = if edit { file.clone() } else { dir.join("b.ink") };
        std::fs::write(&file, r#"(import "std") (body root (shape (sphere 8)))"#).unwrap();
        let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
        let change = engine.clone();
        let new_file = next.clone();
        let after = Box::new(move || {
            let token = change.inner.lock().unwrap().cancel_load.clone().unwrap();
            std::fs::write(&new_file, r#"(import "std") (body root (shape (box 3 4 5)))"#).unwrap();
            // Only the superseded open should need a preview, regardless of
            // how long the watcher and replacement worker are descheduled.
            crate::load::load_ink_exact(&new_file, None, &change.body_cache).unwrap();
            if edit {
                change.poll_background();
            } else {
                change.open_sync(new_file, None);
            }
            assert!(token.load(Ordering::Relaxed));
        });
        engine.spawn_open(file, None, None, None, 0., Some(after)).unwrap().join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.inner.lock().unwrap().loading {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let g = engine.inner.lock().unwrap();
        assert!(matches!(g.build, BuildStatus::Ok { .. }) && !g.refining);
        assert_eq!(g.assembly.file, next);
        assert_eq!(g.bundle_revision, 2);
        assert_eq!(g.recent.len(), 1);
        assert!(g.recent.get(&next, None).unwrap().unchanged());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn several_batches_refine_one_preview_before_the_final_fit() {
    let dir = std::env::temp_dir().join(format!("ink-batched-preview-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("batch.ink");
    let cache = BodyCache::new();
    let mut model = String::from(r#"(import "std") (body wheel (shape (torus-z 12 3)))"#);
    std::fs::write(&file, format!("{model} (assembly root (instance w wheel))")).unwrap();
    crate::load::load_ink_exact(&file, None, &cache).unwrap();
    let mut instances = String::from("(assembly root (instance w wheel)");
    for i in 1..=65 {
        model.push_str(&format!("(body pin{i} (shape (box 1 1 {})))", 1. + i as f64 / 100.));
        instances.push_str(&format!("(instance p{i} pin{i})"));
    }
    std::fs::write(&file, format!("{model}{instances})")).unwrap();
    let mut rev = 0;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let loaded = crate::load::load_progressive(&file, None, &cache, &cancel, None, &[], &|_| {}, 0., |mut frame| {
        assert!(!frame.exact());
        frame.shown.revision = rev + 1;
        if rev > 0 {
            let Some(crate::load::BundleResult::Ready(Ok(bytes))) = frame.shown.delta_from(rev, Default::default()) else { panic!("missing batch delta") };
            let (magic, _, manifest, _) = ink_viewport::bundle::decode(&bytes).unwrap();
            assert_eq!(&magic, b"INKD");
            assert_eq!(manifest["base_revision"], rev);
            assert_eq!(manifest["revision"], rev + 1);
        }
        rev += 1;
        Ok(Arc::new(frame.shown))
    })
    .unwrap();
    assert!(rev >= 3, "expected a preview and at least two updates, got {rev} frames");
    assert!(loaded.exact());
    let direct = crate::load::load_ink_exact(&file, Some("root"), &BodyCache::new()).unwrap();
    assert_eq!(loaded.boxes, direct.boxes);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn deferred_evidence_waits_for_viewer_first_frame_and_clears_on_switch() {
    let dir = std::env::temp_dir().join(format!("ink-defer-evidence-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file_a = dir.join("a.ink");
    let file_b = dir.join("b.ink");
    std::fs::write(&file_a, r#"(import "std") (body root (shape (box 10 10 10)))"#).unwrap();
    std::fs::write(&file_b, r#"(import "std") (body root (shape (sphere 6)))"#).unwrap();

    let engine = Engine::new(dir.clone(), None);
    let _sse_viewer = engine.events.subscribe();
    engine.inner.lock().unwrap().evidence_defer = Duration::from_secs(10);

    engine.open_sync(file_a.clone(), None);
    {
        let g = engine.inner.lock().unwrap();
        let deferred = g.deferred_evidence.as_ref().expect("evidence should defer while SSE viewer fetches first bundle");
        assert_eq!(deferred.0, file_a);
        assert_eq!(g.model_checks.finished(), 0, "checks must not run before defer window");
        assert_eq!(g.model_mass.finished(), 0, "mass must not run before defer window");
    }

    // Switching to another model immediately clears stale deferred evidence and defers the new model.
    engine.open_sync(file_b.clone(), None);
    {
        let g = engine.inner.lock().unwrap();
        let deferred = g.deferred_evidence.as_ref().expect("new model defers evidence");
        assert_eq!(deferred.0, file_b);
    }

    // Once the defer window elapses, poll_background launches the deferred evidence.
    {
        let mut g = engine.inner.lock().unwrap();
        g.deferred_evidence.as_mut().unwrap().1 = Instant::now() - Duration::from_millis(1);
    }
    engine.poll_background();
    {
        let g = engine.inner.lock().unwrap();
        assert!(g.deferred_evidence.is_none(), "deferred evidence should have been released");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn progressive_preview_prewarms_bundle_when_viewer_subscribed() {
    let dir = std::env::temp_dir().join(format!("ink-preview-prewarm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("preview.ink");
    std::fs::write(&file, "(import \"std\")\n(body wheel (shape (torus-z 12 3)))\n(assembly root (instance w wheel))\n").unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let _sse_viewer = engine.events.subscribe();
    let preview_warmed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = preview_warmed.clone();
    let check_engine = engine.clone();
    let after_preview: Box<dyn FnOnce() + Send> = Box::new(move || {
        // Wait briefly for the async `spawn_blocking(s.warm(reads))` triggered right before
        // `after_preview` to finish encoding the preview bundle before exact fitting resumes.
        let shown = check_engine.inner.lock().unwrap().shown.clone().expect("preview shown");
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if shown.is_whole_warmed(crate::load::Reads::default()) {
                seen.store(true, Ordering::Relaxed);
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    });

    let handle = engine.spawn_open(file, None, None, None, 0.0, Some(after_preview)).unwrap();
    tokio::task::spawn_blocking(move || handle.join().unwrap()).await.unwrap();
    assert!(preview_warmed.load(Ordering::Relaxed), "preview frame bundle should pre-warm in background when an SSE viewer is connected");
    let g = engine.inner.lock().unwrap();
    assert!(matches!(g.build, BuildStatus::Ok { .. }) && !g.refining);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn queued_warm_skips_superseded_preview_and_cancelled_load() {
    let dir = std::env::temp_dir().join(format!("ink-queued-warm-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("preview.ink");
    std::fs::write(&file, "(import \"std\")\n(body wheel (shape (torus-z 12 3)))\n(assembly root (instance w wheel))\n").unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let _viewer = engine.events.subscribe();

    // Keep every warm queued until the preview has been replaced and a new load
    // has begun with the previous exact revision still on screen.
    let rt = tokio::runtime::Builder::new_current_thread().max_blocking_threads(1).build().unwrap();
    let (release, blocked) = std::sync::mpsc::channel();
    rt.spawn_blocking(move || blocked.recv().unwrap());
    let (send, recv) = std::sync::mpsc::channel();
    let check = engine.clone();
    let hook = Box::new(move || send.send(check.inner.lock().unwrap().shown.clone().unwrap()).unwrap());
    let worker = rt.block_on(async { engine.spawn_open(file, None, None, None, 0.0, Some(hook)).unwrap() });
    worker.join().unwrap();
    let preview = recv.recv().unwrap();
    let exact = {
        let mut g = engine.inner.lock().unwrap();
        assert!(matches!(g.build, BuildStatus::Ok { .. }) && !g.refining);
        g.begin_load();
        g.shown.clone().unwrap()
    };
    assert_ne!(preview.revision, exact.revision);
    release.send(()).unwrap();
    drop(rt); // drains the blocking queue
    assert!(!preview.is_whole_warmed(Default::default()));
    assert!(!exact.is_whole_warmed(Default::default()));
    std::fs::remove_dir_all(dir).unwrap();
}
