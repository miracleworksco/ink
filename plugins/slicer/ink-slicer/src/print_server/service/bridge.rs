//! `ink-slicer print-bridge`: the same printers and the same rules for a program that keeps its own
//! list of printers and its own queue.
//!
//! It reads one JSON request per line on stdin and writes one JSON answer per line on stdout. A
//! credential is only ever in a request: never in an argument, a file or an answer.

use super::bambu::{Bambu, Way};
use super::discover::{self, Found};
use super::moonraker::Moonraker;
use super::octoprint::OctoPrint;
use super::printers::{Control, Details, HttpSetup, Klipper, Printer, RunId, State, Status, Voron, celsius, check_name};
use super::prusalink::PrusaLink;
use super::registry::{Driver, check_secret};
use super::runs::{self, Cleared, Clock, Sighting, Start};
use super::spools::{Loaded, Spool};
use super::{Error, Result, problem, tls};
use crate::bambu_3mf::md5::md5_hex_upper;
use crate::profile::BuiltInProfile;
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};
use std::io::{self, BufRead, Read, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The longest request, which may hold a G-code file. A longer file is named by its path.
const MAX_LINE: u64 = 64 << 20;
const MAX_FILE: u64 = 512 << 20;
/// Bambu printers announce themselves every few seconds, asked or not.
const DISCOVERY: Duration = Duration::from_secs(6);
/// How long a printer may take to show a print it accepted.
const STARTING_S: f64 = 60.0;
/// The most printers to remember at once.
const MOST: usize = 64;

const UNCONFIRMED: &str = "cannot confirm which print is running; use the printer's own screen or page";
const BUSY: &str = "the printer is not ready for a new print";

/// Printer model names and their built-in profiles. Without one a
/// printer can be watched and controlled, but its bed is not known, so nothing is started on it.
const MODELS: [(&str, &str); 7] = [
    ("Prusa MINI", "mini"),
    ("Prusa MK4S", "mk4s"),
    ("Prusa CORE One", "coreone"),
    ("Voron Trident 300", "voron"),
    ("Voron 2.4 300", "voron24-300"),
    ("Voron 2.4 350", "voron24"),
    ("Klipper", ""),
];
const BAMBU: [&str; 13] = ["X1C", "X1", "X1E", "P1S", "P1P", "P2S", "A1", "A1 Mini", "H2D", "H2C", "H2S", "H3C", "X2D"];
/// These read a print from the root of their FTPS storage, the others from the SD card.
const FTP_ROOT: [&str; 5] = ["H2D", "H2C", "H2S", "H3C", "X2D"];
/// Each nozzle has AMS units and a holder of its own, so a print cannot name just any spool.
const TWO_NOZZLES: [&str; 3] = ["H2D", "H2C", "X2D"];
/// These report a placeholder for a chamber temperature they do not measure.
const NO_CHAMBER: [&str; 4] = ["P1P", "P1S", "A1", "A1 Mini"];

pub struct Bridge {
    pub clock: Clock,
    pub discover: Box<dyn Fn() -> Found + Send + Sync>,
    /// Where a Bambu printer listens for MQTT and FTPS, which tests replace.
    pub bambu_ports: (u16, u16),
    /// Whether whoever asked has gone, so that nobody would learn of a print that starts now.
    pub is_abandoned: Box<dyn Fn() -> bool + Send + Sync>,
    /// Printers, by what a request says of each.
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    /// What is remembered of each machine, by exactly where and who it is.
    memories: Mutex<HashMap<String, Arc<Mutex<Memory>>>>,
    /// Where files are being sent now.
    sending: Mutex<Vec<Places>>,
    holds: Mutex<Vec<Hold>>,
}

/// A printer's addresses, and a Bambu's identity: whatever two descriptions of one may share. Two
/// printers can share one too, so this only keeps a second print away.
type Places = BTreeSet<String>;

/// A printer, as one description of it says to reach it.
struct Slot {
    kind: Driver,
    /// Its name in [`BAMBU`] or its built-in profile, which may be empty.
    model: String,
    host: String,
    port: u16,
    /// Whatever else says which printer this is: its kind, serial number, user, and hashes of its
    /// certificate and secret.
    identity: Value,
    /// A Bambu's serial number and certificate, which it proves on every connection, wherever it is.
    proof: Option<String>,
    /// The one address that any other printer is reached at.
    peer: Option<SocketAddr>,
    /// Kept out of everything that is answered.
    secret: Option<String>,
    device: Box<dyn Printer>,
}

/// A printer for the length of one request.
struct Visit {
    slot: Arc<Slot>,
    places: Places,
    /// Exactly where and who it is.
    identity: String,
    /// Held while the printer is read or told anything but an upload.
    memory: Arc<Mutex<Memory>>,
}

#[derive(Default)]
struct Memory {
    run: Option<Seen>,
    /// How long the slicer said the file of a run takes.
    estimate: Option<(String, Option<f64>)>,
}

/// The run a machine was last seen to have. Anything that could be the end of it, or that does not
/// fit it, forgets it and its token for good.
struct Seen {
    token: String,
    run: RunId,
    file: String,
    /// None: it was asked for by number, and the printer does not show it yet.
    last: Option<Sighting>,
}

/// A print that was started, or may have been, and which its printer does not show yet. Nothing
/// else is started there meanwhile.
struct Hold {
    places: Places,
    /// Which printer it was sent to. No other can show what became of it.
    identity: String,
    /// The run number it was asked for by, if any.
    run: Option<i64>,
    until: f64,
}

/// What [`Bridge::upload_and_start`] and [`Bridge::control`] had sent when they failed.
#[derive(Clone, Copy)]
enum Sent {
    Nothing,
    /// The file, which starts nothing.
    File,
    /// The command itself, which may have been carried out.
    Command,
}

impl Sent {
    fn name(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::File => "file",
            Self::Command => "command",
        }
    }
}

struct Failure {
    error: Error,
    sent: Option<Sent>,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self { error, sent: None }
    }
}

type Answer = std::result::Result<Value, Failure>;

/// Says how much had been sent when something failed.
fn after<T>(sent: Sent, result: Result<T>) -> std::result::Result<T, Failure> {
    result.map_err(|error| Failure { error, sent: Some(sent) })
}

fn unsent<T>(result: Result<T>) -> std::result::Result<T, Failure> {
    after(Sent::Nothing, result)
}

impl Default for Bridge {
    fn default() -> Self {
        Self {
            clock: Clock::default(),
            discover: Box::new(|| discover::listen(DISCOVERY, Found::detailed())),
            bambu_ports: (8883, 990),
            is_abandoned: Box::new(is_stdout_closed),
            slots: Mutex::default(),
            memories: Mutex::default(),
            sending: Mutex::default(),
            holds: Mutex::default(),
        }
    }
}

impl Bridge {
    /// Answers every request from `input` on `output`, each as soon as it is done. Returns once the
    /// input has ended and all are answered.
    pub fn serve(&self, mut input: impl BufRead, output: impl Write + Send) -> io::Result<()> {
        let output = Mutex::new(output);
        let say = |answer: Value| {
            let mut output = lock(&output);
            // A reader that has left is no news.
            let _ = output.write_all(format!("{answer}\n").as_bytes()).and_then(|()| output.flush());
        };
        std::thread::scope(|scope| {
            loop {
                let mut line = Vec::new();
                (&mut input).take(MAX_LINE).read_until(b'\n', &mut line)?;
                if line.is_empty() {
                    return Ok(());
                }
                if line.len() as u64 == MAX_LINE && line.last() != Some(&b'\n') {
                    // Where the next request begins is anyone's guess.
                    say(failed(&Value::Null, &problem::<()>("request too long").unwrap_err().into()));
                    return Err(io::ErrorKind::InvalidData.into());
                }
                if !line.trim_ascii().is_empty() {
                    scope.spawn(|| {
                        let line = line;
                        say(self.answer(&line));
                    });
                }
            }
        })
    }

    /// The answer to one request, whose `id` it repeats.
    pub fn answer(&self, line: &[u8]) -> Value {
        let Ok(Value::Object(mut request)) = serde_json::from_slice(line) else {
            return failed(&Value::Null, &problem::<()>("expected one JSON object per line").unwrap_err().into());
        };
        let id = request.remove("id").filter(|id| id.is_number() || id.as_str().is_some_and(|id| id.len() <= 64)).unwrap_or_default();
        let sent = matches!(request.get("op").and_then(Value::as_str), Some("upload_and_start" | "control")).then_some(Sent::Command);
        // A fault in one request must not leave whoever sent it waiting, or stop the others.
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(&Value::Object(request)))).unwrap_or(Err(Failure { error: Error::Internal, sent }));
        match done {
            Ok(Value::Object(fields)) => {
                let mut answer = Map::from_iter([("id".into(), id), ("ok".into(), json!(true))]);
                answer.extend(fields);
                Value::Object(answer)
            }
            Ok(_) => failed(&id, &Error::Internal.into()),
            Err(failure) => failed(&id, &failure),
        }
    }

    fn run(&self, request: &Value) -> Answer {
        let expect = |known: &[&str]| {
            let all = request.as_object().is_some_and(|fields| fields.keys().all(|key| key == "op" || known.contains(&key.as_str())));
            if all { Ok(()) } else { problem("unknown request parameter") }
        };
        match request["op"].as_str().unwrap_or_default() {
            "discover" => {
                expect(&[])?;
                let mut printers = (self.discover)().printers();
                for printer in printers.as_array_mut().into_iter().flatten() {
                    for key in ["name", "model", "serial"] {
                        if let Some(text) = printer[key].as_str().map(|text| self.redact(text)) {
                            printer[key] = json!(text);
                        }
                    }
                }
                Ok(json!({"printers": printers}))
            }
            "certificate" => {
                expect(&["host", "serial"])?;
                let (Some(host), Some(serial)) = (request["host"].as_str(), request["serial"].as_str()) else {
                    return Err(problem::<()>("certificate needs a host and a serial").unwrap_err().into());
                };
                super::net::check_host(host)?;
                Ok(json!({"certificate": tls::shown(host, self.bambu_ports.0, serial)?}))
            }
            "vet_gcode" => {
                expect(&["model", "file", "gcode"])?;
                Ok(vet_gcode(request)?)
            }
            "status" => {
                expect(&["printer"])?;
                self.status(&self.visit(&request["printer"])?)
            }
            "upload_and_start" => {
                unsent(expect(&["printer", "file", "name", "title", "spool", "confirm"]))?;
                let visit = unsent(self.visit(&request["printer"]))?;
                self.upload_and_start(&visit, request)
            }
            "control" => {
                unsent(expect(&["printer", "action", "run_token", "confirm"]))?;
                let visit = unsent(self.visit(&request["printer"]))?;
                self.control(&visit, request)
            }
            _ => Err(problem::<()>("unknown op").unwrap_err().into()),
        }
    }

    /// The printer a request describes, where it is now.
    fn visit(&self, printer: &Value) -> Result<Visit> {
        let slot = Slot::connect(printer, self.bambu_ports, None)?;
        // Each time, since a name can lead elsewhere by now.
        let addresses = super::net::resolve(&slot.host, slot.port, super::link::OFFLINE)?;
        let places = addresses.iter().map(|address| super::net::place(*address)).chain(slot.proof.clone()).collect();
        let slot = self.settle(printer, slot, &addresses)?;
        let identity = json!([slot.identity, slot.peer.map_or_else(|| slot.host.clone(), |peer| peer.to_string())]).to_string();
        let mut memories = lock(&self.memories);
        let memory = match memories.get(&identity) {
            Some(memory) => memory.clone(),
            None => {
                let memory = Arc::default();
                remember(&mut memories, identity.clone(), Arc::clone(&memory));
                memory
            }
        };
        Ok(Visit { slot, places, identity, memory })
    }

    /// Settles on one address for a printer that proves nothing of itself. Where its name leads to
    /// several, they can be several machines, and a command must go to the one that was asked. It
    /// stays with the one it had for as long as that answers.
    fn settle(&self, printer: &Value, mut slot: Slot, addresses: &[SocketAddr]) -> Result<Arc<Slot>> {
        let key = |peer: Option<SocketAddr>| format!("{printer} {peer:?}");
        if slot.proof.is_none() {
            let is_known = |address: &&SocketAddr| lock(&self.slots).contains_key(&key(Some(**address)));
            let (known, new): (Vec<&SocketAddr>, Vec<&SocketAddr>) = addresses.iter().partition(is_known);
            let mut order = known.into_iter().chain(new).copied();
            let answers = |address: &SocketAddr| super::net::dial(*address, Duration::from_secs(3)).is_ok();
            let peer = if addresses.len() == 1 { order.next() } else { order.find(answers) };
            slot = Slot::connect(printer, self.bambu_ports, peer.or(addresses.first().copied()))?;
        }
        let key = key(slot.peer);
        let mut slots = lock(&self.slots);
        if let Some(slot) = slots.get(&key) {
            return Ok(slot.clone());
        }
        let slot = Arc::new(slot);
        remember(&mut slots, key, slot.clone());
        Ok(slot)
    }

    /// Asks a printer how it is, and notes what that says of the run it had. Also says whether a
    /// print was started there that it does not show yet.
    fn look(&self, visit: &Visit, memory: &mut Memory) -> Result<(Status, bool)> {
        let status = visit.slot.device.status().inspect_err(|error| {
            if Err(error.clone()) == super::changed::<()>() || *error == super::over() {
                memory.run = None;
            }
        })?;
        let now = self.now();
        let is_starting = self.is_starting(visit, &status, now);
        memory.see(&visit.slot, &status, is_starting, now);
        Ok((status, is_starting))
    }

    /// Whether a print was started that this status, of now, does not show yet.
    fn is_starting(&self, visit: &Visit, status: &Status, now: f64) -> bool {
        let mut holds = lock(&self.holds);
        holds.retain(|hold| now < hold.until && (hold.identity != visit.identity || !hold.is_settled(status)));
        holds.iter().any(|hold| !hold.places.is_disjoint(&visit.places))
    }

    fn release(&self, visit: &Visit) {
        lock(&self.holds).retain(|hold| hold.identity != visit.identity);
    }

    /// Takes every secret of a known printer out of a text that a printer made up.
    fn redact(&self, text: &str) -> String {
        let mut secrets: Vec<String> = lock(&self.slots).values().filter_map(|slot| slot.secret.as_ref()).map(|secret| secret.to_ascii_lowercase()).collect();
        secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len())); // One may hold another.
        let (mut clean, mut rest) = (String::new(), text);
        while let Some(first) = rest.chars().next() {
            let found = secrets.iter().find(|secret| rest.get(..secret.len()).is_some_and(|start| start.eq_ignore_ascii_case(secret)));
            clean += found.map_or(&rest[..first.len_utf8()], |_| "[redacted]");
            rest = &rest[found.map_or(first.len_utf8(), String::len)..];
        }
        clean
    }

    fn now(&self) -> f64 {
        (self.clock.now)()
    }

    fn status(&self, visit: &Visit) -> Answer {
        let slot = &visit.slot;
        let mut memory = lock(&visit.memory);
        let (mut status, is_starting) = self.look(visit, &mut memory).or_else(|error| {
            // Moonraker can answer while Klipper is down or starting up, which is a state to show.
            let klipper = if error.code() == "refused" { slot.device.klipper() } else { None };
            let Some(klipper) = klipper else { return Err(error) };
            let mut status = Status::new(State::Error);
            status.telemetry.klipper = Some(klipper);
            memory.run = None;
            let is_starting = self.is_starting(visit, &status, self.now());
            Ok((status, is_starting))
        })?;
        let run_token = memory.token();
        if matches!(status.state, State::Printing | State::Paused)
            && let Some(name) = status.filename.as_deref()
        {
            let run = format!("{:?} {name}", status.run);
            if memory.estimate.as_ref().is_none_or(|(known, _)| *known != run) {
                match slot.device.estimate_s(name) {
                    Ok(estimate) => memory.estimate = Some((run, estimate)),
                    Err(error) if error.is_refusal() => memory.estimate = Some((run, None)),
                    Err(_) => memory.estimate = None, // Asked again next time.
                }
            }
            if let (Some((_, Some(estimate))), Some(extruding)) = (&memory.estimate, status.telemetry.extruding_s) {
                status.telemetry.remaining_s = Some((estimate - extruding).max(0.0));
            }
        }
        if let Some(spools) = status.telemetry.bambu.as_mut().and_then(|loaded| loaded.spools.as_mut()) {
            spools.iter_mut().flat_map(Spool::texts).for_each(|text| *text = self.redact(text));
        }
        // Before it is cut to size, which could leave half of a secret.
        let job = status.filename.as_deref().map(|name| self.redact(&name.chars().filter(|c| !c.is_control()).collect::<String>()));
        let mut answer = slot.describe(&status, is_starting, run_token, job.as_deref());
        if let Some(id) = answer["job_id"].as_str().map(|id| self.redact(id)) {
            answer["job_id"] = json!(id);
        }
        Ok(answer)
    }

    /// Checks, uploads, checks again and starts, as the queue does in two steps.
    fn upload_and_start(&self, visit: &Visit, request: &Value) -> Answer {
        let slot = &visit.slot;
        unsent(confirm(request))?;
        let bambu = slot.kind == Driver::Bambu;
        let name = unsent(request["name"].as_str().ok_or_else(|| Error::Problem("invalid artifact filename".into())).and_then(check_name))?;
        if !name.ends_with(if bambu { ".gcode.3mf" } else { ".gcode" }) {
            return unsent(problem("this printer takes a .gcode file, or a .gcode.3mf package if it is a Bambu"));
        }
        let title = match &request["title"] {
            Value::Null => name,
            Value::String(title) if (1..=180).contains(&title.chars().count()) && !title.contains(char::is_control) => title,
            _ => return unsent(problem("invalid print title")),
        };
        if slot.model.is_empty() {
            return unsent(problem("this printer's bed is not known here, so nothing is started on it; it can be watched and controlled"));
        }
        let _sending = unsent(Sending::begin(&self.sending, &visit.places))?;
        // Read once: what is checked is what is sent.
        let data = unsent(read_file(&request["file"]))?;
        if bambu {
            unsent(check_package(&data, &slot.model))?;
        }
        // What the printer will call the print: only a Bambu is told a title.
        let shown = if bambu { title } else { name };
        let clear = |memory: &mut Memory| {
            let is_held = lock(&self.holds).iter().any(|hold| !hold.places.is_disjoint(&visit.places));
            if is_held && self.look(visit, memory)?.1 {
                return problem("a print was just started on this printer, which does not show it yet");
            }
            let cleared = runs::clear(&*slot.device, || self.look(visit, memory).map(|(status, _)| status), name, &data, BUSY)?;
            let spool = slot.chosen_spool(&cleared.status, &request["spool"])?;
            Ok((cleared, spool))
        };
        let hold = |run: Option<i64>| lock(&self.holds).push(Hold { places: visit.places.clone(), identity: visit.identity.clone(), run, until: self.now() + STARTING_S });
        unsent(clear(&mut lock(&visit.memory)))?;
        if let Err(error) = slot.device.upload(name, &data) {
            let mut memory = lock(&visit.memory);
            // Only a start is a start to a Bambu, and a refusal did nothing. The others take both in
            // one request, so a printer that did not say has to show that nothing came of it.
            let is_untouched = |status: &Status| status.state.is_free() && status.hold.is_none() && status.filename.as_deref() != Some(shown);
            let mut is_idle = || self.look(visit, &mut memory).is_ok_and(|(status, _)| is_untouched(&status));
            if bambu || error.is_refusal() || !matches!(error, Error::Ambiguous(_)) && is_idle() {
                return after(Sent::File, Err(error));
            }
            hold(None);
            return after(Sent::Command, may_have_started(&error));
        }

        let mut memory = lock(&visit.memory);
        // A transfer can take minutes: the gantry, the spools or whoever is at the printer may have
        // changed everything since.
        let (Cleared { follows, run, .. }, spool) = match clear(&mut memory) {
            Ok(cleared) => cleared,
            Err(error) => {
                // It says it only took the file, and may have started it all the same.
                let is_ours = |status: &Status| status.filename.as_deref() == Some(shown) && !status.state.is_free();
                let started = !bambu && self.look(visit, &mut memory).is_ok_and(|(status, _)| is_ours(&status));
                return if started { after(Sent::Command, may_have_started(&error)) } else { after(Sent::File, Err(error)) };
            }
        };
        if (self.is_abandoned)() {
            return after(Sent::File, problem("whoever asked for this print has gone"));
        }
        let submitted = self.now();
        hold(run);
        let details = Details { title, md5: &md5_hex_upper(&data), spool: spool.as_ref() };
        if let Err(error) = slot.device.start_with(name, run, &details) {
            return self.lost_start(visit, &mut memory, shown, run, &error);
        }
        let accepted = Some(self.now());
        let is_ours = |seen: &Seen, run: &RunId| seen.run == *run && seen.file == shown;
        let run_token = if let Some(run) = run {
            memory.run = Some(Seen::new(RunId::Number(run), shown.into(), None));
            memory.run.as_ref().map(|seen| seen.token.clone())
        } else if slot.device.is_watched() {
            // Its status can be read, and the print stopped, while the start is watched.
            drop(memory);
            let look = || self.look(visit, &mut lock(&visit.memory)).map(|(status, _)| status);
            let found = runs::watch(look, &self.clock, shown);
            found.and_then(|run| lock(&visit.memory).run.as_ref().filter(|seen| is_ours(seen, &run)).map(|seen| seen.token.clone()))
        } else {
            let start = Start { requested: None, follows, submitted: Some(submitted), accepted };
            let current = self.look(visit, &mut memory).ok().map(|(status, _)| status);
            let current = current.filter(|current| current.filename.as_deref() == Some(shown) && start.began(current, slot.device.is_counted(), self.now()));
            current.and_then(|_| memory.token())
        };
        Ok(json!({"run_token": run_token}))
    }

    /// A start that went wrong may have begun the print all the same, or may yet. Says only what is
    /// known: whose print a printer then shows is not, unless it was asked for by number.
    fn lost_start(&self, visit: &Visit, memory: &mut Memory, shown: &str, run: Option<i64>, error: &Error) -> Answer {
        if let Ok((status, _)) = self.look(visit, memory) {
            let is_ours = run.map_or(status.filename.as_deref() == Some(shown), |run| status.run == Some(RunId::Number(run)));
            if is_ours && status.state.is_under_way() {
                return Ok(json!({"run_token": run.and_then(|_| memory.token())}));
            }
        }
        if error.is_refusal() {
            self.release(visit);
            return after(Sent::File, Err(error.clone()));
        }
        after(Sent::Command, may_have_started(error))
    }

    fn control(&self, visit: &Visit, request: &Value) -> Answer {
        let slot = &visit.slot;
        unsent(confirm(request))?;
        let action = match request["action"].as_str() {
            Some("pause") => Control::Pause,
            Some("resume") => Control::Resume,
            Some("stop") => Control::Cancel,
            _ => return unsent(problem("unknown control: choose pause, resume or stop")),
        };
        let Some(token) = request["run_token"].as_str() else { return unsent(problem(slot.unconfirmed())) };
        let mut memory = lock(&visit.memory);
        // Nothing read before now counts, and nothing is asked between this and the command.
        let (current, _) = unsent(self.look(visit, &mut memory))?;
        if current.state.is_free() {
            return unsent(problem("that print is not running"));
        }
        match memory.token() {
            None => return unsent(problem(slot.unconfirmed())),
            Some(running) if running != token => return unsent(problem("a different print may be running now; check the printer's status again")),
            Some(_) => {}
        }
        if !action.applies_to(current.state) {
            return unsent(problem("the print changed since it was last seen"));
        }
        match slot.device.control(action, &current) {
            Ok(()) => Ok(json!({"requested": request["action"]})),
            Err(error) if error.is_refusal() => unsent(Err(error)),
            Err(error) => after(Sent::Command, Err(error)),
        }
    }
}

fn may_have_started<T>(error: &Error) -> Result<T> {
    problem(format!("{error}; the print may have started all the same: check the printer before trying again"))
}

/// Adds to a map of what can be learned again, and makes room when it is full.
fn remember<T>(map: &mut HashMap<String, Arc<T>>, key: String, value: Arc<T>) {
    if map.len() >= MOST {
        map.retain(|_, value| Arc::strong_count(value) > 1);
    }
    map.insert(key, value);
}

/// A printer that a file is being sent to, until this is dropped.
struct Sending<'a> {
    all: &'a Mutex<Vec<Places>>,
    places: &'a Places,
}

impl<'a> Sending<'a> {
    fn begin(all: &'a Mutex<Vec<Places>>, places: &'a Places) -> Result<Self> {
        let mut sending = lock(all);
        if sending.iter().any(|other| !other.is_disjoint(places)) {
            return problem("a print is already being sent to this printer");
        }
        sending.push(places.clone());
        Ok(Self { all, places })
    }
}

impl Drop for Sending<'_> {
    fn drop(&mut self) {
        // No other overlaps it.
        lock(self.all).retain(|other| other != self.places);
    }
}

impl Seen {
    fn new(run: RunId, file: String, last: Option<Sighting>) -> Self {
        Self { token: super::hex(&super::random::<16>()), run, file, last }
    }
}

impl Memory {
    /// Keeps the run it knows only if this status, of now, shows that same run still going.
    fn see(&mut self, slot: &Slot, status: &Status, is_starting: bool, now: f64) {
        let last = Some(Sighting { at: now, going_s: status.printing_s });
        if let Some(seen) = &mut self.run {
            let is_awaited = seen.last.is_none() && is_starting && status.run.as_ref() != Some(&seen.run);
            if is_awaited {
                return;
            }
            let is_same = slot
                .running(status)
                .is_some_and(|(run, file)| *run == seen.run && file == seen.file && seen.last.is_none_or(|last| last.goes_on(status.printing_s, now, slot.device.is_timed())));
            if is_same {
                // A reading without a clock leaves the last one that had one to compare with.
                if status.printing_s.is_some() || seen.last.is_none() {
                    seen.last = last;
                }
                return;
            }
        }
        self.run = slot.running(status).map(|(run, file)| Seen::new(run.clone(), file.into(), last));
    }

    /// The token for the run that the printer shows. None: it shows none, or cannot say which.
    fn token(&self) -> Option<String> {
        self.run.as_ref().filter(|seen| seen.last.is_some()).map(|seen| seen.token.clone())
    }
}

impl Hold {
    /// Whether a status shows what became of the start. One that is unclear shows nothing.
    fn is_settled(&self, status: &Status) -> bool {
        match status.state {
            State::Printing | State::Paused => true, // Ours, or another that ours cannot start during.
            State::Unknown | State::Error => false,
            // That the file is there, or selected, shows only that it was sent. A number of its own
            // is on the printer only once the print is.
            _ => self.run.is_some_and(|run| status.run == Some(RunId::Number(run))),
        }
    }
}

impl Slot {
    fn connect(printer: &Value, bambu_ports: (u16, u16), peer: Option<SocketAddr>) -> Result<Self> {
        const KEYS: [&str; 8] = ["kind", "model", "host", "port", "serial", "username", "secret", "certificate"];
        let Some(fields) = printer.as_object() else { return problem("missing printer") };
        if !fields.keys().all(|key| KEYS.contains(&key.as_str())) {
            return problem("unknown printer setting");
        }
        let text = |key: &str| match &printer[key] {
            Value::Null => Ok(None),
            Value::String(text) => Ok(Some(text.as_str()).filter(|text| !text.is_empty())),
            _ => problem("invalid printer setting"),
        };
        let kinds = [Driver::Moonraker, Driver::OctoPrint, Driver::PrusaLink, Driver::Bambu];
        let Some(kind) = kinds.into_iter().find(|kind| Some(kind.name()) == printer["kind"].as_str()) else { return problem("unknown printer kind") };
        let Some(host) = text("host")? else { return problem("invalid printer host") };
        let (secret, certificate, model) = (text("secret")?, text("certificate")?, text("model")?.unwrap_or_default());
        check_secret(secret)?;
        if certificate.is_some_and(|certificate| !certificate.starts_with("-----BEGIN ")) {
            return problem("invalid printer TLS certificate: give its PEM text");
        }
        let host = host.to_ascii_lowercase();
        let hash = |text: &str| super::hex(ring::digest::digest(&ring::digest::SHA256, text.as_bytes()).as_ref());
        let certified = certificate.map(tls::fingerprint).transpose()?;
        let identity = json!([kind.name(), text("serial")?, text("username")?, certified, secret.map(hash)]);
        let proof = if kind == Driver::Bambu { text("serial")?.zip(certified.as_ref()).map(|(serial, certificate)| format!("bambu {serial} {certificate}")) } else { None };
        let slot =
            |model: String, port: u16, device: Box<dyn Printer>| Self { kind, model, host: host.clone(), port, peer, identity, proof, secret: secret.map(str::to_owned), device };
        if kind == Driver::Bambu {
            let Some(model) = BAMBU.into_iter().find(|known| known.eq_ignore_ascii_case(model)) else { return problem("unknown printer model") };
            let serial = text("serial")?;
            let mut device = Bambu::new(Some(&host), serial, certificate, secret)?;
            (device.mqtt_port, device.ftps_port) = bambu_ports;
            device.way = Way { folder: "/", url: if FTP_ROOT.contains(&model) { "ftp:///" } else { "file:///sdcard/" }, plate: "auto", is_answered: true };
            return Ok(slot(model.into(), bambu_ports.0, Box::new(device)));
        }
        let Some(machine) = machine(model) else { return problem("unknown printer model") };
        let managed = |profile: BuiltInProfile| profile.qualification.managed_service_drivers.iter().any(|driver| driver == kind.name());
        let is_driven = if machine.is_empty() { kind != Driver::PrusaLink } else { BuiltInProfile::lookup(&machine).is_some_and(managed) };
        if !is_driven {
            return problem("this printer model is not driven that way");
        }
        let port = match &printer["port"] {
            Value::Null if kind == Driver::Moonraker => 7125,
            Value::Null if certificate.is_some() => 443,
            Value::Null => 80,
            port => port.as_u64().and_then(|port| u16::try_from(port).ok()).filter(|port| *port > 0).ok_or_else(|| Error::Problem("invalid printer port".into()))?,
        };
        super::net::check_host(&host)?;
        let scheme = if certificate.is_some() { "https" } else { "http" };
        let url = if host.contains(':') { format!("{scheme}://[{host}]:{port}") } else { format!("{scheme}://{host}:{port}") };
        // Printers' own PrusaLink has this one user. With a name the password never crosses the network.
        let username = if kind == Driver::PrusaLink { Some(text("username")?.unwrap_or("maker")) } else { None };
        let setup = HttpSetup { machine: &machine, url: Some(&url), certificate, username, secret };
        let device: Box<dyn Printer> = match kind {
            Driver::Moonraker => {
                let mut device = Moonraker::new(&setup)?;
                device.link.peer = peer;
                Box::new(device)
            }
            Driver::OctoPrint => {
                let mut device = OctoPrint::new(&setup)?;
                device.link.peer = peer;
                Box::new(device)
            }
            _ => {
                let mut device = PrusaLink::new(&setup)?;
                device.link.peer = peer;
                Box::new(device)
            }
        };
        Ok(slot(machine.clone(), port, device))
    }

    /// The run and the file a status shows, or None when the printer does not say for certain.
    fn running<'a>(&self, status: &'a Status) -> Option<(&'a RunId, &'a str)> {
        let (run, file) = (status.run.as_ref()?, status.filename.as_deref()?);
        // Some Bambu firmware reports this for every number too large for it.
        let is_clamped = self.kind == Driver::Bambu && *run == RunId::Number(i64::from(i32::MAX));
        // Without its clock, a run whose number only counts cannot be told from the next.
        let is_vague = self.device.is_counted() && status.printing_s.is_none();
        (status.state.is_under_way() && !is_clamped && !is_vague && !file.is_empty()).then_some((run, file))
    }

    fn unconfirmed(&self) -> String {
        let why = if self.kind == Driver::Moonraker { "; Moonraker tells prints apart only with [history] in moonraker.conf" } else { "" };
        format!("{UNCONFIRMED}{why}")
    }

    /// The spool to feed from, if one was picked and the printer still reports it in that slot.
    fn chosen_spool(&self, status: &Status, picked: &Value) -> Result<Option<Spool>> {
        if picked.is_null() {
            return Ok(None);
        }
        let loaded = status.telemetry.bambu.as_ref();
        let found = loaded
            .and_then(|loaded| loaded.spools.as_ref())
            .into_iter()
            .flatten()
            .find(|spool| picked["ams"] == spool.unit && picked["tray"] == spool.tray && picked["material"] == *spool.material && picked["color"] == *spool.colors[0]);
        let Some(spool) = found else { return problem("the printer no longer reports the picked spool") };
        let two_nozzles = TWO_NOZZLES.contains(&self.model.as_str()) || loaded.is_some_and(|loaded| loaded.nozzles.is_some());
        if two_nozzles {
            // Each has units and a holder of its own, and the command does not say which one feeds.
            return problem("a print cannot name a spool on a printer with two nozzles; leave it out to feed as the printer is set up");
        }
        Ok(Some(spool.clone()))
    }

    fn describe(&self, status: &Status, is_starting: bool, run_token: Option<String>, job: Option<&str>) -> Value {
        let more = &status.telemetry;
        let state = match (more.klipper, status.state) {
            (Some(Klipper::Starting), _) => "connecting",
            (Some(Klipper::Down), _) | (None, State::Error) => "failed",
            (None, State::Idle | State::Cancelled | State::Finished) if is_starting => "preparing",
            (None, State::Idle | State::Cancelled) => "idle",
            (None, State::Finished) => "finished",
            (None, State::Paused) => "paused",
            (None, State::Printing) => "printing",
            (None, State::Attention) => "attention",
            (None, State::Busy) => "preparing",
            (None, State::Unknown) => "unknown",
        };
        // What an idle printer says of a print is about the last one.
        let going = status.state.is_under_way();
        let live = |value: Option<f64>| value.filter(|_| going);
        let job = job.filter(|_| !is_starting && !matches!(state, "idle" | "connecting"));
        let job_id = status.run.as_ref().filter(|_| job.is_some()).map(|run| match run {
            RunId::Number(number) => number.to_string(),
            RunId::Name(name) => name.split('@').next().unwrap_or_default().to_owned(),
        });
        let within = |value: Option<f64>| value.and_then(|value| celsius(&json!(value)));
        let mut answer = json!({
            "state": state,
            "run_token": run_token,
            "job": job.map(|job| self.title(job)),
            "job_id": job_id,
            "progress_pct": status.progress_pct.filter(|_| !is_starting && (going || status.state == State::Finished)),
            "remaining_s": live(more.remaining_s),
            "elapsed_s": live(status.printing_s),
            "layer": live(more.layer),
            "total_layers": live(more.total_layers),
            "nozzle_c": within(status.nozzle_c),
            "nozzle_target_c": more.nozzle_target_c,
            "bed_c": within(status.bed_c),
            "bed_target_c": more.bed_target_c,
            "chamber_c": more.chamber_c.filter(|_| !NO_CHAMBER.contains(&self.model.as_str())),
            "hold": status.hold,
        });
        if self.kind == Driver::Moonraker {
            answer["klipper"] = json!(match more.klipper {
                None => "ready",
                Some(Klipper::Starting) => "starting",
                Some(Klipper::Down) => "down",
            });
            answer["still_paused"] = json!(more.still_paused);
            answer["gantry_leveled"] = json!(more.leveling.and_then(|leveling| leveling.leveled));
            answer["leveling_configured"] = json!(more.leveling.map(|leveling| leveling.leveled.is_some()));
            answer["leveling_command"] = json!(more.leveling.map(|leveling| leveling.command));
            answer["leveling_section"] = json!(more.leveling.map(|leveling| leveling.section));
        }
        if let Some(Loaded { spools, tray_now, nozzles }) = &more.bambu {
            answer["spools"] = json!(spools.as_ref().map(|spools| spools.iter().map(Spool::json).collect::<Vec<_>>()));
            answer["tray_now"] = json!(tray_now);
            answer["nozzles"] = json!(nozzles.map(|nozzles| nozzles.map(|nozzle| json!({"id": nozzle.id, "temp": nozzle.now_c, "target": nozzle.target_c}))));
        }
        answer
    }

    /// What people know a print by: its file's name, without the folder or the ending.
    fn title(&self, file: &str) -> String {
        let name = if self.kind == Driver::Bambu { file } else { file.rsplit('/').next().unwrap_or(file) };
        let ending = [".bgcode", ".gcode", ".g"].into_iter().find(|ending| name.len() > ending.len() && name.to_ascii_lowercase().ends_with(ending));
        let name = if self.kind == Driver::Bambu { name } else { &name[..name.len() - ending.map_or(0, str::len)] };
        name.chars().take(180).collect()
    }
}

/// The built-in profile a model prints with, by model name or profile ID. Empty
/// for a Klipper printer of no known kind. None for a model that nobody knows.
fn machine(model: &str) -> Option<String> {
    let known = MODELS.iter().find(|(name, _)| name.eq_ignore_ascii_case(model)).map(|(_, machine)| (*machine).to_owned());
    known.or_else(|| BuiltInProfile::lookup(model).map(|profile| profile.id))
}

fn vet_gcode(request: &Value) -> Result<Value> {
    let Some(voron) = request["model"].as_str().and_then(machine).and_then(|machine| Voron::of(&machine)) else {
        return problem("only G-code for a known Voron can be checked");
    };
    let vetted = match (&request["gcode"], &request["file"]) {
        (Value::String(text), Value::Null) => voron.read(text.as_bytes()),
        (Value::Null, file) => voron.read(&read_file(file)?),
        _ => problem("give either a file or its gcode"),
    }?;
    Ok(json!({"max_z_mm": vetted.max_z_mm, "self_levels": true, "leveling_command": vetted.leveling}))
}

fn confirm(request: &Value) -> Result<()> {
    if request["confirm"] == true { Ok(()) } else { problem("this needs \"confirm\": true") }
}

fn read_file(path: &Value) -> Result<Vec<u8>> {
    let Some(path) = path.as_str().map(Path::new).filter(|path| path.is_absolute()) else { return problem("expected the absolute path of a file") };
    // Before it is opened: a device or a pipe may never end, or never begin.
    let is_file = std::fs::metadata(path).is_ok_and(|found| found.is_file());
    let mut data = Vec::new();
    let read = is_file && std::fs::File::open(path).and_then(|file| file.take(MAX_FILE + 1).read_to_end(&mut data)).is_ok();
    if read && (1..=MAX_FILE).contains(&(data.len() as u64)) { Ok(data) } else { problem("cannot read the print file, or it is empty or over 512 MB") }
}

/// Refuses anything but a sliced package for this very model of Bambu.
fn check_package(data: &[u8], model: &str) -> Result<()> {
    let settings = member(data, "Metadata/project_settings.config").and_then(|text| serde_json::from_slice::<Value>(&text).ok());
    let (Some(settings), Some(_)) = (settings, find(data, "Metadata/plate_1.gcode").filter(|plate| plate.size > 0)) else {
        return problem("this file is not a sliced print package");
    };
    let named = settings["printer_model"].as_str().unwrap_or_default().to_ascii_lowercase();
    let named = named.strip_prefix("bambu lab ").unwrap_or(&named).replace("x1 carbon", "x1c");
    if named == model.to_ascii_lowercase() { Ok(()) } else { problem("this print package is for another printer model; slice it again for this one") }
}

/// Where a ZIP archive has a file: its compression method, its stored bytes and its real size.
struct Member<'a> {
    method: u16,
    stored: &'a [u8],
    size: usize,
}

/// Finds a file in an archive that any slicer may have written. The one that verifies Ink's own is
/// stricter than Bambu Studio's keep to.
fn find<'a>(zip: &'a [u8], name: &str) -> Option<Member<'a>> {
    let short = |at: usize| Some(u16::from_le_bytes(*zip.get(at..)?.first_chunk()?));
    let long = |at: usize| usize::try_from(u32::from_le_bytes(*zip.get(at..)?.first_chunk()?)).ok();
    // The directory's own record is last, but for a comment of up to 64 kB.
    let end = zip.len().checked_sub(22)?;
    let end = (end.saturating_sub(0xffff)..=end).rev().find(|at| zip[*at..].starts_with(b"PK\x05\x06"))?;
    let mut at = long(end + 16)?;
    for _ in 0..short(end + 10)? {
        if !zip.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let lengths = [short(at + 28)?, short(at + 30)?, short(at + 32)?].map(usize::from);
        if zip.get(at + 46..at + 46 + lengths[0])? == name.as_bytes() {
            let local = long(at + 42)?;
            let from = local + 30 + usize::from(short(local + 26)?) + usize::from(short(local + 28)?);
            return Some(Member { method: short(at + 10)?, stored: zip.get(from..from.checked_add(long(at + 20)?)?)?, size: long(at + 24)? });
        }
        at += 46 + lengths.iter().sum::<usize>();
    }
    None
}

/// A small file's contents.
fn member(zip: &[u8], name: &str) -> Option<Vec<u8>> {
    let Member { method, stored, size } = find(zip, name).filter(|member| member.size <= 4 << 20)?;
    match method {
        0 => Some(stored.to_vec()),
        8 => miniz_oxide::inflate::decompress_to_vec_with_limit(stored, size).ok(),
        _ => None,
    }
}

fn failed(id: &Value, Failure { error, sent }: &Failure) -> Value {
    let mut answer = json!({"id": id, "ok": false, "error": error.to_string(), "code": error.code()});
    if let Some(sent) = sent {
        answer["sent"] = json!(sent.name());
    }
    answer
}

fn lock<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the other end of a pipe or socket on stdout has closed.
fn is_stdout_closed() -> bool {
    let mut stdout = libc::pollfd { fd: libc::STDOUT_FILENO, events: 0, revents: 0 };
    // SAFETY: `stdout` is one valid pollfd, and a timeout of 0 returns at once.
    let found = unsafe { libc::poll(&raw mut stdout, 1, 0) };
    found > 0 && stdout.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
}

const USAGE: &str = "usage: ink-slicer print-bridge

Reads one JSON request per line on stdin and writes one JSON answer per line on stdout, for a
program that keeps its own list of printers. See ink spec --section Slicer.";

/// `ink-slicer print-bridge`. Returns the exit code.
pub fn main(args: &[String]) -> i32 {
    if args.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}");
        return 0;
    }
    if !args.is_empty() {
        // Not repeated: it may be a credential that someone meant to pass.
        eprintln!("{USAGE}\n\nerror: print-bridge takes no arguments");
        return 2;
    }
    i32::from(Bridge::default().serve(io::stdin().lock(), io::stdout()).is_err())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ZIP archive as a streaming writer leaves it: sizes only in the directory, and a comment.
    fn package(files: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut zip, mut directory) = (Vec::new(), Vec::new());
        for (name, data) in files {
            let stored = miniz_oxide::deflate::compress_to_vec(data, 6);
            let at = (zip.len() as u32).to_le_bytes();
            zip.extend([b"PK\x03\x04\x14\0\x08\0\x08\0".as_slice(), &[0; 16], &(name.len() as u16).to_le_bytes(), &[0; 2], name.as_bytes(), &stored].concat());
            let sizes = [(stored.len() as u32).to_le_bytes(), (data.len() as u32).to_le_bytes()].concat();
            directory.extend([b"PK\x01\x02\x14\0\x14\0\x08\0\x08\0".as_slice(), &[0; 8], &sizes, &(name.len() as u16).to_le_bytes(), &[0; 12], &at, name.as_bytes()].concat());
        }
        let count = (files.len() as u16).to_le_bytes();
        let end = [b"PK\x05\x06\0\0\0\0".as_slice(), &count, &count, &(directory.len() as u32).to_le_bytes(), &(zip.len() as u32).to_le_bytes(), b"\x02\0hi"].concat();
        [zip, directory, end].concat()
    }

    #[test]
    fn a_package_is_for_one_model() {
        let settings = |model: &str| json!({"printer_model": model}).to_string().into_bytes();
        let of = |model: &str| package(&[("Metadata/plate_1.gcode", b"G28\n"), ("Metadata/project_settings.config", &settings(model))]);
        assert_eq!(check_package(&of("Bambu Lab X1 Carbon"), "X1C"), Ok(()));
        assert_eq!(check_package(&of("Bambu Lab A1 mini"), "A1 Mini"), Ok(()));
        assert!(check_package(&of("Bambu Lab A1 mini"), "A1").unwrap_err().to_string().contains("another printer model"));
        let whole = of("Bambu Lab X2D");
        for bad in [
            b"".as_slice(),
            b"G28\n",
            &whole[..whole.len() - 3],
            &whole[40..],
            &package(&[("Metadata/project_settings.config", &settings("Bambu Lab X2D"))]),
            &package(&[("Metadata/plate_1.gcode", b""), ("Metadata/project_settings.config", &settings("Bambu Lab X2D"))]),
        ] {
            assert!(check_package(bad, "X2D").is_err());
        }
    }

    #[test]
    fn every_model_ink_build_knows_has_its_profile() {
        for (name, id) in MODELS {
            assert_eq!(machine(name).as_deref(), Some(id), "{name}");
            assert!(id.is_empty() || BuiltInProfile::lookup(id).is_some_and(|profile| profile.id == id), "{name}");
        }
        assert_eq!((machine("voron24").as_deref(), machine("Ender 3")), (Some("voron24"), None));
    }
}
