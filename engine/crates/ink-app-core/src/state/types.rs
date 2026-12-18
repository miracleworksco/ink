#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Pass,
    Warn,
    Fail,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BotStatus {
    Idle,
    Thinking,
    Working,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bot {
    pub name: String,
    pub status: BotStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Helper {
    pub id: u64,
    pub label: String,
    pub subsystem: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Subsystem {
    pub id: String,
    pub name: String,
    pub bot: Option<Bot>,
    pub health: Health,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Project,
    Subsystem(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub part_id: String,
    pub name: String,
    pub subsystem: String,
    pub point: Option<[f32; 3]>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    #[default]
    Running,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CheckSource {
    #[default]
    Agent,
    Model,
}

pub use ink_agent::checks::CheckTarget;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CheckRun {
    pub id: Option<String>,
    pub name: String,
    pub subsystem: Option<String>,
    pub status: CheckStatus,
    pub detail: String,
    pub part: Option<String>,
    pub target: CheckTarget,
    pub source: CheckSource,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewChange {
    pub focus: Option<Option<String>>,
    pub selection: Option<Option<String>>,
    pub time: Option<f64>,
}
