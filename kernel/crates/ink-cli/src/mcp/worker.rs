//! `ink mcp`'s worker: one `ink` process that answers the server's file commands one after
//! another, so a model asked about again starts from where its last load stood (ink-lang's warm
//! copies, `ink_lang::warm`) rather than from the start in a new process (a 1,247-file assembly: 1.2 s a
//! load from the start, 75 ms from its copy).
//!
//! A call it answers is the call a process of its own answers: the same command line, answered
//! by the same code (`crate::answered`), with the call's time limit and progress file in place
//! of the environment's (each call starts with no deadline passed and no counts of its own), on
//! a thread like `ink`'s own. It reads calls on a copy of its input, its own input being empty
//! as a new process's is (`--x -` reads nothing). After each answer it writes a mark on its
//! output and on its error output, a nonce the call names: what came before the mark is the
//! call's. Its process is the call's while the call runs, in the server's table of those running
//! (`Running`): cancelling the call or ending the server kills it, as it kills a call's own
//! process; the next call starts another worker. One worker at most: a call that comes while it
//! answers another runs in a process of its own. A worker that dies is a call's process dying
//! (a crash, the same exit and error output). A worker that may carry something of a call into
//! the next ends after its answer, as a call's own process would: a search still in flight a
//! moment after its stop (`settled`: it would run on beside the next call, and could pass its
//! stop on), or a panic caught (a lock it held stays poisoned). So does one grown past `MOST_BYTES` (where
//! its memory cannot be read, after `MOST_CALLS`), and one idle for `IDLE`.
//! `INK_MCP_COLD` set: every call in a process of its own.

use std::io::{BufRead, Read, Write};
use std::process::{Child, ChildStdin, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};

/// The worker's command: `ink mcp-worker` (not a command a user asks for).
pub const WORKER: &str = "mcp-worker";

/// A worker holding more after a call is ended: its kept copies are bounded (`ink_lang::warm`),
/// what a call's work left in the allocator is not.
const MOST_BYTES: u64 = 4 << 30;
const MOST_CALLS: u32 = 32;
const SETTLE: std::time::Duration = std::time::Duration::from_secs(1);
const IDLE: std::time::Duration = std::time::Duration::from_secs(600);

const MARK: &str = "\u{1e}ink-mcp-worker ";

/// A panic caught in this process (`serve`).
static PANICKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The worker's loop: a call a line (the path of a file holding `{"argv", "nonce", "progress",
/// "deadline"}`, removed as it is read), until its input ends or a call leaves it unfit for the next.
pub fn serve() -> i32 {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(calls) = calls() else {
        eprintln!("ink {WORKER}: cannot take its input");
        return 1;
    };
    // Said as a process says it (the default hook), and remembered.
    let said = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        PANICKED.store(true, Relaxed);
        said(info);
    }));
    for line in std::io::BufReader::new(calls).lines() {
        let Ok(path) = line else { break };
        let call = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
        let _ = std::fs::remove_file(&path);
        let Some(call) = call else { break };
        let (Some(argv), Some(nonce)) = (call["argv"].as_array(), call["nonce"].as_str()) else { break };
        let argv: Vec<String> = argv.iter().filter_map(|a| a.as_str().map(str::to_string)).collect();
        fresh(call["deadline"].as_f64().unwrap_or(0.0), call["progress"].as_str().map(std::path::Path::new));
        let (text, code) = crate::answered(&crate::Args::parse(&argv), std::time::Instant::now());
        ink::progress::to(None);
        let end = PANICKED.swap(false, Relaxed) || !settled();
        let mut out = std::io::stdout().lock();
        let kept = if end { "end" } else { "kept" };
        if out.write_all(text.as_bytes()).and_then(|()| writeln!(out, "{MARK}{nonce} {code} {kept}")).and_then(|()| out.flush()).is_err() {
            return 1;
        }
        drop(out);
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{MARK}{nonce}").and_then(|()| err.flush());
        if end {
            break;
        }
    }
    0
}

/// The searches a call left in flight stopped, as its own process's end stops them, and whether
/// they ended within `SETTLE` (a search reads the stop between pieces of its work).
fn settled() -> bool {
    ink::stop::now();
    let t = std::time::Instant::now();
    while ink::runners::busy() {
        if t.elapsed() > SETTLE {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    true
}

/// What a new process starts a call with: no deadline but the call's, none passed, its own
/// progress file, and counts a call reports from 0.
fn fresh(deadline: f64, progress: Option<&std::path::Path>) {
    use std::sync::atomic::Ordering::Relaxed;
    ink::lang::command::set_call_limit(deadline);
    ink::stop::reset();
    ink::progress::to(progress);
    for c in [&ink::seen::HITS, &ink::seen::MADE, &ink::cache::HITS, &ink::cache::MISSES, &crate::REPORTED] {
        c.store(0, Relaxed);
    }
}

/// The worker's input, its calls, apart from what its commands read as input: /dev/null, as a
/// call's own process has (`Stdio::null`).
#[cfg(unix)]
fn calls() -> Option<std::fs::File> {
    use std::os::fd::FromRawFd;
    // SAFETY: fds 0 and the copy are this process's own; nothing else is running yet.
    unsafe {
        let copy = libc::fcntl(0, libc::F_DUPFD_CLOEXEC, 3);
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC);
        if copy < 0 || null < 0 || libc::dup2(null, 0) < 0 {
            return None;
        }
        libc::close(null);
        Some(std::fs::File::from_raw_fd(copy))
    }
}

#[cfg(not(unix))]
fn calls() -> Option<std::fs::File> {
    None
}

/// What a worker wrote on one of its outputs, as it came; `true` once it ended.
type Taken = Arc<Mutex<(Vec<u8>, bool)>>;

pub struct Worker {
    child: Option<Child>,
    input: ChildStdin,
    out: Taken,
    err: Taken,
    /// Times it has written on either output (or ended one), so a call's wait ends as its marks come.
    heard: Arc<(Mutex<u64>, std::sync::Condvar)>,
    /// Calls it has answered.
    calls: u32,
}

struct Pool {
    /// The worker between calls, and since when.
    idle: Option<(Worker, std::time::Instant)>,
    busy: bool,
}

static POOL: Mutex<Pool> = Mutex::new(Pool { idle: None, busy: false });

fn pool() -> std::sync::MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(|e| e.into_inner())
}

/// The worker for a call of `cmd`, started if there is none; `None` for a call in a process of
/// its own (the worker is answering another, the command is not one it answers, or it cannot start).
pub fn lease(cmd: &str) -> Option<Lease> {
    if !cfg!(unix) || std::env::var_os("INK_MCP_COLD").is_some() || crate::NO_FILE.contains(&cmd) {
        return None;
    }
    let mut p = pool();
    if p.busy {
        return None;
    }
    let idle = p.idle.take().and_then(|(mut w, _)| {
        let c = w.child.as_mut()?;
        if matches!(c.try_wait(), Ok(None)) {
            return Some(w);
        }
        super::process::kill(c);
        None
    });
    let w = match idle {
        Some(w) => w,
        None => start()?,
    };
    w.out.lock().unwrap().0.clear();
    w.err.lock().unwrap().0.clear();
    p.busy = true;
    Some(Lease { worker: Some(w) })
}

fn start() -> Option<Worker> {
    let exe = std::env::current_exe().ok()?;
    let mut cmd = std::process::Command::new(exe);
    let mut child = super::process::unblocked(&mut cmd)
        .arg(WORKER)
        .env_remove("INK_PROGRESS")
        .env_remove("INK_DEADLINE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let input = child.stdin.take()?;
    let heard: Arc<(Mutex<u64>, std::sync::Condvar)> = Arc::default();
    let taken = |mut r: Box<dyn Read + Send>| {
        let t: Taken = Arc::default();
        let (into, told) = (t.clone(), heard.clone());
        let tell = move || {
            *told.0.lock().unwrap() += 1;
            told.1.notify_all();
        };
        std::thread::spawn(move || {
            let mut b = [0u8; 1 << 16];
            loop {
                match r.read(&mut b) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => into.lock().unwrap().0.extend_from_slice(&b[..n]),
                }
                tell();
            }
            into.lock().unwrap().1 = true;
            tell();
        });
        t
    };
    let out = taken(Box::new(child.stdout.take()?));
    let err = taken(Box::new(child.stderr.take()?));
    Some(Worker { child: Some(child), input, out, err, heard, calls: 0 })
}

/// The worker, a call's while it runs: dropped without `keep`, the worker is gone and the next
/// call starts another.
pub struct Lease {
    worker: Option<Worker>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        // Handed back (`idle`), the worker may be another call's by now.
        let Some(mut w) = self.worker.take() else { return };
        let mut p = pool();
        p.busy = false;
        if let Some(c) = w.child.as_mut() {
            super::process::kill(c);
        }
    }
}

/// How a call the worker took ended.
pub enum Ended {
    /// It answered, with this exit code; `true`: the worker ends after it.
    Answered(i32, bool),
    /// The worker died.
    Died(ExitStatus),
}

impl Lease {
    /// Hands the worker the call, written to `at` (a line naming it never fills the pipe the worker
    /// reads, empty between calls, so this never waits on it); its process is then `child`'s to
    /// put in the table of those running. `None`: the worker could not take it (the lease ends).
    pub fn send(&mut self, argv: &[String], at: &std::path::Path, progress: &std::path::Path, deadline: f64, nonce: &str) -> Option<Child> {
        let w = self.worker.as_mut()?;
        let call = serde_json::json!({"argv": argv, "nonce": nonce, "progress": progress.to_string_lossy(), "deadline": deadline});
        std::fs::write(at, call.to_string()).ok()?;
        if w.input.write_all(format!("{}\n", at.to_string_lossy()).as_bytes()).and_then(|()| w.input.flush()).is_err() {
            let _ = std::fs::remove_file(at);
            return None;
        }
        w.child.take()
    }

    /// How many times the worker has written so far (`wait`).
    pub fn heard(&self) -> u64 {
        self.worker.as_ref().map_or(0, |w| *w.heard.0.lock().unwrap())
    }

    /// Waits until the worker writes again after `since` (`heard`), or `most`.
    pub fn wait(&self, since: u64, most: std::time::Duration) {
        let Some(w) = self.worker.as_ref() else { return std::thread::sleep(most) };
        let n = w.heard.0.lock().unwrap();
        drop(w.heard.1.wait_timeout_while(n, most, |n| *n == since));
    }

    /// Waits a moment for a worker that has exited to have written the last of its outputs.
    pub fn settle(&self) {
        let Some(w) = self.worker.as_ref() else { return };
        let t = std::time::Instant::now();
        while !(w.out.lock().unwrap().1 && w.err.lock().unwrap().1) && t.elapsed() < std::time::Duration::from_secs(2) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// The call's exit code once the worker has written its marks on both outputs, and whether it ends after it.
    pub fn answered(&self, nonce: &str) -> Option<(i32, bool)> {
        let w = self.worker.as_ref()?;
        let err_mark = format!("{MARK}{nonce}\n");
        find(&w.err.lock().unwrap().0, err_mark.as_bytes())?;
        let out = w.out.lock().unwrap();
        let at = find(&out.0, format!("{MARK}{nonce} ").as_bytes())?;
        let rest = &out.0[at + MARK.len() + nonce.len() + 1..];
        let line = std::str::from_utf8(&rest[..rest.iter().position(|&b| b == b'\n')?]).ok()?;
        let (code, kept) = line.split_once(' ')?;
        Some((code.parse().ok()?, kept != "kept"))
    }

    /// What the call wrote on its output and error output: up to its marks if it answered, else
    /// all the dead worker wrote (`settle` first).
    pub fn written(&self, nonce: &str) -> (String, String) {
        let Some(w) = self.worker.as_ref() else { return Default::default() };
        let upto = |t: &Taken, mark: &str| {
            let b = t.lock().unwrap();
            let end = find(&b.0, mark.as_bytes()).unwrap_or(b.0.len());
            String::from_utf8_lossy(&b.0[..end]).into_owned()
        };
        (upto(&w.out, &format!("{MARK}{nonce} ")), upto(&w.err, &format!("{MARK}{nonce}\n")))
    }

    /// The worker back as it was, its call never sent (the call was cancelled first).
    pub fn release(mut self) {
        if let Some(w) = self.worker.take() {
            idle(w);
        }
    }

    /// The worker back, `child` its process, for the next call: unless it ends after this one
    /// (`end`), or has grown past `MOST_BYTES` (where that cannot be read, `MOST_CALLS` calls).
    pub fn keep(mut self, child: Child, end: bool) {
        let Some(mut w) = self.worker.take() else { return };
        w.child = Some(child);
        w.calls += 1;
        let grown = match resident(w.child.as_ref().map_or(0, Child::id)) {
            Some(b) => b > MOST_BYTES,
            None => w.calls >= MOST_CALLS,
        };
        match end || grown {
            true => self.worker = Some(w),
            false => idle(w),
        }
    }
}

/// `w` the idle worker; one idle for `IDLE` is ended, its memory back.
fn idle(w: Worker) {
    static ENDING: std::sync::Once = std::sync::Once::new();
    let mut p = pool();
    p.busy = false;
    p.idle = Some((w, std::time::Instant::now()));
    drop(p);
    ENDING.call_once(|| {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(IDLE / 10);
                let mut p = pool();
                if p.idle.as_ref().is_some_and(|(_, since)| since.elapsed() >= IDLE)
                    && let Some((mut w, _)) = p.idle.take()
                    && let Some(c) = w.child.as_mut()
                {
                    super::process::kill(c);
                }
            }
        });
    });
}

/// The exit a call's own process makes answering with `code` (`std::process::exit`).
pub fn exited(code: i32) -> ExitStatus {
    #[cfg(unix)]
    return std::os::unix::process::ExitStatusExt::from_raw((code & 0xff) << 8);
    #[cfg(windows)]
    return std::os::windows::process::ExitStatusExt::from_raw(code as u32);
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// A process's resident memory, in bytes (Linux; elsewhere `None`).
fn resident(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kb: u64 = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb * 1024)
}

/// A nonce no call's output holds by chance.
pub fn nonce() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    format!("{:x}-{:x}-{:x}", std::process::id(), now, N.fetch_add(1, Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once it is handed back, the worker is another call's to take before the lease that had it is dropped.
    #[test]
    fn a_lease_that_handed_its_worker_back_leaves_the_next_call_busy() {
        pool().busy = true;
        drop(Lease { worker: None });
        assert!(std::mem::take(&mut pool().busy), "the drop freed the worker another call has");
    }
}
