//! The processes calls run: the table of those running, killing one and its group, and ending the
//! server with none left behind.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Each call in flight by its request id: `None` until its process starts (or for a call answered
/// in this process). Cancelling a call or ending the server takes this lock, so neither misses one.
pub type Running = Arc<Mutex<HashMap<String, Option<Child>>>>;

/// A new file name in the server's own directory.
pub fn file(dir: &Path, ext: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    dir.join(format!("{}.{ext}", N.fetch_add(1, Ordering::Relaxed)))
}

/// Kills a child and reaps it. On Unix a plugin runs in its own process group, which goes
/// first, so nothing it started (`tsci` under `bun`) outlives it.
pub fn kill(c: &mut Child) {
    #[cfg(unix)]
    if let Ok(pid) = libc::pid_t::try_from(c.id()) {
        // SAFETY: only sends a signal. While the child is unreaped no other group can have its
        // pid as id, so this reaches its own group or, when it leads none, no process.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    let _ = c.kill();
    let _ = c.wait();
}

pub fn end(running: &Running, dir: &Path, code: i32) -> ! {
    let mut r = running.lock().unwrap();
    for mut c in r.drain().filter_map(|(_, c)| c) {
        kill(&mut c);
    }
    let _ = std::fs::remove_dir_all(dir);
    std::process::exit(code)
}

#[cfg(unix)]
/// Blocks SIGTERM/SIGINT before other threads start and takes them on a sigwait thread:
/// a handler could not clean up. Children inherit the mask, so `unblocked` clears it.
pub fn end_on_signal(running: Running, dir: PathBuf) {
    // SAFETY: the set is initialized by sigemptyset before use; the calls
    // only read it and write `sig`.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGTERM);
        libc::sigaddset(&mut set, libc::SIGINT);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        std::thread::spawn(move || {
            let mut sig = 0;
            if libc::sigwait(&set, &mut sig) == 0 {
                end(&running, &dir, 128 + sig);
            }
        });
    }
}

#[cfg(not(unix))]
pub fn end_on_signal(_: Running, _: PathBuf) {}

#[cfg(unix)]
pub fn unblocked(cmd: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: runs between fork and exec, where sigemptyset and sigprocmask
    // may be called (they are async-signal-safe).
    unsafe {
        cmd.pre_exec(|| {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            Ok(())
        })
    }
}

#[cfg(not(unix))]
pub fn unblocked(cmd: &mut Command) -> &mut Command {
    cmd
}
