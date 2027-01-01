//! What every printer driver promises, and the G-code checks before an upload or a start.

use super::link::Link;
use super::spools::{Loaded, Spool};
use super::{Error, Result, problem};
use crate::profile::BuiltInProfile;
use rusqlite::types::{Assign, FromSql, FromSqlResult, ToSql, ValueRef};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Finished,
    Cancelled,
    Paused,
    Printing,
    Error,
    /// Waiting for someone at the printer: filament ran out, or a question before the print.
    Attention,
    Busy,
    Unknown,
}

impl State {
    /// What a printer's own word for its state means.
    pub fn read(word: &Value) -> Self {
        match word.as_str().unwrap_or_default().to_ascii_lowercase().as_str() {
            "idle" | "operational" | "ready" | "standby" => Self::Idle,
            "complete" | "finished" | "finish" => Self::Finished,
            "cancelled" | "stopped" => Self::Cancelled,
            "paused" | "pause" => Self::Paused,
            "printing" | "running" => Self::Printing,
            "error" | "failed" => Self::Error,
            "attention" => Self::Attention,
            "prepare" | "slicing" | "busy" | "pausing" | "resuming" | "finishing" | "cancelling" | "starting" => Self::Busy,
            _ => Self::Unknown,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Finished => "finished",
            Self::Cancelled => "cancelled",
            Self::Paused => "paused",
            Self::Printing => "printing",
            Self::Error => "error",
            Self::Attention => "attention",
            Self::Busy => "busy",
            Self::Unknown => "unknown",
        }
    }

    /// Whether a print is on the printer. In any other state it is over, or may be.
    pub fn is_under_way(self) -> bool {
        matches!(self, Self::Printing | Self::Paused | Self::Attention | Self::Busy)
    }

    /// Whether the printer can take a print.
    pub fn is_free(self) -> bool {
        matches!(self, Self::Idle | Self::Finished | Self::Cancelled)
    }
}

/// What a printer calls one run of a print, so two prints of one file can be told apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunId {
    Number(i64),
    Name(String),
}

impl ToSql for RunId {
    fn to_sql(&self, to: Assign) -> rusqlite::Result<()> {
        match self {
            Self::Number(number) => number.to_sql(to),
            Self::Name(name) => name.to_sql(to),
        }
    }
}

impl FromSql for RunId {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value {
            ValueRef::Integer(number) => Ok(Self::Number(number)),
            value => value.as_str().map(|name| Self::Name(name.to_owned())),
        }
    }
}

/// One reading of a printer.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: State,
    pub progress_pct: Option<f64>,
    pub nozzle_c: Option<f64>,
    pub bed_c: Option<f64>,
    pub filename: Option<String>,
    /// None: the printer doesn't say.
    pub run: Option<RunId>,
    /// How long the run has been going, in seconds.
    pub printing_s: Option<f64>,
    /// What came right before this run, as [`Printer::before`] names it. None: it doesn't say.
    pub follows: Option<String>,
    /// Why no print may start, though the state says the printer is free.
    pub hold: Option<&'static str>,
    pub telemetry: Telemetry,
}

/// What else the same reading says, for the print bridge to show. No decision rests on it, except
/// that a spool someone picked must still be there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Telemetry {
    pub nozzle_target_c: Option<f64>,
    pub bed_target_c: Option<f64>,
    pub chamber_c: Option<f64>,
    pub layer: Option<f64>,
    pub total_layers: Option<f64>,
    pub remaining_s: Option<f64>,
    /// How long filament has been moving, in seconds, to weigh against [`Printer::estimate_s`].
    pub extruding_s: Option<f64>,
    /// Klipper itself is not running, which is not a failed print.
    pub klipper: Option<Klipper>,
    pub leveling: Option<Leveling>,
    pub still_paused: bool,
    pub bambu: Option<Loaded>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Klipper {
    Starting,
    Down,
}

/// How a Klipper printer levels its gantry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leveling {
    pub command: &'static str,
    pub section: &'static str,
    /// None: Klipper has no such section, so it cannot level. False once the motors go off.
    pub leveled: Option<bool>,
}

impl Status {
    pub fn new(state: State) -> Self {
        Self { state, progress_pct: None, nozzle_c: None, bed_c: None, filename: None, run: None, printing_s: None, follows: None, hold: None, telemetry: Telemetry::default() }
    }

    /// What a client may see. A printer's own strings, filenames included, are never in it.
    pub fn public(&self) -> Value {
        json!({"state": self.state.name(), "progress_pct": self.progress_pct, "nozzle_c": self.nozzle_c, "bed_c": self.bed_c})
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Pause,
    Resume,
    Cancel,
}

impl Control {
    pub fn name(self) -> &'static str {
        match self {
            Self::Pause => "pause",
            Self::Resume => "resume",
            Self::Cancel => "cancel",
        }
    }

    /// The states it makes sense in.
    pub fn applies_to(self, state: State) -> bool {
        match self {
            Self::Pause => state == State::Printing,
            Self::Resume => state == State::Paused,
            Self::Cancel => matches!(state, State::Printing | State::Paused | State::Attention),
        }
    }
}

/// One printer. Every method is one or more fresh exchanges with it: nothing is remembered.
pub trait Printer: Send + Sync {
    fn status(&self) -> Result<Status>;

    /// A run number for one [`start`](Self::start) to ask for, never used before. None: the
    /// printer numbers its own runs.
    fn new_run(&self) -> Option<i64> {
        None
    }

    /// Of an idle printer: what [`Status::follows`] will say of the next run of `name`. Refuses if
    /// the printer's own records say it is not idle.
    fn before(&self, _name: &str) -> Result<Option<String>> {
        Ok(None)
    }

    /// Whether a run's number only counts the runs before it. The count can lag behind a reprint, so
    /// the run's own clock then has to agree that it is still the same one.
    fn is_counted(&self) -> bool {
        false
    }

    /// Whether the run's own clock has to agree that a run is still the one seen before: its number
    /// proves too little, or the clock never stops, so that it costs nothing to ask.
    fn is_timed(&self) -> bool {
        self.is_counted()
    }

    /// Whether the printer never tells what ran before, so that a start has to be watched.
    fn is_watched(&self) -> bool {
        false
    }

    /// Refuses a file this printer must not run.
    fn vet(&self, _data: &[u8]) -> Result<()> {
        Ok(())
    }

    /// Refuses a file the printer is not set up to run.
    fn ready(&self, _data: &[u8]) -> Result<()> {
        Ok(())
    }

    fn upload(&self, name: &str, data: &[u8]) -> Result<()>;
    fn start(&self, name: &str, run: Option<i64>) -> Result<()>;

    /// Starts a file, telling the printer more about it where the printer can be told.
    fn start_with(&self, name: &str, run: Option<i64>, _details: &Details) -> Result<()> {
        self.start(name, run)
    }

    /// How long the slicer said a file takes, in seconds. None: the printer doesn't know.
    fn estimate_s(&self, _name: &str) -> Result<Option<f64>> {
        Ok(None)
    }

    /// Of a printer whose status failed though it answered: whether its Klipper is why.
    fn klipper(&self) -> Option<Klipper> {
        None
    }

    /// Acts on the run that `current` shows.
    fn control(&self, action: Control, current: &Status) -> Result<()>;
}

/// What a Bambu printer is told of a print besides its file.
pub struct Details<'a> {
    /// What its screen calls the print.
    pub title: &'a str,
    /// The file's MD5, in uppercase hex.
    pub md5: &'a str,
    pub spool: Option<&'a Spool>,
}

/// A number a printer reports, unless it is a placeholder far outside what it can mean.
pub(super) fn within(value: &Value, low: f64, high: f64) -> Option<f64> {
    value.as_f64().filter(|value| (low..=high).contains(value))
}

pub(super) fn celsius(value: &Value) -> Option<f64> {
    within(value, -50.0, 500.0)
}

/// Refuses a name that could mean anything but one file in the folder it is sent to.
pub fn check_name(name: &str) -> Result<&str> {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"._-".contains(&b);
    if (1..=128).contains(&name.len()) && name.as_bytes()[0].is_ascii_alphanumeric() && name.bytes().all(allowed) && !name.contains("..") {
        Ok(name)
    } else {
        problem("invalid artifact filename")
    }
}

/// A `live` reading with the run it shows, which the printer names in a separate answer.
///
/// `identify` gives that name and what came before it, or None. It is asked before and after the
/// reading that is returned: the same run then went on all through it.
pub(super) fn identified(live: impl Fn() -> Result<Status>, identify: impl Fn(&Status) -> Option<(RunId, String)>) -> Result<Status> {
    let first = live()?;
    if first.filename.as_deref().unwrap_or_default().is_empty() {
        return Ok(first);
    }
    let Some(run) = identify(&first) else { return Ok(first) };
    let mut now = live().map_err(|error| if first.state.is_under_way() { error } else { super::over() })?;
    let Some(again) = identify(&now) else { return Ok(now) };
    if again != run || now.filename != first.filename || now.state != first.state || now.printing_s.unwrap_or(0.0) < first.printing_s.unwrap_or(0.0) {
        return super::changed();
    }
    (now.run, now.follows) = (Some(run.0), Some(run.1));
    Ok(now)
}

/// The Klipper commands that level a Voron, and the `printer.cfg` section each needs. Klipper logs
/// a command it lacks and prints on.
const KLIPPER_LEVELING: [(&str, &str); 2] = [("Z_TILT_ADJUST", "z_tilt"), ("QUAD_GANTRY_LEVEL", "quad_gantry_level")];

/// The sections `data` needs, by the leveling commands it runs.
pub(super) fn leveling_sections(data: &[u8]) -> Vec<&'static str> {
    let text = String::from_utf8_lossy(data).to_ascii_uppercase();
    let runs =
        |command: &str| text.lines().filter_map(|line| line.trim_start().strip_prefix(command)).any(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
    KLIPPER_LEVELING.iter().filter(|(command, _)| runs(command)).map(|(_, section)| *section).collect()
}

/// What a Voron preset levels with, and its highest Z in mm, both as the slicer has them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Voron {
    leveling: &'static str,
    top: f64,
}

/// What a file that passed [`Voron::read`] does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Vetted {
    pub max_z_mm: f64,
    /// The command it levels the gantry with, before it homes Z again and moves.
    pub leveling: &'static str,
}

impl Voron {
    /// None for any other machine.
    pub fn of(machine: &str) -> Option<Self> {
        let machine = BuiltInProfile::lookup(machine)?.machine;
        Some(Self { leveling: machine.klipper_leveling()?, top: machine.bed_size_mm[2] })
    }

    /// How this Voron levels, given Klipper's own objects.
    pub fn leveling(self, objects: &Value) -> Leveling {
        let section = KLIPPER_LEVELING.iter().find(|(command, _)| *command == self.leveling).map_or("", |(_, section)| *section);
        Leveling { command: self.leveling, section, leveled: objects[section]["applied"].as_bool() }
    }

    pub fn vet(self, data: &[u8]) -> Result<()> {
        self.read(data).map(drop)
    }

    /// Refuses a file unless, as Klipper reads it, every move is leveled and below the top.
    ///
    /// The slicer's own verdict is not enough: a job may have been sliced by an older one.
    /// Anything that a current file does not contain is refused, not guessed at.
    ///
    /// Klipper starts a new word at every letter, with or without a space: `G92 E0Z-10` also moves
    /// Z's zero. So a line counts only if each of its words is exactly one letter and one number.
    pub fn read(self, data: &[u8]) -> Result<Vetted> {
        let refuse = |why: String| Err(Error::Problem(format!("{why}; slice the part again with the current ink-slicer")));
        let mut level = None; // The last leveling command run since the motors came on.
        let (mut settled, mut homed, mut absolute, mut moved) = (false, false, false, false);
        let mut max_z_mm = 0.0_f64;
        for line in String::from_utf8_lossy(data).split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let code = line.split(';').next().unwrap_or_default();
            // Whether a stray return ends a line, or an exotic space a word, depends on who reads it.
            if line.contains('\r') || code.contains(|c: char| c != '\t' && !(' '..='~').contains(&c)) {
                return refuse("this file has a line the server cannot check".into());
            }
            let code = code.to_ascii_uppercase();
            let mut words = code.split_ascii_whitespace();
            let Some(command) = words.next() else { continue };
            let words: Vec<&str> = words.collect();
            let leveling = KLIPPER_LEVELING.iter().map(|(command, _)| *command).find(|leveling| *leveling == command);
            match command {
                "G0" | "G1" | "G2" | "G3" => {
                    if level != Some(self.leveling) || !settled {
                        return refuse("this file does not level the printer before it prints".into());
                    }
                    if !absolute || words.is_empty() || !words.iter().all(|word| is_word(word, "XYZEFIJ")) {
                        return refuse("this file has a move the server cannot check".into());
                    }
                    moved = true;
                    for height in words.iter().filter_map(|word| word.strip_prefix('Z')?.parse::<f64>().ok()) {
                        if height > self.top + 1e-6 {
                            return refuse(format!("this file moves to Z {height:.4} mm and this printer stops at {} mm", self.top));
                        }
                        if height < 0.0 {
                            return refuse(format!("this file moves to Z {height:.4} mm, below the bed"));
                        }
                        max_z_mm = max_z_mm.max(height);
                    }
                }
                "G28" if matches!(words[..], [] | ["Z"]) && !moved => {
                    homed |= words.is_empty();
                    settled = true;
                }
                _ if leveling.is_some() && words.is_empty() && homed && !moved => {
                    (level, settled) = (leveling, false); // It moved Z, so it holds once Z is homed again.
                }
                "M18" | "M84" => (level, homed) = (None, false),
                "G90" if words.is_empty() => absolute = true,
                // Any other axis would move where its zero is, and with it every height after.
                "G92" if matches!(words[..], [word] if is_word(word, "E")) => {}
                _ if is_harmless(command, &words) => {}
                _ => {
                    let command: String = command.chars().take(32).collect();
                    return refuse(format!("this file runs '{}', which the server cannot check", command.escape_default()));
                }
            }
        }
        if moved { Ok(Vetted { max_z_mm, leveling: self.leveling }) } else { refuse("this file prints nothing".into()) }
    }
}

/// Whether a command neither moves a Voron nor changes what a move means.
fn is_harmless(command: &str, words: &[&str]) -> bool {
    let numbers = |letters| words.iter().all(|word| is_word(word, letters));
    match command {
        "G21" | "M82" | "M83" | "M107" => words.is_empty(),
        "G4" | "M73" | "M104" | "M106" | "M109" | "M140" | "M190" | "M204" => numbers("PRST"),
        "SET_VELOCITY_LIMIT" | "SET_PRESSURE_ADVANCE" => words
            .iter()
            .all(|word| word.split_once('=').is_some_and(|(key, value)| !key.is_empty() && key.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') && is_number(value))),
        _ => false,
    }
}

/// Whether a word is one of `letters` and a plain decimal number.
fn is_word(word: &str, letters: &str) -> bool {
    word.starts_with(|letter| letters.contains(letter)) && is_number(&word[1..])
}

fn is_number(text: &str) -> bool {
    let text = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    digits(whole) && digits(part) && !(whole.is_empty() && part.is_empty())
}

/// What the drivers behind an HTTP service are set up with.
pub struct HttpSetup<'a> {
    /// The canonical name of the printer's built-in profile.
    pub machine: &'a str,
    pub url: Option<&'a str>,
    pub certificate: Option<&'a str>,
    pub username: Option<&'a str>,
    pub secret: Option<&'a str>,
}

impl HttpSetup<'_> {
    pub(super) fn link(&self) -> Result<Link> {
        Link::new(self.url, self.certificate, self.secret)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "G21\nG90 ; mm\nM83\nM190 S60\nG28\nZ_TILT_ADJUST\nG28 Z ; again\nG1 X1 Y-2. Z.2 F+600\nG92 E0\nG1 X5 E0.4\nM84\n";

    #[test]
    fn a_voron_file_is_read_as_klipper_reads_it() {
        let trident = Voron::of("voron").unwrap();
        assert_eq!((trident.leveling, trident.top), ("Z_TILT_ADJUST", 250.0));
        assert_eq!(trident.vet(GOOD.as_bytes()), Ok(()));
        assert_eq!(trident.read(GOOD.as_bytes()), Ok(Vetted { max_z_mm: 0.2, leveling: "Z_TILT_ADJUST" }));
        assert!(Voron::of("voron24").unwrap().vet(GOOD.as_bytes()).is_err(), "the other Voron levels otherwise");
        assert!(Voron::of("mk4s").is_none());
        for (old, new, why) in [
            ("G28\nZ_TILT_ADJUST", "Z_TILT_ADJUST\nG28", "runs 'Z_TILT_ADJUST'"),
            ("Z_TILT_ADJUST\nG28 Z", "Z_TILT_ADJUST", "does not level"),
            ("Z_TILT_ADJUST", "Z_TILT_ADJUST RETRIES=0", "runs 'Z_TILT_ADJUST'"),
            ("G28\n", "G28 X\n", "runs 'G28'"),
            ("G28 Z", "M18\nG28", "does not level"),
            ("G1 X5", "G28\nG1 X5", "runs 'G28'"),
            ("G1 X5", "Z_TILT_ADJUST\nG1 X5", "runs 'Z_TILT_ADJUST'"),
            ("G90", "", "cannot check"),
            ("G92 E0", "G92 Z0", "runs 'G92'"),
            ("G92 E0", "G92 E0 Z0", "runs 'G92'"),
            ("G92 E0", "SAVE_GCODE_STATE", "runs 'SAVE_GCODE_STATE'"),
            ("X5", "X5 Z250.001", "moves to Z 250.0010 mm and this printer stops at 250 mm"),
            ("X5", "X1e3", "cannot check"),
            ("X5", "X", "cannot check"),
            ("X5", "XNAN", "cannot check"),
            ("X5", "X{x}", "cannot check"),
            ("G1 X5 E0.4", "G1", "cannot check"),
            ("G1", "N1 G1", "runs 'N1'"),
            // Klipper reads all of these as more words than there are spaces.
            ("G92 E0", "G92 E0Z-10", "runs 'G92'"),
            ("G92 E0", "G92 Z-10E0", "runs 'G92'"),
            ("G92 E0", "G92E0Z-10", "runs 'G92E0Z-10'"),
            ("G92 E0", "G92 E0X0Y0", "runs 'G92'"),
            ("G92 E0", "G92 E", "runs 'G92'"),
            ("G92 E0", "G92", "runs 'G92'"),
            ("G92 E0", "G92 E0 E0", "runs 'G92'"),
            ("G92 E0", "G92.1", "runs 'G92.1'"),
            ("G92 E0", "G 92 Z-10", "runs 'G'"),
            ("G1 X5 E0.4", "G1X10Z260", "runs 'G1X10Z260'"),
            ("G1 X5 E0.4", "G1 X10Z260", "cannot check"),
            ("G1 X5 E0.4", "G1 X1 Z 260", "cannot check"),
            ("G1 X5 E0.4", "G1 X1 Z-0.5", "moves to Z -0.5000 mm, below the bed"),
            ("G90", "G90G91", "runs 'G90G91'"),
            ("G90", "G90 G91", "runs 'G90'"),
            ("G21", "G21 G91", "runs 'G21'"),
            ("M83", "M83 Z1", "runs 'M83'"),
            ("M190 S60", "M190 S60G91", "runs 'M190'"),
            ("M190 S60", "M190 S60*5", "runs 'M190'"),
            ("M190 S60", "SET_VELOCITY_LIMIT ACCEL=1 G91", "runs 'SET_VELOCITY_LIMIT'"),
            ("M190 S60", "SET_VELOCITY_LIMIT ACCEL=1G91", "runs 'SET_VELOCITY_LIMIT'"),
            ("M190 S60", "M190 S60\rG91", "has a line"),
            ("; mm", "; mm\rG91", "has a line"),
            ("X5 E0.4", "X5\u{a0}Z260", "has a line"),
            ("X5 E0.4", "X5\u{b}Z260", "has a line"),
        ] {
            let bad = GOOD.replacen(old, new, 1);
            assert_ne!(bad, GOOD);
            let error = trident.vet(bad.as_bytes()).unwrap_err().to_string();
            assert!(error.contains(why), "{new}: {error}");
        }
        for (old, new) in
            [("\n", "\r\n"), ("; mm", "; millim\u{e8}tres"), ("G92 E0", "g92 e-1.5"), ("M190 S60", "SET_PRESSURE_ADVANCE ADVANCE=0.0400\nM204 S3000\nM107\nM106 S255")]
        {
            assert_eq!(trident.vet(GOOD.replace(old, new).as_bytes()), Ok(()), "{new}");
        }
        assert!(trident.vet(b"G28\n").unwrap_err().to_string().contains("prints nothing"));
    }

    #[test]
    fn a_file_needs_the_sections_its_commands_do() {
        assert_eq!(leveling_sections(GOOD.as_bytes()), ["z_tilt"]);
        assert_eq!(leveling_sections(b"  quad_gantry_level;x\r\n"), ["quad_gantry_level"]);
        assert!(leveling_sections(b"; Z_TILT_ADJUST\nZ_TILT_ADJUSTED\nM117 Z_TILT_ADJUST\n").is_empty());
    }
}
