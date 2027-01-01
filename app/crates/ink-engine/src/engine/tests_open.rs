//! Unit tests for opening, progress, cancellation, hot-reload deltas, recent cache, and
//! incremental file-watch reuse.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use ink_viewport::ink_open::{BodyCache, OpenProgress, OpenStage};
use ink_viewport::viewer::watch;

use crate::dto::{BuildProgressDto, EngineEvent};
use crate::engine::Engine;
use crate::load::OnScreen;
use crate::viewer_mcp::BuildStatus;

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
        assert!(g.recent.get(&file, None, &Default::default()).is_some(), "the scene shown is fitted whole (kept as exact)");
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
            last_progress = state.build_progress.clone();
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
    use crate::catalog;
    use axum::extract::State;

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
    use crate::viewer_mcp::{InspectRequest, ViewerController};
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
        assert_eq!((g.recent.len(), g.boxes), (0, 0), "nothing is drawn of what has no shape yet");
        assert_eq!(g.resolved_target().as_deref(), Some("root"), "a picture is of the design it will be exact as");
        assert_eq!(&g.shown.as_ref().unwrap().whole().unwrap()[..4], b"INKB");
    });
    engine.spawn_open(file.clone(), None, None, None, 0., Some(after)).unwrap().join().unwrap();
    let mut revisions = Vec::new();
    let mut plays = false;
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::State { state } = ev {
            plays |= state.refining && serde_json::to_value(&state).unwrap()["timeSpan"] == serde_json::json!([5., 6.]);
            revisions.push((state.bundle_revision, state.refining));
        }
    }
    revisions.dedup();
    assert!(plays, "it can be played before its shapes are done");
    // However many pictures it fills in by (a slow fit sends more), each is a preview but the last. (Where they came to have
    // all its shapes and its motion, the last of them is the model's: said to be exact, and not sent again.)
    let (exact, previews) = revisions.split_last().unwrap();
    let last = previews.len() as u64 - 1;
    assert!(last >= 1, "{revisions:?}");
    assert_eq!(previews, (0..=last).map(|r| (r, 0 < r)).collect::<Vec<_>>());
    let as_filled_in = last > 1 && *exact == (last, false);
    assert!(as_filled_in || *exact == (last + 1, false), "{revisions:?}");
    let exact = crate::load::load_ink_exact(&file, None, &BodyCache::new()).unwrap();
    let g = engine.inner.lock().unwrap();
    assert!(matches!(g.build, BuildStatus::Ok { .. }) && !g.loading && !g.refining);
    assert_eq!(g.boxes, exact.boxes);
    assert!(g.boxes > 1);
    assert_eq!(g.t, 5.);
    assert_eq!(g.t, exact.assembly.time_span.0);
    assert!(g.shown.as_ref().unwrap().motion().is_some());
    let kept = g.recent.get(&file, None, &Default::default()).unwrap().shown;
    assert!(kept.draws_as(&exact.shown));
    // (Made anew it is the same to the byte; one filled in still has the words of what it was filled in over.)
    assert!(as_filled_in || kept.whole().unwrap() == exact.shown.whole().unwrap());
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
    // (The one before it: the preview, or what a slow fit filled in since.)
    let last = g.bundle_revision;
    assert!(!g.refining, "{last}");
    let Some(crate::load::BundleResult::Ready(Ok(bytes))) = g.shown.as_ref().unwrap().delta_from(last - 1, Default::default()) else {
        panic!("expected a patch of revision {}", last - 1)
    };
    let (magic, _, manifest, _) = ink_viewport::bundle::decode(&bytes).unwrap();
    assert_eq!(&magic, b"INKD");
    // (Never one with nothing new: what a slow fit had shown whole is the last.)
    assert_eq!(manifest["geo_mode"], "append");
    assert_eq!((manifest["base_revision"].as_u64(), manifest["revision"].as_u64()), (Some(last - 1), Some(last)));
    let bytes = |k: &str| manifest[k].as_u64().unwrap();
    assert!(4 * bytes("patch_geo_bytes") < bytes("geo_bytes"), "{} bytes of {}", bytes("patch_geo_bytes"), bytes("geo_bytes"));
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
        assert!(g.recent.get(&next, None, &Default::default()).unwrap().unchanged());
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
    model.push_str("(t-span 0 1s)");
    let mut instances = String::from("(assembly root (instance w wheel (at (move 0 0 (* 9 (/ t 1s)))))");
    for i in 1..=65 {
        model.push_str(&format!("(body pin{i} (shape (box 1 1 {})))", 1. + i as f64 / 100.));
        instances.push_str(&format!("(instance p{i} pin{i})"));
    }
    std::fs::write(&file, format!("{model}{instances})")).unwrap();
    // What a client has whole at each picture: its manifest, its geometry, and its motion.
    let mut whole: Vec<(serde_json::Value, Vec<u8>, _)> = Vec::new();
    let mut show = |mut shown: crate::load::Shown| {
        shown.revision = whole.len() as u64 + 1;
        let (_, _, manifest, mut bin) = ink_viewport::bundle::decode(&shown.whole().unwrap()).unwrap();
        bin.truncate(manifest["geo_bytes"].as_u64().unwrap() as usize);
        let ops = |m: &serde_json::Value| m["patch_ops_offsets"].as_array().cloned().unwrap_or_default();
        // What each picture before it is sent: the one just before, the patch; one further behind, all it lacks in one.
        let reads = crate::load::Reads { plain: true, keeps_motion: true };
        let mut last: Option<(serde_json::Value, Vec<u8>)> = None;
        for (k, (was, held, motion)) in whole.iter().enumerate().rev() {
            let base = k as u64 + 1;
            let Some(crate::load::BundleResult::Ready(Ok(bytes))) = shown.delta_from(base, reads) else { panic!("missing batch delta") };
            let (magic, _, mut delta, patch) = ink_viewport::bundle::decode(&bytes).unwrap();
            assert_eq!(&magic, b"INKD");
            assert_eq!((&delta["base_revision"], &delta["revision"]), (&base.into(), &shown.revision.into()));
            assert_eq!(delta["motion_kept"] == true, motion == &shown.motion().cloned());
            let n = delta["patch_geo_bytes"].as_u64().unwrap() as usize;
            assert_eq!(delta["base_geo_words"].as_u64().unwrap() as usize * 4, held.len());
            assert!([held, &patch[..n]].concat() == bin, "{base} to {}", shown.revision);
            assert_eq!([ops(was), ops(&delta)].concat(), ops(&manifest));
            // And all else a picture has, whatever it is sent from (its motion too, to one that has another).
            let tables = patch[n.next_multiple_of(16)..].to_vec();
            delta.as_object_mut().unwrap().retain(|k, _| !["base_revision", "geo_mode", "base_geo_words", "patch_geo_bytes", "patch_ops_offsets"].contains(&&**k));
            delta["motion"].as_object_mut().unwrap().retain(|k, _| !k.ends_with("_offset"));
            for k in ["lo", "hi", "time_span", "instances"] {
                assert_eq!(delta[k], manifest[k], "{k}");
            }
            let rest = (delta, tables);
            assert!(last.as_ref().is_none_or(|l| *l == rest || l.0["motion_kept"] != rest.0["motion_kept"]), "{rest:?}");
            last = Some(rest);
        }
        whole.push((manifest, bin, shown.motion().cloned()));
        Arc::new(shown)
    };
    let mut frames = 0;
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let loaded = crate::load::load_progressive(&file, None, &Default::default(), &cache, &cancel, None, OnScreen::Other, &[], &|_| {}, 0., |frame| {
        assert!(!frame.exact());
        frames += 1;
        let up = show(frame.shown);
        // (Its motion comes when it is made: here once more, longer, with pictures before it and after.)
        Ok(match up.motion() {
            Some(motion) if frames == 3 => {
                let mut longer = motion.clone();
                *longer.times.last_mut().unwrap() += 1.;
                show(up.playing(longer, ([-20.; 3], [20.; 3])).unwrap().unwrap().1)
            }
            _ => up,
        })
    })
    .unwrap();
    assert!(frames >= 3, "expected a preview and at least two updates, got {frames} frames");
    assert!(loaded.exact());
    let direct = crate::load::load_ink_exact(&file, Some("root"), &BodyCache::new()).unwrap();
    assert_eq!(loaded.boxes, direct.boxes);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A picture filled in from nothing is all its own: the first edit to it sends what changed, not the model again.
#[test]
fn a_first_edit_patches_a_picture_that_was_filled_in_from_nothing() {
    let dir = std::env::temp_dir().join(format!("ink-first-edit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("pins.ink");
    let model = |last: i32| {
        let (mut text, mut root) = (String::from("(import \"std\")"), String::from("(assembly root"));
        for (k, h) in (1..=20).chain([last]).enumerate() {
            text.push_str(&format!("(body b{k} (shape (box 2 3 {h})))"));
            root.push_str(&format!("(instance i{k} b{k} (at (move {} 0 0)))", 4 * k));
        }
        text + &root + ")"
    };
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // What it shows first, and the last.
    let open = |cache: &BodyCache, up: Option<&Arc<crate::load::Shown>>| {
        let (mut last, mut first) = (up.map_or(0, |s| s.revision), None);
        let on_screen = if up.is_some() { OnScreen::Whole } else { OnScreen::Other };
        let mut shown = crate::load::load_progressive(&file, None, &Default::default(), cache, &cancel, up, on_screen, &[], &|_| {}, 0., |mut frame| {
            last += 1;
            frame.shown.revision = last;
            let shown = Arc::new(frame.shown);
            first.get_or_insert_with(|| shown.clone());
            Ok(shown)
        })
        .unwrap()
        .shown;
        if shown.revision == 0 {
            shown.revision = last + 1;
        }
        let shown = Arc::new(shown);
        (first.unwrap_or_else(|| shown.clone()), shown)
    };
    std::fs::write(&file, model(21)).unwrap();
    // (A machine slow enough shows a rough shape first, whose words are then of no more use.)
    let (cache, up) = std::iter::repeat_with(BodyCache::new)
        .take(20)
        .map(|cache| (open(&cache, None).1, cache))
        .find_map(|(up, cache)| up.is_all_its_own().then_some((cache, up)))
        .expect("what filled it in is counted as left over");
    std::fs::write(&file, model(22)).unwrap();
    let (first, _) = open(&cache, Some(&up));
    assert!(first.delta_from(up.revision, Default::default()).is_some(), "all of it is sent again");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn deferred_evidence_waits_for_the_bundle_and_clears_on_switch() {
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

/// A cold viewer's first frame waits out shader compiles and a whole upload, so its evidence
/// waits 900 ms after the bundle fetch. Reloading the scene it shows uploads a delta: 150 ms.
#[tokio::test]
async fn reloads_of_the_shown_scene_start_evidence_sooner_after_the_bundle_fetch() {
    use super::loader::{EVIDENCE_AFTER_COLD_BUNDLE, EVIDENCE_AFTER_RELOAD_BUNDLE};
    use axum::extract::State;

    let dir = std::env::temp_dir().join(format!("ink-warm-evidence-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file_a = dir.join("a.ink");
    let file_b = dir.join("b.ink");
    std::fs::write(&file_a, r#"(import "std") (body root (shape (box 10 10 10)))"#).unwrap();
    std::fs::write(&file_b, r#"(import "std") (body root (shape (sphere 6)))"#).unwrap();

    let engine = Engine::new(dir.clone(), None);
    let _sse_viewer = engine.events.subscribe();
    engine.inner.lock().unwrap().evidence_defer = Duration::from_secs(10);
    let open = |path: &PathBuf| {
        let (e, p) = (engine.clone(), path.clone());
        tokio::task::spawn_blocking(move || e.open_sync(p, None))
    };
    // Fetches the bundle and returns how long evidence still waits afterwards.
    let fetch = || async {
        let response = crate::http::handle_bundle(State(engine.clone()), "/bundle".parse().unwrap()).await;
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        let g = engine.inner.lock().unwrap();
        let (_, due, after_bundle) = g.deferred_evidence.as_ref().expect("evidence still deferred");
        (due.duration_since(g.bundle_fetched.unwrap()), *after_bundle)
    };

    open(&file_a).await.unwrap();
    let (cold_wait, cold) = fetch().await;
    assert_eq!(cold, EVIDENCE_AFTER_COLD_BUNDLE, "the first open is cold");
    assert_eq!(cold_wait, EVIDENCE_AFTER_COLD_BUNDLE);
    let first = engine.inner.lock().unwrap().bundle_fetched.unwrap();
    assert_eq!(fetch().await, (cold_wait, cold));
    assert_eq!(engine.inner.lock().unwrap().bundle_fetched, Some(first));

    std::fs::write(&file_a, r#"(import "std") (body root (shape (box 10 10 12)))"#).unwrap();
    open(&file_a).await.unwrap();
    let (warm_wait, warm) = fetch().await;
    assert_eq!(warm, EVIDENCE_AFTER_RELOAD_BUNDLE, "an edit of the shown scene is warm");
    assert_eq!(warm_wait, EVIDENCE_AFTER_RELOAD_BUNDLE);

    // Another model is a whole new upload: cold again.
    open(&file_b).await.unwrap();
    assert_eq!(fetch().await.1, EVIDENCE_AFTER_COLD_BUNDLE, "switching models is cold");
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
    // (Nobody looked on: nothing is packed yet. A first picture with a viewer is packed at once, not queued.)
    let _viewer = engine.events.subscribe();
    let (exact, generation) = {
        let g = engine.inner.lock().unwrap();
        assert!(matches!(g.build, BuildStatus::Ok { .. }) && !g.refining);
        (g.shown.clone().unwrap(), g.load_gen)
    };
    assert_ne!(preview.revision, exact.revision);
    for shown in [&preview, &exact] {
        engine.queue_warm(rt.handle(), generation, shown.revision);
    }
    engine.inner.lock().unwrap().begin_load();
    release.send(()).unwrap();
    drop(rt); // drains the blocking queue
    assert!(!preview.is_whole_warmed(Default::default()));
    assert!(!exact.is_whole_warmed(Default::default()));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn rapid_broken_edits_delete_rename_and_touch_stay_resilient() {
    use axum::extract::State;

    let dir = std::env::temp_dir().join(format!("ink-engine-resilience-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("part.ink");
    let valid =
        |h: u32| format!("(import \"std\")\n(body a (shape (box 10 10 {h})))\n(body b (shape (sphere 4)))\n(assembly root (instance a a) (instance b b (at (move 20 0 0))))\n");
    std::fs::write(&file, valid(10)).unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file.clone(), None);
    // Warm an alternate target in Recent too, then verify editing the file evicts ALL targets for it.
    let _ = engine.target_bundle(&file, "a").unwrap();
    assert_eq!(engine.inner.lock().unwrap().recent.len(), 2);

    // 1. Atomic same-bytes rename (`touch` / no-op save) must promote verified stamp without reloading.
    let gen_before = engine.inner.lock().unwrap().load_gen;
    let tmp = dir.join("part.ink.tmp");
    std::fs::write(&tmp, valid(10)).unwrap();
    std::fs::rename(&tmp, &file).unwrap();
    let new_stamp = watch::stamp(&file);
    engine.poll_background();
    assert_eq!(engine.inner.lock().unwrap().load_gen, gen_before, "same-bytes touch must not trigger reload");
    {
        let g = engine.inner.lock().unwrap();
        let entry = g.watched.iter().find(|(p, ..)| p == &file).expect("watched entry for main file");
        assert_eq!(entry.1, watch::Loaded::Verified(new_stamp), "touch must promote verified stamp so future ticks stay on metadata fast path");
    }

    // 2. Rapid sequence of broken and valid edits never wedges or leaves /bundle returning 503.
    for step in 0..8u32 {
        if step % 2 == 0 {
            std::fs::write(&file, "(body broken (shape (unclosed").unwrap();
        } else {
            std::fs::write(&file, valid(10 + step)).unwrap();
        }
        let load_gen = engine.inner.lock().unwrap().load_gen;
        engine.start_reload(file.clone(), None, load_gen);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Wait for the last (valid) edit to settle.
    let final_rev = engine.wait_for_build().await.expect("final valid edit must settle");
    assert!(final_rev > 1);
    assert_eq!(engine.inner.lock().unwrap().recent.len(), 1, "stale alternate target for edited file must be evicted");
    let bundle_resp = crate::http::handle_bundle(State(engine.clone()), "/bundle".parse().unwrap()).await;
    assert_eq!(bundle_resp.status(), axum::http::StatusCode::OK, "bundle must remain servable after rapid edits");

    // 3. Deleting the open file fails cleanly without an infinite reload loop; restoring recovers.
    let backup = dir.join("moved.ink");
    std::fs::rename(&file, &backup).unwrap();
    engine.poll_background();
    let err = engine.wait_for_build().await.expect_err("deleted file must fail build");
    assert!(err.to_string().contains("failed to build"), "{err}");
    let gen_after_del = engine.inner.lock().unwrap().load_gen;
    engine.poll_background();
    engine.poll_background();
    assert_eq!(engine.inner.lock().unwrap().load_gen, gen_after_del, "missing file must not trigger an infinite reload loop");

    // Rename back -> watcher recovers to BuildStatus::Ok.
    std::fs::rename(&backup, &file).unwrap();
    engine.poll_background();
    let recovered_rev = engine.wait_for_build().await.expect("restoring deleted file must recover cleanly");
    assert!(recovered_rev > final_rev);

    // 4. Loader worker panic must never leave engine stuck in `Building` forever.
    let panic_handle = engine.start_open_with_hook(file.clone(), None, Some(Box::new(|| panic!("simulated worker panic"))));
    let _ = panic_handle.join();
    let err = engine.wait_for_build().await.expect_err("panicked loader must transition to Failed, not wedge");
    assert!(err.to_string().contains("internal error"), "{err}");
    assert!(!engine.inner.lock().unwrap().loading);
    assert!(engine.inner.lock().unwrap().build_progress.is_none());

    // Subsequent valid open recovers normally after a worker panic.
    engine.open_sync(file, None);
    assert!(matches!(engine.inner.lock().unwrap().build, BuildStatus::Ok { .. }));

    std::fs::remove_dir_all(dir).unwrap();
}

/// Benchmarks interactive API hot paths on real assemblies (`INK_ENGINE_API_PROFILE`,
/// colon/newline-separated `LABEL|MODEL.ink` lines): `GET /state`, `POST /select` (with 2 SSE
/// subscribers), `POST /inspect` (`part_colors` heatmap), `POST /overlay` + repeated `GET /overlay`
/// (`.inkv`), and `poll_background` after a no-op `touch` on the watched file.
#[tokio::test]
#[ignore = "benchmark: set INK_ENGINE_API_PROFILE"]
async fn profile_engine_api() {
    use axum::extract::{Path, State};
    use ink_viewport::{Colormap, ScalarFieldOverlay, ScalarVolume, SimOverlay, WitnessGeometry, WitnessOverlay, WitnessSeverity};

    let Some(given) = profiled("INK_ENGINE_API_PROFILE", "lines of LABEL|MODEL.ink") else { return };
    let cases: Vec<(&str, PathBuf)> = given
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| match l.trim().splitn(2, '|').collect::<Vec<_>>()[..] {
            [label, model] => (label, PathBuf::from(model).canonicalize().unwrap_or_else(|e| panic!("{model}: {e}"))),
            _ => panic!("INK_ENGINE_API_PROFILE: {l:?} is not LABEL|MODEL.ink"),
        })
        .collect();

    let dummy_dir = std::env::temp_dir().join(format!("ink-engine-api-prof-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dummy_dir);
    std::fs::create_dir_all(&dummy_dir).unwrap();

    // Realistic 48^3 FEA/CFD scalar volume + witnesses overlay (~442 KiB raw float payload).
    let n_vox = 48usize * 48 * 48;
    let overlay = SimOverlay {
        id: "bench:stress".into(),
        title: "Von Mises Stress".into(),
        visible: true,
        scalar: Some(ScalarFieldOverlay {
            units: "MPa".into(),
            min: 0.0,
            max: 500.0,
            center: None,
            colormap: Colormap::Turbo,
            opacity: 0.9,
            volume: Some(ScalarVolume {
                origin_mm: [-50.0, -50.0, -50.0],
                step_mm: [2.0, 2.0, 2.0],
                dims: [48, 48, 48],
                values: (0..n_vox).map(|i| ((i * 31) % 5000) as f32 * 0.1).collect(),
            }),
            part_values: Default::default(),
            part_filter: Vec::new(),
            fluid: false,
        }),
        vectors: Vec::new(),
        polylines: Vec::new(),
        witnesses: (0..32)
            .map(|i| WitnessOverlay {
                id: format!("w-{i}"),
                label: format!("hotspot {i}"),
                detail: "Peak stress".into(),
                severity: WitnessSeverity::Warning,
                geometry: WitnessGeometry::Point { at_mm: [i as f32, 0.0, 0.0] },
                radius_mm: 2.0,
                parts: vec![],
                camera_focus: None,
            })
            .collect(),
    };
    let overlay_inkv = ink_viewport::overlay::encode_inkv(&overlay).unwrap();

    for (label, orig) in cases {
        let temp_copy = orig.parent().unwrap().join(format!("._apiprof_{label}_{}.ink", std::process::id()));
        let src = std::fs::read_to_string(&orig).unwrap();
        std::fs::write(&temp_copy, &src).unwrap();
        struct Rm(PathBuf);
        impl Drop for Rm {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _rm = Rm(temp_copy.clone());

        let project = orig.parent().unwrap().parent().unwrap().to_path_buf();
        let engine = Engine::with_cache(project, None, Arc::new(BodyCache::with_disk(dummy_dir.join(label))));
        let mut sub1 = engine.events.subscribe();
        let mut sub2 = engine.events.subscribe();

        let e = engine.clone();
        let p = temp_copy.clone();
        tokio::task::spawn_blocking(move || e.open_sync(p, None)).await.unwrap();
        while sub1.try_recv().is_ok() {}
        while sub2.try_recv().is_ok() {}

        let (parts_n, sample_parts, rev, inst_id) = {
            let g = engine.inner.lock().unwrap();
            let sample: Vec<String> = g.assembly.parts.iter().take(100).map(|p| p.id.clone()).collect();
            (g.assembly.parts.len(), sample, g.bundle_revision, g.instance_id.clone())
        };

        // 1. GET /state x 20
        let t_state = Instant::now();
        let mut state_bytes = 0usize;
        for _ in 0..20 {
            let resp = crate::http::handle_state(State(engine.clone())).await;
            state_bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().len();
        }
        let state_ms = t_state.elapsed().as_secs_f64() * 1e3 / 20.0;

        // 2. POST /select x 20 (picking different parts, with 2 SSE subscribers draining)
        let t_sel = Instant::now();
        for i in 0..20 {
            let part = &sample_parts[i % sample_parts.len()];
            let body = serde_json::json!({
                "instanceId": inst_id,
                "bundleRevision": rev,
                "part": part,
                "point": [1.0, 2.0, 3.0],
                "normal": [0.0, 0.0, 1.0],
            })
            .to_string();
            let resp = crate::http::handle_select(State(engine.clone()), body.into()).await;
            assert_eq!(resp.status(), axum::http::StatusCode::OK);
            let _ = sub1.try_recv();
            let _ = sub2.try_recv();
        }
        let select_ms = t_sel.elapsed().as_secs_f64() * 1e3 / 20.0;

        // 3. POST /inspect with part_colors (up to 100 parts) x 10
        let mut colors = serde_json::Map::new();
        for (i, part) in sample_parts.iter().enumerate() {
            colors.insert(part.clone(), serde_json::json!([(i % 10) as f64 / 10.0, 0.5, 0.2]));
        }
        let inspect_body = serde_json::json!({ "part_colors": colors }).to_string();
        let t_insp = Instant::now();
        for _ in 0..10 {
            let resp = crate::http::handle_inspect(State(engine.clone()), inspect_body.clone().into()).await;
            assert_eq!(resp.status(), axum::http::StatusCode::OK);
            let _ = sub1.try_recv();
            let _ = sub2.try_recv();
        }
        let inspect_ms = t_insp.elapsed().as_secs_f64() * 1e3 / 10.0;

        // 4. POST /overlay (.inkv) + GET /overlay x 20
        let t_post_ov = Instant::now();
        let post_resp = super::post_overlay(&engine, overlay_inkv.clone().into()).await;
        assert_eq!(post_resp.status(), axum::http::StatusCode::OK);
        let post_ov_ms = t_post_ov.elapsed().as_secs_f64() * 1e3;
        while sub1.try_recv().is_ok() {}
        while sub2.try_recv().is_ok() {}

        let t_get_ov = Instant::now();
        let mut ov_bytes = 0usize;
        for _ in 0..20 {
            let resp = crate::http::handle_get_overlay(State(engine.clone()), Path("bench:stress".into()), axum::http::HeaderMap::new()).await;
            assert_eq!(resp.status(), axum::http::StatusCode::OK);
            ov_bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().len();
        }
        let get_ov_ms = t_get_ov.elapsed().as_secs_f64() * 1e3 / 20.0;

        // 5. poll_background x 10 after no-op save (same bytes, new mtime/inode via rename)
        let tmp = orig.parent().unwrap().join(format!("._apiprof_tmp_{label}_{}.ink", std::process::id()));
        std::fs::write(&tmp, &src).unwrap();
        std::fs::rename(&tmp, &temp_copy).unwrap();
        {
            let mut g = engine.inner.lock().unwrap();
            g.catalog_poll_tick = 1;
        }
        let t_touch = Instant::now();
        for _ in 0..10 {
            engine.poll_background();
        }
        let poll_after_touch_ms = t_touch.elapsed().as_secs_f64() * 1e3 / 10.0;

        eprintln!(
            "=== API PROFILE {label} (parts={parts_n}, state={:.1} KiB, ov={:.1} KiB) ===\n\
             GET /state:          {state_ms:.3} ms\n\
             POST /select:        {select_ms:.3} ms\n\
             POST /inspect(100c): {inspect_ms:.3} ms\n\
             POST /overlay:       {post_ov_ms:.3} ms\n\
             GET /overlay(inkv):  {get_ov_ms:.3} ms\n\
             poll_after_touch:    {poll_after_touch_ms:.3} ms/tick",
            state_bytes as f64 / 1024.0,
            ov_bytes as f64 / 1024.0,
        );
    }

    let _ = std::fs::remove_dir_all(&dummy_dir);
}

/// How long a rebuild may take on a machine doing much else before it is taken to be stuck: no promise of how soon it is there.
const SETTLES: Duration = Duration::from_secs(60);

#[tokio::test]
async fn watch_loop_coalesces_five_rapid_writes_and_recovers_from_syntax_errors() {
    use axum::extract::State;

    let dir = std::env::temp_dir().join(format!("ink-engine-burst-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("box.ink");
    let model = |h: u32| format!("(import \"std\")\n(body block (shape (box 10 10 {h})) (attr material \"v{h}\"))\n(assembly root (instance b block))\n");
    std::fs::write(&file, model(10)).unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let mut rx = engine.events.subscribe();
    let e_init = engine.clone();
    let f_init = file.clone();
    tokio::task::spawn_blocking(move || e_init.open_sync(f_init, None)).await.unwrap();
    let rev_initial = engine.inner.lock().unwrap().bundle_revision;
    while rx.try_recv().is_ok() {}

    let watcher_task = tokio::spawn(crate::engine::watcher::run_watch_loop(engine.clone()));
    // Let watcher register its OS watch before the burst starts.
    tokio::time::sleep(Duration::from_millis(25)).await;

    // 1. Burst of 5 rapid atomic writes within ~35 ms: must coalesce into 1 rebuild matching h = 30.
    for (idx, h) in [14u32, 18, 22, 26, 30].into_iter().enumerate() {
        let tmp = dir.join(format!(".tmp-burst-{idx}.ink"));
        std::fs::write(&tmp, model(h)).unwrap();
        std::fs::rename(&tmp, &file).unwrap();
        if idx < 4 {
            tokio::time::sleep(Duration::from_millis(8)).await;
        }
    }

    let mut settled_revs = Vec::new();
    let deadline = Instant::now() + SETTLES;
    while settled_revs.is_empty() {
        assert!(Instant::now() < deadline, "burst rebuild never settled");
        if let Ok(Ok(EngineEvent::State { state })) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await
            && matches!(state.build, BuildStatus::Ok { .. })
            && !state.refining
            && state.bundle_revision > rev_initial
        {
            settled_revs.push(state.bundle_revision);
        }
    }
    // Wait past another coalesce window to verify no redundant trailing rebuilds fire.
    tokio::time::sleep(Duration::from_millis(120)).await;
    while let Ok(ev) = rx.try_recv() {
        if let EngineEvent::State { state } = ev
            && matches!(state.build, BuildStatus::Ok { .. })
            && !state.refining
            && state.bundle_revision > *settled_revs.last().unwrap()
        {
            settled_revs.push(state.bundle_revision);
        }
    }
    assert_eq!(settled_revs.len(), 1, "5 writes in <50ms must coalesce into 1 rebuild, got revisions {settled_revs:?}");
    let (mat, size) = {
        let g = engine.inner.lock().unwrap();
        (g.assembly.parts[0].material.clone(), g.assembly.parts[0].size_mm.expect("settled part size"))
    };
    assert_eq!(mat.as_deref(), Some("v30"), "final state must match write #5 (v30)");
    assert!((30.0..=32.5).contains(&size[2]), "final geometry must match write #5 (h=30), got size={size:?}");
    let rev_after_burst = settled_revs[0];

    // 2. Broken-syntax edit -> Failed diagnostic without bumping bundle_revision, then restore
    //    exact last-good bytes -> clean instant recovery.
    let tmp_bad = dir.join(".tmp-bad.ink");
    std::fs::write(&tmp_bad, "(import \"std\")\n(body broken (shape (unclosed").unwrap();
    std::fs::rename(&tmp_bad, &file).unwrap();

    let deadline = Instant::now() + SETTLES;
    let mut saw_failed = false;
    while !saw_failed {
        assert!(Instant::now() < deadline, "broken edit never surfaced BuildStatus::Failed");
        if let Ok(Ok(EngineEvent::State { state })) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await
            && let BuildStatus::Failed { message } = &state.build
        {
            assert!(!message.is_empty());
            assert_eq!(state.bundle_revision, rev_after_burst, "failed build must not bump bundle_revision");
            assert!(state.build_progress.is_none());
            saw_failed = true;
        }
    }

    let tmp_good = dir.join(".tmp-good.ink");
    std::fs::write(&tmp_good, model(30)).unwrap();
    std::fs::rename(&tmp_good, &file).unwrap();

    let deadline = Instant::now() + SETTLES;
    let mut recovered = false;
    while !recovered {
        assert!(Instant::now() < deadline, "restoring last-good bytes never recovered");
        if let Ok(Ok(EngineEvent::State { state })) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await
            && matches!(state.build, BuildStatus::Ok { .. })
            && !state.refining
            && state.bundle_revision > rev_after_burst
        {
            assert!(!state.ghosting);
            assert!(state.build_progress.is_none());
            recovered = true;
        }
    }
    let resp = crate::http::handle_bundle(State(engine.clone()), "/bundle?plain=1".parse().unwrap()).await;
    assert_eq!(resp.status(), axum::http::StatusCode::OK);

    watcher_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn helper_import_edit_rebuilds_root_and_evicts_dependent_recent_models() {
    let dir = std::env::temp_dir().join(format!("ink-engine-helper-watch-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let helper = dir.join("helper.ink");
    let root_a = dir.join("root_a.ink");
    let root_b = dir.join("root_b.ink");
    let write_helper = |h: u32| {
        let tmp = dir.join(".tmp-helper.ink");
        std::fs::write(&tmp, format!("(import \"std\")\n(body peg (shape (box 4 4 {h})) (attr material \"h{h}\"))\n")).unwrap();
        std::fs::rename(&tmp, &helper).unwrap();
    };
    write_helper(10);
    let root_src = "(import \"std\")\n(import \"helper.ink\" as h)\n(assembly root (instance p h.peg))\n";
    std::fs::write(&root_a, root_src).unwrap();
    std::fs::write(&root_b, root_src).unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let mut rx = engine.events.subscribe();
    let e1 = engine.clone();
    let (ra, rb) = (root_a.clone(), root_b.clone());
    tokio::task::spawn_blocking(move || {
        e1.open_sync(ra, None);
        e1.open_sync(rb, None);
    })
    .await
    .unwrap();
    assert_eq!(engine.inner.lock().unwrap().recent.len(), 2, "both root_a and root_b cached in Recent");
    let rev_before = engine.inner.lock().unwrap().bundle_revision;
    while rx.try_recv().is_ok() {}

    let watcher_task = tokio::spawn(crate::engine::watcher::run_watch_loop(engine.clone()));
    tokio::time::sleep(Duration::from_millis(25)).await;

    // Edit the imported helper: root_b must automatically rebuild and root_a must be evicted from Recent.
    write_helper(24);
    let deadline = Instant::now() + SETTLES;
    let mut rebuilt = false;
    while !rebuilt {
        assert!(Instant::now() < deadline, "helper edit did not trigger root rebuild");
        if let Ok(Ok(EngineEvent::State { state })) = tokio::time::timeout(Duration::from_millis(100), rx.recv()).await
            && matches!(state.build, BuildStatus::Ok { .. })
            && !state.refining
            && state.bundle_revision > rev_before
        {
            rebuilt = true;
        }
    }
    let (recent_len, mat, size) = {
        let g = engine.inner.lock().unwrap();
        (g.recent.len(), g.assembly.parts[0].material.clone(), g.assembly.parts[0].size_mm.expect("updated part size"))
    };
    assert_eq!(recent_len, 1, "stale root_a depending on edited helper.ink must be evicted from Recent");
    assert_eq!(mat.as_deref(), Some("h24"), "root_b must reflect updated helper h24");
    assert!((24.0..=26.5).contains(&size[2]), "root_b must reflect updated helper height=24, got size={size:?}");

    watcher_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A folder that is not there yet cannot be watched, so this polls on Linux as macOS always does.
#[tokio::test]
async fn an_unattended_engine_polls_slowly_and_a_request_still_sees_the_edit() {
    let dir = std::env::temp_dir().join(format!("ink-engine-doze-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("box.ink");
    std::fs::write(&file, "(import \"std\")\n(body b (shape (box 10 10 10)))\n(assembly root (instance b b))\n").unwrap();
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let (e, f) = (engine.clone(), file.clone());
    tokio::task::spawn_blocking(move || e.open_sync(f, None)).await.unwrap();
    let missing = dir.join("parts/pin.ink");
    Arc::make_mut(&mut engine.inner.lock().unwrap().watched).push((missing.clone(), watch::Loaded::Verified(None), watch::Content::Any));

    let viewer = engine.events.subscribe();
    let watcher_task = tokio::spawn(crate::engine::watcher::run_watch_loop(engine.clone()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(*engine.fresh.borrow(), "an open viewer keeps the poll quick");
    drop(viewer);
    let answering = engine.attend().await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(*engine.fresh.borrow(), "so does a request still being answered");
    drop(answering);

    let dozed = async {
        while *engine.fresh.borrow() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    tokio::time::timeout(SETTLES, dozed).await.expect("nobody is waiting, so the poll slows");
    let before = engine.inner.lock().unwrap().load_gen;
    std::fs::create_dir(missing.parent().unwrap()).unwrap();
    std::fs::write(&missing, "(import \"std\")\n").unwrap();
    let _answering = tokio::time::timeout(SETTLES, engine.attend()).await.expect("the sweep answers");
    assert_ne!(engine.inner.lock().unwrap().load_gen, before, "the request sees the restored import");

    watcher_task.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn mid_load_disk_edit_cancels_obsolete_in_flight_build() {
    let dir = std::env::temp_dir().join(format!("ink-engine-midload-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    let model = |h: u32| format!("(import \"std\")\n(body b (shape (box 8 8 {h})) (attr material \"v{h}\"))\n(assembly root (instance b b))\n");
    std::fs::write(&file, model(10)).unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let e1 = engine.clone();
    let f1 = file.clone();
    tokio::task::spawn_blocking(move || e1.open_sync(f1, None)).await.unwrap();

    // Pause a reload of v2 inside `before_load` (so `loading == true && !refining`) with
    // `in_flight_stamps` recorded for v2.
    std::fs::write(&file, model(20)).unwrap();
    let v2_stamp = watch::stamp(&file);
    let entered = Arc::new(Barrier::new(2));
    let release = Arc::new(Barrier::new(2));
    let (b_enter, b_release) = (entered.clone(), release.clone());
    let h_v2 = engine.start_open_with_hook(
        file.clone(),
        None,
        Some(Box::new(move || {
            b_enter.wait();
            b_release.wait();
        })),
    );
    entered.wait();
    let v2_cancel = {
        let mut g = engine.inner.lock().unwrap();
        g.in_flight_stamps = Some(vec![(file.clone(), v2_stamp)]);
        g.cancel_load.clone().expect("active cancel token")
    };
    assert!(!v2_cancel.load(Ordering::Relaxed));

    // Write v3 while v2 is still blocked in flight: check_watched_disk must cancel v2 immediately.
    let tmp = dir.join(".tmp-v3.ink");
    std::fs::write(&tmp, model(36)).unwrap();
    std::fs::rename(&tmp, &file).unwrap();
    let triggered = engine.check_watched_disk(None);
    assert!(triggered, "mid-load disk edit must trigger immediate superseding reload");
    assert!(v2_cancel.load(Ordering::Relaxed), "obsolete in-flight load must be cancelled immediately");

    release.wait();
    tokio::task::spawn_blocking(move || h_v2.join().unwrap()).await.unwrap();
    engine.wait_for_build().await.expect("v3 build must settle");
    let (mat, size) = {
        let g = engine.inner.lock().unwrap();
        (g.assembly.parts[0].material.clone(), g.assembly.parts[0].size_mm.expect("v3 part size"))
    };
    assert_eq!(mat.as_deref(), Some("v36"), "settled model must match v3 (v36)");
    assert!((36.0..=38.5).contains(&size[2]), "settled model must match v3 (h=36), got size={size:?}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn whole_bundle_fetch_preserves_keeps_motion_so_first_edit_hits_prewarmed_inkd_delta() {
    use axum::extract::State;

    let dir = std::env::temp_dir().join(format!("ink-engine-first-delta-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("moving.ink");
    let model = |h: u32| {
        format!(
            "(import \"std\")\n(t-span 0 1s)\n\
             (body slider (shape (box 4 4 4)))\n\
             (body pin (shape (cylinder-z 2 {h})))\n\
             (assembly root (instance slider slider (at (move (* 10 (/ t 1s)) 0 0))) (instance pin pin (at (move 0 10 0))))\n"
        )
    };
    std::fs::write(&file, model(12)).unwrap();

    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    // Mirror daemon defaults from `lib.rs::serve`.
    engine.inner.lock().unwrap().reads = crate::load::Reads { plain: true, keeps_motion: true };
    let _sub = engine.events.subscribe();

    let e1 = engine.clone();
    let f1 = file.clone();
    tokio::task::spawn_blocking(move || e1.open_sync(f1, None)).await.unwrap();
    let rev1 = engine.inner.lock().unwrap().bundle_revision;

    // Initial cold fetch omits `keep_motion=1` (local browser viewers only send it alongside `base=`).
    let whole_resp = crate::http::handle_bundle(State(engine.clone()), "/bundle?plain=1".parse().unwrap()).await;
    assert_eq!(whole_resp.status(), axum::http::StatusCode::OK);
    assert!(engine.inner.lock().unwrap().reads.keeps_motion, "whole /bundle?plain=1 must preserve keeps_motion=true for subsequent pre-warmed deltas");

    // First live edit: atomic rename guarantees a fresh inode even within one coarse mtime jiffy.
    let tmp = dir.join(".tmp-edit.ink");
    std::fs::write(&tmp, model(14)).unwrap();
    std::fs::rename(&tmp, &file).unwrap();
    let e2 = engine.clone();
    let f2 = file.clone();
    tokio::task::spawn_blocking(move || e2.open_sync(f2, None)).await.unwrap();
    let (shown, reads, reopened) = {
        let g = engine.inner.lock().unwrap();
        (g.shown.clone().unwrap(), g.reads, g.reopened)
    };
    assert_eq!(reopened, 0, "edited model must reload, not reopen from Recent");
    shown.warm(reads);

    let delta_resp = crate::http::handle_bundle(State(engine.clone()), format!("/bundle?base={rev1}&plain=1&keep_motion=1").parse().unwrap()).await;
    assert_eq!(delta_resp.status(), axum::http::StatusCode::OK);
    let body = axum::body::to_bytes(delta_resp.into_body(), usize::MAX).await.unwrap();
    let (magic, _, manifest, _) = ink_viewport::bundle::decode(&body).unwrap();
    assert_eq!(&magic, b"INKD", "first live edit after cold /bundle?plain=1 must serve INKD delta, not fall back to full INKB");
    assert_eq!(manifest["motion_kept"].as_bool(), Some(true));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_model_opened_again_with_its_files_as_they_were_is_the_model_it_was() {
    let dir = std::env::temp_dir().join(format!("ink-engine-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    let two = "(import \"std\")\n(body block (shape (box 10 8 6)))\n(assembly root (instance a block) (instance b block (at (move 20 0 0))))\n";
    std::fs::write(&file, two).unwrap();
    let open = || {
        // A process of its own: only what is on disk is there.
        let cache = BodyCache::with_disk(dir.join("cache").join("fit-v2"));
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut shown = Vec::new();
        let loaded = crate::load::load_progressive(&file, None, &Default::default(), &cache, &cancel, None, OnScreen::Other, &[], &|_| {}, 0., |mut frame| {
            shown.push((frame.exact(), frame.assembly.parts.len(), frame.shown.whole()?));
            frame.shown.revision = shown.len() as u64;
            Ok(Arc::new(frame.shown))
        })
        .unwrap();
        (shown, loaded.exact(), loaded.assembly.parts.len(), loaded.shown.whole().unwrap())
    };
    // (Drawn of one that nothing was kept of or shown before: a slow fit fills in the first open's own, which keeps what it filled.)
    let picture = crate::load::load_ink_exact(&file, None, &BodyCache::default()).unwrap().shown.whole().unwrap();
    let (first, exact, parts, _) = open();
    assert!(exact && parts == 2 && first.iter().all(|(e, ..)| !e));
    let (shown, exact, parts, last) = open();
    assert!(shown.is_empty() && exact && parts == 2 && last == picture);
    // Once edited, no picture of what it was.
    std::fs::write(&file, two.replace("(instance b block (at (move 20 0 0)))", "")).unwrap();
    let (shown, exact, parts, last) = open();
    assert!(shown.iter().all(|(.., p)| *p != picture) && exact && parts == 1 && last != picture);
    std::fs::remove_dir_all(dir).unwrap();
}

/// What is kept of a real model is, to the last byte, what a load of it comes to: it is the model from then on, with no load
/// behind it. Check the wired slide and its imported chain, plus the models INK_TEST_KEPT names (paths as PATH separates them, relative to this crate).
#[test]
fn a_real_model_kept_is_what_its_load_comes_to() {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let more = std::env::var_os("INK_TEST_KEPT").map(|v| std::env::split_paths(&v).map(|p| here.join(p)).collect::<Vec<_>>()).unwrap_or_default();
    for file in std::iter::once(here.join("../../../kernel/examples/wired-slide.ink")).chain(more) {
        let dir = std::env::temp_dir().join(format!("ink-engine-real-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let open = || {
            let (cache, mut shown) = (BodyCache::with_disk(dir.join("fit-v2")), 0);
            let loaded = crate::load::load_progressive(&file, None, &Default::default(), &cache, &Arc::default(), None, OnScreen::Other, &[], &|_| {}, 0., |frame| {
                shown += 1;
                Ok(Arc::new(frame.shown))
            });
            (shown, loaded.unwrap_or_else(|e| panic!("{}: {}", file.display(), e.message)))
        };
        let ((_, loaded), (shown, kept)) = (open(), open());
        assert!(shown == 0 && kept.exact(), "{}: loaded again", file.display());
        assert_eq!((&kept.assembly, &kept.studies, &kept.part_bounds, kept.boxes), (&loaded.assembly, &loaded.studies, &loaded.part_bounds, loaded.boxes), "{}", file.display());
        assert!(kept.shown.whole().unwrap() == loaded.shown.whole().unwrap(), "{}: another picture", file.display());
        let watched = |l: &crate::load::LoadedGeometry| l.watched.iter().map(|(p, at, of)| (p.clone(), format!("{at:?} {of:?}"))).collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(watched(&kept), watched(&loaded), "{}", file.display());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Wires from one plug to another over a floor, unless what they are kept off is another box: eight, so that a guess is drawn
/// well before they settle. (`spare` a length no other run has settled: what is kept of wires is every model's.)
fn loose_wires(spare: f64, box_: &str) -> String {
    let wire = |k: usize| {
        let y = 30 * k;
        format!(
            "(def lead{k} (settle-wires (vec (loose-wire (end 0 {y} 1) (end 60 {y} -1) (pvc-wire 16) (called \"a{k}\") (spare {spare}))) (box-bounds {box_})))\n(body wire{k} (shape (cable-shape lead{k})))\n"
        )
    };
    let wires: String = (0..8).map(wire).collect();
    let placed: String = (0..8).map(|k| format!(" (instance w{k} wire{k})")).collect();
    format!(
        "(import \"std\")\n(fn end (x y e) (cable-port (vec x y 0) (vec e 0 0) 3 (vec 0 1 0)))\n{wires}(body floor (shape (box-bounds {FLOOR})))\n(assembly root{placed} (instance b floor))\n"
    )
}
const FLOOR: &str = "-20 80 -20 230 -8 -5";
const WALL: &str = "28 32 -900 900 -900 900";

/// Loose wires nobody has settled are left out at first, with checks and Recent waiting as for any
/// preview, till the model itself is there: what an open that waits for it comes to.
#[test]
fn loose_wires_are_shown_as_a_guess_till_the_model_is_there() {
    let dir = std::env::temp_dir().join(format!("ink-engine-guess-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    crate::load::MODEL_AFTER_GUESS.lock().unwrap().push(file.clone());
    let spare = 9. + std::process::id() as f64 / 1e7;
    let open = |spare: f64, box_: &str, seconds: f64| {
        std::fs::write(&file, loose_wires(spare, box_)).unwrap();
        let (cache, cancel) = (BodyCache::default(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let (mut shown, settling) = (Vec::new(), std::sync::Mutex::new(Vec::new()));
        let mut last = Instant::now();
        let told = |p: OpenProgress| _ = (p.stage == OpenStage::Settling).then(|| settling.lock().unwrap().push((p.done, p.total)));
        let loaded = crate::load::load_progressive(&file, None, &Default::default(), &cache, &cancel, None, OnScreen::Other, &[], &told, seconds, |mut frame| {
            frame.shown.revision = shown.len() as u64 + 1;
            shown.push((frame.exact(), frame.shown.whole()?));
            last = Instant::now();
            Ok(Arc::new(frame.shown))
        });
        let waited = last.elapsed();
        // Of its eight wires, as many as have come to rest are counted, from the guess on.
        let settling = settling.into_inner().unwrap();
        assert!(settling.first().is_none_or(|&s| s == (0, 8)) && settling.is_sorted(), "{settling:?}");
        assert!(settling.is_empty() || !shown.is_empty());
        // The guess of a model held back for it is made again after a minute, which the model does not wait for.
        assert!(waited < Duration::from_secs(60), "{waited:?}");
        (shown, loaded.map(|l| (l.exact(), l.shown.whole().unwrap())))
    };
    // Whether its parts are fitted before the first picture is due or after.
    for (k, seconds) in [0., 60.].into_iter().enumerate() {
        let spare = spare + k as f64;
        let (shown, model) = open(spare, FLOOR, seconds);
        let (exact, picture) = model.unwrap();
        assert!(exact && !shown.is_empty() && shown.iter().all(|(e, p)| !e && *p != picture), "{} pictures before the model", shown.len());
        // (Settled once, there is nothing to guess.)
        let (again, model) = open(spare, FLOOR, 60.);
        assert!(again.is_empty() && model.unwrap() == (true, picture));
    }
    // Who wants no preview is given no guess either.
    assert!(open(spare + 2., FLOOR, 120.).0.is_empty());
    // Wires that cannot be laid are a failure, as they were with no picture to show.
    let (shown, model) = open(spare, WALL, 60.);
    assert!(!shown.is_empty() && model.err().unwrap().message.contains("wire 'a0'"));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A model closed as its loose wires settle opens next time as the guess it was, said to be one, till the model is there;
/// and then as the model.
#[test]
fn a_model_closed_as_its_wires_settle_opens_as_the_guess_it_was() {
    let dir = std::env::temp_dir().join(format!("ink-engine-guess-kept-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    crate::load::MODEL_AFTER_GUESS.lock().unwrap().push(file.clone());
    std::fs::write(&file, loose_wires(9.8 + std::process::id() as f64 / 1e7, FLOOR)).unwrap();
    let open = |close: bool| {
        let (cache, cancel) = (BodyCache::with_disk(dir.join("cache/fit-v2")), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let mut shown = Vec::new();
        let told = |p: OpenProgress| cancel.fetch_or(close && p.stage == OpenStage::Settling, std::sync::atomic::Ordering::Relaxed);
        let seen = |l: &crate::load::LoadedGeometry| (l.assembly.picture_notes.clone(), l.assembly.parts.len(), l.shown.whole().unwrap());
        let model = crate::load::load_progressive(&file, None, &Default::default(), &cache, &cancel, None, OnScreen::Other, &[], &|p| _ = told(p), 60., |frame| {
            shown.push(seen(&frame));
            Ok(Arc::new(frame.shown))
        });
        (shown, model.ok().map(|m| seen(&m)))
    };
    let (guess, None) = open(true) else { panic!("closed") };
    let (shown, Some(model)) = open(false) else { panic!("opened") };
    assert_eq!((&shown[0].0[..], shown[0].1), (&["Settling: 8 wires.".to_string()][..], guess.last().unwrap().1));
    assert!(shown[0].2 == guess.last().unwrap().2 && shown[0].1 < model.1 && model.0.is_empty());
    let (shown, again) = open(false);
    assert!(shown.is_empty() && again == Some(model));
    // One whose wires cannot be laid is not said to settle once that is known, the first time or the next.
    std::fs::write(&file, loose_wires(10.8 + std::process::id() as f64 / 1e7, WALL)).unwrap();
    for _ in 0..2 {
        let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::with_disk(dir.join("cache/fit-v2"))));
        engine.spawn_open(file.clone(), None, None, None, 60., None).unwrap().join().unwrap();
        let g = engine.inner.lock().unwrap();
        assert!(matches!(g.build, BuildStatus::Failed { .. }) && g.shown.is_some());
        assert!(g.assembly.picture_notes.iter().all(|n| !n.starts_with("Settling")), "{:?}", g.assembly.picture_notes);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// An edit can leave a wire in place, whether it follows a slider or a timeline.
#[test]
fn a_settled_machine_needs_no_guess_for_a_change_of_paint() {
    use crate::load::{MODEL_AFTER_GUESS, TRIED_GUESS, run_with_own_drawings};
    if run_with_own_drawings() {
        return;
    }
    for drive in ["(param u 100 (limits 98 102))", "(t-span 0s 1s) (def u (+ 100 (* 2 (/ t 1s))))"] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("machine.ink");
        let part = dir.path().join("post.ink");
        let post = |w| std::fs::write(&part, format!(r#"(import "std") (def width {w})"#)).unwrap();
        let write = |paint, y, limit| {
            let src = format!(
                r##"(import "std") (import "post.ink" as p) {drive}
                (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port pin (at) (pins pin) (lead 4)))
                (body post (shape (box p.width 16 120)) (attr color "{paint}"))
                (assembly head (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move u 0 0)))
                  (wiring loom (wire lead a/pin b/pin (fep-wire 24) (length 130))))
                (assembly root (instance head head) (instance p post (at (move 50 {y} 0))))
                (require test (value 1 <= {limit}))"##
            );
            std::fs::write(&file, src).unwrap();
        };
        post(8);
        write("#110000", 30, 1);
        // Open again from disk. Even before the background read, the saved drawing
        // has its settled wires and the first edit can find their surroundings.
        let cache = || BodyCache::with_disk(dir.path().join("cache/fit-v2"));
        Engine::with_cache(dir.path().to_owned(), None, Arc::new(cache())).open_sync(file.clone(), None);
        let opts = ink_viewport::ink_open::Options { pieces: true, fit_seconds: 0., ..Default::default() };
        assert!(ink_viewport::ink_open::open_kept(&file, &opts, &cache()).is_some_and(|o| !o.checking && !o.hung.is_empty()));
        let engine = Engine::with_cache(dir.path().to_owned(), None, Arc::new(cache()));
        engine.open_sync(file.clone(), None);
        let picture = || {
            let g = engine.inner.lock().unwrap();
            assert!(matches!(g.build, BuildStatus::Ok { .. }), "{:?}", g.last_build_error);
            g.shown.as_ref().unwrap().whole().unwrap()
        };
        let before = picture();
        {
            let mut g = engine.inner.lock().unwrap();
            let mut req = g.ask(file.clone(), None);
            assert_eq!(g.on_screen(&req, true), OnScreen::SettledWires);
            assert_eq!(g.on_screen(&req, false), OnScreen::Whole);
            for bit in 0..3 {
                (g.loading, g.refining, g.older) = (bit == 0, bit == 1, bit == 2);
                assert_eq!(g.on_screen(&req, true), OnScreen::Whole);
            }
            g.older = false;
            g.shown_inputs.sweep = Some(ink_viewport::ink_open::Sweep { name: "u".into(), lo: 98., hi: 102., t: 0. });
            assert_eq!(g.on_screen(&req, true), OnScreen::Whole);
            g.shown_inputs.sweep = None;
            g.target = Some("root".into());
            req.target = g.target.clone();
            // A request alone does not change the target of the picture on screen.
            assert_eq!(g.on_screen(&req, true), OnScreen::Other);
            g.shown_target = g.target.clone();
            assert_eq!(g.on_screen(&req, true), OnScreen::Whole);
            g.target = None;
            g.shown_target = None;
            let failed = BuildStatus::Failed { message: "broken".into() };
            let saved = std::mem::replace(&mut g.build, failed);
            req.target = None;
            assert_eq!(g.on_screen(&req, true), OnScreen::Whole);
            g.build = saved;
        }
        MODEL_AFTER_GUESS.lock().unwrap().push(file.clone());
        let reload = |guess| {
            let generation = engine.inner.lock().unwrap().load_gen;
            engine.spawn_open(file.clone(), None, None, Some(generation), 0., None).unwrap().join().unwrap();
            let mut tried = TRIED_GUESS.lock().unwrap();
            let ran = tried.iter().position(|f| f == &file).map(|i| tried.swap_remove(i)).is_some();
            drop(tried);
            assert_eq!(ran, guess, "{drive}");
            picture()
        };
        write("#ee0000", 30, 0);
        assert!(reload(false) != before);
        write("#ee0000", 20, 0);
        reload(true);
        post(6);
        reload(true);
    }
}

#[tokio::test]
async fn a_broken_edit_during_refinement_restores_the_last_fitted_model() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("model.ink");
    let model = |r| {
        format!(r#"(import "std") (body ball (shape (sphere {r}))) (body plate (shape (box 100 40 2))) (assembly root (instance a ball (at (move 0 0 6))) (instance b plate))"#)
    };
    std::fs::write(&file, model(3)).unwrap();
    let engine = Engine::with_cache(dir.path().to_owned(), None, Arc::new(BodyCache::new()));
    engine.open_sync(file.clone(), None);
    let (generation, original, source) = {
        let g = engine.inner.lock().unwrap();
        (g.load_gen, g.shown.as_ref().unwrap().whole().unwrap(), g.assembly.sources)
    };
    // Force a rough fit without relying on how long the edit takes.
    std::fs::write(&file, model(4)).unwrap();
    let (change, broken) = (engine.clone(), file.clone());
    let after = Box::new(move || {
        {
            let g = change.inner.lock().unwrap();
            assert!(g.refining && g.assembly.sources != source);
        }
        std::fs::write(broken, "(").unwrap();
        assert!(change.check_watched_disk(None));
    });
    engine.spawn_open(file, None, None, Some(generation), 0., Some(after)).unwrap().join().unwrap();
    engine.wait_for_build().await.unwrap_err();
    let g = engine.inner.lock().unwrap();
    let state = g.snapshot_dto();
    assert!(matches!(state.build, BuildStatus::Failed { .. }) && !state.refining && state.scene_for_file);
    assert_eq!(g.assembly.sources, source);
    assert!(g.shown.as_ref().unwrap().whole().unwrap() == original, "the unfinished preview is still on screen");
}

/// An edit that leaves a wire no way is shown as a guess at first. When it fails, the error stands over the model as it was:
/// also where another edit, which fails too, came before the first was done.
#[test]
fn a_wire_edited_to_have_no_way_leaves_the_model_as_it_was() {
    let dir = std::env::temp_dir().join(format!("ink-engine-no-way-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    crate::load::MODEL_AFTER_GUESS.lock().unwrap().push(file.clone());
    let spare = 9.5 + std::process::id() as f64 / 1e7;
    for (k, (again, switch)) in [(false, false), (true, false), (true, true)].into_iter().enumerate() {
        std::fs::write(&file, loose_wires(spare + k as f64, FLOOR)).unwrap();
        let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
        engine.open_sync(file.clone(), None);
        let picture = |engine: &Engine| {
            let g = engine.inner.lock().unwrap();
            (g.shown.as_ref().unwrap().whole().unwrap(), g.assembly.sources, g.boxes)
        };
        let was = picture(&engine);
        std::fs::write(&file, loose_wires(spare + k as f64, WALL)).unwrap();
        let (guess, change, broken) = (Arc::new(std::sync::Mutex::new(None)), engine.clone(), file.clone());
        let seen = guess.clone();
        let after = Box::new(move || {
            let refining = change.inner.lock().unwrap().refining;
            *seen.lock().unwrap() = Some((refining, picture(&change)));
            if again {
                std::fs::write(&broken, "(import \"std\")\n(body broken (shape (unclosed").unwrap();
                if switch {
                    change.start_open(broken, Some("floor".into()));
                } else {
                    change.poll_background();
                }
            }
        });
        let generation = engine.inner.lock().unwrap().load_gen;
        engine.spawn_open(file.clone(), None, None, Some(generation), 0., Some(after)).unwrap().join().unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.inner.lock().unwrap().loading {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        let (refining, guess) = guess.lock().unwrap().take().expect("a guess was shown");
        assert!(refining && guess.0 != was.0);
        assert!(picture(&engine) == was, "the guess is still up");
        let mut g = engine.inner.lock().unwrap();
        if switch {
            assert!(!g.snapshot_dto().scene_for_file);
            let expect = crate::inner::Expect { target: Some(Some("root".into())), ..Default::default() };
            assert!(g.admit(&crate::inner::Write { expect: Some(expect), ..Default::default() }).is_err(), "the restored picture belongs to root, not floor");
        }
        assert!(!g.refining && matches!(&g.build, BuildStatus::Failed { message } if message.contains("wire 'a0'") != again), "{:?}", g.last_build_error);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn switching_models_fetches_the_saved_picture_once_and_checks_only_the_confirmed_revision() {
    use super::loader::EVIDENCE_AFTER_COLD_BUNDLE;
    use axum::extract::State;

    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let (from, to) = (dir.path().join("from.ink"), dir.path().join("to.ink"));
    let next = other.path().join("to.ink");
    std::fs::write(&from, r#"(import "std") (body block (shape (box 5 6 7)))"#).unwrap();
    std::fs::write(&to, r#"(import "std") (body wheel (shape (torus-z 9 2)))"#).unwrap();
    std::fs::write(&next, r#"(import "std") (body peg (shape (cylinder-z 3 8)))"#).unwrap();
    let cache = || Arc::new(BodyCache::with_disk(dir.path().join("fit-v2")));
    let direct = crate::load::load_ink_exact(&to, None, &cache()).unwrap().shown.whole().unwrap();
    let fallback = Duration::from_secs(10);
    for change_project in [false, true] {
        // As another build left them: a picture each, which this one's load is to confirm.
        const ANOTHER: &str = "0000000000000001.open";
        let kept: Vec<_> = std::fs::read_dir(dir.path().join("open")).unwrap().map(|e| e.unwrap().path()).collect();
        for kept in kept.iter().filter(|p| !p.to_str().unwrap().ends_with(ANOTHER)) {
            let key = kept.file_name().unwrap().to_str().unwrap().split_once('-').unwrap().0;
            std::fs::rename(kept, kept.with_file_name(format!("{key}-{ANOTHER}"))).unwrap();
        }
        let engine = Engine::with_cache(dir.path().to_owned(), None, cache());
        let _viewer = engine.events.subscribe();
        engine.inner.lock().unwrap().evidence_defer = fallback;
        engine.open_sync(from.clone(), None);
        assert!(engine.inner.lock().unwrap().shown.is_some());

        // Hold confirmation until the viewer has fetched the destination from disk.
        let (send, seen) = tokio::sync::oneshot::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let after = Box::new(move || {
            send.send(()).unwrap();
            let _ = wait.recv();
        });
        let worker = engine.spawn_open(to.clone(), None, None, None, 0., Some(after)).unwrap();
        seen.await.expect("a preview was shown");
        let response = crate::http::handle_bundle(State(engine.clone()), "/bundle".parse().unwrap()).await;
        assert!(axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap() == direct);
        let (revision, fetched) = {
            let g = engine.inner.lock().unwrap();
            assert_eq!(g.assembly.file, to);
            assert!(g.refining && g.deferred_evidence.is_none());
            (g.bundle_revision, g.bundle_fetched.unwrap())
        };
        if change_project {
            let body = serde_json::json!({ "project": other.path(), "autoOpen": false }).to_string();
            assert!(crate::http::handle_project(State(engine.clone()), body.into()).await.status().is_success());
            engine.open_sync(next.clone(), None);
        }
        resume.send(()).unwrap();
        worker.join().unwrap();
        let g = engine.inner.lock().unwrap();
        assert!(matches!(g.build, BuildStatus::Ok { .. }) && !g.refining && !g.older);
        let (path, due, _) = g.deferred_evidence.as_ref().unwrap();
        if change_project {
            assert_eq!(path, &next);
            assert!(g.bundle_revision > revision && *due >= fetched + fallback);
        } else {
            assert_eq!(path, &to);
            assert_eq!(g.bundle_revision, revision);
            assert_eq!(*due, fetched + EVIDENCE_AFTER_COLD_BUNDLE);
        }
    }
}

/// What another build of Ink left is looked at, and nothing is answered from it: nor, once this build has the model, from
/// what was picked on it meanwhile.
#[test]
fn a_picture_another_build_left_answers_nothing() {
    let dir = std::env::temp_dir().join(format!("ink-engine-older-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    std::fs::write(
        &file,
        "(import \"std\")\n(body block (shape (box 10 8 6)) (attr material \"abs\"))\n(assembly root (instance a block) (instance b block (at (move 20 0 0))))\n",
    )
    .unwrap();
    let cache = || Arc::new(BodyCache::with_disk(dir.join("cache").join("fit-v2")));
    crate::load::load_ink_exact(&file, None, &cache()).unwrap();
    // As another build's: its file under another build's name.
    let kept = std::fs::read_dir(dir.join("cache").join("open")).unwrap().next().unwrap().unwrap().path();
    let name = kept.file_name().unwrap().to_str().unwrap().split_once('-').unwrap().0.to_string();
    std::fs::rename(&kept, kept.with_file_name(format!("{name}-0000000000000001.open"))).unwrap();
    let engine = Engine::with_cache(dir.clone(), None, cache());
    let state = |g: &crate::inner::EngineInner| serde_json::to_value(g.viewer_state()).unwrap();
    let (e, seen) = (engine.clone(), Arc::new(std::sync::Mutex::new(None)));
    let saw = seen.clone();
    let after = Box::new(move || {
        let mut g = e.inner.lock().unwrap();
        let part = g.assembly.parts[0].id.clone();
        g.selection = Some(crate::inner::Pick { part, point: Some([1.0, 2.0, 3.0]), normal: None });
        assert!(g.snapshot_dto().parts.iter().all(|p| p.size_mm.is_none() && p.material.is_none() && p.density_kg_m3.is_none()));
        *saw.lock().unwrap() = Some((g.older, g.refining, state(&g)));
    });
    engine.spawn_open(file.clone(), None, None, None, 0., Some(after)).unwrap().join().unwrap();
    let (older, refining, v) = seen.lock().unwrap().take().expect("the picture was shown");
    assert!(older && refining && v["notes"][0].as_str().unwrap().contains("as it was last drawn"), "{v}");
    assert!(v["selection"]["point"].is_null() && v["selection"]["material"].is_null() && v["selection"]["part"].is_string(), "{v}");
    let g = engine.inner.lock().unwrap();
    let v = state(&g);
    assert!(!g.older && !g.refining && v["selection"]["point"].is_null() && v["selection"]["material"] == "abs", "{v}");
    drop(g);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A slider taken hold of draws the parts it reshapes from formulas no preview has yet, and an edit wants its parts fitted
/// again: over the model as it was, whole, neither takes a part away, however slow the machine
/// (no time to fit anything in here). An edit shows them roughly meanwhile.
#[test]
fn a_whole_picture_is_never_replaced_by_one_that_lacks_a_part() {
    let dir = std::env::temp_dir().join(format!("ink-engine-boxes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("model.ink");
    let text = |r: u32| {
        format!(
            "(import \"std\")\n(param reach 12 (limits 10 20))\n(body ring (shape (torus-z reach 3)))\n(body wheel (shape (torus-z {r} 2)))\n(assembly root (instance r ring) (instance w wheel (at (move 0 0 20))))\n"
        )
    };
    std::fs::write(&file, text(9)).unwrap();
    let cache = BodyCache::new();
    let whole = Arc::new(crate::load::load_ink_exact(&file, None, &cache).unwrap().shown);
    let sweep = ink_viewport::ink_open::Sweep { name: "reach".into(), lo: 10., hi: 20., t: 0. };
    let swept = crate::load::OpenInputs { sweep: Some(sweep), ..Default::default() };
    let pictures = |inputs: &crate::load::OpenInputs, on_screen| {
        let (cancel, mut up) = (Arc::default(), Vec::new());
        let last = crate::load::load_progressive(&file, None, inputs, &cache, &cancel, Some(&whole), on_screen, &[], &|_| {}, 0., |mut frame| {
            frame.shown.revision = up.len() as u64 + 2;
            up.push(frame.shown.is_whole());
            Ok(Arc::new(frame.shown))
        })
        .unwrap();
        assert!(last.exact() && last.shown.is_whole());
        up
    };
    assert!(pictures(&swept, OnScreen::Whole).is_empty(), "the slider's own ring has no shape before the last picture");
    std::fs::write(&file, text(8)).unwrap();
    let up = pictures(&Default::default(), OnScreen::Whole);
    assert!(!up.is_empty() && up.iter().all(|w| *w), "{up:?}");
    // With nothing whole up, what is ready is shown first.
    std::fs::write(&file, text(7)).unwrap();
    assert!(!pictures(&Default::default(), OnScreen::Other)[0]);

    // The engine itself: the model opened cold, then edited.
    let engine = Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new()));
    let first = |reload: Option<u64>| {
        let (send, seen) = std::sync::mpsc::channel();
        let look = engine.clone();
        let hook = Box::new(move || send.send(look.inner.lock().unwrap().shown.as_ref().unwrap().is_whole()).unwrap());
        engine.spawn_open(file.clone(), None, None, reload, 0., Some(hook)).unwrap().join().unwrap();
        seen.recv().unwrap()
    };
    assert!(!first(None));
    std::fs::write(&file, text(6)).unwrap();
    let generation = engine.inner.lock().unwrap().load_gen;
    assert!(first(Some(generation)));
    std::fs::remove_dir_all(dir).unwrap();
}
