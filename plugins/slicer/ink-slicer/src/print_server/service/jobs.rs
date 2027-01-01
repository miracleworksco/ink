//! The verified queue. Per-printer locks cover every step from preflight through submission.

use super::printers::{Control, Printer, RunId, State, Status};
use super::registry::{Config, Driver, Entry, Registry};
pub use super::runs::Clock;
use super::runs::{self, Cleared, Sighting, Start};
use super::slice::slice;
use super::{Error, Result, problem};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Added to the jobs table since the first release.
const COLUMNS: [(&str, &str); 7] = [
    ("submitted_at", "REAL"),
    ("accepted_at", "REAL"),     // When the printer answered the start. NULL: it never did.
    ("requested_id", "INTEGER"), // The run number the start asked for, if the driver chooses it.
    ("follows", "TEXT"),         // What the printer named, just before the start, as its last run.
    ("remote_id", "INTEGER"),    // The run seen to be this job's. Only that run is controlled.
    ("seen_at", "REAL"),         // When it was last seen, and how long it had been going by its own
    ("seen_s", "REAL"),          // clock, in seconds. Kept where its number alone proves too little.
];

const NOT_NOW: &str = "start requires the queue head and an idle printer";

const ACTIONS: [&str; 10] = ["printers", "queue", "slice", "status", "upload", "start", "remove", "pause", "resume", "cancel"];

pub struct Spool {
    root: PathBuf,
    binary: PathBuf,
    pub registry: Arc<Registry>,
    slicing: Mutex<()>,
    database: PathBuf,
    pub clock: Clock,
}

impl Spool {
    /// Opens the queue kept in `directory`. Models must be under `root`. `binary` slices them.
    pub fn open(directory: &Path, root: &Path, binary: &Path, registry: Arc<Registry>) -> Result<Self> {
        let database = directory.join("jobs.sqlite3");
        // SQLite would create it for everyone to read. It gives its journals the same mode.
        std::fs::OpenOptions::new().append(true).create(true).mode(0o600).open(&database)?;
        std::fs::set_permissions(&database, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        let spool = Self { root: std::fs::canonicalize(root)?, binary: binary.into(), registry, slicing: Mutex::new(()), database, clock: Clock::default() };
        let db = spool.connect()?;
        db.pragma_update_and_check(None, "journal_mode", "WAL", |_| Ok(()))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, printer TEXT, profile TEXT, state TEXT, report TEXT, artifact BLOB)")?;
        // Queues from before these columns. Their active jobs stay unidentified.
        let have: Vec<String> = db.prepare("SELECT name FROM pragma_table_info('jobs')")?.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        for (column, kind) in COLUMNS {
            if !have.iter().any(|name| name == column) {
                db.execute_batch(&format!("ALTER TABLE jobs ADD COLUMN {column} {kind}"))?;
            }
        }
        Ok(spool)
    }

    fn connect(&self) -> Result<Connection> {
        let db = Connection::open(&self.database)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.pragma_update(None, "synchronous", "FULL")?;
        Ok(db)
    }

    /// Whether [`call`](Self::call) knows `action`.
    pub fn knows(action: &str) -> bool {
        ACTIONS.contains(&action)
    }

    /// Does one action, given a request's `printer`, `job`, `file`, `sources`, `imports`, `supports` and `confirm`.
    pub fn call(&self, action: &str, request: &Value) -> Result<Value> {
        if !Self::knows(action) {
            return problem("unknown action");
        }
        if action == "printers" {
            return Ok(self.registry.iter().map(|Entry { config, .. }| describe(config)).collect());
        }
        let Some(printer) = request["printer"].as_str().and_then(|id| self.registry.get(id)) else { return problem("unknown printer") };
        let config = &printer.config;
        let db = self.connect()?;
        match action {
            "queue" => {
                let mut jobs = db.prepare("SELECT id, state, report FROM jobs WHERE printer=? ORDER BY rowid")?;
                let jobs = jobs.query_map([&config.id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?;
                jobs.map(|job| {
                    let (id, state, report) = job?;
                    Ok(record(&id, config, &state, serde_json::from_str(&report).map_err(|_| Error::Internal)?))
                })
                .collect()
            }
            "slice" => {
                let supports = request.get("supports").map_or(Some(false), Value::as_bool);
                let (Some(file), Some(supports)) = (request["file"].as_str(), supports) else {
                    return problem("slice needs a file and optional boolean supports");
                };
                let text = |key: &str| match request.get(key) {
                    None => Ok(None),
                    Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.as_str())),
                    _ => problem("expected a model fingerprint and import folders"),
                };
                let (sources, imports) = (text("sources")?, text("imports")?);
                if imports.is_some() && sources.is_none() {
                    return problem("import folders require a model fingerprint");
                }
                let (report, data) = {
                    let _one_at_a_time = self.slicing.lock().unwrap_or_else(PoisonError::into_inner);
                    slice(&self.root, &self.binary, config, file, supports, sources, imports)?
                };
                let id = super::hex(&super::random::<8>());
                db.execute(
                    "INSERT INTO jobs (id, printer, profile, state, report, artifact) VALUES (?, ?, ?, 'queued', ?, ?)",
                    params![id, config.id, config.fingerprint(), Value::Object(report.clone()).to_string(), data],
                )?;
                Ok(record(&id, config, "queued", report))
            }
            _ => {
                let _printer_is_ours = printer.lock.lock().unwrap_or_else(PoisonError::into_inner);
                let session = Session { db, clock: &self.clock, config, device: &*printer.device, profile: config.fingerprint() };
                if action == "status" { session.status() } else { session.act(action, request["job"].as_str().unwrap_or_default(), request["confirm"] == true) }
            }
        }
    }
}

fn describe(config: &Config) -> Value {
    json!({
        "id": config.id, "driver": config.driver.name(), "machine": config.machine, "material": config.material,
        "export_verified": true,
        // Supervised hardware qualification trials are tracked per firmware in GRADUATION.md.
        "hardware_qualified": false,
    })
}

fn record(id: &str, config: &Config, state: &str, report: Map<String, Value>) -> Value {
    let mut job = Map::from_iter([("id".into(), json!(id)), ("printer".into(), json!(config.id)), ("state".into(), json!(state))]);
    job.extend(report);
    Value::Object(job)
}

/// The name of a job's file on its printer. No other job has it.
fn filename(config: &Config, job: &str) -> String {
    format!("ink-{job}.gcode{}", if config.driver == Driver::Bambu { ".3mf" } else { "" })
}

/// One action on one printer, whose lock is held.
struct Session<'a> {
    db: Connection,
    clock: &'a Clock,
    config: &'a Config,
    device: &'a dyn Printer,
    profile: String,
}

impl Session<'_> {
    /// Asks the printer how it is.
    fn look(&self) -> Result<Status> {
        let current = self.device.status();
        if current.as_ref().is_err_and(|error| *error == super::over()) {
            self.end_run()?;
        }
        current
    }

    /// Asks it, and lets go of the run it had unless a print is on it.
    fn look_or_end(&self) -> Result<Status> {
        let current = self.look()?;
        if !current.state.is_under_way() {
            self.end_run()?;
        }
        Ok(current)
    }

    /// The run that a job here is known to have is over, or may be. Whatever prints next is not it,
    /// under whatever name and number.
    fn end_run(&self) -> Result<()> {
        let end = "UPDATE jobs SET state='ended' WHERE printer=? AND state IN ('submitted', 'printing', 'paused') AND remote_id IS NOT NULL";
        self.db.execute(end, [&self.config.id])?;
        Ok(())
    }

    fn status(&self) -> Result<Value> {
        let current = self.look()?;
        let mut result = current.public();
        let active = self
            .db
            .query_row(
                "SELECT id, state, remote_id FROM jobs WHERE printer=? AND profile=? AND state IN ('submitted', 'printing', 'paused')",
                [&self.config.id, &self.profile],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<RunId>>(2)?)),
            )
            .optional()?;
        let Some((job, state, known)) = active else { return Ok(result) };
        let matched = self.owns(&job, &current, true)?;
        // Nobody watched the run, but the file it printed is done. Nothing is left to control.
        let done = known.is_none() && current.filename.as_ref() == Some(&filename(self.config, &job)) && matches!(current.state, State::Finished | State::Cancelled);
        // A printer runs one print at a time, so another number means ours is over.
        let replaced = known.is_some() && current.run.is_some() && current.run != known;
        if done || matched && matches!(current.state, State::Printing | State::Paused | State::Finished | State::Cancelled) {
            self.set_state(&job, current.state.name())?;
            result["job"] = json!(job);
        } else if matched && current.state == State::Attention {
            result["job"] = json!(job);
        } else if replaced || known.is_some() && !current.state.is_under_way() || state != "submitted" && current.state.is_free() {
            // Some printers clear the filename on completion or cancellation.
            self.set_state(&job, "ended")?;
        }
        Ok(result)
    }

    fn act(&self, action: &str, job: &str, confirmed: bool) -> Result<Value> {
        let named = job.len() == 16 && job.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let row = if named {
            let query = "SELECT state, profile FROM jobs WHERE id=? AND printer=?";
            self.db.query_row(query, [job, &self.config.id], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))).optional()?
        } else {
            None
        };
        let Some((state, profile)) = row else { return problem("unknown job for printer") };
        let active = matches!(state.as_str(), "submitted" | "printing" | "paused");
        if action == "remove" {
            if active && !(confirmed && self.look_or_end()?.state.is_free()) {
                return problem("confirm printer is idle before clearing an active submission");
            }
            self.db.execute("DELETE FROM jobs WHERE id=?", [job])?;
            return Ok(json!({"removed": job}));
        }
        if profile != self.profile {
            return problem("printer configuration changed; slice again");
        }
        if action == "upload" && state == "queued" {
            let data = self.artifact(job)?;
            self.device.vet(&data)?;
            self.device.upload(&filename(self.config, job), &data)?;
            self.set_state(job, "uploaded")?;
            return Ok(json!({"id": job, "state": "uploaded"}));
        }
        if action != "upload" && !confirmed {
            return problem("explicit --confirm required");
        }
        let control = [Control::Pause, Control::Resume, Control::Cancel].into_iter().find(|control| control.name() == action);
        match control {
            None if action == "start" && state == "uploaded" => self.start(job),
            Some(control) if active => {
                let current = self.look_or_end()?;
                if current.filename != Some(filename(self.config, job)) || !control.applies_to(current.state) {
                    return problem("live print or state does not match request");
                }
                if !self.owns(job, &current, false)? {
                    return problem("cannot confirm the running print is this job; check status, or use the printer's own screen");
                }
                self.device.control(control, &current)?;
                Ok(json!({"id": job, "requested": action}))
            }
            _ => problem("invalid action for job state"),
        }
    }

    fn start(&self, job: &str) -> Result<Value> {
        let head = "SELECT id FROM jobs WHERE printer=? AND state IN ('queued', 'uploaded', 'submitted', 'printing', 'paused') ORDER BY rowid LIMIT 1";
        let head: Option<String> = self.db.query_row(head, [&self.config.id], |row| row.get(0)).optional()?;
        if head.as_deref() != Some(job) {
            return problem(NOT_NOW);
        }
        let name = filename(self.config, job);
        let data = self.artifact(job)?;
        let Cleared { follows, run, .. } = runs::clear(self.device, || self.device.status(), &name, &data, NOT_NOW)?;
        // Persist BEFORE I/O. A lost response or crash must never trigger an automatic retry.
        self.db.execute("UPDATE jobs SET state='submitted', submitted_at=?, follows=?, requested_id=? WHERE id=?", params![(self.clock.now)(), follows, run, job])?;
        self.device.start(&name, run)?;
        self.db.execute("UPDATE jobs SET accepted_at=? WHERE id=?", params![(self.clock.now)(), job])?;
        if self.device.is_watched() {
            if let Some(run) = runs::watch(|| self.device.status(), self.clock, &name) {
                self.identify(job, &run)?;
            }
        } else if run.is_none()
            && let Ok(current) = self.device.status()
        {
            // Learn the run's number now, before anyone can print the same file again. If the
            // printer does not answer, a later status can still identify the run.
            self.owns(job, &current, true)?;
        }
        Ok(json!({"id": job, "state": "submitted"}))
    }

    /// Whether `current` shows the run this job's start began, not another print of its file. `bind`
    /// keeps the first one that [`Start::began`] accepts. Otherwise the job stays unidentified.
    fn owns(&self, job: &str, current: &Status, bind: bool) -> Result<bool> {
        let Some(run) = &current.run else { return Ok(false) };
        if current.filename != Some(filename(self.config, job)) {
            return Ok(false);
        }
        let query = "SELECT remote_id, requested_id, accepted_at, follows, submitted_at FROM jobs WHERE id=?";
        let (known, requested, accepted, follows, submitted) = self.db.query_row(query, [job], |row| {
            Ok((row.get::<_, Option<RunId>>(0)?, row.get::<_, Option<i64>>(1)?, row.get::<_, Option<f64>>(2)?, row.get::<_, Option<String>>(3)?, row.get::<_, Option<f64>>(4)?))
        })?;
        if let Some(known) = known {
            return Ok(known == *run && self.goes_on(job, current)?);
        }
        let start = Start { requested, follows, submitted, accepted };
        let ours = (bind || requested.is_some()) && start.began(current, self.device.is_counted(), (self.clock.now)());
        if ours {
            self.identify(job, run)?;
            self.sight(job, current)?;
        }
        Ok(ours)
    }

    /// Whether the run that `current` shows is the one this job was last seen to have, by its clock.
    fn goes_on(&self, job: &str, current: &Status) -> Result<bool> {
        let query = "SELECT seen_at, seen_s FROM jobs WHERE id=?";
        let seen = self.db.query_row(query, [job], |row| Ok((row.get::<_, Option<f64>>(0)?, row.get::<_, Option<f64>>(1)?)))?;
        let (Some(at), going_s) = seen else {
            // A queue from before these columns.
            self.sight(job, current)?;
            return Ok(!self.device.is_counted());
        };
        let same = Sighting { at, going_s }.goes_on(current.printing_s, (self.clock.now)(), self.device.is_timed());
        if same {
            self.sight(job, current)?;
        } else if !self.device.is_timed() {
            // Another run under the same number, which nothing would tell from ours later on.
            self.set_state(job, "ended")?;
        }
        Ok(same)
    }

    fn sight(&self, job: &str, current: &Status) -> Result<()> {
        // A reading without a clock leaves the last one that had one to compare with.
        self.db.execute("UPDATE jobs SET seen_at=?, seen_s=? WHERE id=? AND (seen_s IS NULL OR ?2 IS NOT NULL)", params![(self.clock.now)(), current.printing_s, job])?;
        Ok(())
    }

    fn identify(&self, job: &str, run: &RunId) -> Result<()> {
        self.db.execute("UPDATE jobs SET remote_id=? WHERE id=?", params![run, job])?;
        Ok(())
    }

    fn set_state(&self, job: &str, state: &str) -> Result<()> {
        self.db.execute("UPDATE jobs SET state=? WHERE id=?", [state, job])?;
        Ok(())
    }

    fn artifact(&self, job: &str) -> Result<Vec<u8>> {
        Ok(self.db.query_row("SELECT artifact FROM jobs WHERE id=?", [job], |row| row.get(0))?)
    }
}
