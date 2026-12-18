mod common;

use std::path::Path;
use std::time::Duration;

use agent_client_protocol::v1::schema::{ContentBlock, TextContent};
use common::*;
use ink_agent::acp::{AcpClient, AgentEvent, AgentProvider, PermissionPolicy, is_inside};
use ink_agent::viewer_mcp::{ViewerMcpServer, session_mcp_servers};

fn mock() -> AgentProvider {
    AgentProvider::new("mock", "Mock", env!("CARGO_BIN_EXE_ink-agent-mock-acp"), &[])
}

fn say(s: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text(TextContent::new(s))]
}

async fn launch(root: &Path) -> (AcpClient, tokio::sync::mpsc::UnboundedReceiver<AgentEvent>) {
    AcpClient::launch(&mock(), PermissionPolicy::project(root)).await.expect("launch mock agent")
}

#[tokio::test]
async fn lifecycle_with_mcp_servers_streaming_and_turn_order() {
    let project = tempfile::tempdir().unwrap();
    let (client, mut rx) = launch(project.path()).await;
    let info = client.info();
    assert_eq!(info.name.as_deref(), Some("mock-acp"));
    assert!(info.mcp_http && info.system_prompt);

    let viewer = ViewerMcpServer::start(FakeViewer::new()).await.unwrap();
    let ink = Path::new("/opt/ink/bin/ink");
    let plugin = "/opt/ink/plugins/pcb.ink-plugin.json";
    let servers = session_mcp_servers(&viewer, project.path(), Some(ink), &[plugin.into()]);
    let sid = client.new_session(project.path(), servers, Some("Be brief.")).await.unwrap();

    client.prompt(&sid, say("servers")).unwrap();
    let events = until_turn_end(&mut rx).await;
    let setup: serde_json::Value = serde_json::from_str(&text_of(&events)).unwrap();
    assert_eq!(setup["cwd"], project.path().display().to_string());
    let servers = setup["mcpServers"].as_array().unwrap();
    assert_eq!(servers.len(), 2);
    assert_eq!(servers[0]["type"], "http");
    assert_eq!(servers[0]["name"], "ink-viewer");
    assert_eq!(servers[0]["url"], viewer.url());
    assert_eq!(servers[0]["headers"][0]["name"], "Authorization");
    assert_eq!(servers[0]["headers"][0]["value"], format!("Bearer {}", viewer.token()));
    assert_eq!(servers[1]["name"], "ink");
    assert_eq!(servers[1]["command"], "/opt/ink/bin/ink");
    assert_eq!(servers[1]["args"], serde_json::json!(["mcp"]));
    let project_str = project.path().display().to_string();
    assert_eq!(
        servers[1]["env"],
        serde_json::json!([
            {"name": "INK_PLUGINS", "value": plugin},
            {"name": "INK_PLUGIN_ROOT", "value": project_str},
        ])
    );
    assert_eq!(setup["systemPrompt"]["mode"], "append");
    assert_eq!(setup["systemPrompt"]["content"][0]["text"], "Be brief.");

    client.prompt(&sid, say("make the bracket 2 mm thicker")).unwrap();
    let events = until_turn_end(&mut rx).await;
    let s = sid.to_string();
    assert_eq!(
        events,
        vec![
            AgentEvent::Thought { session: s.clone(), text: "thinking".into() },
            AgentEvent::ToolCallStarted { session: s.clone(), id: "read-1".into(), title: "Read gear.ink".into(), kind: "read".into() },
            AgentEvent::ToolCallFinished { session: s.clone(), id: "read-1".into(), title: None, ok: true },
            AgentEvent::TextDelta { session: s.clone(), text: "make the brack".into() },
            AgentEvent::TextDelta { session: s.clone(), text: "et 2 mm thicker".into() },
            AgentEvent::TurnComplete { session: s.clone(), stop_reason: "end_turn".into() },
        ]
    );
}

#[tokio::test]
async fn permissions_are_approved_inside_the_project_only() {
    let project = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join("parts")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(elsewhere.path(), project.path().join("escape")).unwrap();
    let (client, mut rx) = launch(project.path()).await;
    let sid = client.new_session(project.path(), vec![], None).await.unwrap();

    let root = project.path().display().to_string();
    let cases = [
        (format!("{root}/gear.ink"), true),
        (format!("{root}/parts/new/deep.ink"), true),
        ("parts/gear.ink".to_string(), true),
        (format!("{root}/parts/../gear.ink"), true),
        (format!("{root}/../outside.ink"), false),
        ("../outside.ink".to_string(), false),
        ("/etc/passwd".to_string(), false),
        (format!("{root}-sibling/gear.ink"), false),
        #[cfg(unix)]
        (format!("{root}/escape/gear.ink"), false),
    ];
    for (path, inside) in cases {
        client.prompt(&sid, say(&format!("permission {path}"))).unwrap();
        let events = until_turn_end(&mut rx).await;
        let decided = events
            .iter()
            .find_map(|e| match e {
                AgentEvent::PermissionDecided { approved, title, .. } => Some((*approved, title.clone())),
                _ => None,
            })
            .expect("a permission decision event");
        assert_eq!(decided.0, inside, "{path}");
        assert_eq!(decided.1, format!("Edit {path}"));
        assert_eq!(text_of(&events), if inside { "approved" } else { "rejected" }, "{path}");
    }

    let open = PermissionPolicy { project_root: project.path().into(), approve_outside: true };
    let (client, mut rx) = AcpClient::launch(&mock(), open).await.unwrap();
    let sid = client.new_session(project.path(), vec![], None).await.unwrap();
    client.prompt(&sid, say("permission /etc/passwd")).unwrap();
    assert_eq!(text_of(&until_turn_end(&mut rx).await), "approved");
}

#[test]
fn is_inside_handles_dots_and_missing_paths() {
    let root = tempfile::tempdir().unwrap();
    let r = root.path();
    assert!(is_inside(r, r));
    assert!(is_inside(r, &r.join("a/b/../c")));
    assert!(!is_inside(r, &r.join("a/../../b")));
    assert!(is_inside(r, Path::new("./x")));
}

#[cfg(unix)]
#[test]
fn symlinks_are_resolved_before_parents_and_dangling_links_are_refused() {
    let dirs = tempfile::tempdir().unwrap();
    check_symlink_rules(dirs.path());
}

// macOS temp dirs sit under /var, a symlink to /private/var: absolute paths through it must still reach the project.
#[cfg(unix)]
#[test]
fn absolute_paths_through_a_symlinked_ancestor_keep_the_symlink_rules() {
    let dirs = tempfile::tempdir().unwrap();
    std::fs::create_dir(dirs.path().join("private")).unwrap();
    std::os::unix::fs::symlink("private", dirs.path().join("var")).unwrap();
    check_symlink_rules(&dirs.path().join("var"));
}

#[cfg(unix)]
fn check_symlink_rules(base: &Path) {
    use std::os::unix::fs::symlink;

    let project = base.join("proj");
    let sibling = base.join("proj-evil");
    std::fs::create_dir_all(project.join("parts/deep")).unwrap();
    std::fs::create_dir_all(sibling.join("deep")).unwrap();
    symlink(sibling.join("deep"), project.join("escape")).unwrap();
    symlink(sibling.join("missing"), project.join("dangling")).unwrap();
    symlink("loop", project.join("loop")).unwrap();
    symlink("parts/deep", project.join("inside")).unwrap();
    let alias = base.join("alias");
    symlink(&project, &alias).unwrap();

    assert!(!is_inside(&project, &sibling.join("deep/model.ink")));
    assert!(!is_inside(&project, Path::new("escape/../model.ink")));
    assert!(!is_inside(&project, Path::new("dangling")));
    assert!(!is_inside(&project, Path::new("loop/model.ink")));
    assert!(!is_inside(&project, Path::new("../proj/model.ink")));
    assert!(is_inside(&project, Path::new("inside/../../new/model.ink")));
    assert!(is_inside(&alias, &alias.join("parts/new/model.ink")));
    assert!(is_inside(&alias, &project.join("parts/new/model.ink")));
    assert!(!is_inside(&project.join("missing"), Path::new("model.ink")));
    for root in [&project, &alias] {
        assert!(is_inside(root, &project.join("inside/../../new/model.ink")));
        assert!(is_inside(root, &project.canonicalize().unwrap().join("parts/new/model.ink")));
        assert!(!is_inside(root, &project.join("escape/../model.ink")));
        assert!(!is_inside(root, &alias.join("escape/../model.ink")));
        assert!(!is_inside(root, &project.join("dangling")));
        assert!(!is_inside(root, &project.join("dangling/model.ink")));
        assert!(!is_inside(root, &project.join("loop/model.ink")));
        assert!(!is_inside(root, &project.join("../proj/model.ink")));
        assert!(!is_inside(root, &base.join("missing/../proj/model.ink")));
        assert!(!is_inside(root, &sibling.join("model.ink")));
        assert!(!is_inside(root, &base.join("proj-evil/deep/model.ink")));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn relative_permission_paths_are_resolved_in_the_session_directory() {
    let project = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let nested = project.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    std::os::unix::fs::symlink(outside.path(), nested.join("local")).unwrap();

    let (client, mut rx) = launch(project.path()).await;
    let sid = client.new_session(&nested, vec![], None).await.unwrap();
    client.prompt(&sid, say("permission local/model.ink")).unwrap();
    assert_eq!(text_of(&until_turn_end(&mut rx).await), "rejected");
    client.prompt(&sid, say("permission ../model.ink")).unwrap();
    assert_eq!(text_of(&until_turn_end(&mut rx).await), "approved");
}

#[tokio::test]
async fn helpers_are_reported() {
    let project = tempfile::tempdir().unwrap();
    let (client, mut rx) = launch(project.path()).await;
    let sid = client.new_session(project.path(), vec![], None).await.unwrap();
    client.prompt(&sid, say("helper")).unwrap();
    let events = until_turn_end(&mut rx).await;
    let s = sid.to_string();
    let helpers: Vec<_> =
        events.iter().filter(|e| matches!(e, AgentEvent::HelperSpawned { .. } | AgentEvent::HelperUpdated { .. } | AgentEvent::HelperDone { .. })).cloned().collect();
    assert_eq!(
        helpers,
        vec![
            AgentEvent::HelperUpdated { session: s.clone(), helper_id: "helper-1".into(), title: Some("Check gear mesh".into()), state: "running".into() },
            AgentEvent::HelperSpawned { session: s.clone(), helper_id: "task-1".into(), title: "Measure backlash".into() },
            AgentEvent::HelperDone { session: s.clone(), helper_id: "task-1".into(), ok: true },
            AgentEvent::HelperDone { session: s.clone(), helper_id: "helper-1".into(), ok: true },
        ]
    );
}

#[tokio::test]
async fn cancel_ends_the_turn_and_drop_ends_the_agent() {
    let project = tempfile::tempdir().unwrap();
    let (client, mut rx) = launch(project.path()).await;
    let sid = client.new_session(project.path(), vec![], None).await.unwrap();
    client.prompt(&sid, say("wait")).unwrap();
    let first = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
    assert!(matches!(first, AgentEvent::TextDelta { ref text, .. } if text == "working"));
    client.cancel(&sid).unwrap();
    let events = until_turn_end(&mut rx).await;
    assert_eq!(events.last(), Some(&AgentEvent::TurnComplete { session: sid.to_string(), stop_reason: "cancelled".into() }));

    client.prompt(&sid, say("again")).unwrap();
    assert_eq!(text_of(&until_turn_end(&mut rx).await), "again");

    drop(client);
    let last = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap();
    assert!(matches!(last, Some(AgentEvent::Disconnected { .. })), "{last:?}");
}

#[tokio::test]
async fn a_missing_agent_fails_to_launch() {
    let project = tempfile::tempdir().unwrap();
    let missing = AgentProvider::new("x", "X", "/nonexistent/agent-binary", &[]);
    let err = AcpClient::launch(&missing, PermissionPolicy::project(project.path())).await;
    let Err(err) = err else { panic!("launched a missing agent") };
    assert_eq!(err.to_string(), "starting the ACP agent");
    assert!(err.source().is_some(), "{err:#}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn dropping_the_last_client_terminates_the_agent_and_its_children() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("agent-pids");
    let mut provider = AgentProvider::new("mock-wrapper", "Mock wrapper", "/bin/sh", &["-c", r#"sleep 60 & printf '%s\n' "$$" "$!" > "$PID_FILE"; exec "$MOCK_AGENT""#]);
    provider.env.insert("MOCK_AGENT".into(), mock().command);
    provider.env.insert("PID_FILE".into(), pid_file.display().to_string());
    let (client, mut rx) = AcpClient::launch(&provider, PermissionPolicy::project(dir.path())).await.unwrap();
    let pids = std::fs::read_to_string(pid_file).unwrap();
    let pids: Vec<_> = pids.lines().collect();
    assert_eq!(pids.len(), 2);
    assert!(pids.iter().all(|pid| process_running(pid)));
    let remaining = client.clone();
    drop(client);
    let session = remaining.new_session(dir.path(), vec![], None).await.unwrap();
    remaining.prompt(&session, say("still running")).unwrap();
    assert_eq!(text_of(&until_turn_end(&mut rx).await), "still running");
    drop(remaining);
    let event = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await.unwrap().unwrap();
    assert!(matches!(event, AgentEvent::Disconnected { .. }), "{event:?}");
    wait_for_exit(&pids).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancelling_initialization_terminates_the_process() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("agent-pid");
    let mut provider = AgentProvider::new("unresponsive", "Unresponsive", "/bin/sh", &["-c", r#"printf '%s\n' "$$" > "$PID_FILE"; exec sleep 60"#]);
    provider.env.insert("PID_FILE".into(), pid_file.display().to_string());
    let policy = PermissionPolicy::project(dir.path());
    let launch = tokio::spawn(async move { AcpClient::launch(&provider, policy).await });
    let pid = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = text.trim().parse::<u32>()
            {
                break pid.to_string();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(process_running(&pid));
    launch.abort();
    assert!(matches!(launch.await, Err(e) if e.is_cancelled()));
    wait_for_exit(&[&pid]).await;
}

#[cfg(target_os = "linux")]
fn process_running(pid: &str) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok();
    // A dead grandchild can still have a zombie entry until its new parent reaps it.
    stat.and_then(|stat| stat.rsplit_once(") ").map(|(_, rest)| rest.starts_with('Z'))).is_some_and(|zombie| !zombie)
}

#[cfg(target_os = "linux")]
async fn wait_for_exit(pids: &[&str]) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while pids.iter().any(|pid| process_running(pid)) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("agent processes should exit after shutdown");
}

#[test]
fn builtin_providers() {
    let p = AgentProvider::builtin();
    assert_eq!(p[0].id, "claude-code");
    assert!(p[0].enabled);
    assert_eq!(p[0].command, if cfg!(windows) { "npx.cmd" } else { "npx" });
    assert!(p[0].args.iter().any(|a| a.starts_with("@agentclientprotocol/claude-agent-acp@")));
    assert_eq!(p[1].id, "codex");
    assert!(!p[1].enabled);
    assert!(p[1].args.iter().any(|a| a.starts_with("@agentclientprotocol/codex-acp@")));
    let json = serde_json::to_string(&p).unwrap();
    let back: Vec<AgentProvider> = serde_json::from_str(&json).unwrap();
    assert_eq!(back, p);
}
