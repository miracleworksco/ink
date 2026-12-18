use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::{AppState, Bot, BotStatus, CheckRun, CheckStatus, Health, Helper, Scope};

#[derive(Clone, Debug, PartialEq)]
pub enum Speaker {
    User,
    Bot(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatMessage {
    pub from: Speaker,
    pub text: String,
    pub streaming: bool,
}

pub const LEAD_BOT: &str = "Lead Bot";

#[derive(Clone, Debug, PartialEq)]
pub struct AgentRequest {
    pub bot: String,
    pub scope: Scope,
    pub selection: Option<String>,
    pub selection_subsystem: Option<String>,
    pub selection_point: Option<[f32; 3]>,
    pub selection_product: Option<String>,
    pub markup: Option<String>,
    pub markup_id: Option<u64>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AgentEvent {
    ReplyStart { bot: String },
    ReplyChunk { text: String },
    ReplyEnd,
    BotStatus { bot: String, status: BotStatus },
    MarkupReleased(u64),
    HelperStarted(Helper),
    HelperFinished { id: u64 },
    Check(CheckRun),
    Health { subsystem: String, health: Health },
    BotAssigned { subsystem: String, bot: String },
}

pub trait AgentBridge {
    fn send(&mut self, request: AgentRequest);
    fn cancel(&mut self) {}
    fn poll(&mut self) -> Vec<AgentEvent>;
}

impl AppState {
    pub fn agent_busy(&self) -> bool {
        self.lead.status != BotStatus::Idle || self.subsystems.iter().any(|s| s.bot.as_ref().is_some_and(|b| b.status != BotStatus::Idle))
    }

    pub fn send(&mut self, text: &str) -> Option<AgentRequest> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        self.chat.push(ChatMessage { from: Speaker::User, text: text.into(), streaming: false });
        self.chat_open = true;
        Some(AgentRequest {
            bot: self.active_bot().name.clone(),
            scope: self.scope.clone(),
            selection: self.selection.as_ref().map(|s| s.part_id.clone()),
            selection_subsystem: self.selection.as_ref().map(|s| s.subsystem.clone()),
            selection_point: self.selection.as_ref().and_then(|s| s.point),
            selection_product: self.selection.as_ref().and_then(|s| self.assembly.part(&s.part_id)?.product.as_ref()).map(|p| p.id.clone()),
            markup: None,
            markup_id: None,
            text: text.into(),
        })
    }

    fn bot_mut(&mut self, name: &str) -> Option<&mut Bot> {
        if self.lead.name == name {
            return Some(&mut self.lead);
        }
        self.subsystems.iter_mut().filter_map(|s| s.bot.as_mut()).find(|b| b.name == name)
    }

    pub fn apply(&mut self, event: AgentEvent) {
        match event {
            AgentEvent::ReplyStart { bot } => self.chat.push(ChatMessage { from: Speaker::Bot(bot), text: String::new(), streaming: true }),
            AgentEvent::ReplyChunk { text } => {
                if let Some(m) = self.chat.iter_mut().rev().find(|m| m.streaming) {
                    m.text.push_str(&text);
                }
            }
            AgentEvent::ReplyEnd => {
                if let Some(m) = self.chat.iter_mut().rev().find(|m| m.streaming) {
                    m.streaming = false;
                }
            }
            AgentEvent::BotStatus { bot, status } => {
                if let Some(b) = self.bot_mut(&bot) {
                    b.status = status;
                }
            }
            AgentEvent::HelperStarted(h) => self.helpers.push(h),
            AgentEvent::HelperFinished { id } => self.helpers.retain(|h| h.id != id),
            AgentEvent::Check(run) => {
                if let Some(c) = self.checks.iter_mut().find(|c| c.name == run.name && c.subsystem == run.subsystem && c.status == CheckStatus::Running && c.source == run.source) {
                    *c = run;
                } else {
                    self.checks.push(run);
                }
            }
            AgentEvent::Health { subsystem, health } => {
                if let Some(s) = self.subsystems.iter_mut().find(|s| s.id == subsystem) {
                    s.health = health;
                }
            }
            AgentEvent::BotAssigned { subsystem, bot } => {
                if let Some(s) = self.subsystems.iter_mut().find(|s| s.id == subsystem) {
                    s.bot = Some(Bot { name: bot, status: BotStatus::Idle });
                }
            }
            AgentEvent::MarkupReleased(_) => {}
        }
    }
}

pub struct MockAgent {
    pub(super) queue: VecDeque<AgentEvent>,
    immediate: Vec<AgentEvent>,
    pub pace: Duration,
    last: Instant,
    next_helper: u64,
}

impl MockAgent {
    pub fn new(pace: Duration) -> MockAgent {
        MockAgent { queue: VecDeque::new(), immediate: Vec::new(), pace, last: Instant::now(), next_helper: 1 }
    }

    fn reply(&self, r: &AgentRequest) -> String {
        let about = match (&r.selection, &r.scope) {
            (Some(part), _) => format!("the {}", part.replace('-', " ")),
            (None, Scope::Subsystem(s)) => format!("the {s}"),
            (None, Scope::Project) => "the whole machine".into(),
        };
        let markup_note = if r.markup.is_some() { " (with your 3D markup)" } else { "" };
        let words = r.text.split_whitespace().count();
        format!(
            "Looking at {about}{markup_note}. I ran a quick stress check on it — results are under Checks. \
             ({words} words heard; this is the scripted agent, --mock-agent.)"
        )
    }
}

impl AgentBridge for MockAgent {
    fn send(&mut self, r: AgentRequest) {
        let id = self.next_helper;
        self.next_helper += 1;
        let subsystem = match &r.scope {
            Scope::Subsystem(s) => Some(s.clone()),
            Scope::Project => None,
        };
        let check = format!("Stress: {}", r.selection.as_deref().or(subsystem.as_deref()).unwrap_or("machine"));
        let reply = self.reply(&r);
        let mut events = vec![
            AgentEvent::BotStatus { bot: r.bot.clone(), status: BotStatus::Thinking },
            AgentEvent::HelperStarted(Helper { id, label: format!("{check} (helper)"), subsystem: subsystem.clone() }),
            AgentEvent::Check(CheckRun { name: check.clone(), subsystem: subsystem.clone(), status: CheckStatus::Running, detail: "Running…".into(), ..Default::default() }),
        ];
        if let Some(s) = &subsystem {
            events.push(AgentEvent::Health { subsystem: s.clone(), health: Health::Busy });
        }
        events.push(AgentEvent::BotStatus { bot: r.bot.clone(), status: BotStatus::Working });
        events.push(AgentEvent::ReplyStart { bot: r.bot.clone() });
        let words: Vec<&str> = reply.split_inclusive(' ').collect();
        for chunk in words.chunks(3) {
            events.push(AgentEvent::ReplyChunk { text: chunk.concat() });
        }
        events.push(AgentEvent::ReplyEnd);
        events.push(AgentEvent::Check(CheckRun {
            name: check,
            subsystem: subsystem.clone(),
            status: CheckStatus::Pass,
            detail: "Peak 38 MPa; safety factor 7.2".into(),
            ..Default::default()
        }));
        if let Some(s) = &subsystem {
            events.push(AgentEvent::Health { subsystem: s.clone(), health: Health::Pass });
        }
        events.push(AgentEvent::HelperFinished { id });
        if let Some(markup_id) = r.markup_id {
            events.push(AgentEvent::MarkupReleased(markup_id));
        }
        events.push(AgentEvent::BotStatus { bot: r.bot, status: BotStatus::Idle });
        self.queue.extend(events);
    }

    fn cancel(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let mut unstarted_helpers = std::collections::HashSet::new();
        let mut unstarted_checks = std::collections::HashSet::new();
        let mut unstarted_health = std::collections::HashSet::new();
        let mut stopped_subsystems = std::collections::HashSet::new();
        let mut emitted_health = std::collections::HashSet::new();
        let mut unstarted_replies = 0usize;
        let mut idle_bots = std::collections::HashSet::new();
        let mut cleanup = VecDeque::new();
        while let Some(ev) = self.queue.pop_front() {
            match ev {
                AgentEvent::HelperStarted(h) => {
                    unstarted_helpers.insert(h.id);
                }
                // (A helper that never started is dropped with its finish.)
                AgentEvent::HelperFinished { id } if !unstarted_helpers.remove(&id) => {
                    cleanup.push_back(AgentEvent::HelperFinished { id });
                }
                AgentEvent::ReplyStart { .. } => {
                    unstarted_replies += 1;
                }
                AgentEvent::ReplyEnd => {
                    if unstarted_replies > 0 {
                        unstarted_replies -= 1;
                    } else {
                        cleanup.push_back(AgentEvent::ReplyEnd);
                    }
                }
                AgentEvent::Check(mut run) => {
                    let key = (run.name.clone(), run.subsystem.clone(), run.source);
                    if run.status == CheckStatus::Running {
                        unstarted_checks.insert(key);
                    } else if !unstarted_checks.remove(&key) {
                        if let Some(sub) = &run.subsystem {
                            stopped_subsystems.insert(sub.clone());
                        }
                        run.status = CheckStatus::Warn;
                        run.detail = "Stopped.".into();
                        cleanup.push_back(AgentEvent::Check(run));
                    }
                }
                AgentEvent::Health { subsystem, health } => {
                    if health == Health::Busy {
                        unstarted_health.insert(subsystem);
                    } else if !unstarted_health.remove(&subsystem) {
                        let resolved = if stopped_subsystems.contains(&subsystem) { Health::Warn } else { health };
                        emitted_health.insert(subsystem.clone());
                        cleanup.push_back(AgentEvent::Health { subsystem, health: resolved });
                    }
                }
                AgentEvent::MarkupReleased(id) => {
                    cleanup.push_back(AgentEvent::MarkupReleased(id));
                }
                AgentEvent::BotStatus { bot, status: BotStatus::Idle } if idle_bots.insert(bot.clone()) => {
                    cleanup.push_back(AgentEvent::BotStatus { bot, status: BotStatus::Idle });
                }
                _ => {}
            }
        }
        for subsystem in stopped_subsystems {
            if !emitted_health.contains(&subsystem) {
                cleanup.push_back(AgentEvent::Health { subsystem, health: Health::Warn });
            }
        }
        self.immediate.extend(cleanup);
    }

    fn poll(&mut self) -> Vec<AgentEvent> {
        let mut out = std::mem::take(&mut self.immediate);
        if self.pace.is_zero() {
            out.extend(self.queue.drain(..));
            return out;
        }
        let due = (self.last.elapsed().as_secs_f64() / self.pace.as_secs_f64()) as usize;
        if due == 0 {
            return out;
        }
        self.last = Instant::now();
        let n = due.min(self.queue.len());
        out.extend(self.queue.drain(..n));
        out
    }
}
