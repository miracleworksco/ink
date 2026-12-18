//! Turns on a GPU: one thread's work at a time in a process, one process's at a time on a GPU.

use super::*;

/// Which thread's lattices a device runs: one thread's at a time, from
/// its first use of the device (building a lattice, writing to or
/// submitting on its queue) until the device has done all of it (`pass`,
/// at every full wait), then the next waiting thread's, in the order they
/// asked. A thread's own lattices (a refined flow's levels) share its turn.
/// Several threads' lattices with work on one queue at once are what
/// NVIDIA's driver 580 on a GB10 does not run: ink-lbm's tests, twenty at
/// once, lost the device (Xid 109, a context switch that timed out; Xid
/// 31, an MMU fault at address 0) or answered wrong (a turbulent inlet's
/// flux 96% off, a flow's means off its replay) in every run, Vulkan's
/// validation (threads, synchronization) reporting nothing before; with
/// one thread's work on the queue at a time, rarely. What runs is
/// unchanged, only when.
///
/// A GPU's turn is also the other processes': the thread with it holds a
/// lock on the GPU (`lock_file`: `across`) until it passes it, so two
/// processes' work is not on one GPU at once either (ink-lbm's tests, two
/// runs at once, take turns as twenty threads of one run do). On a GB10
/// (driver 580, 2026-12-17) two runs of ink-lbm's tests at once passed 8
/// in 8, and nothing in the kernel's log.
///
/// A thread told not to wait (`wait_for_turns`: a flow with a time limit)
/// takes another process's turn only where it is free, and else goes on
/// without it, beside that process's work, and its solve warns of it
/// (`beside`): its time is not another process's to spend. On a GB10 an
/// `ink flow` with a time limit so run beside another process's flow gave
/// the answer it gives alone, to the bit, 31 times in 31, with no Xid in
/// the kernel's log (2026-12-17). Waiting, an
/// `ink flow` beside a refined flow that had an RTX 3080 2 s at a time
/// (each of its waits, and of its answer's reads, behind one of those)
/// ended 0.3 to 13 s past an 8 s limit, 6 times in 6, and not at all
/// beside one stopped (SIGSTOP) with the turn. Waiting to a time, short
/// of its limit, by trying the lock again every 1 to 20 ms, it had no
/// turn in 30 s (the other took the next within the 20 ms), and the wait
/// was time its least work then lacked: on a Radeon it ended 4.2 s past
/// a 20 s limit that it keeps beside the other's work, by 1.5 s. A
/// process's own threads' turns are waited for whatever the limit: a
/// thread with one passes it.
#[derive(Default)]
pub struct Turn {
    pub(super) state: std::sync::Mutex<(Option<std::thread::ThreadId>, std::collections::VecDeque<std::thread::ThreadId>)>,
    pub(super) passed: std::sync::Condvar,
    /// The GPU's lock (`lock_file`), held by the thread with the turn; none
    /// for a CPU adapter (lavapipe's processes share only the CPUs) or
    /// where there is nothing to open.
    pub(super) across: Option<std::fs::File>,
}

impl Turn {
    /// An adapter's turn.
    pub(super) fn of(info: &wgpu::AdapterInfo) -> Turn {
        let across = (info.device_type != wgpu::DeviceType::Cpu).then(|| lock_file(&info.device_pci_bus_id, &gpu_key(info))).flatten();
        Turn { across, ..Turn::default() }
    }

    /// Waits for this thread's turn (at once if it has it, or no one does),
    /// then for the other processes' (`across`), outside the state's lock,
    /// if the thread waits for those (`lock`).
    pub(super) fn take(&self) {
        let me = std::thread::current().id();
        {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if s.0 == Some(me) {
                return;
            }
            if s.0.is_none() && s.1.is_empty() {
                s.0 = Some(me);
            } else {
                s.1.push_back(me);
                while s.0 != Some(me) {
                    s = self.passed.wait(s).unwrap_or_else(|e| e.into_inner());
                }
            }
        }
        if let Some(f) = &self.across
            && !lock(f, WAIT.get())
        {
            BESIDE.set(true);
        }
    }

    /// Passes the turn to the thread that has waited longest, if this
    /// thread has it: called with none of its work left on the device.
    /// The GPU is unlocked first (nothing to undo where the thread went on
    /// without its lock), so a thread of this process waits its turn across
    /// as another process's does.
    pub(super) fn pass(&self) {
        let me = std::thread::current().id();
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.0 == Some(me) {
            if let Some(f) = &self.across {
                let _ = f.unlock();
            }
            s.0 = s.1.pop_front();
            self.passed.notify_all();
        }
    }

    /// Whether this thread has the turn.
    pub(super) fn mine(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).0 == Some(std::thread::current().id())
    }

    /// Passes the turn on, if this thread has it, once the device has done
    /// all it was given (a lost device's poll fails at once).
    pub(super) fn release(&self, device: &wgpu::Device) {
        if self.mine() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| device.poll(wgpu::PollType::wait_indefinitely())));
            self.pass();
        }
    }
}

/// A GPU's name for its lock file, where it has no directory to lock
/// (`lock_file`): its vendor, device and PCI address (two cards of one
/// model are two GPUs), else its name.
fn gpu_key(info: &wgpu::AdapterInfo) -> String {
    let at = if info.device_pci_bus_id.is_empty() { &info.name } else { &info.device_pci_bus_id };
    let at: String = at.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    format!("{:04x}-{:04x}-{at}", info.vendor, info.device)
}

/// What a GPU's turn across processes locks, opened: the same thing for
/// every process on the machine, whatever its TMPDIR (ink-ext's
/// tests/cli gives each `ink` its own: with the lock a file in the
/// temporary directory, none of them took turns).
///
/// On Linux, the directory the kernel keeps for the GPU at PCI address
/// `bus` (/sys/bus/pci/devices/0000:01:00.0; an RTX 3080's and a Radeon's
/// lock so): any user may open it to read and lock it, two cards of one
/// model are two, and there is no file to make, to be another's, or to be
/// cleaned away under a process that has it open.
///
/// A GPU with no PCI address (Metal's, a virtual one), or no such
/// directory: the file /tmp/ink-flow-gpu-`key`.lock, opened as it is if it
/// is there (one another user made can be locked, not opened to write),
/// else made; never through a symbolic link, nor waiting on a pipe put
/// there, and only a regular file. (What cleans /tmp can remove it
/// between turns, systemd-tmpfiles at ten days old: the next process
/// then makes a second.) None where there is neither (Windows).
pub(super) fn lock_file(bus: &str, key: &str) -> Option<std::fs::File> {
    #[cfg(target_os = "linux")]
    if !bus.is_empty()
        && bus.chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        && let Ok(dir) = std::fs::File::open(std::path::Path::new("/sys/bus/pci/devices").join(bus))
    {
        return Some(dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let _ = bus;
        let path = std::path::Path::new("/tmp").join(format!("ink-flow-gpu-{key}.lock"));
        let mut how = std::fs::OpenOptions::new();
        how.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let f = how.clone().read(true).open(&path).or_else(|_| how.write(true).create(true).truncate(false).open(&path)).ok()?;
        f.metadata().is_ok_and(|m| m.is_file()).then_some(f)
    }
    #[cfg(not(unix))]
    {
        let _ = (bus, key);
        None
    }
}

/// How long a non-blocking (`wait_for_turns(false)`) caller retries `try_lock`
/// before running beside another process's GPU work: short enough never to
/// blow a time limit (50 ms) while letting brief GPU bursts finish cleanly
/// without concurrent queue collisions.
pub(super) const NO_WAIT_GRACE: std::time::Duration = std::time::Duration::from_millis(50);

/// Locks `f` (a GPU: `lock_file`), waiting for the process that has it to
/// pass it if `wait`, a signal's interruption waited through (a wait a
/// signal ended was taken as the lock, and ran beside the process that
/// had it). When `!wait`, retries `try_lock` briefly (`NO_WAIT_GRACE`) so a
/// short turn finishes without colliding, then returns `false` rather than
/// blocking past a caller's time limit. Whether it is locked; a lock that
/// fails otherwise (a file system without them) is no turn to wait for, as had.
pub(super) fn lock(f: &std::fs::File, wait: bool) -> bool {
    use std::io::ErrorKind::Interrupted;
    let deadline = (!wait).then(|| std::time::Instant::now() + NO_WAIT_GRACE);
    loop {
        match if wait { f.lock().map_err(std::fs::TryLockError::Error) } else { f.try_lock() } {
            Err(std::fs::TryLockError::WouldBlock) => {
                if deadline.is_none_or(|d| std::time::Instant::now() >= d) {
                    return false;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(std::fs::TryLockError::Error(e)) if e.kind() == Interrupted => {}
            _ => return true,
        }
    }
}

thread_local! {
    /// Whether this thread waits for another process's turn (`wait_for_turns`).
    static WAIT: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// This thread went on without another process's turn (`beside`).
    static BESIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this thread waits for another process's turn on a GPU (it does
/// unless told not to: `Turn`), and whether it did before: a run with a
/// time limit says it does not, and puts back what it was.
pub fn wait_for_turns(wait: bool) -> bool {
    WAIT.replace(wait)
}

/// Whether this thread went on without another process's turn since this
/// was last asked (`Turn`).
pub(crate) fn beside() -> bool {
    BESIDE.replace(false)
}

/// The turn `Gpu::new` takes, released if no lattice comes of it (a
/// refusal or a panic after the take): else its thread kept it, and every
/// other thread's lattice on the device waited for it forever.
pub(super) struct Building {
    pub(super) turn: Option<Arc<Turn>>,
    pub(super) device: wgpu::Device,
}

impl Building {
    /// The lattice is built: its own drop releases the turn from here.
    pub(super) fn built(mut self) {
        self.turn = None;
    }
}

impl Drop for Building {
    fn drop(&mut self) {
        if let Some(t) = &self.turn {
            t.release(&self.device);
        }
    }
}

/// Whether a device is lost, and its adapter's name.
#[derive(Clone)]
pub(super) struct Lost(pub(super) std::sync::Arc<std::sync::Mutex<Option<String>>>, pub(super) String);

impl Lost {
    /// Marks it lost, recording why the first time (`losses`): told by
    /// wgpu's lost callback, or by a poll or a read-back that failed (which
    /// can come first).
    pub(super) fn lose(&self, why: &str) {
        let mut w = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if w.is_none() {
            let why = format!("{}: {why}", self.1);
            LOSSES.lock().unwrap_or_else(|e| e.into_inner()).push(why.clone());
            *w = Some(why);
        }
    }

    /// Why it was lost, if it was.
    fn why(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(super) fn is(&self) -> bool {
        self.why().is_some()
    }
}

/// Whether this thread has, or waits for, an open device's turn.
#[cfg(test)]
pub(crate) fn in_a_turn() -> bool {
    let me = std::thread::current().id();
    OPEN.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|o| {
        let s = o.4.state.lock().unwrap_or_else(|e| e.into_inner());
        s.0 == Some(me) || s.1.contains(&me)
    })
}

#[cfg(test)]
thread_local! {
    /// Reads on this thread (`Gpu::read`).
    pub(crate) static READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
thread_local! {
    /// `Gpu::new` on this thread refuses its lattice once it has the turn,
    /// as too little memory or kernels that do not build do.
    pub(crate) static REFUSE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    /// The devices the solve running on this thread has opened (`solving`).
    pub(super) static SOLVING: std::cell::RefCell<Option<Vec<Lost>>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` as a solve on this thread, and why a device it opened was lost,
/// if one was: a loss is the solve's only where it used that device.
pub(crate) fn solving<T>(f: impl FnOnce() -> T) -> (T, Option<String>) {
    let outer = SOLVING.with(|s| s.replace(Some(vec![])));
    let r = f();
    let mine = SOLVING.with(|s| s.replace(outer)).unwrap_or_default();
    (r, mine.iter().find_map(Lost::why))
}
