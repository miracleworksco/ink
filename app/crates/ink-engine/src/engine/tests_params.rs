//! The live geometry sliders against races: every scene, clock and answer belongs to one request,
//! and a late write never undoes a later one, nor reaches another tab's sweep or another file.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use ink_viewport::ink_open::BodyCache;
use serde_json::{Value, json};

use crate::dto::EvidenceState;
use crate::engine::Engine;
use crate::inner::Write;
use crate::model_checks::ModelChecks;
use crate::model_mass::ModelMass;

use super::tests_api::{post, sliders, sliders_model, state_json};

fn values(pairs: &[(&str, f64)]) -> BTreeMap<String, f64> {
    pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

fn model(name: &str, text: &str) -> (Engine, PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("ink-engine-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join(format!("{name}.ink"));
    std::fs::write(&file, text).unwrap();
    (Engine::with_cache(dir.clone(), None, Arc::new(BodyCache::new())), dir, file)
}

/// A one-shot pause: the first caller says it is there, then waits until resumed.
struct Pause {
    armed: AtomicBool,
    there: Barrier,
    resume: Barrier,
}

impl Pause {
    fn new() -> Arc<Self> {
        Arc::new(Self { armed: AtomicBool::new(true), there: Barrier::new(2), resume: Barrier::new(2) })
    }

    fn hold(&self) {
        if self.armed.swap(false, Ordering::SeqCst) {
            self.there.wait();
            self.resume.wait();
        }
    }
}

async fn disarm(engine: &Engine, body: Value) -> (StatusCode, Value) {
    let res = crate::http::handle_disarm_sweep(State(engine.clone()), body.to_string().into()).await;
    let status = res.status();
    (status, serde_json::from_slice(&axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap())
}

/// Waits until `done` holds of the engine, the build settled.
async fn settled(engine: &Engine, done: impl Fn(&crate::inner::EngineInner) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let _ = engine.wait_for_build().await;
        {
            let g = engine.inner.lock().unwrap();
            if !g.loading && done(&g) {
                return;
            }
        }
        assert!(Instant::now() < deadline, "never settled");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn an_older_cache_hit_resumed_after_reset_never_replaces_it() {
    let (engine, dir, file) = sliders();
    engine.open_sync(file.clone(), None);
    let shown = |engine: &Engine| engine.inner.lock().unwrap().shown.clone().unwrap().whole().unwrap();
    let own = shown(&engine);
    let anyone = Write::default();
    engine.set_params(values(&[("wall", 6.0)]), BTreeMap::new(), true, &anyone).unwrap();
    engine.wait_for_build().await.unwrap();
    assert!(shown(&engine) != own);
    // Reset: a Recent hit. Both the file's values and wall 6 are kept now.
    engine.set_params(BTreeMap::new(), BTreeMap::new(), true, &anyone).unwrap();
    assert!(shown(&engine) == own);

    // wall 6 again, a warm hit paused once its files read unchanged, before it installs...
    let pause = Pause::new();
    let held = pause.clone();
    engine.inner.lock().unwrap().before_reopen_install = Some(Arc::new(move || held.hold()));
    let older = {
        let engine = engine.clone();
        std::thread::spawn(move || engine.set_params(values(&[("wall", 6.0)]), BTreeMap::new(), true, &Write::default()).unwrap())
    };
    pause.there.wait();
    // ...while Reset is asked after it, and installs at once.
    engine.set_params(BTreeMap::new(), BTreeMap::new(), true, &anyone).unwrap();
    pause.resume.wait();
    older.join().unwrap();
    engine.wait_for_build().await.unwrap();

    // The older hit resumed too late to install: shape, values and evidence are all Reset's.
    assert!(shown(&engine) == own, "the shape is the file's own");
    {
        let g = engine.inner.lock().unwrap();
        assert!(g.inputs.is_file() && g.shown_inputs.is_file(), "{:?} {:?}", g.inputs, g.shown_inputs);
        assert_eq!(g.load_request, g.request, "the scene is the latest request's");
        assert!(g.evidence_eligible());
    }
    let state = state_json(&engine).await;
    assert!(state.get("params").is_none() && state["showsFile"] == json!(true), "{state}");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_refusal_retry_never_reopens_a_file_switched_away_from() {
    let (engine, dir, file) = sliders();
    let other = dir.join("other.ink");
    std::fs::write(&other, "(import \"std\")\n(param wall 3 (limits 1 9))\n(body slab (shape (box 30 30 wall)))\n").unwrap();
    engine.open_sync(file.clone(), None);
    // The refused open asks its retry, then another file is opened before the retry starts.
    let switched = Arc::new(AtomicBool::new(false));
    {
        let (engine2, other, switched) = (engine.clone(), other.clone(), switched.clone());
        engine.inner.lock().unwrap().before_retry = Some(Arc::new(move || {
            if !switched.swap(true, Ordering::SeqCst) {
                engine2.start_open(other.clone(), None);
            }
        }));
    }
    // 9 is beyond (limits 2 8): refused, and retried without it.
    engine.set_params(values(&[("wall", 9.0)]), BTreeMap::new(), true, &Write::default()).unwrap();
    settled(&engine, |g| g.file.as_ref() == Some(&other)).await;
    assert!(switched.load(Ordering::SeqCst), "the retry was asked");
    // Give a stray retry every chance to land.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let _ = engine.wait_for_build().await;
    let g = engine.inner.lock().unwrap();
    assert_eq!((g.file.as_ref(), &g.assembly.file), (Some(&other), &other), "the switch stands");
    assert!(g.inputs.is_file() && g.load_request == g.request);
    drop(g);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_release_still_names_the_shown_assembly_while_the_drag_rebuilds() {
    let (engine, dir, file) = sliders();
    engine.open_sync(file.clone(), None);
    let shown = state_json(&engine).await;
    assert_eq!(shown["target"], "root");
    let expect = json!({"instanceId": shown["instanceId"], "file": shown["fileAbs"], "target": shown["target"]});
    let step = async |seq: u64, n: u32, settle: bool| {
        post(crate::http::handle_params, &engine, json!({"values": {"n": n}, "settle": settle, "writer": {"tab": "a", "seq": seq}, "expect": expect})).await
    };
    let pause_next_load = || {
        let pause = Pause::new();
        let held = pause.clone();
        engine.inner.lock().unwrap().before_load = Some(Arc::new(move || held.hold()));
        pause
    };

    // Release before the first move has built, with the same state still on screen.
    let pause = pause_next_load();
    assert_eq!(step(1, 3, false).await.0, StatusCode::OK);
    pause.there.wait();
    let (status, reply) = step(2, 4, true).await;
    pause.resume.wait();
    engine.wait_for_build().await.unwrap();
    let after = state_json(&engine).await;
    assert_eq!((status, &after["params"]), (StatusCode::OK, &json!({"n": 4.0})), "{reply}");
    assert_eq!(after["parts"].as_array().unwrap().len(), shown["parts"].as_array().unwrap().len() + 2);

    // The same assembly is still on screen, but this time a different target is opening.
    let pause = pause_next_load();
    engine.start_open(file, Some("plate".into()));
    pause.there.wait();
    let (status, reply) = step(3, 5, true).await;
    pause.resume.wait();
    engine.wait_for_build().await.unwrap();
    assert_eq!((status, &reply["stale"]), (StatusCode::CONFLICT, &json!(true)), "{reply}");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn late_writes_never_undo_later_ones_nor_reach_another_tab_or_file() {
    let (engine, dir, file) = sliders();
    engine.open_sync(file.clone(), None);
    let id = state_json(&engine).await["instanceId"].clone();
    let expect = json!({"instanceId": id, "file": file.to_string_lossy()});
    let w = |tab: &str, seq: u64| json!({"tab": tab, "seq": seq});
    let params = async |body: Value| post(crate::http::handle_params, &engine, body).await;
    let arm = async |body: Value| post(crate::http::handle_arm_sweep, &engine, body).await;

    // A key step (seq 1) sent before the grab (seq 2) arrives after it: refused, the sweep stands.
    let lift = |seq: u64| json!({"name": "lift", "lo": 0, "hi": 20, "value": 0, "values": {"wall": 5}, "writer": w("a", seq), "expect": expect});
    let (status, armed) = arm(lift(2)).await;
    assert_eq!((status, &armed["arm"]), (StatusCode::OK, &json!("accepted")), "{armed}");
    assert_eq!((&armed["sweep"]["owner"], &armed["params"]), (&json!("a"), &json!({"wall": 5.0})), "the grab carries the key step's value");
    let (status, late) = params(json!({"values": {"wall": 5}, "writer": w("a", 1), "expect": expect})).await;
    assert_eq!((status, &late["stale"]), (StatusCode::CONFLICT, &json!(true)), "{late}");
    engine.wait_for_build().await.unwrap();
    assert_eq!(state_json(&engine).await["sweep"]["name"], json!("lift"));

    // Another tab's late cleanup leaves this tab's sweep alone.
    let (status, other_tab) = disarm(&engine, json!({"writer": w("b", 1), "expect": expect})).await;
    assert_eq!((status, &other_tab["sweep"]["owner"]), (StatusCode::OK, &json!("a")), "{other_tab}");

    // A grab (seq 3) cancelled at once (seq 4), the cancel delivered first: no orphan sweep.
    let (status, cancelled) = disarm(&engine, json!({"writer": w("a", 4), "expect": expect})).await;
    assert!(status == StatusCode::OK && cancelled.get("sweep").is_none(), "{cancelled}");
    let (status, orphan) = arm(lift(3)).await;
    assert_eq!((status, &orphan["stale"]), (StatusCode::CONFLICT, &json!(true)), "{orphan}");
    engine.wait_for_build().await.unwrap();
    assert!(state_json(&engine).await.get("sweep").is_none());

    // Two files share `wall`: a late write for this one never changes the other's.
    let other = dir.join("other.ink");
    std::fs::write(&other, "(import \"std\")\n(param wall 3 (limits 1 9))\n(body slab (shape (box 30 30 wall)))\n").unwrap();
    engine.start_open(other.clone(), None);
    settled(&engine, |g| g.file.as_ref() == Some(&other)).await;
    let (status, late) = params(json!({"values": {"wall": 7}, "writer": w("a", 5), "expect": expect})).await;
    assert_eq!((status, &late["stale"]), (StatusCode::CONFLICT, &json!(true)), "{late}");
    // Nor does a write made against an engine that has since restarted.
    let (status, _) = params(json!({"values": {"wall": 7}, "expect": {"instanceId": "an-engine-before"}})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    engine.wait_for_build().await.unwrap();
    let state = state_json(&engine).await;
    assert!(state.get("params").is_none() && state["fileAbs"] == json!(other.to_string_lossy()), "{state}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A param that moves the port of a bought cable is swept as any other: the cable follows it. One too short for the
/// range asked is refused, the shortest that does named, and drawn again at the value it was at.
#[tokio::test]
async fn a_slider_that_moves_a_bought_cables_port_is_swept_not_rebuilt() {
    let (engine, dir, file) = model(
        "cable",
        "(import \"std\")\n(param reach 0 (limits 0 60))\n(def end (at (rot-z (* .5 reach)) (move (+ 60 reach) 0 0)))\n\
         (def loom (wire-bundle (cable-port (vec 0 0 0) (vec 1 0 0) 4 (vec 0 1 0)) (cable-port (get end \"origin\") (neg (get end \"x\")) 4 (get end \"y\")) inf 1.25 .43 .2 10 (vec 1) (length 110)))\n\
         (body wires (shape (cable-shape loom)))\n(body pod (shape (box 4 4 4)))\n(assembly root (instance wires wires) (instance pod pod end))\n",
    );
    engine.open_sync(file, None);
    let arm = async |body: Value| post(crate::http::handle_arm_sweep, &engine, body).await;
    let (status, armed) = arm(json!({"name": "reach", "lo": 0, "hi": 30, "value": 0})).await;
    assert_eq!((status, &armed["arm"]), (StatusCode::OK, &json!("accepted")), "{armed}");
    engine.wait_for_build().await.unwrap();
    assert_eq!(state_json(&engine).await["shownSweep"]["name"], json!("reach"));
    let (status, refused) = arm(json!({"name": "reach", "lo": 0, "hi": 60, "value": 0})).await;
    assert_eq!((status, &refused["arm"], &refused["fallback"]), (StatusCode::CONFLICT, &json!("refused"), &json!("rebuild")), "{refused}");
    let why = refused["why"].as_str().unwrap();
    assert!(why.contains("cable length 110.0 mm is too short for its motion, from reach = ") && why.contains("(at reach = 60)"), "{why}");
    settled(&engine, |g| g.shown.is_some()).await;
    assert!(state_json(&engine).await.get("shownSweep").is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn an_arm_answers_how_its_own_open_ended() {
    let (engine, dir, file) = sliders();
    engine.open_sync(file.clone(), None);
    let arm = async |body: Value| post(crate::http::handle_arm_sweep, &engine, body).await;

    // Refused at once, and retried without the sweep: refused, never armed.
    let (status, refused) = arm(json!({"name": "n", "lo": 1, "hi": 5})).await;
    assert_eq!((status, &refused["arm"], &refused["fallback"]), (StatusCode::CONFLICT, &json!("refused"), &json!("rebuild")), "{refused}");

    // A save while the sweep's open still parses: superseded, and the sweep is gone.
    engine.wait_for_build().await.unwrap();
    {
        let (engine2, file2) = (engine.clone(), file.clone());
        let once = AtomicBool::new(true);
        engine.inner.lock().unwrap().before_load = Some(Arc::new(move || {
            if once.swap(false, Ordering::SeqCst) {
                std::fs::write(&file2, sliders_model("lift", 3)).unwrap();
                let generation = engine2.inner.lock().unwrap().load_gen;
                engine2.start_reload(file2.clone(), None, generation);
            }
        }));
    }
    let (status, saved) = arm(json!({"name": "lift", "lo": 0, "hi": 20, "value": 0})).await;
    assert_eq!((status, &saved["arm"]), (StatusCode::CONFLICT, &json!("superseded")), "{saved}");
    engine.inner.lock().unwrap().before_load = None;
    settled(&engine, |_| true).await;
    let after = state_json(&engine).await;
    assert!(after.get("sweep").is_none() && after.get("shownSweep").is_none(), "{after}");

    // A save after the arm drops the sweep the viewer holds: the state says so.
    let (status, armed) = arm(json!({"name": "lift", "lo": 0, "hi": 20, "value": 0})).await;
    assert_eq!((status, &armed["arm"]), (StatusCode::OK, &json!("accepted")), "{armed}");
    engine.wait_for_build().await.unwrap();
    assert_eq!(state_json(&engine).await["shownSweep"]["name"], json!("lift"));
    std::fs::write(&file, sliders_model("lift", 2)).unwrap();
    let generation = engine.inner.lock().unwrap().load_gen;
    engine.start_reload(file.clone(), None, generation);
    settled(&engine, |_| true).await;
    let saved = state_json(&engine).await;
    assert!(saved.get("sweep").is_none() && saved.get("shownSweep").is_none(), "{saved}");

    // Past the wait budget while it still parses: pending, not armed.
    let gate = Arc::new(Barrier::new(2));
    {
        let gate = gate.clone();
        let once = AtomicBool::new(true);
        let mut g = engine.inner.lock().unwrap();
        g.build_wait_budget = Duration::ZERO;
        g.before_load = Some(Arc::new(move || {
            if once.swap(false, Ordering::SeqCst) {
                gate.wait();
            }
        }));
    }
    let (status, pending) = arm(json!({"name": "wall", "lo": 2, "hi": 8, "value": 4})).await;
    assert_eq!((status, &pending["arm"]), (StatusCode::ACCEPTED, &json!("pending")), "{pending}");
    assert!(pending.get("shownSweep").is_none(), "nothing swept is drawn yet: {pending}");
    gate.wait();
    {
        let mut g = engine.inner.lock().unwrap();
        g.before_load = None;
        g.build_wait_budget = Duration::from_secs(90);
    }
    settled(&engine, |_| true).await;
    assert_eq!(state_json(&engine).await["shownSweep"]["name"], json!("wall"));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_grab_during_playback_holds_the_routine_where_the_viewer_paused_it() {
    // Time moves the carriage (2 mm/s over 8 s); the lift raises the peg.
    let (engine, dir, file) = model(
        "clocked",
        "(import \"std\") (t-span 0 8s)\n(param lift 0 (limits 0 20))\n(body knob (shape (box 4 4 4)))\n\
         (assembly root (instance carriage knob (at (move (* 2 (/ t 1s)) 0 0))) (instance peg knob (at (move 0 30 lift))))\n",
    );
    engine.open_sync(file.clone(), None);
    let x_at = |table: &ink_viewport::motion::Table, u: f64| table.at(u).1[0][3];
    let z_at = |table: &ink_viewport::motion::Table, u: f64| table.at(u).1[1][11];
    let direct = engine.inner.lock().unwrap().shown.clone().unwrap().motion().cloned().unwrap();
    assert!((x_at(&direct, 4.0) - 8.0).abs() < 1e-3, "a direct build at 4 s: {}", x_at(&direct, 4.0));
    let seek = async |t: f64| post(crate::http::handle_inspect, &engine, json!({"t": t})).await.0;
    let arm = json!({"name": "lift", "lo": 0, "hi": 20, "value": 5, "heldT": 4.0, "writer": {"tab": "a", "seq": 1}});
    let swept_table = |engine: &Engine| engine.inner.lock().unwrap().shown.clone().unwrap().motion().cloned().unwrap();
    let check_swept = |table: &ink_viewport::motion::Table| {
        for u in [0.0, 0.25, 1.0] {
            assert!((x_at(table, u) - x_at(&direct, 4.0)).abs() < 1e-3, "the routine held at 4 s along the sweep, at {u}: {}", x_at(table, u));
            assert!((f64::from(z_at(table, u)) - 20.0 * u).abs() < 1e-3, "the peg follows the lift at {u}: {}", z_at(table, u));
        }
    };

    // The engine hears the pause (4 s) before the grab.
    assert_eq!(seek(4.0).await, StatusCode::OK);
    let (status, armed) = post(crate::http::handle_arm_sweep, &engine, arm.clone()).await;
    assert_eq!(status, StatusCode::OK, "{armed}");
    engine.wait_for_build().await.unwrap();
    let swept = state_json(&engine).await;
    assert_eq!((&swept["sweep"]["t"], &swept["t"]), (&json!(4.0), &json!(0.25)), "{swept}");
    check_swept(&swept_table(&engine));
    let (status, _) = disarm(&engine, json!({"writer": {"tab": "a", "seq": 2}})).await;
    assert_eq!(status, StatusCode::OK);
    engine.wait_for_build().await.unwrap();
    let released = state_json(&engine).await;
    assert!(released.get("sweep").is_none() && released["t"] == json!(4.0), "the routine's 4 s again: {released}");

    // The grab carries 4 s itself, before the engine hears the pause, which then arrives late.
    assert_eq!(seek(0.0).await, StatusCode::OK);
    let mut again = arm.clone();
    again["writer"] = json!({"tab": "a", "seq": 3});
    let (status, armed) = post(crate::http::handle_arm_sweep, &engine, again).await;
    assert_eq!(status, StatusCode::OK, "{armed}");
    assert_eq!(seek(4.0).await, StatusCode::CONFLICT, "a seek of the routine never lands on the sweep's clock");
    engine.wait_for_build().await.unwrap();
    let swept = state_json(&engine).await;
    assert_eq!((&swept["sweep"]["t"], &swept["t"]), (&json!(4.0), &json!(0.25)), "{swept}");
    check_swept(&swept_table(&engine));
    // Letting go rebuilds the value and restores the very time the grab held.
    let (status, _) = post(crate::http::handle_params, &engine, json!({"values": {"lift": 5}, "settle": true, "writer": {"tab": "a", "seq": 4}})).await;
    assert_eq!(status, StatusCode::OK);
    engine.wait_for_build().await.unwrap();
    let released = state_json(&engine).await;
    assert!(released.get("sweep").is_none() && released["t"] == json!(4.0) && released["params"] == json!({"lift": 5.0}), "{released}");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn no_file_evidence_is_started_or_shown_while_the_view_previews_other_values() {
    // The plate's depth reads the wall and the time: its mass differs at every wall and moment.
    let (engine, dir, file) = model(
        "weighed",
        "(import \"std\") (t-span 0 1s)\n(param wall 4 (limits 2 8))\n\
         (body plate (shape (box 20 20 (+ wall (* 2 (/ t 1s))))) (attr material \"brass\"))\n(assembly root (instance p plate))\n",
    );
    let (checked, weighed) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    {
        let (checked, weighed) = (checked.clone(), weighed.clone());
        let mut g = engine.inner.lock().unwrap();
        g.model_checks = ModelChecks::with_job(
            "test-checks",
            Some(Arc::new(move |_| {
                checked.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { anyhow::bail!("checked") })
            })),
        );
        g.model_mass = ModelMass::with_job(
            "test-mass",
            Some(Arc::new(move |_| {
                weighed.fetch_add(1, Ordering::SeqCst);
                Box::pin(async { anyhow::bail!("weighed") })
            })),
        );
    }
    let jobs = || (checked.load(Ordering::SeqCst), weighed.load(Ordering::SeqCst));
    let wait_for_jobs = || {
        let g = engine.inner.lock().unwrap();
        assert!(g.model_checks.wait_sent(Duration::from_secs(5)), "the file check did not finish");
        assert!(g.model_mass.wait_sent(Duration::from_secs(5)), "the weighing did not finish");
    };
    engine.open_sync(file.clone(), None);
    wait_for_jobs();
    assert_eq!(jobs(), (1, 1), "the file's own values are checked and weighed");
    engine.poll_background();

    // A preview at wall 6: the file's checks and mass would describe the wall-4 plate.
    let (status, _) = post(crate::http::handle_params, &engine, json!({"values": {"wall": 6}, "settle": true})).await;
    assert_eq!(status, StatusCode::OK);
    engine.wait_for_build().await.unwrap();
    engine.poll_background();
    let previewing = state_json(&engine).await;
    assert_eq!(
        (&previewing["showsFile"], &previewing["checksState"], &previewing["massState"], &previewing["mass"]),
        (&json!(false), &json!("unavailable"), &json!("unavailable"), &Value::Null),
        "{previewing}"
    );

    // Scrubbing the time-dependent plate starts no weighing of the file's wall.
    assert_eq!(post(crate::http::handle_inspect, &engine, json!({"t": 0.5})).await.0, StatusCode::OK);
    engine.poll_background();
    assert_eq!(jobs(), (1, 1), "nothing of the file's ran on the preview");
    assert_eq!(EvidenceState::from(&engine.inner.lock().unwrap().mass_status), EvidenceState::Unavailable);

    // Nor do a manual check, a study or a guarded report land on it.
    let scene = state_json(&engine).await;
    let require = json!({"instanceId": scene["instanceId"], "bundleRevision": scene["bundleRevision"], "caseRevision": scene["caseRevision"]});
    let (status, refused) = post(crate::http::handle_require, &engine, require).await;
    assert_eq!((status, &refused["error"]), (StatusCode::CONFLICT, &json!(crate::http::PREVIEWING)), "{refused}");
    let solve = crate::http::start_solve(engine.clone(), "study", |_| Ok(Vec::new()));
    assert!(matches!(solve, Err((StatusCode::CONFLICT, crate::http::PREVIEWING))));

    // Reset: the file's own values again, checked and weighed again.
    let (status, _) = post(crate::http::handle_params, &engine, json!({"values": {}, "settle": true})).await;
    assert_eq!(status, StatusCode::OK);
    engine.wait_for_build().await.unwrap();
    wait_for_jobs();
    assert_eq!(jobs(), (2, 2));
    assert_eq!(state_json(&engine).await["showsFile"], json!(true));
    let _ = std::fs::remove_dir_all(dir);
}
