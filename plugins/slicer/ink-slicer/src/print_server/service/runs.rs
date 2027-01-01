//! Which run of a print is which. The queue and the print bridge start and control prints by these
//! same rules, and differ only in where they keep what they know.

use super::printers::{Printer, RunId, State, Status};
use super::{Result, problem};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A run that began within this long of its submission is the one the submission started.
const START_WINDOW_S: f64 = 120.0;

/// How far apart two readings may put the beginning of one run: a printer rounds its clock to whole
/// seconds, and its answer takes time.
const CLOCK_SLACK_S: f64 = 1.5;

/// How much more than the time between two readings a run's clock may gain. Beyond that it is
/// another run's. Loose, since only the clock of a run that began much earlier gains so much.
const AHEAD_S: f64 = 5.0;

/// The time, and how closely a start is watched, which tests replace.
pub struct Clock {
    /// Seconds since 1970.
    pub now: Box<dyn Fn() -> f64 + Send + Sync>,
    pub sleep: Box<dyn Fn(Duration) + Send + Sync>,
    /// After a start, how long to wait for a printer that never says what ran before to name the
    /// run, in seconds.
    pub watch_s: f64,
    /// The longest between two answers meanwhile: too short to stop that run and start another.
    pub unseen_s: f64,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            now: Box::new(|| SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |since| since.as_secs_f64())),
            sleep: Box::new(std::thread::sleep),
            watch_s: 10.0,
            unseen_s: 1.0,
        }
    }
}

/// A printer that passed every check there is before a start.
pub struct Cleared {
    /// What the printer named as its last run.
    pub follows: Option<String>,
    /// The run number to ask for, if the driver chooses it.
    pub run: Option<i64>,
    /// Its last answer, with nothing left to ask.
    pub status: Status,
}

/// Refuses unless `device` can print `data` as `name` now. `busy` says why not when it is in use.
/// Every status is read by `look`, so that whoever keeps track of runs hears of each at once.
pub fn clear(device: &dyn Printer, mut look: impl FnMut() -> Result<Status>, name: &str, data: &[u8], busy: &str) -> Result<Cleared> {
    check_free(look()?, busy)?;
    device.vet(data)?;
    device.ready(data)?;
    let (follows, run) = (device.before(name)?, device.new_run());
    // Again, with nothing left to ask: the printer may have been put to use meanwhile.
    Ok(Cleared { follows, run, status: check_free(look()?, busy)? })
}

/// Refuses unless the printer can take a print now.
fn check_free(current: Status, busy: &str) -> Result<Status> {
    match current.hold {
        _ if !current.state.is_free() => problem(busy),
        Some(why) => problem(why),
        None => Ok(current),
    }
}

/// A start that was sent, as far as it tells which run it began.
pub struct Start {
    /// The run number it asked for.
    pub requested: Option<i64>,
    /// See [`Cleared::follows`].
    pub follows: Option<String>,
    pub submitted: Option<f64>,
    /// When the printer answered it. None: it never did.
    pub accepted: Option<f64>,
}

impl Start {
    /// Whether `current`, of the file that was started, shows the run this start began.
    ///
    /// Two prints of one file share its name, so what the printer calls the run decides. Where the
    /// driver could not choose that, it takes proof that no other run came between: the printer
    /// accepted the start, and names the same last run before this one as it did before the start.
    /// When a run began is no such proof, but one that began long after the start is refused, since
    /// a power loss can leave a run out of the printer's records.
    pub fn began(&self, current: &Status, is_counted: bool, now: f64) -> bool {
        let Some(run) = &current.run else { return false };
        if let Some(requested) = self.requested {
            return *run == RunId::Number(requested);
        }
        let Some(submitted) = self.submitted else { return false };
        let began = now - current.printing_s.unwrap_or(0.0);
        // A lagging count can hide a run in between, but not one that begins this soon.
        let in_time =
            if is_counted { current.printing_s.is_some() && self.accepted.is_some_and(|accepted| began - accepted <= CLOCK_SLACK_S) } else { began - submitted <= START_WINDOW_S };
        current.state.is_under_way() && self.accepted.is_some() && self.follows.is_some() && self.follows == current.follows && in_time
    }
}

/// When a run was last seen, and how long it had been going by its own clock, in seconds.
#[derive(Clone, Copy, Debug)]
pub struct Sighting {
    pub at: f64,
    pub going_s: Option<f64>,
}

impl Sighting {
    /// Whether a run of the same number that has been going for `going_s` now can be the one seen
    /// then. No run's clock goes back, or gains more time than has passed.
    ///
    /// `is_timed` also asks for proof: a reprint begins after that sighting, so either the run began
    /// when it did then, or it has been going for longer than the time since. A pause may stop the
    /// clock, which makes a run seem to begin later: one that nobody watched for longer than the
    /// run had lasted proves nothing.
    pub fn goes_on(self, going_s: Option<f64>, now: f64, is_timed: bool) -> bool {
        let (Some(then_s), Some(going_s)) = (self.going_s, going_s) else { return !is_timed };
        let (since_s, gained_s) = (now - self.at, going_s - then_s);
        let is_possible = gained_s >= 0.0 && gained_s <= since_s * 1.01 + AHEAD_S;
        is_possible && (!is_timed || since_s - gained_s <= CLOCK_SLACK_S || going_s > since_s + CLOCK_SLACK_S)
    }
}

/// The first run that `look` shows after a start, if it was hardly out of sight till then.
///
/// Anything that could be the end of our run, or hide it, ends the watch: whatever prints next may
/// be someone else's, and the run stays unidentified.
pub fn watch(look: impl Fn() -> Result<Status>, clock: &Clock, name: &str) -> Option<RunId> {
    let begun = Instant::now();
    let (mut seen, mut stirred) = (begun, false);
    while (seen - begun).as_secs_f64() <= clock.watch_s {
        let current = look();
        let now = Instant::now();
        if (now - seen).as_secs_f64() > clock.unseen_s {
            return None;
        }
        let current = current.ok()?;
        match (current.state, current.run) {
            (State::Printing | State::Paused | State::Attention | State::Busy, Some(run)) => return (current.filename.as_deref() == Some(name)).then_some(run),
            (State::Printing | State::Paused | State::Attention | State::Busy, None) => stirred = true,
            (State::Idle, None) if !stirred => {} // It has not begun yet.
            _ => return None,
        }
        seen = now;
        (clock.sleep)(Duration::from_millis(250));
    }
    None
}
