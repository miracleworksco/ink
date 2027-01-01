//! Bambu LAN: the file over FTPS, everything else over one MQTT session per request.

use super::mqtt::Until;
use super::printers::{Control, Details, Printer, RunId, State, Status, Telemetry, celsius, check_name, within};
use super::spools::{self, Loaded};
use super::{Error, Result, ftps, mqtt, net, problem, tls};
use rustls::ClientConfig;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;

const USERNAME: &str = "bblp";
/// The fields of a report that say which run is in which state.
const IDENTITY: [&str; 3] = ["gcode_state", "subtask_name", "subtask_id"];

/// How a print reaches the printer.
#[derive(Clone, Copy, Debug)]
pub struct Way {
    /// The folder a file is stored in, and what the printer calls that folder.
    pub folder: &'static str,
    pub url: &'static str,
    pub plate: &'static str,
    /// Whether to wait for the printer's own answer to a command. Without Developer Mode it turns
    /// down every one, long after the broker has acknowledged it.
    pub is_answered: bool,
}

/// The queue's way.
const CACHE: Way = Way { folder: "/cache/", url: "file:///sdcard/cache/", plate: "textured_plate", is_answered: false };

pub struct Bambu {
    host: String,
    serial: String,
    secret: String,
    tls: Arc<ClientConfig>,
    pub mqtt_port: u16,
    pub ftps_port: u16,
    pub way: Way,
}

impl Bambu {
    /// LAN certificates name a printer, not its DHCP address. `certificate` is the operator's copy
    /// of the device's own, and the only one trusted.
    pub fn new(host: Option<&str>, serial: Option<&str>, certificate: Option<&str>, secret: Option<&str>) -> Result<Self> {
        let Some(host) = host else { return problem("invalid printer host") };
        net::check_host(host)?;
        let Some(serial) = serial.filter(|serial| !serial.is_empty() && serial.bytes().all(|b| b.is_ascii_alphanumeric())) else { return problem("invalid serial") };
        let Some(secret) = secret else { return problem("missing printer credential") };
        let Some(certificate) = certificate else { return problem("Bambu printer requires an operator-supplied device certificate") };
        let tls = tls::config(Some(certificate), false)?;
        Ok(Self { host: host.into(), serial: serial.into(), secret: secret.into(), tls, mqtt_port: 8883, ftps_port: 990, way: CACHE })
    }

    /// Sends one message under `kind`. A reading also returns what the printer then reports.
    ///
    /// The broker's acknowledgement covers the submission only. Never infer from it that the
    /// machine started.
    fn exchange(&self, kind: &str, command: &str, fields: Value) -> Result<Map<String, Value>> {
        let until = match kind {
            "pushing" => Until::Reported,
            _ if self.way.is_answered => Until::Answered,
            _ => Until::Acknowledged,
        };
        let tcp = net::connect(&self.host, self.mqtt_port, Duration::from_secs(6), mqtt::OFFLINE)?;
        let stream = tls::handshake(&self.tls, &self.host, tcp, mqtt::OFFLINE)?;
        let mut session = mqtt::Session::open(stream, USERNAME, &self.secret, Duration::from_secs(10))?;
        let topic = format!("device/{}/report", self.serial);
        if until != Until::Acknowledged {
            session.subscribe(&topic)?;
        }
        let sequence = u32::from_be_bytes(super::random()) % 1_000_000;
        let mut request = json!({"command": command, "sequence_id": sequence.to_string()});
        if let (Some(request), Value::Object(fields)) = (request.as_object_mut(), fields) {
            request.extend(fields);
        }
        let (mut report, mut accepted) = (Map::new(), None);
        let heard = |from: &[u8], payload: &[u8]| {
            if from == topic.as_bytes()
                && let Ok(Value::Object(mut message)) = serde_json::from_slice(payload)
                && let Some(Value::Object(print)) = message.remove("print")
            {
                if until == Until::Answered {
                    let ours = print.get("command").is_some_and(|name| name == command) && print.get("sequence_id").and_then(spools::int) == Some(i64::from(sequence));
                    if ours && let Some(result) = print.get("result").and_then(Value::as_str) {
                        accepted = Some(result.eq_ignore_ascii_case("success"));
                    }
                    return accepted.is_some();
                }
                // Reports may hold only what changed. What says which run this is must come from one
                // of them whole: a number from one and a name from the next can be of two runs.
                if IDENTITY.iter().any(|key| print.contains_key(*key)) {
                    report.retain(|key, _| !IDENTITY.contains(&key.as_str()));
                }
                spools::merge(&mut report, print);
            }
            report.contains_key("gcode_state")
        };
        let topic_out = format!("device/{}/request", self.serial);
        session.publish(&topic_out, json!({kind: request}).to_string().as_bytes(), heard, until)?;
        session.close();
        if accepted == Some(false) {
            return Err(Error::Refused("printer refused the command; check its screen, and that LAN Only and Developer Mode are on".into()));
        }
        Ok(report)
    }

    fn submit(&self, name: &str, run: Option<i64>, more: Value) -> Result<()> {
        let name = check_name(name)?;
        let Some(run) = run.or_else(|| self.new_run()).map(|run| run.to_string()) else { return problem("missing Bambu run number") };
        let mut fields = json!({
            "param": "Metadata/plate_1.gcode", "subtask_name": name, "url": format!("{}{name}", self.way.url),
            "project_id": run, "profile_id": "0", "task_id": run, "subtask_id": run, "md5": "", "bed_type": self.way.plate,
            "timelapse": false, "bed_leveling": true, "flow_cali": false, "vibration_cali": false, "layer_inspect": false, "use_ams": false,
        });
        if let (Some(fields), Value::Object(more)) = (fields.as_object_mut(), more) {
            fields.extend(more);
        }
        self.print("project_file", fields)
    }

    fn print(&self, command: &str, fields: Value) -> Result<()> {
        self.exchange("print", command, fields).map(drop)
    }
}

impl Printer for Bambu {
    fn status(&self) -> Result<Status> {
        let report = Value::Object(self.exchange("pushing", "pushall", json!({"version": 1, "push_target": 1}))?);
        // A reprint from the printer's own history reports no number, or 0.
        let run = match &report["subtask_id"] {
            Value::String(run) => run.clone(),
            run => run.to_string(),
        };
        let numbered = (1..=18).contains(&run.len()) && !run.starts_with('0') && run.bytes().all(|b| b.is_ascii_digit());
        Ok(Status {
            progress_pct: report["mc_percent"].as_f64(),
            nozzle_c: report["nozzle_temper"].as_f64(),
            bed_c: report["bed_temper"].as_f64(),
            filename: report["subtask_name"].as_str().map(str::to_owned),
            run: if numbered { run.parse().ok().map(RunId::Number) } else { None },
            telemetry: Telemetry {
                nozzle_target_c: celsius(&report["nozzle_target_temper"]),
                bed_target_c: celsius(&report["bed_target_temper"]),
                chamber_c: spools::chamber(&report),
                layer: within(&report["layer_num"], 0.0, 1e6),
                total_layers: within(&report["total_layer_num"], 1.0, 1e6),
                remaining_s: within(&report["mc_remaining_time"], 0.0, 1e6).map(|minutes| minutes * 60.0),
                bambu: Some(Loaded::read(&report)),
                ..Telemetry::default()
            },
            ..Status::new(State::read(&report["gcode_state"]))
        })
    }

    /// The printer reports a job's `subtask_id` for its whole run. A reprint from the printer's own
    /// history reports none, and another start sends its own. Some firmware clamps at 2^31 - 1.
    fn new_run(&self) -> Option<i64> {
        Some((u64::from_be_bytes(super::random()) % ((1 << 31) - 2)) as i64 + 1)
    }

    fn upload(&self, name: &str, data: &[u8]) -> Result<()> {
        let path = format!("{}{}", self.way.folder, check_name(name)?);
        ftps::Server { host: &self.host, port: self.ftps_port, tls: &self.tls, username: USERNAME, password: &self.secret }.store(&path, data)
    }

    fn start(&self, name: &str, run: Option<i64>) -> Result<()> {
        self.submit(name, run, json!({}))
    }

    fn start_with(&self, name: &str, run: Option<i64>, details: &Details) -> Result<()> {
        // A print here uses one filament, so the map has one entry: the slot that feeds it.
        let fed = details.spool.filter(|spool| !spool.is_external()).map(|spool| json!({"index": [spool.index()], "slot": [{"ams_id": spool.unit, "slot_id": spool.tray}]}));
        let mut more = json!({"subtask_name": details.title, "md5": details.md5, "ams_mapping": []});
        if let Some(fed) = fed {
            (more["use_ams"], more["ams_mapping"], more["ams_mapping2"]) = (json!(true), fed["index"].clone(), fed["slot"].clone());
        }
        self.submit(name, run, more)
    }

    fn control(&self, action: Control, _current: &Status) -> Result<()> {
        let command = if action == Control::Cancel { "stop" } else { action.name() };
        self.print(command, json!({"param": ""}))
    }
}
