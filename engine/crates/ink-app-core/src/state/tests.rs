use std::time::Duration;

use super::*;
use crate::assembly::test_robot;

const BEAM: &str = "root/arm/beam";
const CLAW: &str = "root/arm/claw-roller";
const ROLLER: &str = "root/intake/roller-1";

fn state() -> AppState {
    AppState::new(test_robot())
}

#[test]
fn lines_and_the_head_say_mass_as_far_as_it_is_known() {
    let mut s = state();
    let pm = |g: f64| PartMass { mass_g: g, center_mm: Some([0.0; 3]), rough: false };
    let masses = [("root/intake/roller-1", 5.0), ("root/intake/roller-2", 5.0 + 1e-9), ("root/drivetrain/wheel-1", 20.0), ("root/drivetrain/wheel-2", 30.0)];
    s.set_masses(MassStatus::Done(None), masses.iter().map(|&(id, g)| (id.to_owned(), pm(g))).collect(), HashSet::new());
    let line = |s: &AppState, id: &str| s.bom().iter().find(|l| l.part_ids.iter().any(|p| p == id)).unwrap().clone();
    let rollers = line(&s, ROLLER);
    assert_eq!((rollers.mass_g, rollers.mass_text()), (Some(5.0), Some((Some("5.00 g each".into()), "10.0 g".into()))));
    let wheels = line(&s, "root/drivetrain/wheel-1");
    assert_eq!((wheels.qty, wheels.weighed, wheels.mass_g, wheels.mass_text()), (4, 2, None, None));
    assert_eq!(mass_label(&s.mass_status, s.bom(), 0).as_deref(), Some("60.0 g (4/11 parts)"));
    assert_eq!(mass_label(&s.mass_status, std::iter::once(&rollers), 0).as_deref(), Some("10.0 g"), "of the lines shown");
    s.set_masses(MassStatus::Done(None), HashMap::new(), HashSet::new());
    assert_eq!(mass_label(&s.mass_status, s.bom(), 0).as_deref(), Some("No densities"));
    let all_ids: HashSet<String> = s.assembly.parts.iter().map(|p| p.id.clone()).collect();
    s.set_masses(MassStatus::Done(None), HashMap::new(), all_ids);
    assert_eq!(mass_label(&s.mass_status, s.bom(), 0).as_deref(), Some("Unbounded"));
    let one_unbounded: HashSet<String> = [ROLLER.to_owned()].into_iter().collect();
    s.set_masses(MassStatus::Done(None), HashMap::new(), one_unbounded);
    assert_eq!(mass_label(&s.mass_status, s.bom(), 0).as_deref(), Some("Mass unknown"));
    for (status, said) in [
        (MassStatus::Weighing, Some("Weighing…")),
        (MassStatus::Failed("x".into()), Some("Mass unknown")),
        (MassStatus::Moving, None),
        (MassStatus::NoCli, None),
        (MassStatus::Nothing, None),
    ] {
        s.set_masses(status, HashMap::new(), HashSet::new());
        assert_eq!(mass_label(&s.mass_status, s.bom(), 0).as_deref(), said);
    }
}

fn news() -> Vec<AgentEvent> {
    let check = |name: &str, subsystem: Option<&str>, status| AgentEvent::Check(CheckRun { name: name.into(), subsystem: subsystem.map(Into::into), status, ..Default::default() });
    vec![
        AgentEvent::BotAssigned { subsystem: "arm".into(), bot: "Arm Bot".into() },
        check("Interference", None, CheckStatus::Pass),
        check("Hinge shaft bending", Some("intake"), CheckStatus::Warn),
        check("Arm pivot torque", Some("arm"), CheckStatus::Fail),
        AgentEvent::Health { subsystem: "arm".into(), health: Health::Fail },
    ]
}

fn with_news() -> AppState {
    let mut s = state();
    news().into_iter().for_each(|e| s.apply(e));
    s
}

#[test]
fn focus_scopes_breadcrumb_bom_and_ghosting() {
    let mut s = state();
    assert_eq!(s.breadcrumb(), vec!["ridgeback"]);
    let all = s.bom().iter().map(|l| l.qty).sum::<usize>();
    assert_eq!(all, s.assembly.parts.len());

    let change = s.focus(Some("arm"));
    assert_eq!(change.focus, Some(Some("arm".into())));
    assert_eq!(s.breadcrumb(), vec!["ridgeback", "Arm"]);
    assert!(s.bom().iter().all(|l| l.part_ids.iter().all(|id| s.assembly.part(id).unwrap().subsystem == "arm")));
    assert!(s.in_scope("arm"));
    assert!(!s.in_scope("drivetrain"), "drawn ghosted");

    let change = s.focus(Some("arm"));
    assert_eq!(change.focus, Some(None));
    assert_eq!(s.scope, Scope::Project);
    assert!(s.in_scope("drivetrain"));
}

#[test]
fn unknown_subsystem_focuses_the_machine() {
    let mut s = state();
    s.focus(Some("arm"));
    s.focus(Some("no-such"));
    assert_eq!(s.scope, Scope::Project);
}

#[test]
fn bom_groups_by_kind() {
    let mut s = state();
    s.focus(Some("drivetrain"));
    let wheels = s.bom().iter().find(|l| l.sku == "wheel").unwrap();
    assert_eq!(wheels.qty, 4);
    assert_eq!(wheels.part_ids, ["root/drivetrain/wheel-1", "root/drivetrain/wheel-2", "root/drivetrain/wheel-3", "root/drivetrain/wheel-4"]);
}

#[test]
fn filter_bom_matches_tokens_across_name_group_and_paths() {
    let s = state();
    let bom = s.bom();
    assert_eq!(filter_bom(bom, "   ").len(), bom.len());

    let wheels = filter_bom(bom, "WHEEL");
    assert_eq!(wheels.len(), 1);
    assert_eq!(bom[wheels[0].0].sku, "wheel");

    let arm_beam = filter_bom(bom, "arm beam");
    assert_eq!(arm_beam.len(), 1);
    assert_eq!(arm_beam[0].1.part_ids, ["root/arm/beam"]);

    let roller = filter_bom(bom, "roller-1");
    assert_eq!(roller.len(), 1);
    assert!(roller[0].1.part_ids.contains(&ROLLER.to_string()));

    assert!(filter_bom(bom, "nonexistent-bolt-xyz").is_empty());
}

#[test]
fn focusing_elsewhere_drops_the_selection() {
    let mut s = state();
    let c = s.select(Some(BEAM), Some([1.0, 2.0, 3.0]));
    assert_eq!(c.selection, Some(Some(BEAM.into())));
    assert_eq!(s.selection.as_ref().unwrap().subsystem, "arm");
    assert_eq!(s.focus(Some("arm")).selection, None);
    assert!(s.selection.is_some());
    let c = s.focus(Some("intake"));
    assert_eq!(c.selection, Some(None));
    assert!(s.selection.is_none());
}

#[test]
fn selection_is_scoped_and_toggles_from_the_list() {
    let mut s = state();
    s.focus(Some("intake"));
    s.select(Some(BEAM), None);
    assert!(s.selection.is_none(), "a ghosted part cannot be selected");
    s.select(Some(ROLLER), None);
    assert_eq!(s.selection.as_ref().unwrap().part_id, ROLLER);
    s.select(Some(ROLLER), None);
    assert!(s.selection.is_none(), "choosing it again in the list lets it go");
    s.select(Some(ROLLER), Some([0.0; 3]));
    s.select(Some(ROLLER), Some([0.0; 3]));
    assert!(s.selection.is_some(), "clicking it again in 3D keeps it");
    s.select(None, None);
    assert!(s.selection.is_none());
}

#[test]
fn active_bot_follows_scope() {
    let mut s = state();
    assert_eq!(s.active_bot().name, LEAD_BOT);
    s.apply(AgentEvent::BotAssigned { subsystem: "arm".into(), bot: "Arm Bot".into() });
    s.focus(Some("arm"));
    assert_eq!(s.active_bot().name, "Arm Bot");
    s.focus(Some("intake"));
    assert_eq!(s.active_bot().name, LEAD_BOT, "no specialist: the Lead answers");
}

#[test]
fn sending_opens_the_chat_and_carries_context() {
    let mut s = state();
    s.chat_open = false;
    assert_eq!(s.send("   "), None);
    s.focus(Some("arm"));
    s.select(Some(CLAW), None);
    let r = s.send(" make it grip harder ").unwrap();
    assert_eq!(r.text, "make it grip harder");
    assert_eq!(r.scope, Scope::Subsystem("arm".into()));
    assert_eq!(r.selection.as_deref(), Some(CLAW));
    assert_eq!(r.bot, LEAD_BOT);
    assert!(s.chat_open);
}

#[test]
fn mock_agent_round_trip() {
    let mut s = with_news();
    let mut agent = MockAgent::new(Duration::ZERO);
    assert!(agent.poll().is_empty(), "nothing said until asked");

    s.focus(Some("arm"));
    let r = s.send("why is it failing").unwrap();
    assert_eq!(r.bot, "Arm Bot");
    agent.send(r);
    let events = agent.poll();
    let mid = events.iter().position(|e| matches!(e, AgentEvent::ReplyStart { .. })).unwrap();
    for e in events[..mid].iter().cloned() {
        s.apply(e);
    }
    assert_eq!(s.helpers.len(), 1);
    assert_eq!(s.subsystem("arm").unwrap().health, Health::Busy);
    assert!(s.checks.iter().any(|c| c.status == CheckStatus::Running));
    for e in events[mid..].iter().cloned() {
        s.apply(e);
    }
    assert!(s.helpers.is_empty());
    assert_eq!(s.subsystem("arm").unwrap().health, Health::Pass);
    assert!(s.checks.iter().all(|c| c.status != CheckStatus::Running), "the run was replaced by its result");
    let last = s.chat.last().unwrap();
    assert_eq!(last.from, Speaker::Bot("Arm Bot".into()));
    assert!(!last.streaming);
    assert!(last.text.starts_with("Looking at the arm."), "{}", last.text);
    assert_eq!(s.subsystem("arm").unwrap().bot.as_ref().unwrap().status, BotStatus::Idle);
}

#[test]
fn checks_follow_scope() {
    let mut s = with_news();
    let n_all = s.checks_in_scope().len();
    s.focus(Some("intake"));
    let names: Vec<_> = s.checks_in_scope().iter().map(|c| c.name.clone()).collect();
    assert!(names.contains(&"Hinge shaft bending".to_string()));
    assert!(names.contains(&"Interference".to_string()), "machine-wide checks show everywhere");
    assert!(!names.contains(&"Arm pivot torque".to_string()));
    assert!(names.len() < n_all);
}

#[test]
fn play_runs_to_the_end_and_stops() {
    let mut s = state();
    assert_eq!(s.advance(0.1), None, "paused: time stays");
    s.toggle_play();
    let mut last = None;
    for _ in 0..100 {
        if let Some(c) = s.advance(0.1) {
            last = c.time;
        }
    }
    assert_eq!(last, Some(4.0));
    assert!(!s.playing);
    let c = s.toggle_play().unwrap();
    assert_eq!(c.time, Some(0.0));
}

#[test]
fn a_new_model_keeps_what_still_names_something() {
    let mut s = with_news();
    s.focus(Some("arm"));
    s.select(Some(BEAM), Some([1.0, 2.0, 3.0]));
    s.set_time(3.0);
    s.send("keep this").unwrap();
    let chat = s.chat.len();
    assert_eq!(chat, 1);
    let c = s.set_assembly(test_robot());
    assert_eq!(c.focus, Some(Some("arm".into())));
    assert_eq!(c.selection, Some(Some(BEAM.into())));
    assert_eq!(s.subsystem("arm").unwrap().health, Health::Fail, "health kept");
    assert_eq!(s.subsystem("arm").unwrap().bot.as_ref().unwrap().name, "Arm Bot", "bot kept");
    assert_eq!((s.chat.len(), s.time), (chat, 3.0));
    let labels: Vec<String> = ["left", "right"].iter().map(|l| l.to_string()).collect();
    let c = s.set_assembly(crate::assembly::from_labels(std::path::Path::new("plates.ink"), &labels, None));
    assert_eq!((c.focus, c.selection, c.time), (Some(None), Some(None), Some(0.0)));
    assert_eq!(s.scope, Scope::Project);
    assert!(s.selection.is_none());
    assert_eq!(s.subsystems.len(), 1);
    assert_eq!(s.bom().len(), 2);
    assert_eq!(s.chat.len(), chat, "the conversation stays with another model");
    let r = s.send("what is this").unwrap();
    assert_eq!((r.selection, r.selection_point), (None, None));
}

#[test]
fn the_empty_stage_has_no_parts_and_still_talks() {
    let mut s = AppState::new(Assembly::empty());
    assert!(s.bom().is_empty() && s.checks_in_scope().is_empty() && s.subsystems.is_empty());
    assert_eq!(s.focus(Some("arm")).focus, Some(None), "nothing to focus");
    assert_eq!(s.select(Some(BEAM), None).selection, Some(None), "nothing to select");
    assert_eq!(s.set_time(2.0).time, Some(0.0), "no motion");
    assert_eq!(s.toggle_play(), None);
    assert!(s.chat_open);
    assert_eq!(s.send("how do I open a model?").map(|r| r.bot), Some(LEAD_BOT.into()));
}

#[test]
fn the_request_carries_where_the_part_was_clicked() {
    let mut s = state();
    s.select(Some(BEAM), Some([1.0, 2.0, 3.0]));
    let r = s.send("thicker").unwrap();
    assert_eq!(r.selection_subsystem.as_deref(), Some("arm"));
    assert_eq!(r.selection_point, Some([1.0, 2.0, 3.0]));
}

#[test]
fn a_reply_keeps_streaming_past_a_note_or_a_new_message() {
    let mut s = state();
    s.apply(AgentEvent::ReplyStart { bot: LEAD_BOT.into() });
    s.apply(AgentEvent::ReplyChunk { text: "The plate ".into() });
    s.note("Ink", "The last save would not open.");
    s.apply(AgentEvent::ReplyChunk { text: "is 20 mm".into() });
    s.send("and the screws?").unwrap();
    s.apply(AgentEvent::ReplyChunk { text: " thick.".into() });
    s.apply(AgentEvent::ReplyEnd);
    let lines: Vec<(&str, bool)> = s.chat.iter().map(|m| (m.text.as_str(), m.streaming)).collect();
    assert_eq!(lines, [("The plate is 20 mm thick.", false), ("The last save would not open.", false), ("and the screws?", false)]);
    s.apply(AgentEvent::ReplyEnd);
    s.apply(AgentEvent::ReplyChunk { text: "lost".into() });
    assert!(s.chat.iter().all(|m| !m.text.contains("lost")));
}

#[test]
fn time_is_never_set_outside_the_span_or_to_nan() {
    let mut s = state();
    s.set_time(2.0);
    assert_eq!(s.set_time(f64::NAN).time, Some(2.0), "NaN is ignored");
    assert_eq!(s.set_time(f64::INFINITY).time, Some(2.0));
    assert_eq!(s.set_time(-5.0).time, Some(0.0));
    let mut backwards = test_robot();
    backwards.time_span = (4.0, 1.0);
    s.set_assembly(backwards);
    assert_eq!(s.assembly.time_span, (1.0, 4.0));
    assert_eq!(s.set_time(9.0).time, Some(4.0));
    let mut nan = test_robot();
    nan.time_span = (f64::NAN, 3.0);
    let c = s.set_assembly(nan);
    assert_eq!((s.assembly.time_span, c.time), ((0.0, 0.0), Some(0.0)));
    assert_eq!(AppState::new(Assembly { time_span: (2.0, f64::NAN), ..test_robot() }).assembly.time_span, (0.0, 0.0));
}

#[test]
fn a_reload_renames_the_selected_part() {
    let mut s = state();
    s.select(Some(BEAM), None);
    let mut renamed = test_robot();
    renamed.parts.iter_mut().find(|p| p.id == BEAM).unwrap().name = "Main beam".into();
    s.set_assembly(renamed);
    assert_eq!(s.selection.as_ref().map(|x| x.name.as_str()), Some("Main beam"));
}

#[test]
fn the_parts_list_follows_scope_and_model_though_made_once() {
    let mut s = state();
    assert_eq!(s.bom().iter().map(|l| l.qty).sum::<usize>(), 11);
    assert!(std::ptr::eq(s.bom(), s.bom()), "made once while nothing changes");
    s.focus(Some("drivetrain"));
    assert_eq!(s.bom().iter().map(|l| l.qty).sum::<usize>(), 6);
    s.focus(None);
    s.set_assembly(crate::assembly::from_labels(std::path::Path::new("p.ink"), &["a".to_string()], None));
    assert_eq!(s.bom().len(), 1);
}

#[test]
fn model_checks_replace_their_last_run_and_leave_the_agents() {
    let mut s = with_news();
    let agents = s.checks.len();
    let model = |name: &str, status| CheckRun { name: name.into(), status, ..Default::default() };
    s.set_model_checks(vec![model("Body sheet", CheckStatus::Warn), model("Published mass of arm", CheckStatus::Fail)]);
    assert_eq!(s.checks.len(), agents + 2);
    assert!(s.checks.iter().filter(|c| c.source == CheckSource::Model).count() == 2);
    s.set_model_checks(vec![model("Published mass of arm", CheckStatus::Pass)]);
    assert_eq!(s.checks.len(), agents + 1, "the last run's are gone");
    s.set_model_checks(Vec::new());
    assert_eq!(s.checks.len(), agents, "the agents' stay");
}

#[test]
fn mock_agent_paces_its_events() {
    let mut s = state();
    let mut a = MockAgent::new(Duration::from_secs(3600));
    a.send(s.send("hi").unwrap());
    assert!(a.poll().is_empty(), "nothing is due yet");
}

#[test]
fn mock_agent_cancel_closes_active_turn_and_releases_markup() {
    let mut s = state();
    let mut a = MockAgent::new(Duration::from_secs(3600));
    let mut r1 = s.send("first question").unwrap();
    r1.markup_id = Some(11);
    a.send(r1);
    for ev in a.queue.drain(..6).collect::<Vec<_>>() {
        s.apply(ev);
    }
    assert!(s.agent_busy());
    assert_eq!(s.helpers.len(), 1);
    assert!(s.chat.last().unwrap().streaming);

    let mut r2 = s.send("second question").unwrap();
    r2.markup_id = Some(22);
    a.send(r2);

    a.cancel();
    let events = a.poll();
    let mut released = Vec::new();
    for ev in events {
        if let AgentEvent::MarkupReleased(id) = ev {
            released.push(id);
        }
        s.apply(ev);
    }
    assert_eq!(released, [11, 22], "both active and queued markup pins must release");
    assert!(!s.agent_busy(), "bot must return to Idle");
    assert!(s.helpers.is_empty(), "active helper must finish");
    assert!(s.chat.iter().all(|m| !m.streaming), "streaming reply must close");
    assert!(s.checks.iter().all(|c| c.status != CheckStatus::Running), "no check left stuck Running");

    let mut s2 = state();
    s2.focus(Some("arm"));
    let mut a2 = MockAgent::new(Duration::from_secs(3600));
    a2.send(s2.send("check arm").unwrap());
    for ev in a2.queue.drain(..3).collect::<Vec<_>>() {
        s2.apply(ev);
    }
    a2.cancel();
    for ev in a2.poll() {
        s2.apply(ev);
    }
    assert_eq!(s2.checks.last().unwrap().status, CheckStatus::Warn);
    assert_eq!(s2.subsystem("arm").unwrap().health, Health::Warn);

    let mut s3 = state();
    s3.focus(Some("arm"));
    let mut a3 = MockAgent::new(Duration::from_secs(3600));
    a3.send(s3.send("check arm").unwrap());
    while let Some(ev) = a3.queue.pop_front() {
        let done = matches!(&ev, AgentEvent::Check(c) if c.status == CheckStatus::Pass);
        s3.apply(ev);
        if done {
            break;
        }
    }
    a3.cancel();
    for ev in a3.poll() {
        s3.apply(ev);
    }
    assert_eq!(s3.checks.last().unwrap().status, CheckStatus::Pass);
    assert_eq!(s3.subsystem("arm").unwrap().health, Health::Pass);
}
