//! Past the deadline every search stops and no answer is cached: it would hold what the stop left undecided.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

static AT: AtomicU64 = AtomicU64::new(0);
static PASSED: AtomicBool = AtomicBool::new(false);
/// Told to stop by `now`: no share of a time limit gives that back.
static NOW: AtomicBool = AtomicBool::new(false);
/// By whoever runs the command, not by a limit it was given.
static TOLD: AtomicBool = AtomicBool::new(false);
/// A search already in flight must still observe the stop, even if it returns after the scope ends.
static CLEARED: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
pub struct Limit<'a>(End<'a>);

#[derive(Clone, Copy)]
enum End<'a> {
    Never,
    Process(u64),
    Search(&'a Search<'a>),
}

struct Search<'a> {
    started: u64,
    stop: &'a (dyn Fn() -> bool + Sync),
    stopped: AtomicBool,
}

impl Limit<'_> {
    pub const NEVER: Self = Self(End::Never);
    /// Reached from the first: what is asked with it is answered from what is kept, or not at all.
    pub const PASSED: Self = Self(End::Process(u64::MAX));

    pub fn current() -> Self {
        Self(End::Process(CLEARED.load(Ordering::Acquire)))
    }

    pub fn reached(self) -> bool {
        let started = match self.0 {
            End::Never => return false,
            End::Process(started) => started,
            End::Search(s) => {
                if s.stopped.load(Ordering::Relaxed) {
                    return true;
                }
                if (s.stop)() {
                    s.stopped.store(true, Ordering::Relaxed);
                    return true;
                }
                s.started
            }
        };
        reached() || CLEARED.load(Ordering::Acquire) != started
    }
}

/// The current limit with a stop for just this search, shared with its parallel workers. A single
/// stop must stick through the last check that decides whether the answer can be kept.
pub fn until<R>(stop: &(dyn Fn() -> bool + Sync), search: impl FnOnce(Limit) -> R) -> R {
    let local = Search { started: CLEARED.load(Ordering::Acquire), stop, stopped: AtomicBool::new(false) };
    search(Limit(End::Search(&local)))
}

/// Whether the process answers one question at a time, so what one may take is its own to say (`within_seconds`).
static ALONE: AtomicBool = AtomicBool::new(false);

/// Told by a process that answers one question at a time, as the command does.
pub fn alone() {
    ALONE.store(true, Ordering::Relaxed);
}

pub fn at(at: f64) {
    AT.store(at.to_bits(), Ordering::Relaxed);
}

/// Seconds remaining before the active deadline, or `None` if no deadline is set.
pub fn remaining() -> Option<f64> {
    if PASSED.load(Ordering::Acquire) {
        return Some(0.0);
    }
    let at = f64::from_bits(AT.load(Ordering::Relaxed));
    if !(at > 0.0) {
        return None;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    Some((at - now).max(0.0))
}

/// The deadline passed now: what a process does to the searches still in flight when it exits,
/// for one that answers one call after another (`ink mcp`'s worker) before it starts the next.
pub fn now() {
    NOW.store(true, Ordering::Release);
    AT.store(1.0f64.to_bits(), Ordering::Relaxed);
    PASSED.store(true, Ordering::Release);
}

/// `now`, told by whoever runs the command. (Only atomics: a signal's handler may call it.)
pub fn tell() {
    TOLD.store(true, Ordering::Release);
    now();
}

/// What stopped it, where something did: "the call's time limit (timeout_s) passed".
pub fn why() -> &'static str {
    if TOLD.load(Ordering::Acquire) { "it was told to stop (Ctrl-C or SIGTERM)" } else { "the call's time limit (timeout_s) passed" }
}

/// No deadline, none passed: where a process that answers one call after another starts each.
/// A search of an earlier call still in flight sees its scope ended (`Limit::reached`).
pub fn reset() {
    NOW.store(false, Ordering::Relaxed);
    TOLD.store(false, Ordering::Relaxed);
    AT.store(0, Ordering::Relaxed);
    PASSED.store(false, Ordering::Release);
    CLEARED.fetch_add(1, Ordering::Release);
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stopped;

pub fn reached() -> bool {
    if PASSED.load(Ordering::Acquire) {
        return true;
    }
    let at = f64::from_bits(AT.load(Ordering::Relaxed));
    let passed = at > 0.0 && std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).is_ok_and(|d| d.as_secs_f64() >= at);
    if passed {
        PASSED.store(true, Ordering::Relaxed);
    }
    passed
}

fn seconds_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// How many are asked beside each other under one limit ([`beside`]).
static BESIDE: AtomicUsize = AtomicUsize::new(0);

/// `f`, that asks several questions beside each other: there is one limit in the process, so what each would take a share of
/// is all of theirs, and meanwhile none does.
pub fn beside<T>(f: impl FnOnce() -> T) -> T {
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            BESIDE.fetch_sub(1, Ordering::Relaxed);
        }
    }
    BESIDE.fetch_add(1, Ordering::Relaxed);
    let _done = Done;
    f()
}

/// `f` with this share of the time left, where there is a limit, and whether that is what stopped it.
pub fn within<T>(share: f64, f: impl FnOnce() -> T) -> (T, bool) {
    let limit = f64::from_bits(AT.load(Ordering::Relaxed));
    if !(limit > 0.0) || BESIDE.load(Ordering::Relaxed) > 0 || reached() {
        return (f(), false);
    }
    before(seconds_now() + share * (limit - seconds_now()).max(0.0), limit, f)
}

/// [`within`], and stopped after `seconds` though there be no limit: where the process answers nothing else meanwhile
/// (`alone`), as the limit is all of its.
pub fn within_seconds<T>(share: f64, seconds: f64, f: impl FnOnce() -> T) -> (T, bool) {
    let limit = f64::from_bits(AT.load(Ordering::Relaxed));
    if reached() || BESIDE.load(Ordering::Relaxed) > 0 || !(limit > 0.0 || ALONE.load(Ordering::Relaxed)) {
        return (f(), false);
    }
    let left = if limit > 0.0 { share * (limit - seconds_now()).max(0.0) } else { f64::INFINITY };
    before(seconds_now() + left.min(seconds), limit, f)
}

/// `f` stopped at `at`, before `limit` (0: none).
fn before<T>(at: f64, limit: f64, f: impl FnOnce() -> T) -> (T, bool) {
    AT.store(at.to_bits(), Ordering::Relaxed);
    let out = f();
    if NOW.load(Ordering::Acquire) {
        return (out, false);
    }
    AT.store(limit.to_bits(), Ordering::Relaxed);
    let own = PASSED.load(Ordering::Relaxed) && !(limit > 0.0 && seconds_now() >= limit);
    if own {
        CLEARED.fetch_add(1, Ordering::Release);
        PASSED.store(false, Ordering::Release);
    }
    // Told to stop since that was read: the limit put back is not the stop's.
    if NOW.load(Ordering::Acquire) {
        now();
    }
    (out, own)
}
