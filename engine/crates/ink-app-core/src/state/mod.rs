use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use crate::assembly::Assembly;

mod agent;
mod app;
mod bom;
#[cfg(test)]
mod tests;
mod types;

pub use agent::{AgentBridge, AgentEvent, AgentRequest, ChatMessage, LEAD_BOT, MockAgent, Speaker};
pub use bom::{BomLine, MassStatus, MassSummary, PartMass, filter_bom, mass_label, mass_summary};
pub use types::{Bot, BotStatus, CheckRun, CheckSource, CheckStatus, CheckTarget, Health, Helper, Scope, Selection, Subsystem, ViewChange};

pub struct AppState {
    pub assembly: Assembly,
    pub lead: Bot,
    pub subsystems: Vec<Subsystem>,
    pub helpers: Vec<Helper>,
    pub scope: Scope,
    pub selection: Option<Selection>,
    pub checks: Vec<CheckRun>,
    pub chat: Vec<ChatMessage>,
    pub session: u64,
    pub chat_open: bool,
    pub time: f64,
    pub playing: bool,
    bom: OnceCell<Vec<BomLine>>,
    pub mass_status: MassStatus,
    pub(crate) masses: HashMap<String, PartMass>,
    unbounded_parts: HashSet<String>,
}
