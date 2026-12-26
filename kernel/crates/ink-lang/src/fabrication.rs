//! The fabrication names read by a part, a command, the BOM and the process checks.
use serde::{Deserialize, Serialize};
use std::str::FromStr;

/// Manufacturing process to check against.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ProcessKind {
    #[default]
    #[serde(rename = "3d-print")]
    Print3d,
    #[serde(rename = "cnc")]
    Cnc,
    #[serde(rename = "sheet-metal")]
    SheetMetal,
    #[serde(rename = "molded-plastic")]
    MoldedPlastic,
}

impl ProcessKind {
    pub const ALL: [ProcessKind; 4] = [Self::Print3d, Self::Cnc, Self::SheetMetal, Self::MoldedPlastic];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Print3d => "3d-print",
            Self::Cnc => "cnc",
            Self::SheetMetal => "sheet-metal",
            Self::MoldedPlastic => "molded-plastic",
        }
    }
}

impl FromStr for ProcessKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Self::parse(s)
    }
}

impl std::fmt::Display for ProcessKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The route, including any technology the writer actually specified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Process {
    Print,
    Fdm,
    Sla,
    Sls,
    Mjf,
    Cnc,
    Mill,
    Turn,
    Sheet,
    Laser,
    Cut,
    Mold,
}

use Process::*;
const WORDS: &[(Process, &[&str])] = &[
    (Print, &["3d-print", "3dprint", "3dp", "3d-printed", "print", "printed", "printing", "additive"]),
    (Fdm, &["fdm", "fff"]),
    (Sla, &["sla"]),
    (Sls, &["sls"]),
    (Mjf, &["mjf"]),
    (Cnc, &["cnc", "machining", "machined", "machine"]),
    (Mill, &["cnc-mill", "cnc-milled", "milling", "milled", "mill", "router", "routed"]),
    (Turn, &["cnc-turn", "cnc-turned", "turn", "turned", "turning", "lathe"]),
    (Sheet, &["sheet-metal", "sheet", "sheetmetal", "bend", "bent", "brake", "press-brake", "formed"]),
    (Laser, &["laser-cut", "laser", "lasercut"]),
    (Cut, &["waterjet", "water-jet", "waterjet-cut", "plasma", "plasma-cut"]),
    (
        Mold,
        &[
            "molded-plastic",
            "moulded-plastic",
            "injection-molding",
            "injection-moulding",
            "injection-molded",
            "injection",
            "molding",
            "moulding",
            "molded",
            "moulded",
            "mold",
            "mould",
        ],
    ),
];

impl Process {
    pub fn names() -> impl Iterator<Item = &'static str> {
        WORDS.iter().flat_map(|(_, words)| words.iter().copied())
    }

    pub fn kind(self) -> ProcessKind {
        match self {
            Print | Fdm | Sla | Sls | Mjf => ProcessKind::Print3d,
            Cnc | Mill | Turn => ProcessKind::Cnc,
            Sheet | Laser | Cut => ProcessKind::SheetMetal,
            Mold => ProcessKind::MoldedPlastic,
        }
    }

    pub fn read(name: &str) -> Option<Self> {
        Self::parse(name).ok()
    }

    /// A note like "CNC mill from stock" can contain ordinary words. A separate
    /// operation after a comma, a slash or "then" must itself name a process.
    /// A technology refines its family. Two different ones leave the route open.
    pub fn parse(name: &str) -> Result<Self, String> {
        let name = name.trim();
        let lower = name.to_ascii_lowercase().replace('_', "-");
        let word = |s: &str| WORDS.iter().find(|(_, names)| names.contains(&s)).map(|&(p, _)| p);
        if let Some(p) = word(&lower) {
            return Ok(p);
        }
        let unknown = || {
            let hint = crate::words::closest(&lower, Process::names()).map_or(String::new(), |s| format!(" {s}"));
            let kinds = ProcessKind::ALL.map(ProcessKind::as_str).join(", ");
            format!("unknown process '{name}'.{hint} Ink checks {kinds}.")
        };
        let mut found: Option<Self> = None;
        for step in lower.replace(" then ", ",").split([',', ';', '/', '+']).filter(|s| !s.trim().is_empty()) {
            let mut stated = false;
            for token in step.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()) {
                if matches!(token, "resin" | "dmls" | "casting" | "polyjet") {
                    return Err(format!("Ink cannot check process '{name}'."));
                }
                let Some(p) = word(token) else { continue };
                stated = true;
                if let Some(prior) = found {
                    if p.kind() != prior.kind() || prior != p && !matches!(prior, Print | Cnc | Sheet) && !matches!(p, Print | Cnc | Sheet) {
                        return Err(format!("Conflicting processes in '{name}'. Check each operation separately."));
                    }
                    if matches!(p, Print | Cnc | Sheet) {
                        continue;
                    }
                }
                found = Some(p);
            }
            if !stated {
                return Err(unknown());
            }
        }
        found.ok_or_else(unknown)
    }

    pub fn bought(name: &str) -> bool {
        matches!(
            name.trim().to_ascii_lowercase().as_str(),
            "buy"
                | "bought"
                | "cots"
                | "stock"
                | "purchased"
                | "purchase"
                | "off-the-shelf"
                | "cut-stock"
                | "cut-to-length"
                | "stock-cut"
                | "shop-prep"
                | "shop-modify"
                | "shop"
                | "in-house"
                | "cut-and-tap"
                | "cut-and-drill"
                | "modify-stock"
        )
    }
}

impl ProcessKind {
    pub fn of_fabrication(name: &str) -> Option<Self> {
        Process::read(name).map(Process::kind)
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        Process::parse(s).map(Process::kind)
    }
}
