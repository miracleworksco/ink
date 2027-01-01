//! OctoPrint, beside any printer it drives over USB.

use super::link::Link;
use super::printers::{Control, HttpSetup, Printer, RunId, State, Status, Telemetry, Voron, celsius, check_name, identified, leveling_sections, within};
use super::{Error, Result, problem};
use serde_json::{Value, json};

pub struct OctoPrint {
    pub link: Link,
    voron: Option<Voron>,
}

impl OctoPrint {
    pub fn new(setup: &HttpSetup) -> Result<Self> {
        Ok(Self { link: setup.link()?, voron: Voron::of(setup.machine) })
    }

    /// How many runs of the file have ended, or None if OctoPrint doesn't say.
    ///
    /// It numbers no runs, but logs each one that ends, done, failed or cancelled, with its file.
    /// A later print of the file therefore finds a longer log.
    ///
    /// It leaves the counts out until a first run of the file is in the log, which it writes some
    /// time after that run ended. So no count is no proof that nothing ran, and never means zero.
    fn ended(&self, name: &str) -> Option<i64> {
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
            return None;
        }
        let file = self.link.ask(&format!("/api/files/local/{name}"));
        let count = |key| file["prints"][key].as_i64().filter(|count| *count >= 0);
        if file["name"] == name { count("success")?.checked_add(count("failure")?) } else { None }
    }

    fn live(&self, temperatures: &Value) -> Result<Status> {
        let reply = self.link.get("/api/job")?;
        if !reply["state"].is_string() {
            return problem("unexpected OctoPrint status response");
        }
        let (file, progress) = (&reply["job"]["file"], &reply["progress"]);
        Ok(Status {
            progress_pct: progress["completion"].as_f64(),
            nozzle_c: temperatures["tool0"]["actual"].as_f64(),
            bed_c: temperatures["bed"]["actual"].as_f64(),
            filename: file["path"].as_str().filter(|_| file["origin"] == "local").map(str::to_owned),
            printing_s: progress["printTime"].as_f64(),
            telemetry: Telemetry {
                nozzle_target_c: celsius(&temperatures["tool0"]["target"]),
                bed_target_c: celsius(&temperatures["bed"]["target"]),
                chamber_c: celsius(&temperatures["chamber"]["actual"]),
                remaining_s: within(&progress["printTimeLeft"], 0.0, 1e8),
                ..Telemetry::default()
            },
            ..Status::new(State::read(&reply["state"]))
        })
    }
}

impl Printer for OctoPrint {
    fn status(&self) -> Result<Status> {
        let reply = self.link.get("/api/printer")?;
        let temperatures = &reply["temperature"];
        if !temperatures.is_object() {
            return problem("unexpected OctoPrint status response");
        }
        let identify = |current: &Status| {
            let ended = self.ended(current.filename.as_deref()?)?;
            Some((RunId::Number(ended + 1), ended.to_string()))
        };
        identified(|| self.live(temperatures), identify)
    }

    fn before(&self, name: &str) -> Result<Option<String>> {
        Ok(self.ended(name).map(|ended| ended.to_string()))
    }

    fn is_counted(&self) -> bool {
        true
    }

    fn vet(&self, data: &[u8]) -> Result<()> {
        self.voron.map_or(Ok(()), |voron| voron.vet(data))
    }

    fn ready(&self, data: &[u8]) -> Result<()> {
        if self.voron.is_none() && leveling_sections(data).is_empty() {
            return Ok(());
        }
        problem("this connection cannot show whether Klipper is set up to level this printer; use its Moonraker address, or start the print at the printer")
    }

    fn upload(&self, name: &str, data: &[u8]) -> Result<()> {
        let reply = self.link.post_form("/api/files/local", check_name(name)?, data, &[("select", "false"), ("print", "false")])?;
        if reply["effectivePrint"] == true {
            return Err(Error::Ambiguous("OctoPrint says it started this print by itself".into()));
        }
        if reply["files"]["local"]["path"] == name { Ok(()) } else { Err(Error::Ambiguous("unexpected OctoPrint upload response".into())) }
    }

    fn start(&self, name: &str, _run: Option<i64>) -> Result<()> {
        self.link.post_json(&format!("/api/files/local/{}", check_name(name)?), &json!({"command": "select", "print": true})).map(drop)
    }

    fn control(&self, action: Control, _current: &Status) -> Result<()> {
        let command = match action {
            Control::Cancel => json!({"command": "cancel"}),
            _ => json!({"command": "pause", "action": action.name()}),
        };
        self.link.post_json("/api/job", &command).map(drop)
    }
}
