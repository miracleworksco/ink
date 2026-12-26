//! While a long check runs as a command of its own: a line on stderr every so often that says how far it is, and an
//! answer with what it has when it is told to stop.
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Between two lines, and before the first: an answer that comes sooner says nothing but itself.
const EVERY: Duration = Duration::from_secs(10);

static STATE: Mutex<String> = Mutex::new(String::new());

/// What it is at now.
pub(crate) fn at(state: String) {
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = state;
}

/// From here on `cmd` says how far it is, and Ctrl-C or SIGTERM makes it answer with what it has. A second one ends it.
pub(crate) fn begin(cmd: &str) {
    stop_answers();
    at("reading the model and laying its wires".into());
    if one_stream() {
        return;
    }
    let (cmd, began) = (cmd.to_owned(), Instant::now());
    // It ends with the process.
    _ = std::thread::Builder::new().spawn(move || {
        loop {
            std::thread::sleep(EVERY);
            let state = STATE.lock().unwrap_or_else(|e| e.into_inner()).clone();
            eprintln!("ink {cmd}: {:.0} s, {state}", began.elapsed().as_secs_f64());
        }
    });
}

/// Do stdout and stderr go to one place that is no terminal? A line there would stand in the answer.
#[cfg(unix)]
fn one_stream() -> bool {
    use std::io::IsTerminal;
    let of = |fd: i32| {
        // SAFETY: fstat fills the zeroed struct it is given, or says that it did not.
        unsafe {
            let mut s: libc::stat = std::mem::zeroed();
            (libc::fstat(fd, &mut s) == 0).then_some((s.st_dev, s.st_ino))
        }
    };
    !std::io::stderr().is_terminal() && of(1) == of(2)
}

#[cfg(not(unix))]
fn one_stream() -> bool {
    use std::io::IsTerminal;
    !std::io::stderr().is_terminal()
}

#[cfg(unix)]
fn stop_answers() {
    extern "C" fn stop(_: libc::c_int) {
        ink::stop::tell();
    }
    // SAFETY: the handler only stores to atomics, and the struct is zeroed, then filled.
    unsafe {
        let mut act: libc::sigaction = std::mem::zeroed();
        act.sa_sigaction = stop as extern "C" fn(libc::c_int) as usize;
        act.sa_flags = libc::SA_RESETHAND | libc::SA_RESTART;
        libc::sigemptyset(&mut act.sa_mask);
        for sig in [libc::SIGINT, libc::SIGTERM] {
            libc::sigaction(sig, &act, std::ptr::null_mut());
        }
    }
}

#[cfg(not(unix))]
fn stop_answers() {}
