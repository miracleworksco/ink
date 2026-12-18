use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, CancelNotification, ContentBlock, ContentChunk, IdleStateUpdate, Implementation, InitializeRequest, InitializeResponse, McpCapabilities, NewSessionRequest,
    NewSessionResponse, PermissionOption, PermissionOptionKind, PromptRequest, PromptResponse, RequestPermissionOutcome, RequestPermissionRequest, RunningStateUpdate,
    SessionCapabilities, SessionId, SessionNotification, SessionSystemPromptCapabilities, SessionUpdate, StateUpdate, StopReason, SubagentUpdate, TextContent, ToolCall,
    ToolCallLocation, ToolCallStatus, ToolCallUpdate, ToolCallUpdateFields, ToolKind,
};
use agent_client_protocol::{Agent, Client, Stdio};
use tokio::sync::oneshot;

#[derive(Default)]
struct Session {
    setup: serde_json::Value,
    active_cancels: Vec<oneshot::Sender<()>>,
}

type Sessions = Arc<Mutex<HashMap<String, Session>>>;

fn text(s: impl Into<String>) -> ContentBlock {
    ContentBlock::Text(TextContent::new(s.into()))
}

fn send(cx: &ConnectionTo<Client>, sid: &SessionId, update: SessionUpdate) -> agent_client_protocol::Result<()> {
    cx.send_notification(SessionNotification::new(sid.clone(), update))
}

fn say(cx: &ConnectionTo<Client>, sid: &SessionId, s: &str) -> agent_client_protocol::Result<()> {
    send(cx, sid, SessionUpdate::AgentMessageChunk(ContentChunk::new(text(s))))
}

async fn turn(cx: ConnectionTo<Client>, sessions: Sessions, req: PromptRequest, cancel_rx: oneshot::Receiver<()>) -> agent_client_protocol::Result<StopReason> {
    let sid = req.session_id.clone();
    let words: Vec<String> = req
        .prompt
        .iter()
        .filter_map(|b| match b {
            ContentBlock::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect();
    let all = words.join("\n");
    let last_line = all.lines().last().unwrap_or("").to_string();
    let mut parts = last_line.split_whitespace();
    let command = parts.next().unwrap_or("");

    match command {
        "servers" => {
            let setup = sessions.lock().unwrap()[&sid.to_string()].setup.clone();
            say(&cx, &sid, &setup.to_string())?;
        }
        "permission" => {
            let path = PathBuf::from(parts.next().unwrap_or("x"));
            let call = ToolCallUpdate::new(
                "edit-1",
                ToolCallUpdateFields::new().title(format!("Edit {}", path.display())).kind(ToolKind::Edit).locations(vec![ToolCallLocation::new(path)]),
            );
            let options = vec![
                PermissionOption::new("always", "Always allow", PermissionOptionKind::AllowAlways),
                PermissionOption::new("once", "Allow", PermissionOptionKind::AllowOnce),
                PermissionOption::new("no", "Reject", PermissionOptionKind::RejectOnce),
            ];
            let answer = cx.send_request(RequestPermissionRequest::new(sid.clone(), call, options)).block_task().await?;
            let reply = match answer.outcome {
                RequestPermissionOutcome::Selected(s) if s.option_id.to_string() == "once" => "approved",
                RequestPermissionOutcome::Selected(s) if s.option_id.to_string() == "always" => "approved-always",
                RequestPermissionOutcome::Selected(_) => "rejected",
                _ => "cancelled",
            };
            say(&cx, &sid, reply)?;
        }
        "helper" => {
            let child = SessionId::new("helper-1");
            send(&cx, &sid, SessionUpdate::SubagentUpdate(SubagentUpdate::new(child.clone()).title("Check gear mesh").state(StateUpdate::Running(RunningStateUpdate::new()))))?;
            send(
                &cx,
                &sid,
                SessionUpdate::ToolCall(
                    ToolCall::new("task-1", "Measure backlash")
                        .kind(ToolKind::Think)
                        .status(ToolCallStatus::InProgress)
                        .meta(serde_json::json!({"claudeCode": {"toolName": "Task"}}).as_object().cloned()),
                ),
            )?;
            send(&cx, &sid, SessionUpdate::ToolCallUpdate(ToolCallUpdate::new("task-1", ToolCallUpdateFields::new().status(ToolCallStatus::Completed))))?;
            send(&cx, &sid, SessionUpdate::SubagentUpdate(SubagentUpdate::new(child).state(StateUpdate::Idle(IdleStateUpdate::new()))))?;
            say(&cx, &sid, "helpers done")?;
        }
        "wait" => {
            say(&cx, &sid, "working")?;
            let _ = cancel_rx.await;
            return Ok(StopReason::Cancelled);
        }
        _ => {
            send(&cx, &sid, SessionUpdate::AgentThoughtChunk(ContentChunk::new(text("thinking"))))?;
            send(&cx, &sid, SessionUpdate::ToolCall(ToolCall::new("read-1", "Read gear.ink").kind(ToolKind::Read)))?;
            send(&cx, &sid, SessionUpdate::ToolCallUpdate(ToolCallUpdate::new("read-1", ToolCallUpdateFields::new().status(ToolCallStatus::Completed))))?;
            let (a, b) = all.split_at(all.len() / 2);
            say(&cx, &sid, a)?;
            say(&cx, &sid, b)?;
        }
    }
    Ok(StopReason::EndTurn)
}

#[tokio::main]
async fn main() -> agent_client_protocol::Result<()> {
    let sessions: Sessions = Arc::default();
    let system_prompt = std::env::var_os("MOCK_NO_SYSTEM_PROMPT").is_none();
    let (s_new, s_prompt, s_cancel) = (sessions.clone(), sessions.clone(), sessions.clone());
    Agent
        .v1()
        .name("mock-acp")
        .on_receive_request(
            async move |init: InitializeRequest, responder, _cx| {
                let mut sc = SessionCapabilities::new();
                if system_prompt {
                    sc = sc.system_prompt(SessionSystemPromptCapabilities::new());
                }
                responder.respond(
                    InitializeResponse::new(init.protocol_version)
                        .agent_capabilities(AgentCapabilities::new().mcp_capabilities(McpCapabilities::new().http(true)).session_capabilities(sc))
                        .agent_info(Implementation::new("mock-acp", "0.0.0")),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: NewSessionRequest, responder, _cx| {
                let mut all = s_new.lock().unwrap();
                let id = format!("mock-{}", all.len() + 1);
                let setup = serde_json::json!({
                    "cwd": req.cwd,
                    "mcpServers": req.mcp_servers,
                    "systemPrompt": req.system_prompt,
                });
                all.insert(id.clone(), Session { setup, ..Default::default() });
                responder.respond(NewSessionResponse::new(id))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |req: PromptRequest, responder, cx| {
                let sessions = s_prompt.clone();
                let task_cx = cx.clone();
                // Register cancel_tx before spawn so CancelNotification cannot race ahead.
                let (cancel_tx, cancel_rx) = oneshot::channel();
                if let Some(s) = sessions.lock().unwrap().get_mut(&req.session_id.to_string()) {
                    s.active_cancels.retain(|tx| !tx.is_closed());
                    s.active_cancels.push(cancel_tx);
                }
                cx.spawn(async move {
                    match turn(task_cx, sessions, req, cancel_rx).await {
                        Ok(stop) => responder.respond(PromptResponse::new(stop)),
                        Err(e) => responder.respond_with_error(e),
                    }
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |note: CancelNotification, _cx| {
                if let Some(s) = s_cancel.lock().unwrap().get_mut(&note.session_id.to_string()) {
                    for tx in s.active_cancels.drain(..) {
                        let _ = tx.send(());
                    }
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_to(Stdio::new())
        .await
}
