//! Reading emitted G-code back into moves, without trusting the planner.

use crate::arc_fit::arc_sweep_angle;
use crate::nonplanar::footprint::dist3;
use crate::orca_profile::template::line_has_unexpanded_placeholder;

/// Delimiter comments bounding the verified print body inside vendor-wrapped G-code.
pub const CORE_BODY_START: &str = crate::orca_profile::CORE_BODY_START;
pub const CORE_BODY_END: &str = crate::orca_profile::CORE_BODY_END;

/// Most samples taken along one move, however long the text claims it is.
const MAX_SAMPLES_PER_MOVE: usize = 20_000;

/// The `; ROLE:` a move was printed under, as far as the verifiers tell roles apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveRole {
    Other,
    Support,
    SupportInterface,
}

/// One motion command parsed back from G-code text, in absolute bed coordinates.
#[derive(Clone, Copy, Debug)]
pub struct Move {
    pub line: usize,
    pub x_word: bool,
    pub y_word: bool,
    pub raw_e: f64,
    pub feature: Option<crate::PathRole>,
    pub rapid: bool,
    /// `Some(ccw)` for `G2` / `G3`.
    pub arc: Option<bool>,
    pub from: [f64; 3],
    pub to: [f64; 3],
    pub center: [f64; 2],
    /// Filament fed over the move (mm), whichever extruder mode the text was written in.
    pub e: f64,
    pub feed_mm_min: f64,
    pub z_word: bool,
    pub role: MoveRole,
    /// Printed under `; ROLE:NonPlanarLeveling`: the leveling pass under a finishing shell.
    pub leveling: bool,
    /// Inside a `; WIPE_RETRACT` .. `; WIPE_RETRACT_END` block: a wipe that may retract.
    pub wipe: bool,
    /// Dry backward pass marked WIPE, ending at the next retract or travel.
    pub dry_wipe: bool,
    /// Retracted lift, crossing and landing. Layer changes are not lifts.
    pub z_hop: bool,
    /// Inside a planar scarf ramp (`; SCARF_UP` .. `; SCARF_BODY`) before any skin pass: a wall
    /// bead climbing to its own layer, not a skin move. The scarf verifiers bound the ramp.
    pub scarf_ramp: bool,
    /// The tool slot selected when the move ran: 0 until a scheduled tool change, whether a
    /// bare `T` command or a vendor macro, selects another.
    pub tool: usize,
}

impl Move {
    pub fn length(&self) -> f64 {
        match self.arc {
            Some(ccw) => {
                let r = (self.from[0] - self.center[0]).hypot(self.from[1] - self.center[1]);
                let a0 = (self.from[1] - self.center[1]).atan2(self.from[0] - self.center[0]);
                let a1 = (self.to[1] - self.center[1]).atan2(self.to[0] - self.center[0]);
                (r * arc_sweep_angle(a0, a1, ccw)).hypot(self.to[2] - self.from[2])
            }
            None => dist3(self.from, self.to),
        }
    }

    pub fn extrudes(&self) -> bool {
        !self.rapid && self.e > 1e-9 && self.length() > 1e-6
    }

    /// Points along the move no further than `step` apart, both ends included.
    pub fn polyline(&self, step: f64) -> Vec<[f64; 3]> {
        let n = ((self.length() / step).ceil() as usize).clamp(1, MAX_SAMPLES_PER_MOVE);
        match self.arc {
            Some(ccw) => {
                let c = self.center;
                let r = (self.from[0] - c[0]).hypot(self.from[1] - c[1]);
                let a0 = (self.from[1] - c[1]).atan2(self.from[0] - c[0]);
                let a1 = (self.to[1] - c[1]).atan2(self.to[0] - c[0]);
                let sweep = arc_sweep_angle(a0, a1, ccw) * if ccw { 1.0 } else { -1.0 };
                (0..=n)
                    .map(|k| {
                        let t = k as f64 / n as f64;
                        let th = a0 + sweep * t;
                        [
                            c[0] + r * th.cos(),
                            c[1] + r * th.sin(),
                            self.from[2] + t * (self.to[2] - self.from[2]),
                        ]
                    })
                    .collect()
            }
            None => (0..=n)
                .map(|k| {
                    let t = k as f64 / n as f64;
                    [
                        self.from[0] + t * (self.to[0] - self.from[0]),
                        self.from[1] + t * (self.to[1] - self.from[1]),
                        self.from[2] + t * (self.to[2] - self.from[2]),
                    ]
                })
                .collect(),
        }
    }
}

/// One `; WIPE_RETRACT` .. `; WIPE_RETRACT_END` block read back.
#[derive(Clone, Copy, Debug)]
pub struct WipeBlock {
    /// Line of the opening comment (1-based).
    pub line: usize,
    /// Largest filament retraction in the hotend while the block ran, counting any retraction
    /// made since the last extrusion before it (mm).
    pub retracted_mm: f64,
    /// Filament fed forward inside the block (mm); a wipe only ever retracts.
    pub fed_mm: f64,
    /// Ended by its own `; WIPE_RETRACT_END`, not cut off by another block, a role, a layer, a
    /// scarf ramp, the skin pass, the end sequence, a rapid move or the end of the program.
    pub closed: bool,
}

/// A G-code program read back as the motion a printer would make of it.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub line_count: usize,
    pub wrapped: bool,
    pub(crate) body_end: usize,
    pub(crate) firmware: Vec<(usize, String)>,
    pub controls: Vec<(usize, Control)>,
    pub skin_line: Option<usize>,
    // Only a reconciled, swept schedule authorizes a return to planar motion.
    pub(crate) skin_end: Option<usize>,
    pub moves: Vec<Move>,
    /// Every wipe block, in order.
    pub wipe_blocks: Vec<WipeBlock>,
    /// Lines whose effect on position, units or extrusion this reader does not model. A
    /// program with any of them cannot be verified, because the printer would not be where the
    /// reader thinks it is.
    pub rejected: Vec<String>,
    /// The Klipper leveling command in force at the first motion: Z homed after it, and the
    /// motors never off since.
    pub(crate) leveled: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub enum Control {
    Comment(String),
    Acceleration(f64),
    Jerk(f64),
    Fan(f64),
    Temperature(u16, f64),
    Tool(usize),
    Park(usize),
    Pause(crate::intent::Pause),
    ConfirmInsertion(usize),
    Resume(usize),
}
impl Program {
    pub(crate) fn in_skin(&self, line: usize) -> bool {
        self.skin_line.is_some_and(|start| line >= start)
            && self.skin_end.is_none_or(|end| line <= end)
    }
    pub fn planar_moves(&self) -> &[Move] {
        &self.moves[..self.skin_line.map_or(self.moves.len(), |line| {
            self.moves.partition_point(|m| m.line < line)
        })]
    }
    /// Project a verified directed execution onto its planar substrate.
    pub(crate) fn substrate(&self) -> Self {
        let mut out = self.clone();
        if let Some(start) = self.skin_line {
            let end = self.skin_end.unwrap_or(usize::MAX);
            out.moves.retain(|m| m.line < start || m.line > end);
            out.controls.retain(|(n, _)| *n < start || *n > end);
            out.skin_line = None;
            out.skin_end = None;
        }
        out
    }
    /// What `tool` prints off the prime tower, as the program a printer with that nozzle alone
    /// would run: its beads outside the tower (`on_tower` names a tower bead) and the travel
    /// between them. A stretch between two such beads in which another tool moves or anything
    /// else is laid (the other material, a tower wall, a purge) is kept only for where it
    /// leaves the nozzle: its moves lose their words and their filament, so a single-tool
    /// verifier checks none of the lifts, crossings and retractions the multi-material
    /// verifier owns. No bead of `tool` off the tower is ever dropped or changed.
    pub(crate) fn tool_body(&self, tool: usize, on_tower: impl Fn(&Move) -> bool) -> Self {
        let mut out = self.clone();
        let (mut gap, mut foreign) = (0, false);
        for i in 0..=out.moves.len() {
            let bead = out
                .moves
                .get(i)
                .map(|m| m.tool == tool && m.extrudes() && !on_tower(m));
            if bead == Some(false) {
                foreign |= out.moves[i].tool != tool || out.moves[i].extrudes();
                continue;
            }
            if foreign {
                for m in &mut out.moves[gap..i] {
                    *m = Move {
                        rapid: true,
                        arc: None,
                        e: 0.,
                        raw_e: 0.,
                        x_word: false,
                        y_word: false,
                        z_word: false,
                        ..*m
                    };
                }
            }
            (gap, foreign) = (i + 1, false);
        }
        out
    }
    /// Walk comments/controls and motion in source order without rescanning text.
    pub fn events(&self) -> impl Iterator<Item = (usize, Event<'_>)> {
        let mut moves = self.moves.iter().peekable();
        let mut controls = self.controls.iter().peekable();
        std::iter::from_fn(move || {
            if let Some(m) = moves.peek()
                && controls.peek().is_none_or(|(n, _)| *n > m.line)
            {
                return moves.next().map(|m| (m.line, Event::Motion(m)));
            }
            controls.next().map(|(n, c)| (*n, Event::Control(c)))
        })
    }

    /// This program as `machine` would run it: rejected when the machine levels by a Klipper
    /// command and would print without it. Klipper skips a leveling command it does not know and
    /// forgets a leveling when the motors turn off, so nothing on the printer stops that print.
    pub(crate) fn on(&self, machine: &crate::MachineSpec) -> std::borrow::Cow<'_, Self> {
        let Some(level) = machine.klipper_leveling().filter(|l| self.leveled != Some(*l)) else {
            return std::borrow::Cow::Borrowed(self);
        };
        let mut out = self.clone();
        out.rejected.push(format!(
            "{} is not leveled when printing starts (needs `{level}`, then Z homed again, with the motors left on)",
            machine.name
        ));
        std::borrow::Cow::Owned(out)
    }

    /// One failure reason naming the lines that could not be read, if there are any.
    pub fn rejection(&self) -> Option<String> {
        let first: Vec<&str> = self.rejected.iter().take(3).map(String::as_str).collect();
        (!first.is_empty()).then(|| {
            format!(
                "{} G-code lines cannot be verified: {}",
                self.rejected.len(),
                first.join("; ")
            )
        })
    }
}

/// Read every motion command (`G0`-`G3`) of a G-code program, following the modal state a
/// printer keeps: absolute or relative positioning (`G90` / `G91`), absolute or relative
/// extrusion (`M82` / `M83`), `G92 E`, and the feed.
///
/// Anything else that would move the coordinate system, change units, scale motion or flow, or
/// that this reader does not know, is recorded in [`Program::rejected`] instead of being
/// skipped: inches (`G20`), work offsets (`G54`..`G59`, `G92` on X, Y or Z, `M206`), flow and
/// feed scaling (`M221`, `M220`), tool changes, macros. `G90` / `G91` also switch the extruder
/// mode on some firmwares and not on others, so extrusion after one of them is rejected until
/// `M82` or `M83` says which mode is meant.
pub fn parse_program(gcode: &str) -> Program {
    read(gcode, None, None, None)
}

/// The package preamble establishes relative extrusion and a safe initial position.
/// Only this dialect admits object labels, fan channels and layer notifications.
pub(crate) fn parse_plate(gcode: &str, start: [f64; 3]) -> Program {
    read(gcode, Some(start), None, None)
}

/// Only a multi-material job can authorize a tool sequence. The vendor
/// template remains a delimited firmware command, checked separately by
/// the multi-material collision and thermal verifier.
pub(crate) fn parse_multimaterial(gcode: &str, plan: &crate::multimaterial::MmPlan) -> Program {
    read(gcode, None, Some(plan), None)
}

pub(crate) fn directed(gcode: &str, tools: &[usize]) -> Program {
    read(gcode, None, None, Some(tools))
}

fn read(
    gcode: &str,
    plate_start: Option<[f64; 3]>,
    multi: Option<&crate::multimaterial::MmPlan>,
    directed: Option<&[usize]>,
) -> Program {
    use crate::multimaterial::{TOOLCHANGE_BLOCK_END, TOOLCHANGE_BLOCK_START};
    let mut tools = Vec::new();
    if let Some(plan) = multi {
        tools = plan.tool_sequence();
    }
    if let Some(schedule) = directed {
        tools.extend_from_slice(schedule);
    }
    let mut tools = tools.into_iter().peekable();
    let mut debts = std::collections::HashMap::new();
    // The slot the last authorized change selected.
    let mut active = 0;
    let mut in_macro = false;
    let mut macro_tool = None;
    let mut switch = |slot, active: &mut usize, debt: &mut f64| {
        if tools.next() != Some(slot) {
            return false;
        }
        if directed.is_some() || multi.is_some_and(|p| p.config.independent_extruders) {
            debts.insert(*active, *debt);
            *debt = debts.get(&slot).copied().unwrap_or(0.);
        } else {
            *debt = 0.;
        }
        *active = slot;
        true
    };
    let plate = plate_start.is_some();
    let mut controls = Vec::new();
    let mut firmware = Vec::new();
    let mut dry_wipe = false;
    let mut layer_change = false;
    let mut hop_from = None;
    let mut feature = None;
    let mut skin_line = None;
    let mut line_count = 0;
    let mut moves = Vec::new();
    let mut rejected: Vec<String> = Vec::new();

    // Pre-scan full program for unexpanded placeholders and print-body delimiters.
    let mut start_lines = Vec::new();
    let mut end_lines = Vec::new();
    for (n, raw) in gcode.lines().enumerate() {
        line_count = n + 1;
        let trimmed = raw.trim();
        if trimmed == CORE_BODY_START {
            start_lines.push(n);
        } else if trimmed == CORE_BODY_END {
            end_lines.push(n);
        }
        if line_has_unexpanded_placeholder(raw) {
            let code = raw.split(';').next().unwrap_or("").trim();
            rejected.push(format!(
                "line {}: `{code}` (unexpanded template placeholder)",
                n + 1
            ));
        }
    }
    let (body_start, body_end) = match (start_lines.as_slice(), end_lines.as_slice()) {
        ([], []) => (0usize, usize::MAX),
        ([s], [e]) if s < e => (*s + 1, *e),
        ([_], []) => {
            rejected.push("CORE_BODY_START without matching CORE_BODY_END".into());
            return Program {
                moves,
                rejected,
                ..Default::default()
            };
        }
        ([], [_]) => {
            rejected.push("CORE_BODY_END without matching CORE_BODY_START".into());
            return Program {
                moves,
                rejected,
                ..Default::default()
            };
        }
        ([s], [e]) => {
            rejected.push(format!(
                "CORE_BODY_END (line {}) precedes CORE_BODY_START (line {})",
                e + 1,
                s + 1
            ));
            return Program {
                moves,
                rejected,
                ..Default::default()
            };
        }
        _ => {
            rejected.push("duplicate print-body delimiter in G-code".into());
            return Program {
                moves,
                rejected,
                ..Default::default()
            };
        }
    };

    let [x, y, z] = plate_start.unwrap_or_default();
    let mut modal = MotionModal::new(x, y, z);
    modal.rel_e = plate;
    let mut e_mode_known = true;

    // Physical filament retraction debt in the hotend (mm). Positive E consumes retraction debt
    // before depositing plastic, and G92 E resets only the coordinate counter, never the debt.
    let mut retract_debt = 0.0f64;
    let mut printed = false;
    let mut role = MoveRole::Other;
    let mut leveling = false;
    let mut wipe_blocks: Vec<WipeBlock> = Vec::new();
    let mut wipe: Option<WipeBlock> = None;
    let mut scarf_ramp = false;
    let mut skin_started = false;
    let mut handoff = None;
    let mut homed = false;
    let mut motors_off = false;
    // The last leveling command, and whether Z was homed after it.
    let mut level: Option<(&'static str, bool)> = None;
    let mut leveled = None;
    for (n, raw) in gcode.lines().enumerate() {
        if n < body_start || n >= body_end {
            continue;
        }
        let line = raw.trim();
        if multi.is_some() {
            if line == TOOLCHANGE_BLOCK_START {
                if in_macro {
                    rejected.push("nested toolchange macro".into());
                }
                in_macro = true;
                macro_tool = None;
            } else if line == TOOLCHANGE_BLOCK_END {
                if !in_macro
                    || !macro_tool.is_some_and(|slot| switch(slot, &mut active, &mut retract_debt))
                {
                    rejected.push("missing or unscheduled macro tool".into());
                }
                in_macro = false;
            } else if in_macro {
                if let Some(slot) = line
                    .split_whitespace()
                    .next()
                    .and_then(|cmd| cmd.strip_prefix('T'))
                    .and_then(|v| v.parse::<usize>().ok())
                    && !matches!(slot, 255 | 65279 | 65535)
                    && macro_tool.replace(slot).is_some_and(|last| last != slot)
                {
                    rejected.push("multiple tool targets in macro".into());
                }
                // The macro contract restores absolute XYZ at the tower.
                // Preserve each source line for byte-level reconciliation.
                if let Some(c) = line.strip_prefix(';') {
                    controls.push((n, Control::Comment(c.trim().into())));
                } else {
                    firmware.push((n, raw.to_owned()));
                }
                continue;
            }
        }
        // A pause must be a blocking firmware command between the park and
        // confirmation. No motion or state change may split this transaction.
        use crate::intent::Pause;
        let marker = |prefix: &str| line.strip_prefix(prefix)?.parse::<usize>().ok();
        let pause = [Pause::Bambu, Pause::Klipper, Pause::Marlin]
            .into_iter()
            .find(|p| p.command() == line);
        let action = match (
            handoff,
            marker("; PARK "),
            pause,
            marker("; CONFIRM_INSERTION "),
            marker("; RESUME "),
        ) {
            (None, Some(id), _, _, _) => {
                handoff = Some((id, 1));
                Some(Control::Park(id))
            }
            (Some((id, 1)), _, Some(p), _, _) if !plate || p == Pause::Bambu => {
                handoff = Some((id, 2));
                Some(Control::Pause(p))
            }
            (Some((id, 2)), _, _, Some(i), _) if i == id => {
                handoff = Some((id, 3));
                Some(Control::ConfirmInsertion(id))
            }
            (Some((id, 3)), _, _, _, Some(i)) if i == id => {
                handoff = None;
                Some(Control::Resume(id))
            }
            (None, None, None, None, None) => None,
            _ => {
                rejected.push(format!("line {}: invalid insertion sequence", n + 1));
                continue;
            }
        };
        if let Some(action) = action {
            controls.push((n, action));
            continue;
        }
        if let Some(c) = line.strip_prefix(';').map(str::trim) {
            if c == "END_SKIN" {
                skin_started = false;
            }
            dry_wipe = c == "WIPE";
            if c.starts_with("LAYER:") {
                layer_change = true;
            }
            if c == "WIPE_RETRACT"
                || c == "WIPE_RETRACT_END"
                || c.starts_with("ROLE:")
                || c.starts_with("LAYER:")
                || c.starts_with("SCARF_")
                || c.starts_with("NONPLANAR_SKIN")
                || c == "END GCODE"
            {
                // A block is cut off by anything but its own end: another block, a role, a
                // layer, a scarf ramp, the skin pass or the end sequence.
                if let Some(mut block) = wipe.take() {
                    block.closed = c == "WIPE_RETRACT_END";
                    wipe_blocks.push(block);
                }
            }
            if c.starts_with("NONPLANAR_SKIN") {
                skin_line.get_or_insert(n);
                skin_started = true;
            }
            controls.push((n, Control::Comment(c.to_owned())));
            if c.starts_with("SCARF_")
                || c.starts_with("ROLE:")
                || c.starts_with("LAYER:")
                || c.starts_with("NONPLANAR_SKIN")
                || c == "END GCODE"
            {
                // Only a ramp of the planar body: a marker inside the skin pass excuses nothing.
                scarf_ramp = c.starts_with("SCARF_UP") && !skin_started;
            }
            if c == "WIPE_RETRACT" {
                wipe = Some(WipeBlock {
                    line: n + 1,
                    retracted_mm: retract_debt,
                    fed_mm: 0.0,
                    closed: false,
                });
            }
        }
        if let Some(rest) = line.strip_prefix("; ROLE:") {
            let name = rest.split_whitespace().next();
            feature = name.and_then(crate::PathRole::from_label);
            role = match name {
                Some("Support") => MoveRole::Support,
                Some("SupportInterface") => MoveRole::SupportInterface,
                _ => MoveRole::Other,
            };
            leveling = name == Some(crate::nonplanar::LEVELING_ROLE);
            continue;
        }
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        let code = line
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_uppercase();
        let mut parts = code.split_whitespace();
        let Some(cmd) = parts.next() else {
            continue;
        };
        if !matches!(cmd, "G0" | "G1" | "G2" | "G3")
            && (!printed || matches!(cmd, "M73" | "M84") || multi.is_some())
        {
            firmware.push((n, line.to_owned()));
        }
        let mut reject = |why: &str| rejected.push(format!("line {}: `{code}` ({why})", n + 1));
        // A word is a letter and a finite number.
        let word = |tok: &str| -> Option<(char, f64)> {
            let letter = tok.chars().next()?;
            if !letter.is_ascii_uppercase() || tok[1..].contains('E') {
                return None;
            }
            let val = tok[letter.len_utf8()..].parse::<f64>().ok()?;
            val.is_finite().then_some((letter, val))
        };
        if let Some(plan) = multi
            && matches!(cmd, "M620" | "M621")
        {
            let slot = parts
                .next()
                .and_then(|v| v.strip_prefix('S'))
                .and_then(|v| v.strip_suffix('A'))
                .and_then(|v| v.parse::<usize>().ok());
            if parts.next().is_some()
                || slot.is_none_or(|s| !plan.zones.iter().any(|z| z.slot == s))
            {
                reject("invalid slot selector");
            }
            continue;
        }
        if multi.is_some() && cmd == "M141" {
            if !matches!(parts.next().and_then(word),Some(('S',s)) if (0.0..=100.).contains(&s))
                || parts.next().is_some()
            {
                reject("invalid chamber temperature");
            }
            continue;
        }
        if plate {
            match cmd {
                "M624" if parts.clone().eq(["AQAAAAAAAAA="]) => continue,
                "M625" if parts.clone().next().is_none() => continue,
                "M73" | "M991" | "M142" => {
                    let allowed = match cmd {
                        "M73" => "PRL",
                        "M991" => "SP",
                        _ => "PRSUVO",
                    };
                    let mut seen = Vec::new();
                    for arg in parts {
                        if let Some((k, v)) = word(arg)
                            && allowed.contains(k)
                            && !seen.contains(&k)
                            && v >= 0.
                        {
                            seen.push(k);
                        } else {
                            reject("invalid vendor control");
                        }
                    }
                    if seen.is_empty() {
                        reject("missing vendor parameter");
                    }
                    continue;
                }
                "M82" | "G91" => {
                    reject("unexpected print-body mode");
                    continue;
                }
                _ => {}
            }
        }
        if matches!(cmd, "SET_VELOCITY_LIMIT" | "SET_PRESSURE_ADVANCE") {
            let mut seen = 0u8;
            for arg in parts {
                let Some((name, value)) = arg.split_once('=') else {
                    reject("malformed setting");
                    continue;
                };
                let Ok(v) = value.parse::<f64>() else {
                    reject("malformed setting");
                    continue;
                };
                let bit = match (cmd, name) {
                    ("SET_VELOCITY_LIMIT", "ACCEL") => {
                        controls.push((n, Control::Acceleration(v)));
                        1
                    }
                    ("SET_VELOCITY_LIMIT", "VELOCITY") => 2,
                    ("SET_PRESSURE_ADVANCE", "ADVANCE") => 4,
                    _ => 0,
                };
                if bit == 0 || seen & bit != 0 || !v.is_finite() || v < 0. {
                    reject("unsupported setting");
                }
                seen |= bit;
            }
            if seen == 0 {
                reject("empty setting");
            }
            continue;
        }
        // Klipper's gantry leveling. It moves Z, so only Z homing or motion set after it holds.
        let leveling_command = ["Z_TILT_ADJUST", "QUAD_GANTRY_LEVEL"]
            .into_iter()
            .find(|l| *l == cmd);
        if let Some(command) = leveling_command {
            if parts.next().is_some() {
                reject("unexpected arguments");
            }
            if !homed || !moves.is_empty() {
                reject("leveling outside homing and first motion");
            }
            level = Some((command, false));
            continue;
        }
        if cmd == "G28" && homed && moves.is_empty() && parts.clone().eq(["Z"]) {
            level = level.map(|(command, _)| (command, true));
            continue;
        }
        let Some((kind, number)) = word(cmd) else {
            reject("unsupported command");
            continue;
        };
        if !cmd[1..].bytes().all(|b| b.is_ascii_digit()) {
            reject("unsupported command number");
            continue;
        }
        // Klipper matches names literally: it skips a G028, and what it skips never happened.
        if cmd.len() > 2 && cmd.as_bytes()[1] == b'0' {
            reject("leading zero in command number");
            continue;
        }
        let number = number as i64;
        if matches!(
            (kind, number),
            ('G', 17 | 21 | 28 | 90 | 91) | ('M', 82 | 83 | 84 | 107) | ('T', _)
        ) && parts.clone().next().is_some()
        {
            reject("unexpected arguments");
            continue;
        }
        match (kind, number) {
            ('G', motion @ (0..=3)) => {
                if motors_off {
                    reject("motion after the motors turned off");
                }
                if moves.is_empty() {
                    leveled = level.and_then(|(command, z_homed)| z_homed.then_some(command));
                }
                let parsed = modal.decode(motion, parts, false);
                let Ok(mv) = parsed else {
                    reject(parsed.unwrap_err());
                    continue;
                };
                if motion >= 2 && !modal.move_path_len(cmd, &mv).1 {
                    reject("inconsistent arc radii");
                }
                let pos = [modal.cur_x, modal.cur_y, modal.cur_z];
                let to = [mv.nx, mv.ny, mv.nz];
                let ij = [mv.i_off, mv.j_off];
                let raw_de = mv.delta_e;
                if mv.has_e && !e_mode_known {
                    reject("extrusion after G90/G91 without M82/M83");
                }
                modal.commit_pos(&mv);
                let de = if raw_de < 0.0 {
                    retract_debt += -raw_de;
                    raw_de
                } else if raw_de > 0.0 {
                    let recovered = raw_de.min(retract_debt);
                    retract_debt -= recovered;
                    raw_de - recovered
                } else {
                    0.0
                };
                if motion == 0
                    && let Some(block) = wipe.take()
                {
                    wipe_blocks.push(block);
                }
                if let Some(block) = &mut wipe {
                    block.retracted_mm = block.retracted_mm.max(retract_debt);
                    block.fed_mm += raw_de.max(0.0);
                }
                dry_wipe &= motion != 0 && !mv.has_e && !mv.has_z;
                if !layer_change
                    && retract_debt > 1e-9
                    && to[2] > pos[2]
                    && !skin_started
                    && !scarf_ramp
                {
                    hop_from.get_or_insert(pos[2]);
                }
                let z_hop = hop_from.is_some();
                if hop_from.is_some_and(|z| to[2] <= z) {
                    hop_from = None;
                }
                if mv.has_z || de > 0. {
                    layer_change = false;
                }
                let mv = Move {
                    rapid: motion == 0,
                    arc: match motion {
                        2 => Some(false),
                        3 => Some(true),
                        _ => None,
                    },
                    from: pos,
                    to,
                    center: [pos[0] + ij[0], pos[1] + ij[1]],
                    e: de,
                    feed_mm_min: modal.cur_feed,
                    z_word: mv.has_z,
                    x_word: mv.has_x,
                    y_word: mv.has_y,
                    raw_e: raw_de,
                    line: n,
                    feature,
                    role,
                    leveling,
                    wipe: wipe.is_some(),
                    dry_wipe,
                    z_hop,
                    scarf_ramp,
                    tool: active,
                };
                printed |= mv.extrudes() || raw_de > 1e-9;
                moves.push(mv);
            }
            // Dwell, XY plane, millimetres.
            ('G', 17 | 21) => {}
            ('G', 28) => {
                if !moves.is_empty() {
                    reject("homing after motion");
                }
                if printed {
                    reject("homing after printing has started");
                }
                homed = true;
                motors_off = false;
                level = level.map(|(command, _)| (command, true));
            }
            ('G', 90) => {
                modal.abs_xyz = true;
                e_mode_known = false;
            }
            ('G', 91) => {
                modal.abs_xyz = false;
                e_mode_known = false;
            }
            ('G', 92) => {
                let mut seen = Vec::new();
                for tok in parts {
                    if seen.contains(&tok.as_bytes()[0]) {
                        reject("duplicate offset");
                    }
                    seen.push(tok.as_bytes()[0]);
                    match word(tok) {
                        Some(('E', val)) => modal.cur_e = val,
                        Some((axis @ ('X' | 'Y' | 'Z'), val))
                            if (val
                                - [modal.cur_x, modal.cur_y, modal.cur_z]
                                    [axis as usize - 'X' as usize])
                                .abs()
                                <= 1e-9 => {}
                        _ => reject("coordinate offset"),
                    }
                }
                if seen.is_empty() {
                    reject("coordinate offset");
                }
            }
            ('M', 82) => {
                modal.rel_e = false;
                e_mode_known = true;
            }
            ('M', 83) => {
                modal.rel_e = true;
                e_mode_known = true;
            }
            // The printer no longer knows where it is, and Klipper drops its leveling.
            ('M', 84) => {
                motors_off = true;
                homed = false;
                level = None;
            }
            ('M', 107) => controls.push((n, Control::Fan(0.))),
            // Progress shown on the printer's screen: percent done and minutes left.
            ('M', 73) => {
                let words: Vec<_> = parts.map(word).collect();
                if !matches!(words[..], [Some(('P', p)), Some(('R', r))] if (0.0..=100.0).contains(&p) && r >= 0.0)
                {
                    reject("invalid progress report");
                }
            }
            ('M', 104 | 106 | 109 | 140 | 190 | 204 | 205 | 572) | ('G', 4) => {
                let allowed = match (kind, number) {
                    ('M', 104 | 109) if multi.is_some() => "TS",
                    ('M', 205) => "XY",
                    ('M', 106) if plate => "PS",
                    ('G', 4) => "PS",
                    _ => "S",
                };
                let mut seen = Vec::new();
                for arg in parts {
                    let Some((k, v)) = word(arg) else {
                        reject("malformed word");
                        continue;
                    };
                    if !allowed.contains(k) || seen.contains(&k) || v < 0. {
                        reject("unsupported or duplicate word");
                        continue;
                    }
                    seen.push(k);
                    match (number, k) {
                        (204, 'S') => controls.push((n, Control::Acceleration(v))),
                        (205, 'X') => controls.push((n, Control::Jerk(v))),
                        (106, 'S') if v <= 255. => controls.push((n, Control::Fan(v))),
                        (106, 'P') if plate && matches!(v, 1. | 2. | 3. | 10.) => {}
                        (106, _) => reject("invalid fan"),
                        (104 | 109 | 140 | 190, 'S') => {
                            controls.push((n, Control::Temperature(number as u16, v)))
                        }
                        _ => {}
                    }
                }
                if seen.is_empty() || (matches!(number, 104 | 106 | 109) && !seen.contains(&'S')) {
                    reject("missing parameter");
                }
            }
            ('T', slot) => {
                controls.push((n, Control::Tool(slot as usize)));
                let authorized = if multi.is_some() || directed.is_some() {
                    switch(slot as usize, &mut active, &mut retract_debt)
                } else {
                    slot == 0
                };
                if !authorized {
                    reject("unscheduled tool change");
                }
            }
            _ => reject("unsupported command"),
        }
    }
    if handoff.is_some() {
        rejected.push("incomplete insertion".into());
    }
    if in_macro || tools.next().is_some() {
        rejected.push("incomplete tool schedule".into());
    }
    wipe_blocks.extend(wipe);
    Program {
        line_count,
        controls,
        skin_line,
        skin_end: None,
        wrapped: body_start > 0,
        body_end,
        firmware,
        moves,
        wipe_blocks,
        rejected,
        leveled,
    }
}

pub enum Event<'a> {
    Motion(&'a Move),
    Control(&'a Control),
}
pub(crate) struct MotionModal {
    pub abs_xyz: bool,
    pub rel_e: bool,
    pub cur_e: f64,
    pub cur_x: f64,
    pub cur_y: f64,
    pub cur_z: f64,
    pub cur_feed: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedMove {
    pub nx: f64,
    pub ny: f64,
    pub nz: f64,
    pub has_x: bool,
    pub has_y: bool,
    pub has_xy: bool,
    pub has_z: bool,
    pub has_e: bool,
    pub i_off: f64,
    pub j_off: f64,
    pub delta_e: f64,
}

impl From<&Move> for ParsedMove {
    fn from(m: &Move) -> Self {
        Self {
            nx: m.to[0],
            ny: m.to[1],
            nz: m.to[2],
            has_x: m.x_word,
            has_y: m.y_word,
            has_z: m.z_word,
            has_xy: m.x_word || m.y_word,
            has_e: m.raw_e != 0.,
            i_off: m.center[0] - m.from[0],
            j_off: m.center[1] - m.from[1],
            delta_e: m.raw_e,
        }
    }
}

impl MotionModal {
    pub(crate) fn new(cur_x: f64, cur_y: f64, cur_z: f64) -> Self {
        Self {
            abs_xyz: true,
            rel_e: true,
            cur_e: 0.0,
            cur_x,
            cur_y,
            cur_z,
            cur_feed: 1200.0,
        }
    }

    pub(crate) fn apply_modal(&mut self, cmd: &str, args: &[&str]) -> bool {
        match cmd {
            "G90" => self.abs_xyz = true,
            "G91" => self.abs_xyz = false,
            "M82" => self.rel_e = false,
            "M83" => self.rel_e = true,
            "G92" => {
                if let Some(v) = args.iter().find_map(|s| s.strip_prefix('E')?.parse().ok()) {
                    self.cur_e = v;
                }
            }
            _ => return false,
        }
        true
    }

    pub(crate) fn decode<'a>(
        &mut self,
        motion: i64,
        args: impl Iterator<Item = &'a str>,
        tool_change: bool,
    ) -> Result<ParsedMove, &'static str> {
        let mut mv = ParsedMove {
            nx: self.cur_x,
            ny: self.cur_y,
            nz: self.cur_z,
            has_x: false,
            has_y: false,
            has_z: false,
            has_xy: false,
            has_e: false,
            i_off: 0.,
            j_off: 0.,
            delta_e: 0.,
        };
        let mut seen = 0u32;
        for tok in args {
            let axis = tok.as_bytes()[0];
            if !axis.is_ascii_uppercase() {
                return Err("malformed word");
            }
            let bit = 1u32 << (axis - b'A');
            if seen & bit != 0 {
                return Err("duplicate axis");
            }
            seen |= bit;
            if tok[1..].contains(['E', 'e']) {
                return Err("ambiguous joined words");
            }
            let v = tok[1..]
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or("non-finite or malformed word")?;
            let target = |old| if self.abs_xyz { v } else { old + v };
            match axis {
                b'X' => {
                    mv.has_x = true;
                    mv.nx = target(self.cur_x);
                }
                b'Y' => {
                    mv.has_y = true;
                    mv.ny = target(self.cur_y);
                }
                b'Z' => {
                    mv.has_z = true;
                    mv.nz = target(self.cur_z);
                }
                // X2D parks with a single-turn, non-extruding helical lift.
                b'P' if tool_change && motion >= 2 && v == 1. => {}
                b'I' if motion >= 2 => mv.i_off = v,
                b'J' if motion >= 2 => mv.j_off = v,
                b'E' if motion != 0 => {
                    mv.has_e = true;
                    mv.delta_e = if self.rel_e { v } else { v - self.cur_e };
                    self.cur_e += mv.delta_e;
                }
                b'F' if v > 0. => {
                    self.cur_feed = v;
                }
                _ => return Err("unsupported word"),
            }
        }
        mv.has_xy = mv.has_x || mv.has_y;
        if seen & (1 << (b'P' - b'A')) != 0 && (mv.has_xy || mv.has_e) {
            return Err("unsupported arc turns");
        }
        if motion >= 2 && mv.i_off.hypot(mv.j_off) < 1e-6 {
            return Err("missing arc centre");
        }
        if seen == 0
            || ![mv.nx, mv.ny, mv.nz, mv.delta_e, self.cur_e]
                .into_iter()
                .all(f64::is_finite)
        {
            return Err("invalid motion");
        }
        Ok(mv)
    }

    pub(crate) fn commit_pos(&mut self, mv: &ParsedMove) {
        self.cur_x = mv.nx;
        self.cur_y = mv.ny;
        self.cur_z = mv.nz;
    }

    pub(crate) fn move_path_len(&self, cmd: &str, mv: &ParsedMove) -> (f64, bool) {
        if matches!(cmd, "G2" | "G3") {
            let cx = self.cur_x + mv.i_off;
            let cy = self.cur_y + mv.j_off;
            let r0 = mv.i_off.hypot(mv.j_off);
            let r1 = (mv.nx - cx).hypot(mv.ny - cy);
            let arc_ok = !(r0 < 1e-4 || (r0 - r1).abs() > 0.002);
            let a0 = (self.cur_y - cy).atan2(self.cur_x - cx);
            let a1 = (mv.ny - cy).atan2(mv.nx - cx);
            let len = (r0 * arc_sweep_angle(a0, a1, cmd == "G3")).hypot(mv.nz - self.cur_z);
            (len, arc_ok)
        } else {
            let len = (mv.nx - self.cur_x)
                .hypot(mv.ny - self.cur_y)
                .hypot(mv.nz - self.cur_z);
            (len, true)
        }
    }
}
