mod common;

use std::time::Duration;

use common::*;
use ink_agent::acp::{AcpClient, AgentEvent, AgentProvider, PermissionPolicy};
use ink_agent::partner::Partner;
use ink_agent::viewer_mcp::{ViewerMcpServer, session_mcp_servers};

#[tokio::test]
#[ignore = "launches Claude Code and spends a prompt"]
async fn claude_code_sees_the_viewer() {
    let project = tempfile::tempdir().unwrap();
    let (client, mut rx) = AcpClient::launch(&AgentProvider::claude_code(), PermissionPolicy::project(project.path())).await.expect("launch Claude Code's ACP adapter");
    let info = client.info().clone();
    eprintln!("agent: {:?} {:?}, mcp http: {}, system prompt: {}", info.name, info.version, info.mcp_http, info.system_prompt);
    assert!(info.mcp_http, "the viewer server needs MCP over HTTP");

    let viewer = FakeViewer::new();
    let server = ViewerMcpServer::start(viewer.clone()).await.unwrap();
    let mut partner = Partner::new(project.path(), session_mcp_servers(&server, project.path(), None, &[]));
    partner.send(&client, "Use the viewer_state tool, then tell me the name of the part I have selected.", None).await.unwrap();

    let mut reply = String::new();
    loop {
        let e = tokio::time::timeout(Duration::from_secs(300), rx.recv()).await.expect("Claude Code went quiet for 5 minutes").expect("event stream ended");
        eprintln!("{e:?}");
        partner.apply(&e);
        match e {
            AgentEvent::TextDelta { text, .. } => reply += &text,
            AgentEvent::TurnComplete { .. } => break,
            AgentEvent::Error { message, .. } | AgentEvent::Disconnected { message } => panic!("{message}"),
            _ => {}
        }
    }
    eprintln!("reply: {reply}");
    assert!(viewer.calls.lock().unwrap().iter().any(|c| c == "state"), "viewer_state was never called");
    assert!(reply.contains("bracket_l"), "{reply}");
}

#[tokio::test]
#[ignore = "downloads and launches Codex's ACP adapter"]
async fn codex_launches_on_the_same_path() {
    let project = tempfile::tempdir().unwrap();
    let (client, _rx) = AcpClient::launch(&AgentProvider::codex(), PermissionPolicy::project(project.path())).await.expect("launch Codex's ACP adapter");
    let info = client.info().clone();
    eprintln!("agent: {:?} {:?}, mcp http: {}, system prompt: {}", info.name, info.version, info.mcp_http, info.system_prompt);
    assert!(info.mcp_http);
}
