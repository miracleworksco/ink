use std::sync::Arc;

use super::*;

#[test]
fn viewer_open_opens_a_project_file_and_refuses_others() {
    let (mut c, _) = core("open");
    let err = |c: &mut AppCore, f: &str| open(c, f).unwrap_err().to_string();
    assert!(err(&mut c, "notes.txt").contains("is not a .ink"));
    assert!(err(&mut c, "missing.ink").contains("no file missing.ink"));
    assert_eq!(c.loads, 0);
    open(&mut c, "a.ink").unwrap();
    assert!(c.has_model());
    assert_eq!((c.loads, c.state.assembly.parts.len()), (1, test_robot().parts.len()));
    let s = ask(&mut c, ViewerCall::State);
    assert_eq!((s.file.as_deref(), s.target.as_deref()), (Some("a.ink"), Some("a")), "said relative to the project");
    assert_eq!(s.build, BuildStatus::Ok { checks_passed: 0, checks_failed: 0 });
    assert_eq!(s.subsystems, ["drivetrain", "intake", "elevator", "arm"]);
    assert!(s.camera.is_some());
}

#[test]
fn a_file_that_will_not_open_is_said_in_the_chat() {
    let (mut c, _) = core("fails");
    c.open_path(Path::new("/nowhere/x.ink"));
    c.tick(0.016);
    assert_eq!(c.failed_loads, 1);
    assert!(c.state.chat.last().unwrap().text.starts_with("Would not open: no file"), "{:?}", c.state.chat);
    assert!(!c.has_model(), "still the empty stage");
}

#[test]
fn viewer_open_refuses_paths_out_of_the_project() {
    let (mut c, _) = core("traversal");
    let outside = std::env::temp_dir().join(format!("ink-app-core-outside-{}.ink", std::process::id()));
    std::fs::write(&outside, "(body x (shape (box 1 1 1)))").unwrap();
    let escape = format!("../{}", outside.file_name().unwrap().to_str().unwrap());
    for f in [escape.as_str(), outside.to_str().unwrap(), "/etc/passwd.ink"] {
        let e = open(&mut c, f).unwrap_err().to_string();
        assert!(e.contains("is outside the project"), "{f}: {e}");
    }
    assert_eq!(c.loads, 0, "nothing opened");
    let inside = c.project.join("a.ink");
    open(&mut c, inside.to_str().unwrap()).unwrap();
    assert_eq!(c.loads, 1);
    let _ = std::fs::remove_file(outside);
}

#[test]
fn opening_another_model_lets_go_of_what_was_alone() {
    let (mut c, seen) = core("solo-open");
    open(&mut c, "a.ink").unwrap();
    c.select(Some("root/arm/beam"));
    c.toggle_solo_selected();
    assert_eq!(seen.borrow().solo.as_deref(), Some(&["root/arm/beam".to_string()][..]));
    open(&mut c, "b.ink").unwrap();
    assert!(c.solo.is_none() && seen.borrow().solo.is_none(), "the new model is not ghosted");
    let s = ask(&mut c, ViewerCall::State);
    assert!(!s.ghosting);
}

#[test]
fn build_status_is_the_loads_own() {
    let (mut c, seen) = core("status");
    let a = c.project.join("a.ink");
    c.open_path(&a);
    assert_eq!(ask(&mut c, ViewerCall::State).build, BuildStatus::Building, "opening, before the view says");
    c.tick(0.016);
    assert_eq!(ask(&mut c, ViewerCall::State).build, BuildStatus::Ok { checks_passed: 0, checks_failed: 0 });
    c.select(Some("root/arm/beam"));
    c.set_solo(Some(vec!["root/arm/beam".into()]));
    seen.borrow_mut().events.push_back(ViewEvent::Failed { message: "bad save".into(), kept: true });
    c.tick(0.016);
    assert!(c.state.selection.is_some() && c.solo.is_some() && !c.state.assembly.parts.is_empty());
    assert!(matches!(ask(&mut c, ViewerCall::State).build, BuildStatus::Ok { .. }));
    seen.borrow_mut().events.push_back(ViewEvent::Failed { message: "no such body\nmore".into(), kept: false });
    c.tick(0.016);
    assert!(c.state.selection.is_none() && c.solo.is_none() && seen.borrow().solo.is_none() && c.state.assembly.parts.is_empty());
    assert_eq!(ask(&mut c, ViewerCall::State).build, BuildStatus::Failed { message: "Would not open: no such body".into() });
    assert_eq!(c.model_title(), "");
}

#[test]
fn a_model_with_no_parts_replaces_the_last() {
    let (mut c, seen) = core("no-parts");
    open(&mut c, "a.ink").unwrap();
    c.select(Some("root/arm/beam"));
    let file = c.project.join("b.ink");
    seen.borrow_mut().events.push_back(ViewEvent::Loaded(assembly::from_labels(&file, &[], None)));
    c.tick(0.016);
    assert!(c.state.assembly.parts.is_empty() && c.state.selection.is_none() && c.state.bom().is_empty(), "none of a.ink's parts stay");
    assert_eq!(c.state.assembly.file, file);
    assert!(c.state.chat.last().unwrap().text.ends_with("has no parts to show."));
}

fn elsewhere(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ink-app-core-elsewhere-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("x.ink"), "(body x (shape (box 1 1 1)))").unwrap();
    dir.canonicalize().unwrap()
}

#[test]
fn a_model_outside_the_project_names_its_real_folder() {
    let (mut c, _) = core("outside");
    let away = elsewhere("outside");
    assert_eq!(c.outside_project_dir(), None, "the empty stage");
    let own = c.project.join("a.ink");
    c.open_path(&own);
    assert_eq!(c.outside_project_dir(), None, "the project's own");
    c.open_path(&away.join("x.ink"));
    assert_eq!(c.outside_project_dir(), Some(away.clone()));
    c.open_text("(body p (shape (box 2 2 2)))");
    assert_eq!(c.outside_project_dir(), None);
    #[cfg(unix)]
    {
        let alias = std::env::temp_dir().join(format!("ink-app-core-outside-alias-{}", std::process::id()));
        let link = c.project.join("away");
        let _ = (std::fs::remove_file(&alias), std::fs::remove_file(&link));
        std::os::unix::fs::symlink(&c.project, &alias).unwrap();
        std::os::unix::fs::symlink(&away, &link).unwrap();
        c.open_path(&alias.join("a.ink"));
        assert_eq!(c.outside_project_dir(), None, "the project by another name");
        c.open_path(&link.join("x.ink"));
        assert_eq!(c.outside_project_dir(), Some(away.clone()), "a link out of the project");
        assert!(c.switch_project(&away));
        let shown = c.viewer_state().file.expect("open model path");
        assert_eq!(shown, "x.ink", "canonicalized path inside new project");
        assert!(open(&mut c, &shown).is_ok(), "viewer_open accepts viewer_state.file after symlink switch");
        let sub_a = away.join("sub_a");
        let outside_hop = std::env::temp_dir().join(format!("ink-app-core-hop-{}", std::process::id()));
        let _ = (std::fs::remove_dir_all(&sub_a), std::fs::remove_dir_all(&outside_hop));
        std::fs::create_dir_all(&sub_a).unwrap();
        std::fs::create_dir_all(&outside_hop).unwrap();
        std::os::unix::fs::symlink(&outside_hop, sub_a.join("jump")).unwrap();
        std::os::unix::fs::symlink(&away, outside_hop.join("back")).unwrap();
        assert!(c.switch_project(&sub_a));
        c.open_path(&sub_a.join("jump").join("back").join("x.ink"));
        assert_eq!(c.outside_project_dir(), Some(away.clone()));
        assert!(c.switch_project(&away));
        let shown_hop = c.viewer_state().file.expect("open model path through hop");
        assert_eq!(shown_hop, "x.ink", "canonical strip beats lexical symlink-hop prefix");
        assert!(open(&mut c, &shown_hop).is_ok());
        std::fs::write(away.join("model.txt"), "(body m (shape (box 1 1 1)))").unwrap();
        std::os::unix::fs::symlink(away.join("model.txt"), away.join("model.ink")).unwrap();
        assert!(open(&mut c, "model.ink").is_ok());
        let shown_txt = c.viewer_state().file.expect("in-project symlink path");
        assert_eq!(shown_txt, "model.ink", "in-project .ink symlink keeps its .ink name");
        assert!(open(&mut c, &shown_txt).is_ok());
        let proj_alias = std::env::temp_dir().join(format!("ink-app-core-proj-alias-{}", std::process::id()));
        let _ = std::fs::remove_file(&proj_alias);
        std::os::unix::fs::symlink(&away, &proj_alias).unwrap();
        c.project = proj_alias.clone();
        assert!(open(&mut c, &away.join("model.ink").display().to_string()).is_ok());
        let shown_via_alias = c.viewer_state().file.expect("in-project symlink path via aliased project");
        assert_eq!(shown_via_alias, "model.ink", "aliased project keeps .ink symlink name");
        assert!(open(&mut c, &shown_via_alias).is_ok());
        let _ = (std::fs::remove_file(&proj_alias), std::fs::remove_file(away.join("model.ink")), std::fs::remove_file(away.join("model.txt")));
        let _ = (std::fs::remove_dir_all(&sub_a), std::fs::remove_dir_all(&outside_hop));
        assert!(c.switch_project(own.parent().unwrap()));
        let nested = c.project.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let dangling = nested.join("dangling.ink");
        let _ = std::fs::remove_file(&dangling);
        std::os::unix::fs::symlink(away.join("missing.ink"), &dangling).unwrap();
        c.open_path(&dangling);
        assert_eq!(c.outside_project_dir(), None, "broken symlink in nested project dir must not offer switch");
        let _ = (std::fs::remove_file(&alias), std::fs::remove_file(&link), std::fs::remove_dir_all(&nested));
    }
    c.open_path(Path::new("nonexistent-bare-model.ink"));
    assert_eq!(c.outside_project_dir(), None);
    c.open_path(&away.join("x.ink"));
    assert!(c.switch_project(&away));
    assert_eq!(c.outside_project_dir(), None);
    let _ = std::fs::remove_dir_all(away);
}

#[test]
fn switching_the_project_starts_a_new_session_there_and_keeps_the_model() {
    use crate::state::{BotStatus, CheckSource, Speaker};
    let home = project("switch");
    let away = elsewhere("switch");
    let made: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    let seen = Rc::new(RefCell::new(Seen::default()));
    let log = made.clone();
    let mut c = AppCore::new(Box::new(Fake(seen.clone())), home.clone(), Vec::new(), move |_, dir| {
        log.borrow_mut().push(dir.to_path_buf());
        Box::new(MockAgent::new(Duration::from_millis(20)))
    });
    checking(&mut c);
    c.open_path(&away.join("x.ink"));
    tick_until(&mut c, |c| model_checks(c) > 0);
    assert_eq!(c.outside_project_dir(), Some(away.clone()));
    c.select(Some("root/arm/beam"));
    let camera = c.backend.camera();
    let checks = model_checks(&c);

    c.toggle_markup_mode();
    c.markup_press(40.0, 150.0, (400, 300));
    c.markup_drag(80.0, 190.0, (400, 300));
    assert!(c.markup_release((400, 300)));
    c.send("check this clearance");
    tick_until(&mut c, |c| c.state.agent_busy() && c.state.checks.iter().any(|x| x.source == CheckSource::Agent));
    assert!(c.state.agent_busy() && !c.state.helpers.is_empty());
    c.cancel_agent();
    assert!(c.cancelling());
    let (old_viewer, old_store) = (Arc::downgrade(&c.viewer), Arc::downgrade(&c.markup_store));

    assert_eq!(c.state.session, 0);
    assert!(c.switch_project(&away));
    assert_eq!(c.state.session, 1);
    assert_eq!(*made.borrow(), [home.clone(), away.clone()]);
    assert_eq!(c.project, away);
    assert!(old_viewer.upgrade().is_none() && old_store.upgrade().is_none(), "nothing of the old session's viewer or pinned markup is kept");
    let only_note = |c: &AppCore| c.state.chat.len() == 1 && c.state.chat[0].text.contains("now work in") && c.state.chat[0].text.contains(&away.display().to_string());
    assert!(only_note(&c), "{:?}", c.state.chat);
    assert!(!c.state.agent_busy() && !c.cancelling() && c.state.helpers.is_empty());
    assert!(c.state.checks.iter().all(|x| x.source == CheckSource::Model) && model_checks(&c) == checks, "the agents' checks go, the model's stay");
    assert!(c.model_shown() && c.state.assembly.file == away.join("x.ink"));
    assert_eq!(c.state.selection.as_ref().map(|s| s.part_id.as_str()), Some("root/arm/beam"));
    assert_eq!(c.backend.camera(), camera);
    assert_eq!(c.outside_project_dir(), None);
    for _ in 0..30 {
        c.tick(0.016);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(only_note(&c), "{:?}", c.state.chat);
    c.send("hello");
    tick_until(&mut c, |c| c.state.lead.status == BotStatus::Idle && c.state.chat.iter().any(|m| m.from == Speaker::Bot(crate::state::LEAD_BOT.into()) && !m.streaming));
    assert!(c.state.chat.iter().any(|m| m.text.contains("words heard")), "{:?}", c.state.chat);
    assert!(open(&mut c, "x.ink").is_ok());

    let before = c.state.chat.len();
    assert!(!c.switch_project(&away));
    assert_eq!(c.state.chat.len(), before);
    assert!(!c.switch_project(&away.join("x.ink")) && !c.switch_project(&away.join("missing")));
    assert!(c.state.chat.last().unwrap().text.contains("not a folder"));
    assert_eq!((c.project.clone(), made.borrow().len()), (away.clone(), 2));
    assert!(c.switch_project(&home));
    assert_eq!(c.state.session, 2);
    assert_eq!(c.outside_project_dir(), Some(away.clone()));
    assert_eq!(made.borrow().last(), Some(&home.canonicalize().unwrap()));
    drop(c);
    let _ = std::fs::remove_dir_all(away);
    let _ = std::fs::remove_dir_all(home);
}

#[cfg(target_os = "linux")]
#[test]
fn switching_the_project_reaps_the_old_agents_process() {
    use ink_agent::acp::AgentProvider;
    let (home, away) = (project("switch-reap"), elsewhere("switch-reap"));
    let pid = |dir: &Path| -> u32 {
        let t = std::time::Instant::now();
        loop {
            if let Some(p) = std::fs::read_to_string(dir.join("agent.pid")).ok().and_then(|p| p.trim().parse().ok()) {
                return p;
            }
            assert!(t.elapsed() < Duration::from_secs(10), "no agent started in {}", dir.display());
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let gone = |pid: u32| {
        let proc = Path::new("/proc").join(pid.to_string());
        let t = std::time::Instant::now();
        while proc.exists() && t.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(5));
        }
        !proc.exists()
    };
    let seen = Rc::new(RefCell::new(Seen::default()));
    let mut c = AppCore::new(Box::new(Fake(seen)), home.clone(), Vec::new(), |viewer, dir| {
        let script = format!("echo $$ > '{}'; exec sleep 30", dir.join("agent.pid").display());
        let provider = AgentProvider::new("hang", "Hanging agent", "/bin/sh", &["-c", &script]);
        Box::new(crate::live_agent::LiveAgentBridge::start(provider, dir.to_path_buf(), viewer, None, Vec::new()))
    });
    let first = pid(&home);
    c.send("hello while it starts");
    assert!(c.switch_project(&away));
    assert!(gone(first), "the old agent's process {first} was killed and reaped");
    let second = pid(&away);
    assert!(Path::new("/proc").join(second.to_string()).exists());
    drop(c);
    assert!(gone(second), "closing reaps the new agent's process {second}");
    let _ = std::fs::remove_dir_all(away);
    let _ = std::fs::remove_dir_all(home);
}

#[test]
fn opening_another_file_lets_go_of_the_last_at_once() {
    let (mut c, seen) = core("switch");
    checking(&mut c);
    open(&mut c, "a.ink").unwrap();
    tick_until(&mut c, |c| model_checks(c) > 0);
    c.select(Some("root/arm/beam"));
    c.toggle_solo_selected();
    seen.borrow_mut().events.push_back(ViewEvent::Reloading);
    seen.borrow_mut().events.push_back(ViewEvent::Failed { message: "bad".into(), kept: true });
    c.tick(0.016);
    assert!(c.state.selection.is_some() && c.solo.is_some() && !c.state.assembly.parts.is_empty());
    let b = c.project.join("b.ink");
    c.open_path(&b);
    assert!(c.state.selection.is_none() && c.solo.is_none() && seen.borrow().solo.is_none());
    assert!(c.state.assembly.parts.is_empty() && c.state.bom().is_empty() && model_checks(&c) == 0, "a.ink's parts and checks are gone");
    assert_eq!((c.state.assembly.file.as_path(), c.model_title()), (b.as_path(), "b"), "named until it has opened");
    assert_eq!(seen.borrow().selection.last(), Some(&None), "the view was told");
    c.tick(0.016);
    assert_eq!(c.state.assembly.parts.len(), test_robot().parts.len(), "then shown");
    c.select(Some("root/arm/beam"));
    c.open_path(&b);
    assert!(c.state.selection.is_some());
}

#[test]
fn each_app_pastes_into_its_own_folder() {
    let (mut a, _) = core("paste-a");
    let (mut b, _) = core("paste-b");
    assert_ne!(a.paste_dir(), b.paste_dir());
    assert!(a.open_text("(body a (shape (box 1 1 1)))") && b.open_text("(body b (shape (box 2 2 2)))"));
    let (pa, pb) = (a.paste_dir().join("pasted.ink"), b.paste_dir().join("pasted.ink"));
    assert_eq!(std::fs::read_to_string(&pa).unwrap(), "(body a (shape (box 1 1 1)))", "not overwritten by b's");
    a.tick(0.016);
    assert_eq!(a.state.assembly.file, pa);
    let dir = a.paste_dir().to_path_buf();
    drop(a);
    assert!(!dir.exists(), "removed with its app");
    assert!(pb.is_file(), "b's untouched");
}

#[test]
fn cancel_agent_stops_active_turn_and_open_clears_camera_drag() {
    let dir = project("cancel-and-drag");
    let seen = Rc::new(RefCell::new(Seen::default()));
    let mut c = AppCore::new(Box::new(Fake(seen.clone())), dir.clone(), Vec::new(), |_, _| Box::new(MockAgent::new(Duration::from_millis(20))));
    let a = dir.join("a.ink");
    let b = dir.join("b.ink");
    c.open_path(&a);
    c.tick(0.016);

    c.send("inspect the frame");
    let t = std::time::Instant::now();
    while !c.state.agent_busy() && t.elapsed() < Duration::from_secs(2) {
        c.tick(0.016);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(c.state.agent_busy());
    assert!(!c.cancelling());

    c.cancel_agent();
    assert!(c.cancelling(), "cancelling flag is true until agent goes idle");
    c.tick(0.016);
    assert!(!c.state.agent_busy(), "cancel_agent stops the paced turn immediately");
    assert!(!c.cancelling(), "cancelling flag clears once idle");

    c.press(100.0, 100.0, false, true);
    assert!(c.drag.is_some());
    c.open_path(&b);
    assert!(c.drag.is_none(), "opening a model must clear any active camera drag");
    assert_eq!(seen.borrow().pointer.last(), Some(&Pointer::Up), "backend must receive Pointer::Up when drag is aborted by open");

    c.tick(0.016);
    c.select(Some("root/arm/beam"));
    assert_eq!(seen.borrow().selection.last(), Some(&Some("root/arm/beam".into())));
    let st = c.viewer_state();
    assert!(!st.notes.iter().any(|n| n.contains("not highlighted in 3D")), "{:?}", st.notes);
    let before_syncs = seen.borrow().selection.len();
    c.open_path(&b);
    c.tick(0.016);
    assert!(seen.borrow().selection.len() > before_syncs);
    assert_eq!(seen.borrow().selection.last(), Some(&Some("root/arm/beam".into())));
    std::fs::remove_dir_all(dir).unwrap();
}
