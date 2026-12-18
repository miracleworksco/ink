use super::*;

fn solving(c: &mut AppCore, sources: Option<u128>) -> std::sync::mpsc::Receiver<crate::forces::Ask> {
    solving_at(c, sources, None)
}

fn solving_at(c: &mut AppCore, sources: Option<u128>, peak: Option<f64>) -> std::sync::mpsc::Receiver<crate::forces::Ask> {
    use ink_agent::solve::Solved;
    use ink_agent::viewer_mcp::{ForceArrowInfo, ForceKind};
    std::fs::write(c.project.join("f.ink"), "(body a (shape (box 1 1 1)))\n(study press (shape a))\n(study twist (shape a))\n").unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let job: crate::forces::Job = std::sync::Arc::new(move |ask: crate::forces::Ask| -> crate::forces::Running {
        let _ = tx.lock().unwrap().send(ask.clone());
        Box::pin(async move {
            let a = |name: &str, kind, at: [f64; 3], f: [f64; 3]| ForceArrowInfo {
                name: name.into(),
                kind,
                at_mm: at,
                force_n: f,
                magnitude_n: (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt(),
                landed_box_mm: None,
            };
            let arrows = vec![
                a("hand", ForceKind::Applied, [0.0, 0.0, 0.0], [0.0, 0.0, -1000.0]),
                a("pin", ForceKind::Reaction, [-150.0, 0.0, -10.0], [0.0, 0.0, 500.0]),
                a("roller", ForceKind::Reaction, [150.0, 0.0, -10.0], [0.0, 0.0, 500.0]),
            ];
            Ok(Ok(Solved { study: ask.study, sources, solved_at_t: peak.or(ask.time).or(Some(0.0)), arrows, ..Solved::default() }))
        })
    });
    c.forces = crate::forces::Forces::with_job(Some(job));
    rx
}

fn labels_in(png: &[u8]) -> usize {
    let img = image::load_from_memory(png).unwrap().to_rgba8();
    img.pixels().filter(|p| [crate::forces::APPLIED_RGBA, crate::forces::REACTION_RGBA].iter().any(|c| p.0[..3] == c[..3])).count()
}

#[test]
fn force_arrows_are_asked_for_solved_off_the_thread_drawn_and_let_go() {
    let (mut c, seen) = core("forces");
    let asked = solving(&mut c, None);
    open(&mut c, "f.ink").unwrap();
    let s = ask(&mut c, ViewerCall::State);
    assert!(s.forces.is_none() && !s.forces_shown && c.forces.available(), "nothing until asked");
    assert!(asked.try_recv().is_err(), "nothing solved until asked");
    let plain = ask(&mut c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx)).unwrap();
    assert_eq!(labels_in(&plain.png), 0);

    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { forces: Some(true), ..Default::default() }, tx)).unwrap();
    let f = s.forces.unwrap();
    assert_eq!((f.status, f.study.as_deref(), f.studies.len()), (ForceStatus::Computing, Some("press"), 2));
    assert!(f.notes[0].contains("working out study 'press'"), "{:?}", f.notes);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().study, "press");
    tick_until(&mut c, |c| !c.force_arrows().is_empty());
    let s = ask(&mut c, ViewerCall::State);
    let f = s.forces.unwrap();
    assert!(s.forces_shown && f.status == ForceStatus::Shown && f.arrows.len() == 3, "{f:?}");
    assert!(s.notes.iter().any(|n| n.starts_with("Force arrows are drawn")), "{:?}", s.notes);
    let drawn = seen.borrow().arrows.clone();
    assert_eq!(drawn.len(), 3);
    for (d, a) in drawn.iter().zip(&f.arrows) {
        assert!((0..3).all(|k| (d.origin[k] + d.vector[k] - a.at_mm[k]).abs() < 1e-9), "{}", a.name);
    }
    let near = seen.borrow().camera;
    seen.borrow_mut().camera = Some(CameraPose { distance: 6000.0, ..POSE });
    let drawn = ask(&mut c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx)).unwrap();
    assert!(labels_in(&drawn.png) > 0, "the arrows' labels on the snapshot");
    seen.borrow_mut().camera = near;
    let v = c.force_view().unwrap();
    let on = v.project((800.0, 600.0));
    assert!((on[0].tip[0] - 400.0).abs() < 1e-3 && (on[0].tip[1] - 300.0).abs() < 1e-3, "{:?}", on[0]);

    let e = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { force_study: Some("nope".into()), t: Some(1.0), ..Default::default() }, tx));
    assert!(e.unwrap_err().to_string().contains("press, twist"));
    assert_eq!(c.state.time, 0.0, "refused whole");
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { force_study: Some("twist".into()), ..Default::default() }, tx)).unwrap();
    assert_eq!((s.forces.unwrap().status, s.forces_shown), (ForceStatus::Computing, false), "press's arrows are not twist's");
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().study, "twist");
    tick_until(&mut c, |c| !c.force_arrows().is_empty());

    seen.borrow_mut().events.push_back(ViewEvent::Reloading);
    c.tick(0.016);
    assert!(c.force_arrows().is_empty() && seen.borrow().arrows.is_empty(), "the view let go of them too");
    let file = c.state.assembly.file.clone();
    seen.borrow_mut().events.push_back(reloaded(file, None));
    c.tick(0.016);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().study, "twist", "the study drawn is kept");
    tick_until(&mut c, |c| !c.force_arrows().is_empty());

    c.let_go();
    assert!(!c.forces.on() && c.force_arrows().is_empty() && seen.borrow().arrows.is_empty());
    c.set_forces(true);
    assert!(!c.force_arrows().is_empty() && seen.borrow().arrows.len() == 3, "kept: shown again at once");
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { forces: Some(false), ..Default::default() }, tx)).unwrap();
    assert!(s.forces.is_none() && !s.forces_shown);
    assert!(ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { forces: Some(false), force_study: Some("press".into()), ..Default::default() }, tx)).is_err());

    c.set_forces(true);
    open(&mut c, "a.ink").unwrap();
    assert!(ask(&mut c, ViewerCall::State).forces.is_none());
    assert!(!c.forces.available() && !c.forces.on() && c.forces.studies().is_empty(), "no Forces button for a file without a study");
    assert!(seen.borrow().arrows.is_empty());
    let f = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { forces: Some(true), ..Default::default() }, tx)).unwrap().forces.unwrap();
    assert_eq!(f.status, ForceStatus::NoStudies);
}

#[test]
fn force_arrows_follow_the_moment_shown() {
    let (mut c, seen) = core("forces-moving");
    let asked = solving(&mut c, None);
    open(&mut c, "f.ink").unwrap();
    c.set_forces(true);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(0.0));
    tick_until(&mut c, |c| !c.force_arrows().is_empty());
    assert_eq!(seen.borrow().arrows.len(), 3);
    c.scrub(1.0);
    assert!(c.force_arrows().is_empty() && seen.borrow().arrows.is_empty(), "no arrows of another moment");
    assert_eq!(c.force_overlay().unwrap().status, ForceStatus::Computing);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(1.0));
    tick_until(&mut c, |c| !c.force_arrows().is_empty());
    c.toggle_play();
    assert!(c.state.playing && c.force_arrows().is_empty() && seen.borrow().arrows.is_empty());
    for _ in 0..10 {
        c.tick(0.05);
    }
    assert!(c.state.time > 1.0);
    assert_eq!(c.force_overlay().unwrap().status, ForceStatus::Moving);
    assert!(asked.try_recv().is_err(), "nothing solved while it plays");
    c.toggle_play();
    let t = c.state.time;
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(t));
    tick_until(&mut c, |c| !c.force_arrows().is_empty());
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { t: Some(3.0), forces: Some(true), ..Default::default() }, tx)).unwrap();
    assert_eq!((s.forces.unwrap().status, s.forces_shown), (ForceStatus::Computing, false));
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(3.0));
    tick_until(&mut c, |c| !c.force_arrows().is_empty());
    c.toggle_play();
    tick_until(&mut c, |c| !c.state.playing);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(4.0));
    tick_until(&mut c, |c| !c.force_arrows().is_empty());
}

#[test]
fn force_arrows_solved_at_their_peak_are_drawn_only_at_that_moment() {
    let (mut c, seen) = core("forces-peak");
    let asked = solving_at(&mut c, None, Some(0.0));
    open(&mut c, "f.ink").unwrap();
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { t: Some(1.0), forces: Some(true), ..Default::default() }, tx)).unwrap();
    assert_eq!(s.forces.unwrap().status, ForceStatus::Computing);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(1.0));
    tick_until(&mut c, |c| c.force_overlay().is_some_and(|o| o.status != ForceStatus::Computing));
    let s = ask(&mut c, ViewerCall::State);
    let f = s.forces.unwrap();
    assert_eq!((f.status, s.forces_shown), (ForceStatus::WrongMoment, false));
    assert!(f.arrows.is_empty() && seen.borrow().arrows.is_empty(), "no arrows of t = 0 over the model at t = 1");
    assert!(f.notes[0].contains("solved it at t = 0 s") && f.notes[0].contains("the view is at t = 1 s"), "{:?}", f.notes);
    assert!(c.force_view().is_none_or(|v| v.arrows.is_empty()), "no labels either");
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { t: Some(0.0), ..Default::default() }, tx)).unwrap();
    assert_eq!(s.forces.unwrap().status, ForceStatus::Computing);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(0.0));
    tick_until(&mut c, |c| !c.force_arrows().is_empty());
    let s = ask(&mut c, ViewerCall::State);
    let f = s.forces.unwrap();
    assert!(s.forces_shown && f.status == ForceStatus::Shown && seen.borrow().arrows.len() == 3, "{f:?}");
    assert!(f.notes.iter().any(|n| n == "solved at t = 0 s, the moment shown"), "{:?}", f.notes);
}

#[test]
fn force_arrows_of_an_older_ink_are_not_drawn_unverified() {
    let (mut c, seen) = core("forces-old-ink");
    let asked = solving(&mut c, None);
    open(&mut c, "f.ink").unwrap();
    let file = c.state.assembly.file.clone();
    seen.borrow_mut().events.push_back(reloaded(file, Some(7)));
    c.tick(0.016);
    c.set_forces(true);
    asked.recv_timeout(Duration::from_secs(10)).unwrap();
    tick_until(&mut c, |c| c.force_overlay().is_some_and(|o| o.status != ForceStatus::Computing));
    let s = ask(&mut c, ViewerCall::State);
    let f = s.forces.unwrap();
    assert_eq!((f.status, s.forces_shown), (ForceStatus::Failed, false));
    assert!(f.notes[0].contains("upgrade ink"), "{:?}", f.notes);
    assert!(seen.borrow().arrows.is_empty());
}

#[test]
fn snapshots_never_carry_labels_of_other_arrows_than_drawn() {
    let (mut c, seen) = core("forces-snapshot-race");
    let _asked = solving(&mut c, None);
    open(&mut c, "f.ink").unwrap();
    seen.borrow_mut().camera = Some(CameraPose { distance: 6000.0, ..POSE });
    c.tick(0.016);
    c.set_forces(true);
    tick_until(&mut c, |c| !c.force_arrows().is_empty());
    seen.borrow_mut().snapshot_steps = 3;
    let begun = seen.borrow().begun;
    let mut shot = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    c.tick(0.016);
    assert_eq!(seen.borrow().begun, begun + 1);
    c.set_forces(false);
    ticks_until(&mut c, 20, |_| {
        shot.try_recv().is_ok_and(|r| {
            assert_eq!(labels_in(&r.unwrap().png), 0, "no label without its arrow");
            true
        })
    });
    assert_eq!(seen.borrow().begun, begun + 2, "begun again for the arrows let go");
    let mut shot = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    c.tick(0.016);
    c.set_forces(true);
    assert!(!c.force_arrows().is_empty(), "the answer kept: shown at once");
    ticks_until(&mut c, 20, |_| {
        shot.try_recv().is_ok_and(|r| {
            assert!(labels_in(&r.unwrap().png) > 0, "the arrows drawn have their labels");
            true
        })
    });
    seen.borrow_mut().snapshot_steps = 2;
    send_marks(&mut c, "look");
    ticks_until(&mut c, 20, |c| c.capture.is_none());
    let f = c.markup_store.resolve_blocking(1, None, None).unwrap();
    assert!(red_ink(&f.png) && labels_in(&f.png) > 0, "the marks' picture has the labels the user saw");
    seen.borrow_mut().snapshot_steps = 5;
    send_marks(&mut c, "again");
    c.tick(0.016);
    c.set_forces(false);
    ticks_until(&mut c, 20, |c| c.capture.is_none());
    let e = c.markup_store.resolve_blocking(2, None, None).unwrap_err().to_string();
    assert!(e.contains("changed before its picture was taken"), "{e}");
}

fn labels_of(png: &[u8], rgba: [u8; 4]) -> usize {
    let img = image::load_from_memory(png).unwrap().to_rgba8();
    img.pixels().filter(|p| p.0[..3] == rgba[..3]).count()
}

#[test]
fn force_loads_from_the_setup_are_drawn_until_the_solve_brings_the_reactions() {
    use crate::forces::{APPLIED_RGBA, REACTION_RGBA};
    use ink_agent::solve::{Reactions, Solved, Stage};
    use ink_agent::viewer_mcp::{ForceArrowInfo, ForceKind};
    let (mut c, seen) = core("forces-two-stage");
    std::fs::write(c.project.join("f.ink"), "(body a (shape (box 1 1 1)))\n(study press (shape a))\n").unwrap();
    let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Arc::new(std::sync::Mutex::new(gate_rx));
    let (asked_tx, asked) = std::sync::mpsc::channel();
    let asked_tx = std::sync::Mutex::new(asked_tx);
    let job: crate::forces::Job = std::sync::Arc::new(move |ask: crate::forces::Ask| -> crate::forces::Running {
        let _ = asked_tx.lock().unwrap().send(ask.stage);
        let gate = gate.clone();
        Box::pin(async move {
            let a = |name: &str, kind, at: [f64; 3], f: [f64; 3]| ForceArrowInfo {
                name: name.into(),
                kind,
                at_mm: at,
                force_n: f,
                magnitude_n: (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt(),
                landed_box_mm: None,
            };
            let hand = a("hand", ForceKind::Applied, [0.0, 0.0, 0.0], [0.0, 0.0, -1000.0]);
            let at = ask.time.or(Some(0.0));
            if ask.stage == Stage::Setup {
                return Ok(Ok(Solved { study: ask.study, solved_at_t: at, arrows: vec![hand], reactions: Reactions::Pending, ..Solved::default() }));
            }
            while gate.lock().unwrap().try_recv().is_err() {
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            let arrows =
                vec![hand, a("pin", ForceKind::Reaction, [-150.0, 0.0, -10.0], [0.0, 0.0, 500.0]), a("roller", ForceKind::Reaction, [150.0, 0.0, -10.0], [0.0, 0.0, 500.0])];
            Ok(Ok(Solved { study: ask.study, solved_at_t: at, arrows, ..Solved::default() }))
        })
    });
    c.forces = crate::forces::Forces::with_job(Some(job));
    open(&mut c, "f.ink").unwrap();
    seen.borrow_mut().camera = Some(CameraPose { distance: 6000.0, ..POSE });
    c.tick(0.016);
    c.set_forces(true);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap(), Stage::Setup);
    tick_until(&mut c, |c| c.force_overlay().is_some_and(|o| o.status == ForceStatus::LoadsOnly));
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap(), Stage::Solve, "the solve right after the setup");
    let s = ask(&mut c, ViewerCall::State);
    let f = s.forces.unwrap();
    assert!(s.forces_shown && f.status == ForceStatus::LoadsOnly && f.arrows.len() == 1, "{f:?}");
    assert!(f.notes[0].contains("still working out the support reactions") && f.notes[0].contains("does not mean they are zero"), "{:?}", f.notes);
    assert!(s.notes.iter().any(|n| n.starts_with("Only the applied loads' force arrows are drawn yet") && n.contains("not yet known")), "{:?}", s.notes);
    assert!(!s.notes.iter().chain(&f.notes).any(|n| n.contains(", not zero")), "unknown, never said to be other than zero: {:?}", s.notes);
    assert!(!s.notes.iter().any(|n| n.starts_with("Force arrows are drawn")), "not said to be all of them: {:?}", s.notes);
    assert_eq!(seen.borrow().arrows.len(), 1, "the view draws the load alone");
    assert_eq!(c.force_view().unwrap().arrows.len(), 1, "the live labels: the load's alone");
    let shot = ask(&mut c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx)).unwrap();
    assert!(labels_of(&shot.png, APPLIED_RGBA) > 0 && labels_of(&shot.png, REACTION_RGBA) == 0, "the load's label alone");
    seen.borrow_mut().snapshot_steps = 5;
    let begun = seen.borrow().begun;
    let mut shot = call(&c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx));
    c.tick(0.016);
    assert_eq!(seen.borrow().begun, begun + 1);
    gate_tx.send(()).unwrap();
    assert!(c.forces.wait_sent(Duration::from_secs(10)), "the solve answered");
    ticks_until(&mut c, 20, |_| {
        shot.try_recv().is_ok_and(|r| {
            let png = r.unwrap().png;
            assert!(labels_of(&png, REACTION_RGBA) > 0, "the reactions' labels with their arrows");
            true
        })
    });
    assert_eq!(seen.borrow().begun, begun + 2, "begun again for the arrows the solve brought");
    let s = ask(&mut c, ViewerCall::State);
    let f = s.forces.unwrap();
    assert!(s.forces_shown && f.status == ForceStatus::Shown && f.arrows.len() == 3, "{f:?}");
    assert_eq!(seen.borrow().arrows.len(), 3);
    assert!(asked.try_recv().is_err(), "nothing more run");
}

#[test]
fn a_study_switched_to_has_its_own_labels_live_and_on_snapshots_at_once() {
    use ink_agent::solve::{Reactions, Solved, Stage};
    use ink_agent::viewer_mcp::{ForceArrowInfo, ForceKind};
    let (mut c, seen) = core("forces-study-switch");
    std::fs::write(c.project.join("f.ink"), "(body a (shape (box 1 1 1)))\n(study ten (shape a))\n(study twenty (shape a))\n(study up (shape a))\n").unwrap();
    let (asked_tx, asked) = std::sync::mpsc::channel();
    let asked_tx = std::sync::Mutex::new(asked_tx);
    let job: crate::forces::Job = std::sync::Arc::new(move |ask: crate::forces::Ask| -> crate::forces::Running {
        let _ = asked_tx.lock().unwrap().send((ask.stage, ask.study.clone()));
        Box::pin(async move {
            let fz = match ask.study.as_str() {
                "ten" => -10.0,
                "twenty" => -20.0,
                _ => 30.0,
            };
            let hand = ForceArrowInfo { name: "hand".into(), kind: ForceKind::Applied, at_mm: [0.0; 3], force_n: [0.0, 0.0, fz], magnitude_n: f64::abs(fz), landed_box_mm: None };
            let reactions = if ask.stage == Stage::Setup { Reactions::Pending } else { Reactions::Solved };
            Ok(Ok(Solved { study: ask.study, sources: Some(7), solved_at_t: ask.time.or(Some(0.0)), arrows: vec![hand], reactions, ..Solved::default() }))
        })
    });
    c.forces = crate::forces::Forces::with_job(Some(job));
    open(&mut c, "f.ink").unwrap();
    let file = c.state.assembly.file.clone();
    seen.borrow_mut().events.push_back(reloaded(file, Some(7)));
    c.tick(0.016);
    seen.borrow_mut().camera = Some(CameraPose { distance: 6000.0, ..POSE });
    c.tick(0.016);
    let shown = |c: &AppCore| c.force_overlay().is_some_and(|o| o.status == ForceStatus::Shown);
    let live = |c: &AppCore| c.force_view().map(|v| v.arrows.iter().map(crate::forces::label).collect::<Vec<_>>());
    let snapshot = |c: &mut AppCore| ask(c, |tx| ViewerCall::Snapshot(SnapshotRequest::default(), tx)).unwrap().png;
    c.set_forces(true);
    tick_until(&mut c, shown);
    let ten = snapshot(&mut c);
    let solved = |c: &mut AppCore, study: &str| {
        ask(c, |tx| ViewerCall::Inspect(InspectRequest { force_study: Some(study.into()), ..Default::default() }, tx)).unwrap();
        tick_until(c, shown);
        assert_eq!(c.force_overlay().unwrap().study.as_deref(), Some(study));
        snapshot(c)
    };
    let up = solved(&mut c, "up");
    let twenty = solved(&mut c, "twenty");
    assert_eq!(live(&c), Some(vec!["hand · 20 N".to_string()]));
    assert!(ten != twenty && ten != up, "the snapshots tell the studies apart");
    let runs: Vec<_> = asked.try_iter().collect();
    assert_eq!(runs.len(), 6, "set up and solved, each study: {runs:?}");
    let drawn = seen.borrow().arrows.clone();
    c.forces.choose("ten").unwrap();
    c.tick(0.016);
    assert!(shown(&c) && c.force_overlay().unwrap().arrows[0].magnitude_n == 10.0);
    assert_eq!(seen.borrow().arrows, drawn, "the same shaft");
    assert_eq!(live(&c), Some(vec!["hand · 10 N".to_string()]), "the live label is of the study shown");
    assert!(snapshot(&mut c) == ten, "the snapshot's label says 10 N, not 20 N");
    let s = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { force_study: Some("up".into()), ..Default::default() }, tx)).unwrap();
    assert!(s.forces_shown && s.forces.unwrap().arrows[0].force_n[2] > 0.0);
    assert_eq!(live(&c), Some(vec!["hand · 30 N".to_string()]));
    assert!(seen.borrow().arrows[0].vector[2] > 0.0, "the view draws the upward load already");
    assert!(snapshot(&mut c) == up, "the snapshot is of the study switched to");
    ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { force_study: Some("twenty".into()), ..Default::default() }, tx)).unwrap();
    assert!(snapshot(&mut c) == twenty);
    ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { force_study: Some("ten".into()), ..Default::default() }, tx)).unwrap();
    assert_eq!(live(&c), Some(vec!["hand · 10 N".to_string()]));
    assert!(snapshot(&mut c) == ten);
    assert!(asked.try_recv().is_err(), "each switch back drew a kept answer: no ink run");
}

#[test]
fn forces_on_the_empty_stage_are_refused() {
    let (mut c, _) = core("forces-empty");
    let e = ask(&mut c, |tx| ViewerCall::Inspect(InspectRequest { forces: Some(true), ..Default::default() }, tx));
    assert!(e.unwrap_err().to_string().contains("no model is shown"));
}

/// The model at `file` saved again, its studies as written.
fn reloaded(file: PathBuf, sources: Option<u128>) -> ViewEvent {
    ViewEvent::Reloaded(assembly::Assembly { studies: crate::forces::tests::written(&file), file, name: "a".into(), sources, ..assembly::test_robot() })
}
