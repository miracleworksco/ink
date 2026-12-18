use std::collections::HashMap;
use std::sync::mpsc;

use ink_agent::acp::AgentEvent as Acp;

use crate::state::{AgentEvent, BotStatus, Helper};

pub(super) struct Out {
    tx: mpsc::Sender<AgentEvent>,
    open: Option<String>,
    pills: HashMap<(String, String), u64>,
    next: u64,
    said: HashMap<String, bool>,
    gap: bool,
}

impl Out {
    pub(super) fn new(tx: mpsc::Sender<AgentEvent>) -> Out {
        Out { tx, open: None, pills: HashMap::new(), next: 1, said: HashMap::new(), gap: false }
    }

    pub(super) fn send(&self, e: AgentEvent) {
        let _ = self.tx.send(e);
    }

    pub(super) fn release(&self, markup_id: Option<u64>) {
        if let Some(id) = markup_id {
            self.send(AgentEvent::MarkupReleased(id));
        }
    }

    fn close(&mut self) {
        if self.open.take().is_some() {
            self.send(AgentEvent::ReplyEnd);
        }
    }

    fn line(&mut self, from: &str, text: String) {
        self.close();
        self.send(AgentEvent::ReplyStart { bot: from.into() });
        self.send(AgentEvent::ReplyChunk { text });
        self.send(AgentEvent::ReplyEnd);
    }

    pub(super) fn note(&mut self, text: String) {
        self.line("Ink", text);
    }

    fn pill(&mut self, session: &str, id: &str, label: String) {
        let key = (session.to_string(), id.to_string());
        if let Some(old) = self.pills.remove(&key) {
            self.send(AgentEvent::HelperFinished { id: old });
        }
        let n = self.next;
        self.next += 1;
        self.pills.insert(key, n);
        self.send(AgentEvent::HelperStarted(Helper { id: n, label, subsystem: None }));
    }

    fn unpill(&mut self, session: &str, id: &str) {
        if let Some(n) = self.pills.remove(&(session.to_string(), id.to_string())) {
            self.send(AgentEvent::HelperFinished { id: n });
        }
    }

    #[cfg(test)]
    pub(super) fn agent(&mut self, e: Acp, bot: &str, agent: &str) {
        self.agent_in_turn(e, bot, agent, true);
    }

    pub(super) fn agent_in_turn(&mut self, e: Acp, bot: &str, agent: &str, active_turn: bool) {
        match e {
            Acp::TextDelta { session, text } => {
                if !active_turn {
                    // Idle-session text (e.g. Claude compaction notice): emit complete line without flipping BotStatus.
                    self.line(bot, text);
                    return;
                }
                let text = if self.open.as_deref() != Some(bot) {
                    self.close();
                    self.send(AgentEvent::ReplyStart { bot: bot.into() });
                    self.open = Some(bot.into());
                    text
                } else if self.gap && !text.starts_with('\n') {
                    format!("\n\n{text}")
                } else {
                    text
                };
                self.gap = false;
                self.said.insert(session, true);
                self.send(AgentEvent::BotStatus { bot: bot.into(), status: BotStatus::Working });
                self.send(AgentEvent::ReplyChunk { text });
            }
            Acp::Thought { .. } | Acp::Status { .. } => {
                if active_turn {
                    self.send(AgentEvent::BotStatus { bot: bot.into(), status: BotStatus::Thinking });
                }
            }
            Acp::ToolCallStarted { session, id, title, .. } => {
                if active_turn {
                    self.send(AgentEvent::BotStatus { bot: bot.into(), status: BotStatus::Working });
                    self.gap = true;
                }
                self.pill(&session, &id, title);
            }
            Acp::ToolCallUpdated { session, id, title: Some(title) } if self.pills.contains_key(&(session.clone(), id.clone())) => self.pill(&session, &id, title),
            Acp::ToolCallUpdated { .. } => {}
            Acp::ToolCallFinished { session, id, .. } => self.unpill(&session, &id),
            Acp::HelperSpawned { session, helper_id, title } => self.pill(&session, &helper_id, format!("{title} (helper)")),
            Acp::HelperUpdated { session, helper_id, title, state } => {
                let label = format!("{} (helper, {state})", title.unwrap_or_else(|| "helper".into()));
                self.pill(&session, &helper_id, label);
            }
            Acp::HelperDone { session, helper_id, .. } => self.unpill(&session, &helper_id),
            Acp::PermissionDecided { title, approved, reason, .. } => {
                let text = if approved { format!("Allowed: {title}") } else { format!("Refused: {title} ({reason})") };
                self.line("Permissions", text);
            }
            Acp::TurnComplete { session, stop_reason } => {
                self.close();
                let keys: Vec<_> = self.pills.keys().filter(|(s, _)| *s == session).cloned().collect();
                for (s, id) in keys {
                    self.unpill(&s, &id);
                }
                if !self.said.remove(&session).unwrap_or(false) || stop_reason != "end_turn" {
                    self.note(format!("{bot}'s turn ended ({stop_reason})."));
                }
                self.send(AgentEvent::BotStatus { bot: bot.into(), status: BotStatus::Idle });
            }
            Acp::Error { message, .. } => {
                self.note(format!("{agent}: {message}"));
                self.send(AgentEvent::BotStatus { bot: bot.into(), status: BotStatus::Idle });
            }
            Acp::Disconnected { message } => {
                let keys: Vec<_> = self.pills.keys().cloned().collect();
                for (s, id) in keys {
                    self.unpill(&s, &id);
                }
                self.note(format!("{agent} stopped: {message}"));
                self.send(AgentEvent::BotStatus { bot: bot.into(), status: BotStatus::Idle });
            }
        }
    }
}
