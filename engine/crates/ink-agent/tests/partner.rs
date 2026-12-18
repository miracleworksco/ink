mod common;

use agent_client_protocol::v1::schema::ContentBlock;
use common::*;
use ink_agent::acp::{AcpClient, AgentEvent, AgentProvider, PermissionPolicy};
use ink_agent::partner::*;
use ink_agent::viewer_mcp::{Selection, ViewerMcpServer, session_mcp_servers};

fn texts(blocks: &[ContentBlock]) -> Vec<String> {
    blocks
        .iter()
        .map(|b| match b {
            ContentBlock::Text(t) => t.text.clone(),
            _ => panic!("not text"),
        })
        .collect()
}

fn pick() -> Selection {
    Selection {
        part: "bracket_l".into(),
        subsystem: Some("gripper".into()),
        point: Some([12.5, 0.0, -40.125]),
        normal: Some([0.0, -0.0, 1.0]),
        material: None,
        density_kg_m3: None,
        mass_g: None,
        ..Default::default()
    }
}

#[test]
fn scope_switching_and_subsystem_bots() {
    let mut p = Partner::new("/proj", vec![]);
    assert_eq!(p.active_scope(), &Scope::Project);
    assert_eq!(p.active_bot().id, LEAD);

    let bot = p.set_active_scope(Scope::Subsystem("drivetrain".into())).clone();
    assert_eq!(bot.id, LEAD);
    assert_eq!(texts(&p.frame_turn(&bot, "why is this slipping?", None)), ["[Scope: the drivetrain subsystem]", "why is this slipping?"]);

    let id = p.assign_subsystem_bot("drivetrain").id.clone();
    assert_eq!(id, "subsystem:drivetrain");
    assert_eq!(p.assign_subsystem_bot("drivetrain").id, id, "assigning twice keeps one bot");
    p.assign_subsystem_bot("gripper");
    assert_eq!(p.subsystem_bots().count(), 2);
    let bot = p.active_bot().clone();
    assert_eq!(bot.id, id);
    assert_eq!(bot.role, BotRole::Subsystem("drivetrain".into()));
    assert_eq!(texts(&p.frame_turn(&bot, "why?", None)), ["why?"]);

    assert_eq!(p.set_active_scope(Scope::Subsystem("gripper".into())).id, "subsystem:gripper");
    assert_eq!(p.set_active_scope(Scope::Project).id, LEAD);
    assert_eq!(texts(&p.frame_turn(p.lead(), "status?", None)), ["status?"]);

    p.set_active_scope(Scope::Subsystem("drivetrain".into()));
    assert_eq!(p.release_subsystem_bot("drivetrain").unwrap().id, id);
    assert_eq!(p.active_bot().id, LEAD);
    assert!(p.release_subsystem_bot("drivetrain").is_none());
}

#[test]
fn selection_chips() {
    let mut p = Partner::new("/proj", vec![]);
    let lead = p.lead().clone();
    assert_eq!(
        texts(&p.frame_turn(&lead, "make this 2 mm thicker", Some(&pick()))),
        ["[Selected in 3D: part \"bracket_l\" in the gripper subsystem, at point (12.5, 0, -40.125) on a face facing (0, 0, 1)]", "make this 2 mm thicker",]
    );
    let bare = Selection { part: "motor".into(), subsystem: None, point: None, normal: None, material: None, density_kg_m3: None, mass_g: None, ..Default::default() };
    assert_eq!(selection_chip(&bare), "[Selected in 3D: part \"motor\"]");
    p.set_active_scope(Scope::Subsystem("gripper".into()));
    assert_eq!(texts(&p.frame_turn(&lead, "this one", Some(&bare))), ["[Selected in 3D: part \"motor\"]\n[Scope: the gripper subsystem]", "this one"]);
    assert_eq!(
        texts(&p.frame_turn_with_context(&lead, "add a fillet here", Some(&bare), Some("[3D Markup attached: 1 arrow]"))),
        ["[Selected in 3D: part \"motor\"]\n[3D Markup attached: 1 arrow]\n[Scope: the gripper subsystem]", "add a fillet here"]
    );
}

#[test]
fn system_prompts_are_short_and_voice_friendly() {
    let mut p = Partner::new("/proj", vec![]);
    let lead = p.system_prompt(p.lead());
    assert!(lead.contains("lead engineer"));
    assert!(lead.contains("/proj"));
    assert!(lead.contains("2-3 short sentences"));
    assert!(lead.contains("viewer_camera"));
    assert!(lead.contains(
        "For optional domain plugins in ink, read their spec section before use and import \
         any generated .ink output into the assembly to verify fit and clearances."
    ));
    let sub = p.assign_subsystem_bot("gripper").clone();
    assert!(p.system_prompt(&sub).contains("You own the gripper subsystem"));
    p.set_style(ReplyStyle::Written);
    assert!(!p.system_prompt(&sub).contains("2-3 short sentences"));
}

#[tokio::test]
async fn bots_get_their_own_sessions_and_track_helpers() {
    let project = tempfile::tempdir().unwrap();
    let mock = AgentProvider::new("mock", "Mock", env!("CARGO_BIN_EXE_ink-agent-mock-acp"), &[]);
    let (client, mut rx) = AcpClient::launch(&mock, PermissionPolicy::project(project.path())).await.unwrap();
    let viewer = ViewerMcpServer::start(FakeViewer::new()).await.unwrap();
    let mut p = Partner::new(project.path(), session_mcp_servers(&viewer, project.path(), None, &[]));

    assert_eq!(p.send(&client, "servers", None).await.unwrap(), LEAD);
    assert_eq!(p.lead().status, BotStatus::Working);
    let events = until_turn_end(&mut rx).await;
    for e in &events {
        p.apply(e);
    }
    assert_eq!(p.lead().status, BotStatus::Idle);
    let setup: serde_json::Value = serde_json::from_str(&text_of(&events)).unwrap();
    assert_eq!(setup["mcpServers"][0]["url"], viewer.url());
    assert!(setup["systemPrompt"]["content"][0]["text"].as_str().unwrap().contains("lead engineer"));
    let lead_session = p.lead().session.clone().unwrap();

    p.send(&client, "make this thicker", Some(&pick())).await.unwrap();
    let echoed = text_of(&until_turn_end(&mut rx).await);
    assert!(echoed.starts_with("[Selected in 3D: part \"bracket_l\""), "{echoed}");
    assert!(echoed.ends_with("\nmake this thicker"));
    assert!(!echoed.contains("lead engineer"));

    p.assign_subsystem_bot("gripper");
    p.set_active_scope(Scope::Subsystem("gripper".into()));
    assert_eq!(p.send(&client, "helper", None).await.unwrap(), "subsystem:gripper");
    let sub_session = p.active_bot().session.clone().unwrap();
    assert_ne!(sub_session, lead_session);
    let events = until_turn_end(&mut rx).await;
    for e in &events {
        p.apply(e);
        if let Some(s) = e.session() {
            assert_eq!(p.bot_for_session(s).unwrap().id, "subsystem:gripper");
        }
    }
    let mut helpers: Vec<_> = p.helpers().cloned().collect();
    helpers.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(
        helpers,
        [
            Helper { id: "helper-1".into(), owner: "subsystem:gripper".into(), title: "Check gear mesh".into(), state: "done".into(), done: Some(true) },
            Helper { id: "task-1".into(), owner: "subsystem:gripper".into(), title: "Measure backlash".into(), state: "done".into(), done: Some(true) },
        ]
    );
    assert_eq!(p.running_helpers().count(), 0);
    assert_eq!(p.bot_for_session("helper-1").unwrap().id, "subsystem:gripper");

    p.send(&client, "wait", None).await.unwrap();
    let first = rx.recv().await.unwrap();
    assert!(matches!(first, AgentEvent::TextDelta { .. }));
    p.cancel(&client).unwrap();
    let end = until_turn_end(&mut rx).await;
    assert_eq!(end.last(), Some(&AgentEvent::TurnComplete { session: sub_session.to_string(), stop_reason: "cancelled".into() }));
}

#[tokio::test]
async fn without_system_prompt_support_the_first_turn_carries_it() {
    let project = tempfile::tempdir().unwrap();
    let mut mock = AgentProvider::new("mock", "Mock", env!("CARGO_BIN_EXE_ink-agent-mock-acp"), &[]);
    mock.env.insert("MOCK_NO_SYSTEM_PROMPT".into(), "1".into());
    let (client, mut rx) = AcpClient::launch(&mock, PermissionPolicy::project(project.path())).await.unwrap();
    assert!(!client.info().system_prompt);
    let mut p = Partner::new(project.path(), vec![]);

    p.send(&client, "first", None).await.unwrap();
    let echoed = text_of(&until_turn_end(&mut rx).await);
    assert!(echoed.starts_with("You are the lead engineer"), "{echoed}");
    assert!(echoed.ends_with("\nfirst"));

    p.send(&client, "second", None).await.unwrap();
    assert_eq!(text_of(&until_turn_end(&mut rx).await), "second");

    p.send(&client, "servers", None).await.unwrap();
    let setup: serde_json::Value = serde_json::from_str(&text_of(&until_turn_end(&mut rx).await)).unwrap();
    assert_eq!(setup["systemPrompt"], serde_json::Value::Null);
}

#[tokio::test]
async fn releasing_a_bot_and_disconnecting_clear_pending_work() {
    let project = tempfile::tempdir().unwrap();
    let mock = AgentProvider::new("mock", "Mock", env!("CARGO_BIN_EXE_ink-agent-mock-acp"), &[]);
    let (client, mut rx) = AcpClient::launch(&mock, PermissionPolicy::project(project.path())).await.unwrap();
    let mut partner = Partner::new(project.path(), vec![]);

    partner.assign_subsystem_bot("gripper");
    partner.set_active_scope(Scope::Subsystem("gripper".into()));
    partner.send(&client, "helper", None).await.unwrap();
    let events = until_turn_end(&mut rx).await;
    let first = events.iter().find(|event| matches!(event, AgentEvent::HelperSpawned { .. })).unwrap();
    partner.apply(first);
    assert_eq!(partner.running_helpers().count(), 1);
    partner.release_subsystem_bot("gripper").unwrap();
    partner.apply(first);
    assert_eq!(partner.helpers().count(), 0);

    partner.send(&client, "helper", None).await.unwrap();
    let events = until_turn_end(&mut rx).await;
    let first = events.iter().find(|event| matches!(event, AgentEvent::HelperSpawned { .. })).unwrap();
    partner.apply(first);
    assert_eq!(partner.running_helpers().count(), 1);
    assert_eq!(partner.lead().status, BotStatus::Working);
    drop(client);
    let disconnected = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    let AgentEvent::Disconnected { message } = &disconnected else { panic!("{disconnected:?}") };
    partner.apply(&disconnected);
    assert_eq!(partner.lead().status, BotStatus::Error(message.clone()));
    assert!(partner.lead().session.is_none());
    assert_eq!(partner.running_helpers().count(), 0);
}
