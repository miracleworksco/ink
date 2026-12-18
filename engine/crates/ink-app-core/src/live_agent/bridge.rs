use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use ink_agent::acp::{AcpClient, AgentEvent as Acp, AgentProvider, PermissionPolicy};
use ink_agent::partner::{BotRole, Partner, ReplyStyle, Scope as PartnerScope};
use ink_agent::viewer_mcp::{Selection, ViewerController, ViewerMcpServer, session_mcp_servers};
use tokio::sync::{mpsc as tmpsc, oneshot};

use super::out::Out;
use crate::cli::AgentChoice;
use crate::state::{AgentBridge, AgentEvent, AgentRequest, BotStatus, Helper, LEAD_BOT, Scope};

pub fn provider(choice: AgentChoice) -> Option<AgentProvider> {
    match choice {
        AgentChoice::Claude => Some(AgentProvider::claude_code()),
        AgentChoice::Codex => Some(AgentProvider { enabled: true, ..AgentProvider::codex() }),
        AgentChoice::Mock => None,
    }
}

enum AgentCommand {
    Send(Box<AgentRequest>),
    Cancel,
}

pub struct LiveAgentBridge {
    commands: Option<tmpsc::UnboundedSender<AgentCommand>>,
    events: mpsc::Receiver<AgentEvent>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(all(test, target_os = "linux"))]
    pub(super) ended: Arc<std::sync::atomic::AtomicBool>,
}

pub(super) const STOP_WAIT: Duration = Duration::from_secs(3);

impl LiveAgentBridge {
    pub fn start(provider: AgentProvider, project: PathBuf, viewer: Arc<dyn ViewerController>, ink: Option<PathBuf>, plugins: Vec<PathBuf>) -> LiveAgentBridge {
        let (commands, rx_commands) = tmpsc::unbounded_channel();
        let (tx_events, events) = mpsc::channel();
        let (stop, stopped) = oneshot::channel::<()>();
        let note = tx_events.clone();
        #[cfg(all(test, target_os = "linux"))]
        let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
        #[cfg(all(test, target_os = "linux"))]
        let ends = ended.clone();
        let thread = std::thread::Builder::new().name("ink-agent".into()).spawn(move || {
            let mut out = Out::new(tx_events);
            match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(rt) => {
                    rt.block_on(async {
                        tokio::select! {
                            _ = run(provider, project, viewer, ink, plugins, rx_commands, out) => {}
                            _ = stopped => {}
                        }
                    });
                    rt.shutdown_timeout(STOP_WAIT);
                }
                Err(e) => out.note(format!("The agent's runtime would not start: {e}")),
            }
            #[cfg(all(test, target_os = "linux"))]
            ends.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        let thread = match thread {
            Ok(t) => Some(t),
            Err(e) => {
                Out::new(note).note(format!("The agent's thread would not start: {e}"));
                None
            }
        };
        LiveAgentBridge {
            commands: Some(commands),
            events,
            stop: Some(stop),
            thread,
            #[cfg(all(test, target_os = "linux"))]
            ended,
        }
    }
}

impl Drop for LiveAgentBridge {
    fn drop(&mut self) {
        (self.commands, self.stop) = (None, None);
        let Some(thread) = self.thread.take() else { return };
        let t = std::time::Instant::now();
        while !thread.is_finished() && t.elapsed() < STOP_WAIT {
            std::thread::sleep(Duration::from_millis(5));
        }
        if thread.is_finished() {
            let _ = thread.join();
        }
    }
}

impl AgentBridge for LiveAgentBridge {
    fn send(&mut self, request: AgentRequest) {
        if let Some(c) = &self.commands {
            let _ = c.send(AgentCommand::Send(Box::new(request)));
        }
    }
    fn cancel(&mut self) {
        if let Some(c) = &self.commands {
            let _ = c.send(AgentCommand::Cancel);
        }
    }
    fn poll(&mut self) -> Vec<AgentEvent> {
        self.events.try_iter().collect()
    }
}

fn app_bot_name(role: &BotRole) -> String {
    match role {
        BotRole::Lead => LEAD_BOT.into(),
        BotRole::Subsystem(s) => format!("{s} bot"),
    }
}

const STARTING: u64 = u64::MAX;

struct InFlight {
    session: String,
    markup_id: Option<u64>,
    cancel_sent: bool,
}

fn release_pending(pending: &mut VecDeque<AgentRequest>, out: &Out) -> bool {
    let had = !pending.is_empty();
    for r in pending.drain(..) {
        out.release(r.markup_id);
        out.send(AgentEvent::BotStatus { bot: r.bot, status: BotStatus::Idle });
    }
    had
}

async fn run(
    provider: AgentProvider,
    project: PathBuf,
    viewer: Arc<dyn ViewerController>,
    ink: Option<PathBuf>,
    plugins: Vec<PathBuf>,
    mut commands: tmpsc::UnboundedReceiver<AgentCommand>,
    mut out: Out,
) {
    let server = match ViewerMcpServer::start(viewer).await {
        Ok(s) => s,
        Err(e) => {
            out.note(format!("The live viewer's MCP server would not start: {e:#}"));
            return refuse(&mut commands, &mut out, &provider.name).await;
        }
    };
    out.send(AgentEvent::HelperStarted(Helper { id: STARTING, label: format!("Starting {}", provider.name), subsystem: None }));
    let mut pending: VecDeque<AgentRequest> = VecDeque::new();
    let launch_fut = AcpClient::launch(&provider, PermissionPolicy::project(&project));
    tokio::pin!(launch_fut);
    let launched = loop {
        tokio::select! {
            res = &mut launch_fut => break res,
            cmd = commands.recv() => {
                match cmd {
                    Some(AgentCommand::Send(r)) => {
                        let r = *r;
                        out.send(AgentEvent::BotStatus { bot: r.bot.clone(), status: BotStatus::Thinking });
                        pending.push_back(r);
                    }
                    Some(AgentCommand::Cancel) => {
                        if release_pending(&mut pending, &out) {
                            out.note(format!("Stopped before {} finished starting.", provider.name));
                        }
                    }
                    None => {
                        release_pending(&mut pending, &out);
                        out.send(AgentEvent::HelperFinished { id: STARTING });
                        return;
                    }
                }
            }
        }
    };
    out.send(AgentEvent::HelperFinished { id: STARTING });
    let (client, mut events) = match launched {
        Ok(c) => c,
        Err(e) => {
            drop(server);
            release_pending(&mut pending, &out);
            out.note(format!("{} would not start: {e:#}. Is it installed and signed in (`{} {}`)?", provider.name, provider.command, provider.args.join(" ")));
            return refuse(&mut commands, &mut out, &provider.name).await;
        }
    };
    let servers = session_mcp_servers(&server, &project, ink.as_deref(), &plugins);
    let tools = if ink.is_some() { "the live viewer and `ink mcp`" } else { "the live viewer (no `ink` CLI found for `ink mcp`)" };
    eprintln!("ink-app: {} is connected, working in {}, with {tools}.", provider.name, project.display());
    let mut partner = Partner::new(&project, servers);
    partner.set_style(ReplyStyle::Written);
    let mut in_flight: Option<InFlight> = None;
    let mut disconnected = false;
    'outer: loop {
        while in_flight.is_none() {
            loop {
                match commands.try_recv() {
                    Ok(AgentCommand::Send(r)) => pending.push_back(*r),
                    Ok(AgentCommand::Cancel) => {
                        release_pending(&mut pending, &out);
                    }
                    Err(tmpsc::error::TryRecvError::Empty) => break,
                    Err(tmpsc::error::TryRecvError::Disconnected) => break 'outer,
                }
            }
            let Some(r) = pending.pop_front() else { break };
            partner.set_active_scope(match &r.scope {
                Scope::Project => PartnerScope::Project,
                Scope::Subsystem(s) => PartnerScope::Subsystem(s.clone()),
            });
            let selection = r.selection.clone().map(|part| Selection {
                part,
                subsystem: r.selection_subsystem.clone(),
                point: r.selection_point.map(|p| p.map(f64::from)),
                normal: None,
                product: r.selection_product.clone().map(|id| ink_agent::viewer_mcp::Product { id, ..Default::default() }),
                ..Default::default()
            });
            let bot = app_bot_name(&partner.active_bot().role);
            out.send(AgentEvent::BotStatus { bot: bot.clone(), status: BotStatus::Thinking });
            let mut deferred_events: Vec<Acp> = Vec::new();
            let mut cancelled_setup = false;
            let send_res = {
                let send_fut = partner.send_with_context(&client, &r.text, selection.as_ref(), r.markup.as_deref());
                tokio::pin!(send_fut);
                loop {
                    tokio::select! {
                        res = &mut send_fut => break Some(res),
                        cmd = commands.recv() => {
                            match cmd {
                                Some(AgentCommand::Send(next)) => pending.push_back(*next),
                                Some(AgentCommand::Cancel) => {
                                    cancelled_setup = true;
                                    break None;
                                }
                                None => {
                                    out.release(r.markup_id);
                                    release_pending(&mut pending, &out);
                                    break 'outer;
                                }
                            }
                        }
                        e = events.recv() => {
                            match e {
                                Some(ev) => {
                                    let gone = matches!(ev, Acp::Disconnected { .. });
                                    deferred_events.push(ev);
                                    if gone {
                                        disconnected = true;
                                        break None;
                                    }
                                }
                                None => {
                                    disconnected = true;
                                    break None;
                                }
                            }
                        }
                    }
                }
            };
            for ev in deferred_events {
                if let Some(s) = ev.session()
                    && partner.bot_for_session(s).is_none()
                {
                    continue;
                }
                let ev_bot = ev.session().and_then(|s| partner.bot_for_session(s)).map(|b| app_bot_name(&b.role)).unwrap_or_else(|| LEAD_BOT.into());
                partner.apply(&ev);
                out.agent_in_turn(ev, &ev_bot, &provider.name, false);
            }
            if cancelled_setup {
                out.release(r.markup_id);
                release_pending(&mut pending, &out);
                out.send(AgentEvent::BotStatus { bot: bot.clone(), status: BotStatus::Idle });
                out.note(format!("Stopped while starting {}'s session.", provider.name));
                continue;
            }
            if disconnected {
                out.release(r.markup_id);
                break 'outer;
            }
            if let Some(res) = send_res {
                match res {
                    Ok(bot_id) => {
                        if let Some(session) = partner.bot(&bot_id).and_then(|b| b.session.as_ref()) {
                            in_flight = Some(InFlight { session: session.to_string(), markup_id: r.markup_id, cancel_sent: false });
                        } else {
                            out.release(r.markup_id);
                        }
                    }
                    Err(e) => {
                        out.release(r.markup_id);
                        out.send(AgentEvent::BotStatus { bot, status: BotStatus::Idle });
                        out.note(format!("Sending to {} failed: {e:#}", provider.name));
                    }
                }
            }
        }
        tokio::select! {
            cmd = commands.recv() => {
                let Some(cmd) = cmd else { break };
                match cmd {
                    AgentCommand::Send(r) => pending.push_back(*r),
                    AgentCommand::Cancel => {
                        pending.drain(..).for_each(|r| out.release(r.markup_id));
                        // Never send session/cancel to an idle session where it could cancel the next turn.
                        if let Some(turn) = in_flight.as_mut()
                            && !turn.cancel_sent
                        {
                            turn.cancel_sent = true;
                            if let Err(e) = partner.cancel(&client) {
                                out.note(format!("Stopping {} failed: {e:#}", provider.name));
                            }
                        }
                    }
                }
            }
            e = events.recv() => {
                let Some(e) = e else { break };
                // Drop late events from abandoned sessions (e.g. cancelled session/new).
                if let Some(session) = e.session()
                    && partner.bot_for_session(session).is_none()
                {
                    continue;
                }
                let active_turn = e.session().is_some_and(|s| in_flight.as_ref().is_some_and(|t| t.session == s));
                match &e {
                    Acp::TurnComplete { session, .. } | Acp::Error { session: Some(session), .. } if in_flight.as_ref().is_some_and(|t| t.session == *session) => {
                        out.release(in_flight.take().and_then(|t| t.markup_id));
                    }
                    Acp::Disconnected { .. } => {
                        out.release(in_flight.take().and_then(|t| t.markup_id));
                        release_pending(&mut pending, &out);
                    }
                    _ => {}
                }
                partner.apply(&e);
                let bot = e.session().and_then(|s| partner.bot_for_session(s)).map(|b| app_bot_name(&b.role)).unwrap_or_else(|| LEAD_BOT.into());
                let gone = matches!(e, Acp::Disconnected { .. });
                out.agent_in_turn(e, &bot, &provider.name, active_turn);
                if gone {
                    break;
                }
            }
        }
    }
    out.release(in_flight.take().and_then(|t| t.markup_id));
    release_pending(&mut pending, &out);
    drop((client, server));
    refuse(&mut commands, &mut out, &provider.name).await;
}

async fn refuse(commands: &mut tmpsc::UnboundedReceiver<AgentCommand>, out: &mut Out, agent: &str) {
    while let Some(cmd) = commands.recv().await {
        let AgentCommand::Send(r) = cmd else { continue };
        out.release(r.markup_id);
        out.send(AgentEvent::BotStatus { bot: r.bot, status: BotStatus::Idle });
        out.note(format!("{agent} is not running, so nothing was sent."));
    }
}
