use super::*;

#[test]
fn asked_for_the_study_is_solved_and_its_arrows_shown_only_for_the_files_shown() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-{}", std::process::id()));
    let m = model(&dir, "two.ink", "(study a (shape x))\n(study b (shape x))\n");
    let (job, answer, asked) = gated();
    let mut f = Forces::with_job(Some(job));
    f.shown(&m, None, None, written(&m));
    assert!(f.available() && f.overlay(None).is_none(), "off: nothing said, nothing solved");
    assert!(asked.try_recv().is_err());
    f.set_on(true);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap(), Ask { model: m.clone(), study: "a".into(), time: None, stage: Stage::Setup });
    let o = f.overlay(Some(7)).unwrap();
    assert_eq!((o.status, o.study.as_deref(), o.studies.len()), (ForceStatus::Computing, Some("a"), 2));
    let solved = Solved { study: "a".into(), sources: Some(7), arrows: beam(), ..Solved::default() };
    answer.send(Ok(solved)).unwrap();
    assert!(wait(&mut f));
    assert_eq!(f.arrows(Some(7)).len(), 3);
    assert_eq!(f.overlay(Some(7)).unwrap().status, ForceStatus::Shown);
    assert!(f.arrows(Some(8)).is_empty());
    assert_eq!(f.overlay(Some(8)).unwrap().status, ForceStatus::Failed);
    f.set_on(false);
    assert!(f.arrows(Some(7)).is_empty() && f.overlay(Some(7)).is_none());
    f.set_on(true);
    assert_eq!(f.arrows(Some(7)).len(), 3);
    assert!(asked.try_recv().is_err());
    assert!(f.choose("nope").unwrap_err().contains("a, b"));
    f.next_study();
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().study, "b");
    assert!(f.arrows(Some(7)).is_empty(), "a's arrows are not b's");
    f.forget();
    std::thread::sleep(Duration::from_millis(30));
    assert!(!f.poll(Some(7)) && f.arrows(Some(7)).is_empty());
    std::fs::write(&m, "(study c (shape x))").unwrap();
    f.shown(&m, None, None, written(&m));
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().study, "c");
    answer.send(Err("study 'c': the solver broke down".into())).unwrap();
    assert!(wait(&mut f));
    let o = f.overlay(None).unwrap();
    assert_eq!((o.status, o.notes[0].as_str()), (ForceStatus::Failed, "study 'c': the solver broke down"));
    let none = model(&dir, "none.ink", "(body b (shape x))");
    f.shown(&none, None, None, written(&none));
    assert!(!f.available() && !f.on() && f.overlay(None).is_none());
    f.set_on(true);
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::NoStudies);
    let mut no_ink = Forces::new(None);
    no_ink.shown(&m, None, None, written(&m));
    no_ink.set_on(true);
    assert_eq!(no_ink.overlay(None).unwrap().status, ForceStatus::NoInk);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_answer_without_sources_is_not_drawn_over_a_model_that_has_them() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-old-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))");
    let (job, answer, asked) = gated();
    let mut f = Forces::with_job(Some(job));
    f.shown(&m, None, None, written(&m));
    f.set_on(true);
    asked.recv_timeout(Duration::from_secs(10)).unwrap();
    answer.send(Ok(Solved { study: "a".into(), arrows: beam(), ..Solved::default() })).unwrap();
    assert!(wait(&mut f));
    assert!(f.arrows(Some(7)).is_empty());
    let o = f.overlay(Some(7)).unwrap();
    assert_eq!(o.status, ForceStatus::Failed);
    assert!(o.arrows.is_empty() && o.notes[0].contains("upgrade ink"), "{:?}", o.notes);
    assert_eq!(f.arrows(None).len(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_moving_model_is_solved_at_the_moment_shown() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-moving-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))");
    let (job, answer, asked) = gated();
    let mut f = Forces::with_job(Some(job));
    f.shown(&m, Some(0.0), None, written(&m));
    f.set_on(true);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(0.0));
    answer.send(Ok(Solved { study: "a".into(), solved_at_t: Some(0.0), arrows: beam(), ..Solved::default() })).unwrap();
    assert!(wait(&mut f));
    assert_eq!(f.arrows(None).len(), 3);
    assert!(f.overlay(None).unwrap().notes.iter().any(|n| n == "solved at t = 0 s, the moment shown"));
    f.at(Some(1.0), false);
    assert!(f.arrows(None).is_empty());
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::Computing);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(1.0));
    f.at(Some(1.0), true);
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::Moving);
    f.at(Some(1.5), true);
    assert!(asked.recv_timeout(Duration::from_millis(50)).is_err(), "nothing solved while playing");
    f.at(Some(2.0), false);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(2.0));
    let late = runs::Finished {
        asked: Ask { model: m.clone(), study: "a".into(), time: Some(1.0), stage: Stage::Setup },
        result: Ok(Ok(Solved { study: "a".into(), arrows: beam(), ..Solved::default() })),
    };
    assert!(!f.take(late, None) && f.arrows(None).is_empty(), "an answer of t = 1 is not t = 2's");
    answer.send(Ok(Solved { study: "a".into(), solved_at_t: Some(2.0), arrows: beam()[..1].to_vec(), ..Solved::default() })).unwrap();
    assert!(wait(&mut f));
    assert_eq!(f.arrows(None).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn arrows_solved_at_another_moment_are_not_drawn_over_the_model_shown() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-peak-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))");
    let (job, answer, asked) = gated();
    let mut f = Forces::with_job(Some(job));
    f.shown(&m, Some(1.0), None, written(&m));
    f.set_on(true);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(1.0));
    let run_with = "ink solve was run with what the model works out at t = 0, the moment of t 0 to 1 where it is largest";
    let peak = || Ok(Solved { study: "a".into(), solved_at_t: Some(0.0), arrows: beam(), notes: vec![run_with.into()], ..Solved::default() });
    answer.send(peak()).unwrap();
    assert!(wait(&mut f));
    assert!(f.arrows(None).is_empty(), "no arrows of t = 0 over the model at t = 1");
    let o = f.overlay(None).unwrap();
    assert_eq!(o.status, ForceStatus::WrongMoment);
    assert!(o.arrows.is_empty());
    assert!(o.notes[0].contains("solved it at t = 0 s") && o.notes[0].contains("the view is at t = 1 s") && o.notes[0].contains("scrub to t = 0 s"), "{:?}", o.notes);
    assert!(o.notes.iter().any(|n| n == run_with) && !o.notes.iter().any(|n| n.contains("the moment shown")), "{:?}", o.notes);
    f.at(Some(5e-5), false);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(5e-5));
    answer.send(peak()).unwrap();
    assert!(wait(&mut f));
    assert!(f.arrows(None).is_empty(), "50 µs away from t = 0 must not draw t = 0 arrows");
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::WrongMoment);
    f.at(Some(0.0), false);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(0.0));
    answer.send(peak()).unwrap();
    assert!(wait(&mut f));
    assert_eq!(f.arrows(None).len(), 3);
    let o = f.overlay(None).unwrap();
    assert_eq!(o.status, ForceStatus::Shown);
    assert!(o.notes.iter().any(|n| n == "solved at t = 0 s, the moment shown"), "{:?}", o.notes);
    f.at(Some(1.0), false);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(1.0));
    answer.send(Ok(Solved { study: "a".into(), solved_at_t: Some(1.0000002), arrows: beam(), ..Solved::default() })).unwrap();
    assert!(wait(&mut f));
    assert!(f.arrows(None).is_empty(), "1.0000002 s arrows must not draw at 1.0 s");
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::WrongMoment);
    f.at(Some(1.0000002), false);
    assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap().time, Some(1.0000002));
    answer.send(Ok(Solved { study: "a".into(), solved_at_t: Some(1.0000002), arrows: beam(), ..Solved::default() })).unwrap();
    assert!(wait(&mut f));
    assert_eq!(f.arrows(None).len(), 3);
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::Shown);
    f.at(Some(0.5), false);
    asked.recv_timeout(Duration::from_secs(10)).unwrap();
    answer.send(Ok(Solved { study: "a".into(), arrows: beam(), ..Solved::default() })).unwrap();
    assert!(wait(&mut f));
    assert!(f.arrows(None).is_empty());
    let o = f.overlay(None).unwrap();
    assert!(o.status == ForceStatus::Failed && o.notes[0].contains("upgrade ink"), "{o:?}");
    f.shown(&m, None, None, written(&m));
    asked.recv_timeout(Duration::from_secs(10)).unwrap();
    answer.send(peak()).unwrap();
    assert!(wait(&mut f));
    assert_eq!(f.arrows(None).len(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_loads_are_drawn_from_the_setup_and_the_reactions_after() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-two-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))");
    let (job, answer, did) = staged();
    let mut f = Forces::with_job(Some(job));
    f.shown(&m, None, None, written(&m));
    f.set_on(true);
    assert_eq!(started(&did), (Stage::Setup, "a".into(), None), "the setup first");
    assert_eq!(f.running(), Some(Stage::Setup));
    let o = f.overlay(Some(7)).unwrap();
    assert_eq!(o.status, ForceStatus::Computing);
    assert!(o.notes[0].contains("working out study 'a'") && o.notes[0].contains("setting it up first"), "{:?}", o.notes);
    answer.send(Ok(setup("a", Some(7), Some(0.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    assert_eq!(f.arrows(Some(7)).iter().map(|a| a.kind).collect::<Vec<_>>(), [ForceKind::Applied]);
    assert_eq!(started(&did), (Stage::Solve, "a".into(), None), "then the solve");
    assert_eq!(f.running(), Some(Stage::Solve));
    assert!(f.solving_for().is_some(), "still solving");
    let o = f.overlay(Some(7)).unwrap();
    assert_eq!((o.status, o.arrows.len()), (ForceStatus::LoadsOnly, 1));
    assert!(
        o.notes[0].contains("the applied loads are drawn") && o.notes[0].contains("still working out the support reactions") && o.notes[0].contains("does not mean they are zero"),
        "{:?}",
        o.notes
    );
    assert!(f.arrows(Some(8)).is_empty());
    assert_eq!(f.overlay(Some(8)).unwrap().status, ForceStatus::Failed);
    answer.send(Ok(whole("a", Some(7), Some(0.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    assert_eq!(f.arrows(Some(7)).len(), 3);
    let o = f.overlay(Some(7)).unwrap();
    assert_eq!(o.status, ForceStatus::Shown);
    assert!(o.notes.is_empty(), "{:?}", o.notes);
    assert_eq!((f.running(), f.solving_for()), (None, None));
    f.set_on(false);
    f.set_on(true);
    assert_eq!(f.arrows(Some(7)).len(), 3);
    nothing_more(&did);
    f.choose("a").unwrap();
    f.forget();
    f.shown(&m, None, None, written(&m));
    assert_eq!(started(&did).0, Stage::Setup);
    let heat = Solved { study: "a".into(), notes: vec!["study 'a' is a heat study".into()], ..Solved::default() };
    answer.send(Ok(heat)).unwrap();
    assert!(wait_with(&mut f, None));
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::NothingToDraw);
    nothing_more(&did);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_setup_ink_answers_whole_is_drawn_at_once_and_nothing_is_solved_after_it() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-whole-setup-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))");
    let (job, answer, did) = staged();
    let mut f = Forces::with_job(Some(job));
    f.shown(&m, None, Some(7), written(&m));
    f.set_on(true);
    assert_eq!(started(&did), (Stage::Setup, "a".into(), None));
    answer.send(Ok(whole("a", Some(7), Some(0.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    assert_eq!(f.arrows(Some(7)).len(), 3, "loads and reactions both");
    assert_eq!(f.overlay(Some(7)).unwrap().status, ForceStatus::Shown);
    assert_eq!((f.running(), f.solving_for()), (None, None));
    nothing_more(&did);
    f.forget();
    f.shown(&m, None, Some(7), written(&m));
    assert_eq!(f.arrows(Some(7)).len(), 3, "kept, as a whole solve's answer is");
    nothing_more(&did);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_setup_that_cannot_be_drawn_is_the_answer_and_nothing_is_solved_after_it() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-two-short-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))\n(study b (shape x))\n(study --setup (shape x))\n(study bar (shape x))");
    let (job, answer, did) = staged();
    let mut f = Forces::with_job(Some(job));
    f.shown(&m, Some(1.0), None, written(&m));
    f.set_on(true);
    assert_eq!(started(&did), (Stage::Setup, "a".into(), Some(1.0)));
    answer.send(Ok(Solved { notes: vec!["ink solve was run with what the model works out at t = 0".into()], ..setup("a", Some(7), Some(0.0)) })).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    let o = f.overlay(Some(7)).unwrap();
    assert_eq!(o.status, ForceStatus::WrongMoment);
    assert!(o.notes[0].contains("solved it at t = 0 s") && o.notes[0].contains("view is at t = 1 s"), "{:?}", o.notes);
    assert!(o.notes.iter().any(|n| n.contains("works out at t = 0")), "{:?}", o.notes);
    assert!(f.arrows(Some(7)).is_empty() && f.running().is_none() && f.solving_for().is_none());
    nothing_more(&did);
    f.at(Some(2.0), false);
    assert_eq!(started(&did), (Stage::Setup, "a".into(), Some(2.0)));
    answer.send(Ok(setup("a", Some(8), Some(2.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    let o = f.overlay(Some(7)).unwrap();
    assert!(o.status == ForceStatus::Failed && o.notes[0].contains("other versions"), "{o:?}");
    assert!(f.arrows(Some(7)).is_empty());
    nothing_more(&did);
    f.at(Some(3.0), false);
    started(&did);
    answer.send(Ok(setup("a", None, Some(3.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    assert!(f.overlay(Some(7)).unwrap().notes[0].contains("sources fingerprint"));
    nothing_more(&did);
    f.at(Some(4.0), false);
    started(&did);
    answer.send(Ok(setup("a", Some(7), None))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    let o = f.overlay(Some(7)).unwrap();
    assert!(o.status == ForceStatus::Failed && o.notes[0].contains("solved_at_t_s"), "{o:?}");
    nothing_more(&did);
    f.choose("b").unwrap();
    started(&did);
    answer.send(Err("study 'b': fix 'wall' touches no material (its region and the shape do not overlap)".into())).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    let o = f.overlay(Some(7)).unwrap();
    assert_eq!((o.status, o.notes[0].as_str()), (ForceStatus::Failed, "study 'b': fix 'wall' touches no material (its region and the shape do not overlap)"));
    nothing_more(&did);
    let named = "study '--setup': fix 'pin' touches no material (its region and the shape do not overlap)";
    f.choose("--setup").unwrap();
    assert_eq!(started(&did).0, Stage::Setup);
    answer.send(Err(named.into())).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    let o = f.overlay(Some(7)).unwrap();
    assert_eq!((o.status, o.notes[0].as_str()), (ForceStatus::Failed, named));
    nothing_more(&did);
    f.choose("bar").unwrap();
    assert_eq!(started(&did).0, Stage::Setup);
    let bar = r#"{"ok":true,"setup_only":true,"study":"bar","sources":"00000000000000000000000000000007","solved_at_t_s":4.0,"loads":[],
      "fixes":[{"name":"hot","dofs":["temperature"],"landed":{"at":[0,0,0]}},{"name":"cold","dofs":["temperature"],"landed":{"at":[50,0,0]}}]}"#;
    answer.send(ink_agent::solve::parse_ink_solve_output(bar, "", true)).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    let o = f.overlay(Some(7)).unwrap();
    assert_eq!(o.status, ForceStatus::NothingToDraw, "{o:?}");
    assert!(o.notes.iter().any(|n| n.contains("heat study")) && !o.notes.iter().any(|n| n.contains("reactions")), "{:?}", o.notes);
    assert!(f.running().is_none() && f.solving_for().is_none());
    nothing_more(&did);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_setup_refused_is_solved_whole_with_nothing_failed() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-two-old-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))\n(study b (shape x))");
    let old = "unknown option --setup for 'solve' ('solve' takes --compact --timeout --param --t --nominal --study --res --points --render --size --keys --plain)";
    assert!(ink_agent::solve::setup_refused(old) && ink_agent::solve::setup_unknown(old));
    let (job, answer, did) = staged();
    let mut f = Forces::with_job(Some(job));
    f.shown(&m, None, None, written(&m));
    f.set_on(true);
    assert_eq!(started(&did).0, Stage::Setup);
    answer.send(Err(old.into())).unwrap();
    assert!(wait_with(&mut f, None));
    assert_eq!(started(&did), (Stage::Solve, "a".into(), None), "solved whole");
    let o = f.overlay(None).unwrap();
    assert_eq!(o.status, ForceStatus::Computing, "nothing failed: {o:?}");
    assert!(!o.notes[0].contains("--setup") && o.notes[0].contains("working out study 'a'"), "{:?}", o.notes);
    answer.send(Ok(whole("a", None, None))).unwrap();
    assert!(wait_with(&mut f, None));
    assert_eq!((f.overlay(None).unwrap().status, f.arrows(None).len()), (ForceStatus::Shown, 3));
    f.choose("b").unwrap();
    assert_eq!(started(&did), (Stage::Setup, "b".into(), None));
    answer.send(Err(old.into())).unwrap();
    assert!(wait_with(&mut f, None));
    assert_eq!(started(&did), (Stage::Solve, "b".into(), None));
    answer.send(Ok(whole("b", None, None))).unwrap();
    assert!(wait_with(&mut f, None));
    let (job, answer, did) = staged();
    let mut f = Forces::with_job(Some(job));
    f.shown(&m, None, None, written(&m));
    f.set_on(true);
    assert_eq!(started(&did).0, Stage::Setup);
    let refused = "--setup does not set up study 'a': its modes are found in its solve";
    assert!(ink_agent::solve::setup_refused(refused) && !ink_agent::solve::setup_unknown(refused));
    answer.send(Err(refused.into())).unwrap();
    assert!(wait_with(&mut f, None));
    assert_eq!(started(&did), (Stage::Solve, "a".into(), None));
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::Computing);
    answer.send(Ok(whole("a", None, None))).unwrap();
    assert!(wait_with(&mut f, None));
    assert_eq!(f.overlay(None).unwrap().status, ForceStatus::Shown);
    f.choose("b").unwrap();
    assert_eq!(started(&did), (Stage::Setup, "b".into(), None), "set up again");
    assert!(!ink_agent::solve::setup_refused("study 'b': fix 'wall' touches no material"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_solve_that_fails_after_its_setup_keeps_the_loads_and_says_why() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-two-fail-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))");
    let (job, answer, did) = staged();
    let mut f = Forces::with_job(Some(job));
    let through_setup = |f: &mut Forces| {
        assert_eq!(started(&did).0, Stage::Setup);
        answer.send(Ok(setup("a", Some(7), None))).unwrap();
        assert!(wait_with(f, Some(7)));
        assert_eq!(started(&did).0, Stage::Solve);
        assert_eq!(f.overlay(Some(7)).unwrap().status, ForceStatus::LoadsOnly);
    };
    let failed = |f: &Forces, why: &str| {
        let o = f.overlay(Some(7)).unwrap();
        assert_eq!((o.status, o.arrows.len(), f.arrows(Some(7)).len()), (ForceStatus::ReactionsFailed, 1, 1), "{o:?}");
        assert!(o.notes[0].contains(why) && o.notes[0].contains("the applied loads are drawn") && o.notes[0].contains("does not mean they are zero"), "{:?}", o.notes);
        assert_eq!((f.running(), f.solving_for()), (None, None));
    };
    f.shown(&m, None, None, written(&m));
    f.set_on(true);
    through_setup(&mut f);
    answer.send(Err("the solve ran out of memory".into())).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    failed(&f, "could not work out the support reactions (the solve ran out of memory)");
    f.forget();
    f.shown(&m, None, None, written(&m));
    through_setup(&mut f);
    answer.send(Ok(Solved { reactions: Reactions::Failed("the solve failed (the solver did not reach its tolerance)".into()), ..setup("a", Some(7), None) })).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    failed(&f, "the solve failed (the solver did not reach its tolerance)");
    f.forget();
    f.shown(&m, None, None, written(&m));
    through_setup(&mut f);
    answer.send(Ok(whole("a", Some(8), None))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    failed(&f, "other versions of the model's files");
    f.forget();
    f.shown(&m, None, None, written(&m));
    through_setup(&mut f);
    answer.send(Ok(setup("a", Some(7), None))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    failed(&f, "only the setup");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn either_stage_is_stopped_the_moment_it_is_not_wanted() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-two-stop-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))\n(study b (shape x))");
    let (job, answer, did) = staged();
    let mut f = Forces::with_job(Some(job));
    let stopped = |did: &mpsc::Receiver<Did>, stage: Stage, study: &str| assert_eq!(did.recv_timeout(SOON).unwrap(), Did::Stopped(stage, study.into()));
    f.shown(&m, Some(0.0), None, written(&m));
    f.set_on(true);
    assert_eq!(started(&did).0, Stage::Setup);
    f.set_on(false);
    stopped(&did, Stage::Setup, "a");
    assert!(f.running().is_none() && f.overlay(Some(7)).is_none());
    f.set_on(true);
    assert_eq!(started(&did).0, Stage::Setup);
    answer.send(Ok(setup("a", Some(7), Some(0.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    assert_eq!(started(&did).0, Stage::Solve);
    f.set_on(false);
    stopped(&did, Stage::Solve, "a");
    f.set_on(true);
    assert_eq!(f.arrows(Some(7)).len(), 1, "the loads kept");
    assert_eq!(started(&did), (Stage::Solve, "a".into(), Some(0.0)), "the solve picked up, not set up again");
    assert_eq!(f.overlay(Some(7)).unwrap().status, ForceStatus::LoadsOnly);
    f.at(Some(0.0), true);
    stopped(&did, Stage::Solve, "a");
    assert!(f.arrows(Some(7)).is_empty() && f.overlay(Some(7)).unwrap().status == ForceStatus::Moving);
    f.at(Some(0.0), false);
    assert_eq!(started(&did).0, Stage::Solve);
    assert_eq!(f.arrows(Some(7)).len(), 1);
    f.at(Some(2.0), false);
    stopped(&did, Stage::Solve, "a");
    assert!(f.arrows(Some(7)).is_empty(), "no loads of another moment");
    assert_eq!(started(&did), (Stage::Setup, "a".into(), Some(2.0)));
    f.at(Some(3.0), false);
    stopped(&did, Stage::Setup, "a");
    assert_eq!(started(&did), (Stage::Setup, "a".into(), Some(3.0)));
    answer.send(Ok(setup("a", Some(7), Some(3.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    assert_eq!(started(&did).0, Stage::Solve);
    let late = |study: &str, time: f64, stage: Stage| runs::Finished {
        asked: Ask { model: m.clone(), study: study.into(), time: Some(time), stage },
        result: Ok(Ok(whole(study, Some(7), Some(time)))),
    };
    assert!(!f.take(late("a", 2.0, Stage::Solve), Some(7)), "of t = 2");
    assert!(!f.take(late("a", 3.0, Stage::Setup), Some(7)), "of the setup, while the solve runs");
    assert!(!f.take(late("b", 3.0, Stage::Solve), Some(7)), "of study b");
    assert_eq!((f.arrows(Some(7)).len(), f.running()), (1, Some(Stage::Solve)), "still the loads, still solving");
    f.choose("b").unwrap();
    stopped(&did, Stage::Solve, "a");
    assert!(f.arrows(Some(7)).is_empty());
    assert_eq!(started(&did), (Stage::Setup, "b".into(), Some(3.0)));
    answer.send(Ok(setup("b", Some(7), Some(3.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    assert_eq!(started(&did).0, Stage::Solve);
    f.forget();
    stopped(&did, Stage::Solve, "b");
    f.shown(&m, Some(3.0), None, written(&m));
    assert_eq!(started(&did), (Stage::Setup, "b".into(), Some(3.0)));
    f.close();
    stopped(&did, Stage::Setup, "b");
    assert!(f.running().is_none() && f.arrows(None).is_empty());
    f.shown(&m, Some(3.0), None, written(&m));
    f.set_on(true);
    assert_eq!(started(&did), (Stage::Setup, "a".into(), Some(3.0)));
    answer.send(Ok(setup("a", Some(7), Some(3.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    assert_eq!(started(&did).0, Stage::Solve);
    drop(f);
    assert_eq!(did.try_recv().unwrap(), Did::Stopped(Stage::Solve, "a".into()), "stopped before drop returned");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_whole_answer_is_drawn_again_for_the_same_files_with_no_run() {
    let dir = std::env::temp_dir().join(format!("ink-app-forces-two-kept-{}", std::process::id()));
    let m = model(&dir, "a.ink", "(study a (shape x))\n(study b (shape x))");
    let (job, answer, did) = staged();
    let mut f = Forces::with_job(Some(job));
    let both = |f: &mut Forces, study: &str, t: f64| {
        assert_eq!(started(&did), (Stage::Setup, study.into(), Some(t)));
        answer.send(Ok(setup(study, Some(7), Some(t)))).unwrap();
        assert!(wait_with(f, Some(7)));
        assert_eq!(started(&did), (Stage::Solve, study.into(), Some(t)));
        answer.send(Ok(whole(study, Some(7), Some(t)))).unwrap();
        assert!(wait_with(f, Some(7)));
        assert_eq!(f.overlay(Some(7)).unwrap().status, ForceStatus::Shown);
    };
    f.shown(&m, Some(0.0), Some(7), written(&m));
    f.set_on(true);
    both(&mut f, "a", 0.0);
    f.at(Some(1.0), false);
    both(&mut f, "a", 1.0);
    f.at(Some(0.0), false);
    assert_eq!((f.arrows(Some(7)).len(), f.overlay(Some(7)).unwrap().status, f.running()), (3, ForceStatus::Shown, None));
    nothing_more(&did);
    f.choose("b").unwrap();
    assert_eq!(started(&did).0, Stage::Setup);
    f.choose("a").unwrap();
    assert_eq!(did.recv_timeout(SOON).unwrap(), Did::Stopped(Stage::Setup, "b".into()));
    assert_eq!(f.arrows(Some(7)).len(), 3);
    nothing_more(&did);
    f.shown(&m, Some(0.0), Some(8), written(&m));
    assert_eq!(started(&did), (Stage::Setup, "a".into(), Some(0.0)));
    f.shown(&m, Some(1.0), None, written(&m));
    assert_eq!(did.recv_timeout(SOON).unwrap(), Did::Stopped(Stage::Setup, "a".into()));
    assert_eq!(started(&did), (Stage::Setup, "a".into(), Some(1.0)));
    f.shown(&m, Some(2.0), Some(7), written(&m));
    assert_eq!(did.recv_timeout(SOON).unwrap(), Did::Stopped(Stage::Setup, "a".into()));
    assert_eq!(started(&did).0, Stage::Setup);
    answer.send(Ok(setup("a", Some(7), Some(2.0)))).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    assert_eq!(started(&did).0, Stage::Solve);
    answer.send(Err("out of memory".into())).unwrap();
    assert!(wait_with(&mut f, Some(7)));
    f.at(Some(1.0), false);
    assert_eq!(f.arrows(Some(7)).len(), 3, "t = 1, kept");
    f.at(Some(2.0), false);
    assert_eq!(started(&did), (Stage::Setup, "a".into(), Some(2.0)));
    let _ = std::fs::remove_dir_all(&dir);
}
