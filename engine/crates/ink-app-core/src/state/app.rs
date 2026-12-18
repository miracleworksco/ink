use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use super::{AppState, Bot, BotStatus, ChatMessage, CheckSource, Health, LEAD_BOT, MassStatus, Scope, Selection, Speaker, Subsystem, ViewChange};
use crate::assembly::Assembly;

fn sane_span((lo, hi): (f64, f64)) -> (f64, f64) {
    if !lo.is_finite() || !hi.is_finite() {
        return (0.0, 0.0);
    }
    (lo.min(hi), lo.max(hi))
}

impl AppState {
    pub fn new(mut assembly: Assembly) -> AppState {
        assembly.time_span = sane_span(assembly.time_span);
        let subsystems = assembly.subsystems.iter().map(|s| Subsystem { id: s.id.clone(), name: s.name.clone(), bot: None, health: Health::Pass }).collect();
        AppState {
            time: assembly.time_span.0,
            assembly,
            lead: Bot { name: LEAD_BOT.into(), status: BotStatus::Idle },
            subsystems,
            helpers: Vec::new(),
            scope: Scope::Project,
            selection: None,
            checks: Vec::new(),
            chat: Vec::new(),
            session: 0,
            chat_open: true,
            playing: false,
            bom: OnceCell::new(),
            mass_status: MassStatus::Nothing,
            masses: HashMap::new(),
            unbounded_parts: HashSet::new(),
        }
    }

    pub fn set_assembly(&mut self, mut assembly: Assembly) -> ViewChange {
        assembly.time_span = sane_span(assembly.time_span);
        self.bom = OnceCell::new();
        let old = std::mem::take(&mut self.subsystems);
        self.subsystems = assembly
            .subsystems
            .iter()
            .map(|s| match old.iter().find(|o| o.id == s.id) {
                Some(o) => Subsystem { name: s.name.clone(), ..o.clone() },
                None => Subsystem { id: s.id.clone(), name: s.name.clone(), bot: None, health: Health::Pass },
            })
            .collect();
        self.assembly = assembly;
        let mut change = ViewChange::default();
        if let Scope::Subsystem(id) = &self.scope
            && self.subsystem(id).is_none()
        {
            self.scope = Scope::Project;
        }
        change.focus = Some(self.scope_id().map(str::to_owned));
        let kept = self.selection.as_ref().and_then(|s| self.assembly.part(&s.part_id)).filter(|p| self.in_scope(&p.subsystem)).map(|p| (p.name.clone(), p.subsystem.clone()));
        match kept {
            Some((name, sub)) => {
                if let Some(s) = self.selection.as_mut() {
                    s.name = name;
                    s.subsystem = sub;
                }
            }
            None => self.selection = None,
        }
        change.selection = Some(self.selection.as_ref().map(|s| s.part_id.clone()));
        let (lo, hi) = self.assembly.time_span;
        self.time = if self.time.is_finite() { self.time.clamp(lo, hi) } else { lo };
        if hi <= lo {
            self.playing = false;
        }
        change.time = Some(self.time);
        change
    }

    pub fn new_conversation(&mut self) {
        self.chat.clear();
        self.session = self.session.wrapping_add(1);
        self.helpers.clear();
        self.checks.retain(|c| c.source == CheckSource::Model);
        self.lead.status = BotStatus::Idle;
        for s in &mut self.subsystems {
            s.bot = None;
            s.health = Health::Pass;
        }
    }

    pub fn note(&mut self, from: &str, text: impl Into<String>) {
        self.chat.push(ChatMessage { from: Speaker::Bot(from.into()), text: text.into(), streaming: false });
    }

    pub fn subsystem(&self, id: &str) -> Option<&Subsystem> {
        self.subsystems.iter().find(|s| s.id == id)
    }

    pub fn scope_id(&self) -> Option<&str> {
        match &self.scope {
            Scope::Project => None,
            Scope::Subsystem(id) => Some(id),
        }
    }

    pub fn focus(&mut self, subsystem: Option<&str>) -> ViewChange {
        let subsystem = subsystem.filter(|id| self.subsystem(id).is_some());
        let next = match subsystem {
            Some(id) if self.scope_id() == Some(id) => Scope::Project,
            Some(id) => Scope::Subsystem(id.into()),
            None => Scope::Project,
        };
        if next != self.scope {
            self.bom = OnceCell::new();
        }
        self.scope = next;
        let mut change = ViewChange { focus: Some(self.scope_id().map(str::to_owned)), ..Default::default() };
        if let Some(sel) = &self.selection
            && !self.in_scope(&sel.subsystem)
        {
            self.selection = None;
            change.selection = Some(None);
        }
        change
    }

    pub fn in_scope(&self, subsystem: &str) -> bool {
        self.scope_id().is_none_or(|id| id == subsystem)
    }

    pub fn select(&mut self, part_id: Option<&str>, point: Option<[f32; 3]>) -> ViewChange {
        let part = part_id.and_then(|id| self.assembly.part(id)).filter(|p| self.in_scope(&p.subsystem));
        self.selection = match part {
            Some(p) if self.selection.as_ref().is_some_and(|s| s.part_id == p.id) && point.is_none() => None,
            Some(p) => Some(Selection { part_id: p.id.clone(), name: p.name.clone(), subsystem: p.subsystem.clone(), point }),
            None => None,
        };
        ViewChange { selection: Some(self.selection.as_ref().map(|s| s.part_id.clone())), ..Default::default() }
    }

    pub fn active_bot(&self) -> &Bot {
        self.scope_id().and_then(|id| self.subsystem(id)).and_then(|s| s.bot.as_ref()).unwrap_or(&self.lead)
    }

    pub fn breadcrumb(&self) -> Vec<String> {
        let mut crumbs = vec![self.assembly.name.clone()];
        if let Some(s) = self.scope_id().and_then(|id| self.subsystem(id)) {
            crumbs.push(s.name.clone());
        }
        crumbs
    }

    pub fn set_time(&mut self, t: f64) -> ViewChange {
        let (lo, hi) = sane_span(self.assembly.time_span);
        if t.is_finite() {
            let next = t.clamp(lo, hi);
            if self.time != next
                && let Some(selection) = &mut self.selection
            {
                // A part can stay selected across poses, its hit in world space cannot.
                selection.point = None;
            }
            self.time = next;
        }
        ViewChange { time: Some(self.time), ..Default::default() }
    }

    pub fn advance(&mut self, dt: f64) -> Option<ViewChange> {
        if !self.playing {
            return None;
        }
        let hi = self.assembly.time_span.1;
        let change = self.set_time(self.time + dt);
        if self.time >= hi {
            self.playing = false;
        }
        Some(change)
    }

    pub fn toggle_play(&mut self) -> Option<ViewChange> {
        let (lo, hi) = self.assembly.time_span;
        self.playing = !self.playing && hi > lo;
        (self.playing && self.time >= hi).then(|| self.set_time(lo))
    }
}
