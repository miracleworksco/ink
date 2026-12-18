use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    CancelNotification, ClientCapabilities, ContentBlock, Implementation, InitializeRequest, InitializeResponse, McpServer, NewSessionRequest, PermissionOptionKind, PromptRequest,
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse, SelectedPermissionOutcome, SessionId, SessionNotification, SessionUpdate, StateUpdate,
    SystemPrompt, TextContent, ToolCallStatus, ToolKind,
};
use agent_client_protocol::{AcpAgent, AcpAgentConfig, Agent, Client, ConnectTo};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentProvider {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

pub const CLAUDE_AGENT_ACP: &str = "@agentclientprotocol/claude-agent-acp@0.113.0";
pub const CODEX_ACP: &str = "@agentclientprotocol/codex-acp@2.12.1";
const NPX: &str = if cfg!(windows) { "npx.cmd" } else { "npx" };

impl AgentProvider {
    pub fn new(id: &str, name: &str, command: &str, args: &[&str]) -> Self {
        Self { id: id.into(), name: name.into(), command: command.into(), args: args.iter().map(|a| a.to_string()).collect(), env: BTreeMap::new(), enabled: true }
    }

    pub fn claude_code() -> Self {
        Self::new("claude-code", "Claude Code", NPX, &["-y", CLAUDE_AGENT_ACP])
    }

    pub fn codex() -> Self {
        let mut p = Self::new("codex", "Codex", NPX, &["-y", CODEX_ACP]);
        p.enabled = false;
        p
    }

    pub fn builtin() -> Vec<Self> {
        vec![Self::claude_code(), Self::codex()]
    }

    fn launcher(&self) -> AcpAgent {
        AcpAgent::new(AcpAgentConfig::new(&self.command).args(self.args.iter().cloned()).envs(self.env.clone()))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    TextDelta { session: String, text: String },
    Thought { session: String, text: String },
    Status { session: String, text: String },
    ToolCallStarted { session: String, id: String, title: String, kind: String },
    ToolCallUpdated { session: String, id: String, title: Option<String> },
    ToolCallFinished { session: String, id: String, title: Option<String>, ok: bool },
    HelperSpawned { session: String, helper_id: String, title: String },
    HelperUpdated { session: String, helper_id: String, title: Option<String>, state: String },
    HelperDone { session: String, helper_id: String, ok: bool },
    PermissionDecided { session: String, title: String, approved: bool, reason: String },
    Error { session: Option<String>, message: String },
    TurnComplete { session: String, stop_reason: String },
    Disconnected { message: String },
}

impl AgentEvent {
    pub fn session(&self) -> Option<&str> {
        use AgentEvent::*;
        match self {
            TextDelta { session, .. }
            | Thought { session, .. }
            | Status { session, .. }
            | ToolCallStarted { session, .. }
            | ToolCallUpdated { session, .. }
            | ToolCallFinished { session, .. }
            | HelperSpawned { session, .. }
            | HelperUpdated { session, .. }
            | HelperDone { session, .. }
            | PermissionDecided { session, .. }
            | TurnComplete { session, .. } => Some(session),
            Error { session, .. } => session.as_deref(),
            Disconnected { .. } => None,
        }
    }
}

fn is_helper_tool(name: Option<&str>) -> bool {
    matches!(name, Some("Task" | "Agent"))
}

fn content_text(block: &ContentBlock) -> Option<String> {
    match block {
        ContentBlock::Text(t) => Some(t.text.clone()),
        _ => None,
    }
}

fn snake<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| "other".into())
}

fn track_update(note: &SessionNotification, helper_calls: &mut HashSet<(String, String)>) -> Vec<AgentEvent> {
    let session = note.session_id.to_string();
    let mut out = Vec::new();
    match &note.update {
        SessionUpdate::AgentMessageChunk(c) => {
            if let Some(text) = content_text(&c.content) {
                out.push(AgentEvent::TextDelta { session, text });
            }
        }
        SessionUpdate::AgentThoughtChunk(c) => {
            if let Some(text) = content_text(&c.content) {
                out.push(AgentEvent::Thought { session, text });
            }
        }
        SessionUpdate::ToolCall(call) => {
            let id = call.tool_call_id.to_string();
            let name = call.name.as_deref().or_else(|| claude_tool_name(&call.meta));
            out.push(AgentEvent::ToolCallStarted { session: session.clone(), id: id.clone(), title: call.title.clone(), kind: snake(&call.kind) });
            let helper = is_helper_tool(name);
            if helper {
                out.push(AgentEvent::HelperSpawned { session: session.clone(), helper_id: id.clone(), title: call.title.clone() });
            }
            if let Some(done) = terminal(&call.status) {
                out.push(AgentEvent::ToolCallFinished { session: session.clone(), id: id.clone(), title: None, ok: done });
                if helper {
                    out.push(AgentEvent::HelperDone { session, helper_id: id, ok: done });
                }
            } else if helper {
                helper_calls.insert((session, id));
            }
        }
        SessionUpdate::ToolCallUpdate(up) => {
            let id = up.tool_call_id.to_string();
            let name = up.fields.name.as_deref().or_else(|| claude_tool_name(&up.meta));
            match up.fields.status.as_ref().and_then(terminal) {
                Some(ok) => {
                    out.push(AgentEvent::ToolCallFinished { session: session.clone(), id: id.clone(), title: up.fields.title.clone(), ok });
                    let tracked = helper_calls.remove(&(session.clone(), id.clone()));
                    if tracked || is_helper_tool(name) {
                        out.push(AgentEvent::HelperDone { session, helper_id: id, ok });
                    }
                }
                None => out.push(AgentEvent::ToolCallUpdated { session, id, title: up.fields.title.clone() }),
            }
        }
        SessionUpdate::SubagentUpdate(sub) => {
            let helper_id = sub.session_id.to_string();
            let title = sub.title.clone().take();
            match sub.state.clone().take() {
                Some(StateUpdate::Idle(_)) => out.push(AgentEvent::HelperDone { session, helper_id, ok: true }),
                state => out.push(AgentEvent::HelperUpdated {
                    session,
                    helper_id,
                    title,
                    state: match state {
                        Some(StateUpdate::Running(_)) => "running".into(),
                        Some(StateUpdate::RequiresAction(_)) => "requires_action".into(),
                        Some(_) => "unknown".into(),
                        None => "announced".into(),
                    },
                }),
            }
        }
        SessionUpdate::Notice(n) => out.push(AgentEvent::Status {
            session,
            text: match &n.description {
                Some(d) => format!("{}: {d}", n.title),
                None => n.title.clone(),
            },
        }),
        SessionUpdate::CurrentModeUpdate(m) => out.push(AgentEvent::Status { session, text: format!("mode: {}", m.current_mode_id) }),
        SessionUpdate::Plan(p) => {
            if let Some(step) = p.entries.iter().find(|e| snake(&e.status) == "in_progress") {
                out.push(AgentEvent::Status { session, text: step.content.clone() });
            }
        }
        _ => {}
    }
    out
}

fn terminal(status: &ToolCallStatus) -> Option<bool> {
    match status {
        ToolCallStatus::Completed => Some(true),
        ToolCallStatus::Failed => Some(false),
        _ => None,
    }
}

fn claude_tool_name(meta: &Option<agent_client_protocol::v1::schema::Meta>) -> Option<&str> {
    meta.as_ref()?.get("claudeCode")?.get("toolName")?.as_str()
}

#[derive(Clone, Debug)]
pub struct PermissionPolicy {
    pub project_root: PathBuf,
    pub approve_outside: bool,
}

impl PermissionPolicy {
    pub fn project(root: impl Into<PathBuf>) -> Self {
        Self { project_root: root.into(), approve_outside: false }
    }

    pub fn decide(&self, req: &RequestPermissionRequest) -> (bool, String) {
        self.decide_in(req, Some(&self.project_root))
    }

    fn decide_in(&self, req: &RequestPermissionRequest, cwd: Option<&Path>) -> (bool, String) {
        let fields = &req.tool_call.fields;
        let unverified = match &fields.locations {
            _ if fields.kind == Some(ToolKind::Execute) => Some("a command can access paths beyond its reported location".into()),
            Some(locations) if !locations.is_empty() => locations.iter().find_map(|location| {
                let path = &location.path;
                let inside = if path.is_absolute() {
                    is_inside(&self.project_root, path)
                } else {
                    !path.as_os_str().is_empty() && cwd.and_then(|cwd| std::path::absolute(cwd).ok()).is_some_and(|cwd| is_inside(&self.project_root, &cwd.join(path)))
                };
                (!inside).then(|| format!("path outside the project or unresolved: {}", path.display()))
            }),
            _ => Some("the tool did not report any project paths".into()),
        };
        match unverified {
            None => (true, "inside the project".into()),
            Some(reason) if self.approve_outside => (true, format!("allowed by outside-project setting: {reason}")),
            Some(reason) => (false, reason),
        }
    }

    fn answer(&self, req: &RequestPermissionRequest, cwd: Option<&Path>) -> (RequestPermissionResponse, bool, String) {
        let (approve, reason) = self.decide_in(req, cwd);
        // Never select AllowAlways: a standing rule in the agent bypasses this check.
        let kinds: &[PermissionOptionKind] = if approve { &[PermissionOptionKind::AllowOnce] } else { &[PermissionOptionKind::RejectOnce, PermissionOptionKind::RejectAlways] };
        let chosen = kinds.iter().find_map(|k| req.options.iter().find(|o| o.kind == *k).map(|o| o.option_id.clone()));
        let approved = approve && chosen.is_some();
        let reason = if approve && !approved { "the tool did not offer a one-time approval".into() } else { reason };
        let outcome = match chosen {
            Some(id) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id)),
            None => RequestPermissionOutcome::Cancelled,
        };
        (RequestPermissionResponse::new(outcome), approved, reason)
    }
}

/// Whether `path` lands inside `root` once symlinks are resolved. Relative paths start at `root`;
/// absolute ones are walked from the filesystem root, so a symlinked ancestor (macOS `/var` ->
/// `/private/var`) still reaches it. Each symlink resolves before a later `..`, dangling links and
/// loops are refused, and once the walk is inside `root` it may not leave.
pub fn is_inside(root: &Path, path: &Path) -> bool {
    let Ok(root) = std::path::absolute(root).and_then(|root| root.canonicalize()) else { return false };
    if !root.is_dir() || path.as_os_str().is_empty() {
        return false;
    }
    let mut current = if path.is_absolute() { PathBuf::new() } else { root.clone() };
    for component in path.components() {
        let entered = current.starts_with(&root);
        match component {
            Component::Prefix(_) | Component::RootDir if path.is_absolute() => current.push(component),
            Component::CurDir => {}
            Component::ParentDir if current != root => {
                current.pop();
            }
            Component::Normal(name) => {
                current.push(name);
                match current.symlink_metadata() {
                    // Dangling symlinks and loops exist but fail to canonicalize.
                    Ok(_) => {
                        let Ok(resolved) = current.canonicalize() else { return false };
                        current = resolved;
                    }
                    // A missing component outside the root can never lead back into it.
                    Err(error) if error.kind() == ErrorKind::NotFound && entered => {}
                    Err(_) => return false,
                }
            }
            _ => return false,
        }
        if entered && !current.starts_with(&root) {
            return false;
        }
    }
    current.starts_with(&root)
}

#[derive(Clone, Debug)]
pub struct AgentInfo {
    pub name: Option<String>,
    pub version: Option<String>,
    pub mcp_http: bool,
    pub system_prompt: bool,
}

#[derive(Clone)]
pub struct AcpClient {
    cx: ConnectionTo<Agent>,
    events: mpsc::UnboundedSender<AgentEvent>,
    info: Arc<AgentInfo>,
    session_dirs: Arc<Mutex<HashMap<SessionId, PathBuf>>>,
    // Dropping the last client closes stop_tx and exits the ACP driver.
    _stop: Arc<oneshot::Sender<()>>,
}

impl AcpClient {
    pub async fn launch(provider: &AgentProvider, policy: PermissionPolicy) -> anyhow::Result<(Self, mpsc::UnboundedReceiver<AgentEvent>)> {
        Self::connect(provider.launcher(), policy).await
    }

    pub async fn connect(transport: impl ConnectTo<Client> + 'static, policy: PermissionPolicy) -> anyhow::Result<(Self, mpsc::UnboundedReceiver<AgentEvent>)> {
        let (events, rx) = mpsc::unbounded_channel();
        let (ready_tx, ready_rx) = oneshot::channel();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

        let on_update = events.clone();
        let on_permission = events.clone();
        let on_end = events.clone();
        let session_dirs = Arc::new(Mutex::new(HashMap::<SessionId, PathBuf>::new()));
        let permission_dirs = session_dirs.clone();
        let connection = tokio::spawn(async move {
            let mut helper_calls = HashSet::new();
            let result = Client
                .v1()
                .name("ink")
                .on_receive_notification(
                    async move |note: SessionNotification, _cx| {
                        for e in track_update(&note, &mut helper_calls) {
                            let _ = on_update.send(e);
                        }
                        Ok(())
                    },
                    agent_client_protocol::on_receive_notification!(),
                )
                .on_receive_request(
                    async move |req: RequestPermissionRequest, responder, _cx| {
                        let cwd = permission_dirs.lock().unwrap().get(&req.session_id).cloned();
                        let (response, approved, reason) = policy.answer(&req, cwd.as_deref());
                        let _ = on_permission.send(AgentEvent::PermissionDecided {
                            session: req.session_id.to_string(),
                            title: req.tool_call.fields.title.clone().unwrap_or_default(),
                            approved,
                            reason,
                        });
                        responder.respond(response)
                    },
                    agent_client_protocol::on_receive_request!(),
                )
                .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
                    let request = InitializeRequest::new(ProtocolVersion::V1)
                        .client_capabilities(ClientCapabilities::new())
                        .client_info(Implementation::new("ink", env!("CARGO_PKG_VERSION")));
                    let init = tokio::select! {
                        _ = &mut stop_rx => return Ok(()),
                        result = cx.send_request(request).block_task() => result?,
                    };
                    if ready_tx.send((cx.clone(), init)).is_err() {
                        return Ok(());
                    }
                    tokio::select! {
                        _ = stop_rx => {}
                        _ = cx.incoming_closed() => {}
                    }
                    Ok(())
                })
                .await;
            let message = match &result {
                Ok(()) => "agent connection closed".to_string(),
                Err(e) => format!("agent connection failed: {e}"),
            };
            let _ = on_end.send(AgentEvent::Disconnected { message });
            result
        });

        let (cx, init): (_, InitializeResponse) = match ready_rx.await {
            Ok(ready) => ready,
            Err(_) => {
                connection.await.context("joining the ACP connection")?.context("starting the ACP agent")?;
                anyhow::bail!("the agent connection ended before initialization");
            }
        };
        let caps = &init.agent_capabilities;
        let info = AgentInfo {
            name: init.agent_info.as_ref().map(|i| i.name.clone()),
            version: init.agent_info.as_ref().map(|i| i.version.clone()),
            mcp_http: caps.mcp_capabilities.http,
            system_prompt: caps.session_capabilities.system_prompt.is_some(),
        };
        Ok((Self { cx, events, info: Arc::new(info), session_dirs, _stop: Arc::new(stop_tx) }, rx))
    }

    pub fn info(&self) -> &AgentInfo {
        &self.info
    }

    pub async fn new_session(&self, cwd: &Path, mcp_servers: Vec<McpServer>, system_prompt: Option<&str>) -> anyhow::Result<SessionId> {
        let cwd = std::path::absolute(cwd).context("resolving the ACP session directory")?;
        let mut req = NewSessionRequest::new(cwd.clone()).mcp_servers(mcp_servers);
        if let (Some(text), true) = (system_prompt, self.info.system_prompt) {
            req = req.system_prompt(SystemPrompt::new(vec![ContentBlock::Text(TextContent::new(text))]));
        }
        let resp = self.cx.send_request(req).block_task().await.map_err(|e| anyhow::anyhow!("session/new failed: {e}"))?;
        self.session_dirs.lock().unwrap().insert(resp.session_id.clone(), cwd);
        Ok(resp.session_id)
    }

    pub fn prompt(&self, session: &SessionId, blocks: Vec<ContentBlock>) -> anyhow::Result<()> {
        let events = self.events.clone();
        let sid = session.to_string();
        self.cx
            .prepare_request(PromptRequest::new(session.clone(), blocks))
            .on_receiving_result(async move |result| {
                let _ = events.send(match result {
                    Ok(r) => AgentEvent::TurnComplete { session: sid, stop_reason: snake(&r.stop_reason) },
                    Err(e) => AgentEvent::Error { session: Some(sid), message: e.to_string() },
                });
                Ok(())
            })
            .map_err(|e| anyhow::anyhow!("prompt failed to send: {e}"))
    }

    pub fn cancel(&self, session: &SessionId) -> anyhow::Result<()> {
        self.cx.send_notification(CancelNotification::new(session.clone())).map_err(|e| anyhow::anyhow!("cancel failed: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{PermissionOption, ToolCallLocation, ToolCallUpdate, ToolCallUpdateFields};

    fn request(kind: ToolKind, paths: &[&str], option: PermissionOptionKind) -> RequestPermissionRequest {
        let locations = paths.iter().map(|path| ToolCallLocation::new(*path)).collect::<Vec<_>>();
        let tool = ToolCallUpdate::new("tool", ToolCallUpdateFields::new().kind(kind).locations(locations));
        RequestPermissionRequest::new(SessionId::new("test"), tool, vec![PermissionOption::new("opt", "Permission", option)])
    }

    #[test]
    fn all_paths_must_be_in_the_project_and_commands_need_an_override() {
        let dir = tempfile::tempdir().unwrap();
        let policy = PermissionPolicy::project(dir.path());
        for (kind, paths, allowed) in [
            (ToolKind::Edit, &["new.ink"][..], true),
            (ToolKind::Move, &["new.ink", "../outside.ink"], false),
            (ToolKind::Edit, &[""], false),
            (ToolKind::Edit, &[], false),
            (ToolKind::Execute, &["."], false),
        ] {
            let req = request(kind, paths, PermissionOptionKind::AllowOnce);
            assert_eq!(policy.decide(&req).0, allowed, "{kind:?} {paths:?}");
        }
    }

    #[test]
    fn permanent_approval_is_never_selected() {
        let dir = tempfile::tempdir().unwrap();
        let policy = PermissionPolicy::project(dir.path());
        let req = request(ToolKind::Edit, &["new.ink"], PermissionOptionKind::AllowAlways);
        let (response, approved, reason) = policy.answer(&req, Some(dir.path()));
        assert!(!approved);
        assert_eq!(response.outcome, RequestPermissionOutcome::Cancelled);
        assert!(reason.contains("one-time approval"));
    }

    #[test]
    fn relative_project_roots_are_resolved_once() {
        let root = Path::new("src");
        assert!(is_inside(root, &std::path::absolute(root).unwrap().join("new.ink")));
        let policy = PermissionPolicy::project(root);
        assert!(policy.decide(&request(ToolKind::Edit, &["new.ink"], PermissionOptionKind::AllowOnce)).0);
        assert!(!policy.decide(&request(ToolKind::Edit, &["../outside.ink"], PermissionOptionKind::AllowOnce)).0);
    }
}
