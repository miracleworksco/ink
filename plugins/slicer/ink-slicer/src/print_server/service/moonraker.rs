//! Klipper through Moonraker.

use super::link::Link;
use super::printers::{Control, HttpSetup, Klipper, Printer, RunId, State, Status, Telemetry, Voron, celsius, check_name, identified, leveling_sections, within};
use super::{Error, Result, problem};
use serde_json::Value;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

const NO_HISTORY: &str = "Moonraker's history does not say whether a print is still running; check the printer, then start again";
/// Every status its history gives a run that has ended.
const ENDED: [&str; 7] = ["completed", "cancelled", "error", "klippy_shutdown", "klippy_disconnect", "interrupted", "server_exit"];
const STILL_RUNNING: &str = "Moonraker's history says a print is still running; check the printer, then start again";

pub struct Moonraker {
    pub link: Link,
    voron: Option<Voron>,
    /// Whether its history last said that something may be running. Until it says otherwise, a
    /// history that is suddenly not there is no sign that nothing is.
    was_running: AtomicBool,
}

/// The last runs of the print history.
struct History {
    /// Newest first. None: at least one entry cannot be read, and with it which run is which.
    entries: Option<Vec<Entry>>,
    /// Why nothing may start: an entry is still running, or whether one is cannot be made out.
    hold: Option<&'static str>,
}

/// One entry of the print history.
struct Entry {
    /// Its number, which can be used again once someone deletes it, and its start, which cannot.
    run: String,
    filename: Option<String>,
    running: bool,
}

impl Moonraker {
    pub fn new(setup: &HttpSetup) -> Result<Self> {
        Ok(Self { link: setup.link()?, voron: Voron::of(setup.machine), was_running: AtomicBool::new(false) })
    }

    /// The last two runs, or None if Moonraker keeps no history. It holds one entry per run, and the
    /// last is the running one.
    fn history(&self) -> Option<History> {
        let unclear = || Some(History { entries: None, hold: Some(NO_HISTORY) });
        let reply = match self.link.get("/server/history/list?limit=2&order=desc") {
            Ok(reply) => reply,
            // What Moonraker answers for a part it is not set up with.
            Err(Error::Refused(why)) if why == "printer HTTP 404" && !self.was_running.load(Ordering::SeqCst) => return None,
            Err(_) => return unclear(),
        };
        let entry = |job: &Value| {
            let id = match &job["job_id"] {
                Value::String(id) if !id.is_empty() => id.clone(),
                Value::Number(id) if id.as_f64() != Some(0.0) => id.to_string(),
                _ => return None,
            };
            let start = job["start_time"].as_number().filter(|start| start.as_f64() != Some(0.0))?;
            Some(Entry { run: format!("{id}@{start}"), filename: job["filename"].as_str().map(str::to_owned), running: job["status"] == "in_progress" })
        };
        let Some(jobs) = reply["result"]["jobs"].as_array() else { return unclear() };
        // Each entry by itself: one that cannot be read must not hide what another says.
        let hold = if jobs.iter().any(|job| job["status"] == "in_progress") {
            Some(STILL_RUNNING)
        } else {
            let all_ended = jobs.iter().all(|job| job["status"].as_str().is_some_and(|status| ENDED.contains(&status)));
            (!all_ended).then_some(NO_HISTORY)
        };
        self.was_running.store(hold.is_some(), Ordering::SeqCst);
        Some(History { entries: jobs.iter().map(entry).collect(), hold })
    }

    fn live(&self) -> Result<Status> {
        let reply = self.link.get("/printer/objects/query?webhooks&print_stats&display_status&extruder&heater_bed&virtual_sdcard&pause_resume&quad_gantry_level&z_tilt")?;
        let objects = &reply["result"]["status"];
        let job = &objects["print_stats"];
        let (Some(klipper), true) = (objects["webhooks"]["state"].as_str(), job["state"].is_string()) else {
            return problem("unexpected Moonraker status response");
        };
        let mut state = if klipper == "ready" { State::read(&job["state"]) } else { State::Error };
        // A file just started is read before Klipper calls it printing.
        if state.is_free() && objects["virtual_sdcard"]["is_active"] == true {
            state = State::Busy;
        }
        let done = objects["display_status"]["progress"].as_f64().or_else(|| objects["virtual_sdcard"]["progress"].as_f64());
        let extruding_s = within(&job["print_duration"], 0.0, 1e8);
        let still_paused = objects["pause_resume"]["is_paused"] == true;
        let telemetry = Telemetry {
            nozzle_target_c: celsius(&objects["extruder"]["target"]),
            bed_target_c: celsius(&objects["heater_bed"]["target"]),
            layer: within(&job["info"]["current_layer"], 0.0, 1e6),
            total_layers: within(&job["info"]["total_layer"], 1.0, 1e6),
            // The file's own pace, once it has one.
            remaining_s: extruding_s.zip(done).filter(|(extruding, done)| *extruding > 0.0 && (0.05..=1.0).contains(done)).map(|(extruding, done)| extruding * (1.0 - done) / done),
            extruding_s,
            klipper: not_running(klipper),
            leveling: self.voron.map(|voron| voron.leveling(objects)),
            still_paused,
            ..Telemetry::default()
        };
        Ok(Status {
            progress_pct: done.map(|progress| progress * 100.0),
            nozzle_c: objects["extruder"]["temperature"].as_f64(),
            bed_c: objects["heater_bed"]["temperature"].as_f64(),
            filename: job["filename"].as_str().map(str::to_owned),
            printing_s: job["total_duration"].as_f64(),
            hold: still_paused.then_some("Klipper is still paused from an earlier print; run CLEAR_PAUSE in Mainsail or Fluidd, then start again"),
            telemetry,
            ..Status::new(state)
        })
    }

    fn identify(current: &Status, history: &[Entry]) -> Option<(RunId, String)> {
        let last = history.first()?;
        let active = matches!(current.state, State::Printing | State::Paused);
        (last.filename == current.filename && last.running == active).then(|| (RunId::Name(last.run.clone()), history.get(1).map_or_else(nothing, |before| before.run.clone())))
    }
}

/// What Klipper's own word for itself means, unless it is running.
fn not_running(klipper: &str) -> Option<Klipper> {
    match klipper {
        "ready" => None,
        "startup" => Some(Klipper::Starting),
        _ => Some(Klipper::Down),
    }
}

/// What a printer's first run follows.
fn nothing() -> String {
    "nothing".into()
}

impl Printer for Moonraker {
    fn status(&self) -> Result<Status> {
        let hold = Cell::new(None);
        let history = || {
            let history = self.history()?;
            hold.set(hold.get().or(history.hold));
            Some(history)
        };
        let mut status = identified(|| self.live(), |current| Self::identify(current, history()?.entries.as_deref()?))?;
        if status.run.is_none() || status.state.is_free() {
            if status.filename.as_deref().unwrap_or_default().is_empty() {
                history();
            }
            // A start may rest on this. Klipper is asked last, so nothing it began meanwhile is missed.
            let last = self.live().map_err(|error| if status.state.is_under_way() { error } else { super::over() })?;
            let same = last.state == status.state && last.filename == status.filename;
            let (run, follows) = if same { (status.run, status.follows) } else { (None, None) };
            status = Status { run, follows, ..last };
        }
        if status.state.is_free() {
            status.hold = status.hold.or(hold.get());
        }
        Ok(status)
    }

    fn before(&self, _name: &str) -> Result<Option<String>> {
        let Some(history) = self.history() else { return Ok(None) };
        if let Some(why) = history.hold {
            return problem(why);
        }
        Ok(history.entries.map(|entries| entries.first().map_or_else(nothing, |last| last.run.clone())))
    }

    /// Klipper reckons it from when the print began, pauses included.
    fn is_timed(&self) -> bool {
        true
    }

    fn vet(&self, data: &[u8]) -> Result<()> {
        self.voron.map_or(Ok(()), |voron| voron.vet(data))
    }

    fn ready(&self, data: &[u8]) -> Result<()> {
        let needed = leveling_sections(data);
        if needed.is_empty() {
            return Ok(());
        }
        let reply = self.link.get("/printer/objects/list")?;
        let sections = reply["result"]["objects"].as_array().ok_or_else(|| Error::Problem("unexpected Moonraker objects response".into()))?;
        match needed.iter().find(|section| !sections.iter().any(|has| has == *section)) {
            Some(missing) => problem(format!("Klipper has no [{missing}] section, so this print would start unleveled; add it to printer.cfg, restart Klipper and try again")),
            None => Ok(()),
        }
    }

    fn upload(&self, name: &str, data: &[u8]) -> Result<()> {
        let reply = self.link.post_form("/server/files/upload", check_name(name)?, data, &[("root", "gcodes"), ("print", "false")])?;
        // Moonraker wraps some answers in `result`, by version.
        let saved = if reply["item"].is_null() { &reply["result"] } else { &reply };
        let says = |key: &str| [&reply, &reply["result"], &saved["item"]].iter().any(|level| !matches!(level[key], Value::Null | Value::Bool(false)));
        if says("print_started") || says("print_queued") {
            return Err(Error::Ambiguous("Moonraker says it started this print by itself".into()));
        }
        if saved["item"]["path"] == name { Ok(()) } else { Err(Error::Ambiguous("unexpected Moonraker upload response".into())) }
    }

    fn start(&self, name: &str, _run: Option<i64>) -> Result<()> {
        self.link.post(&format!("/printer/print/start?filename={}", check_name(name)?)).map(drop)
    }

    fn estimate_s(&self, name: &str) -> Result<Option<f64>> {
        let name: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"._-/".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
        let reply = self.link.get(&format!("/server/files/metadata?filename={name}"))?;
        Ok(within(&reply["result"]["estimated_time"], 1.0, 1e8))
    }

    /// Moonraker answers for itself even while Klipper cannot.
    fn klipper(&self) -> Option<Klipper> {
        not_running(self.link.ask("/server/info")["result"]["klippy_state"].as_str()?)
    }

    fn control(&self, action: Control, _current: &Status) -> Result<()> {
        self.link.post(&format!("/printer/print/{}", action.name())).map(drop)
    }
}
