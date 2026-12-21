use super::{FocusState, HID_AXIS_SCALE, Shared, Status, is_spacemouse_ids};
use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

const O_NONBLOCK: i32 = 0o4000;
const O_CLOEXEC: i32 = 0o2000000;

const POLLIN: i16 = 0x0001;
const POLLERR: i16 = 0x0008;
const POLLHUP: i16 = 0x0010;
const POLLNVAL: i16 = 0x0020;

const EV_SYN: u16 = 0x00;
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const EV_ABS: u16 = 0x03;
const SYN_REPORT: u16 = 0x00;

/// `_IOW('E', 0x90, int)` — exclusively grabs a Linux evdev node so libinput/compositor ignores it.
const EVIOCGRAB: std::ffi::c_ulong = 0x4004_4590;
/// `_IOR('E', 0x40 + code, struct input_absinfo)` (24 bytes).
const EVIOCGABS_BASE: std::ffi::c_ulong = 0x8018_4540;

/// Linux drops `EV_REL` events with value 0; if no relative event arrives for an axis within this window, it returned to neutral.
const REL_IDLE_TIMEOUT: Duration = Duration::from_millis(60);
const ACTIVE_REL_POLL_MS: i32 = 15;
const IDLE_POLL_MS: i32 = 50;
const RESCAN_INTERVAL: Duration = Duration::from_secs(2);

#[repr(C)]
#[derive(Clone, Copy)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InputAbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct InputEvent {
    pub tv_sec: isize,
    pub tv_usec: isize,
    pub type_: u16,
    pub code: u16,
    pub value: i32,
}

unsafe extern "C" {
    fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    fn ioctl(fd: i32, request: std::ffi::c_ulong, ...) -> i32;
    fn pipe2(fds: *mut i32, flags: i32) -> i32;
    fn read(fd: i32, buf: *mut std::ffi::c_void, count: usize) -> isize;
    fn write(fd: i32, buf: *const std::ffi::c_void, count: usize) -> isize;
}

struct WakePipe {
    rx: OwnedFd,
    tx: Arc<OwnedFd>,
}

impl WakePipe {
    fn new() -> Option<Self> {
        let mut fds = [0i32; 2];
        // SAFETY: `fds` is a valid 2-element i32 array for `pipe2`.
        if unsafe { pipe2(fds.as_mut_ptr(), O_NONBLOCK | O_CLOEXEC) } != 0 {
            return None;
        }
        // SAFETY: `pipe2` returned 0, so both file descriptors are newly opened and owned by us.
        let rx = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let tx = Arc::new(unsafe { OwnedFd::from_raw_fd(fds[1]) });
        Some(Self { rx, tx })
    }

    fn notifier(&self) -> impl Fn() + Send + 'static {
        let tx = Arc::clone(&self.tx);
        move || {
            let byte = [1u8; 1];
            // SAFETY: `tx` is an open pipe write fd and `byte` is a valid 1-byte buffer.
            let _ = unsafe { write(tx.as_raw_fd(), byte.as_ptr().cast(), 1) };
        }
    }

    fn drain(&self) {
        let mut buf = [0u8; 64];
        loop {
            // SAFETY: `rx` is an open non-blocking pipe read fd and `buf` is valid for 64 bytes.
            let n = unsafe { read(self.rx.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
        }
    }

    fn raw_fd(&self) -> RawFd {
        self.rx.as_raw_fd()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LinuxDevice {
    Evdev { path: String },
    Joydev { path: String, buttons: Vec<u32> },
}

pub fn spawn(wake: impl Fn() + Send + 'static) -> Arc<Mutex<Shared>> {
    let shared = Arc::new(Mutex::new(Shared::default()));
    let focus = Arc::clone(&shared.lock().unwrap().focus);
    let weak = Arc::downgrade(&shared);
    std::thread::Builder::new().name("ink-spacemouse".into()).spawn(move || run_loop(weak, focus, wake)).expect("spawn spacemouse watcher thread");
    shared
}

fn run_loop(s: Weak<Mutex<Shared>>, focus: Arc<FocusState>, wake: impl Fn()) {
    let wake_pipe = WakePipe::new();
    if let Some(ref pipe) = wake_pipe {
        focus.set_waker(pipe.notifier());
    }

    while s.strong_count() > 0 {
        if !focus.get() {
            reset_shared(&s, &wake);
            wait_for_focus(&s, &focus, wake_pipe.as_ref());
            continue;
        }

        let Some(dev) = find_device() else {
            reset_shared(&s, &wake);
            sleep_interruptible(RESCAN_INTERVAL, &s, &focus, wake_pipe.as_ref());
            continue;
        };

        match dev {
            LinuxDevice::Evdev { path } => {
                if !read_evdev(&path, &s, &focus, wake_pipe.as_ref(), &wake) {
                    // Opening /dev/input/event* failed (e.g. EACCES): try joydev fallback if present.
                    if let Some((js_path, btns)) = find_joydev() {
                        read_joydev(&js_path, &btns, &s, &focus, wake_pipe.as_ref(), &wake);
                    }
                }
            }
            LinuxDevice::Joydev { path, buttons } => {
                read_joydev(&path, &buttons, &s, &focus, wake_pipe.as_ref(), &wake);
            }
        }

        reset_shared(&s, &wake);
        if focus.get() && s.strong_count() > 0 {
            sleep_interruptible(RESCAN_INTERVAL, &s, &focus, wake_pipe.as_ref());
        }
    }

    focus.clear_waker();
}

fn reset_shared(s: &Weak<Mutex<Shared>>, wake: &impl Fn()) {
    let Some(strong) = s.upgrade() else { return };
    let changed = {
        let mut sh = strong.lock().unwrap();
        let had = sh.axes != [0.0; 6] || !sh.pressed.is_empty() || sh.status != Status::default();
        sh.axes = [0.0; 6];
        sh.pressed.clear();
        sh.status = Status::default();
        had
    };
    if changed {
        wake();
    }
}

fn set_status(s: &Weak<Mutex<Shared>>, status: Status, wake: &impl Fn()) {
    let Some(strong) = s.upgrade() else { return };
    let changed = {
        let mut sh = strong.lock().unwrap();
        let diff = sh.status != status;
        sh.status = status;
        diff
    };
    if changed {
        wake();
    }
}

fn wait_for_focus(s: &Weak<Mutex<Shared>>, focus: &FocusState, wake_pipe: Option<&WakePipe>) {
    while s.strong_count() > 0 && !focus.get() {
        poll_wake_only(wake_pipe, IDLE_POLL_MS);
    }
}

/// Sleeps up to `total` while focused, waking at once on blur or when the viewer lets go.
fn sleep_interruptible(total: Duration, s: &Weak<Mutex<Shared>>, focus: &FocusState, wake_pipe: Option<&WakePipe>) {
    let deadline = Instant::now() + total;
    while s.strong_count() > 0 && focus.get() {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let rem_ms = (deadline - now).as_millis().min(IDLE_POLL_MS as u128) as i32;
        poll_wake_only(wake_pipe, rem_ms.max(1));
    }
}

fn poll_wake_only(wake_pipe: Option<&WakePipe>, timeout_ms: i32) {
    let Some(pipe) = wake_pipe else {
        std::thread::sleep(Duration::from_millis(timeout_ms.max(1) as u64));
        return;
    };
    let mut pfd = PollFd { fd: pipe.raw_fd(), events: POLLIN, revents: 0 };
    // SAFETY: `pfd` is a valid single-element PollFd array for the duration of `poll`.
    let r = unsafe { poll(&mut pfd, 1, timeout_ms) };
    if r > 0 && (pfd.revents & POLLIN) != 0 {
        pipe.drain();
    }
}

/// Checks whether a Linux sysfs `capabilities/abs` or `capabilities/rel` hex bitmask has rotational 6-DOF axes (`RX=3, RY=4, RZ=5`).
pub(crate) fn has_6dof_rotational_axes(caps: &str) -> bool {
    let low = caps.split_whitespace().last().and_then(|w| u64::from_str_radix(w, 16).ok()).unwrap_or(0);
    // Bits 3, 4, 5 correspond to RX, RY, RZ in both REL_* and ABS_* Linux input codes.
    (low & 0x38) != 0
}

fn parse_hex_u16(s: &str) -> Option<u16> {
    u16::from_str_radix(s.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok()
}

pub(crate) fn matches_evdev_sysfs(vendor: Option<&str>, product: Option<&str>, name: Option<&str>, abs_caps: Option<&str>, rel_caps: Option<&str>) -> bool {
    let has_6dof = abs_caps.is_some_and(has_6dof_rotational_axes) || rel_caps.is_some_and(has_6dof_rotational_axes);
    if !has_6dof {
        return false;
    }
    if let (Some(v), Some(p)) = (vendor.and_then(parse_hex_u16), product.and_then(parse_hex_u16)) {
        return is_spacemouse_ids(v, p, name);
    }
    name.is_some_and(|n| {
        let lower = n.to_ascii_lowercase();
        !lower.contains("cadmouse") && (lower.contains("3dconnexion") || lower.contains("spacemouse") || lower.contains("spacenavigator"))
    })
}

fn find_device() -> Option<LinuxDevice> {
    if let Some(path) = find_evdev() {
        return Some(LinuxDevice::Evdev { path });
    }
    find_joydev().map(|(path, buttons)| LinuxDevice::Joydev { path, buttons })
}

fn find_evdev() -> Option<String> {
    let mut events: Vec<String> = std::fs::read_dir("/sys/class/input").ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.starts_with("event")).collect();
    // Sort numerically by event number so event2 precedes event10.
    events.sort_by_key(|n| n.strip_prefix("event").and_then(|d| d.parse::<u32>().ok()).unwrap_or(u32::MAX));
    events.into_iter().find_map(|n| {
        let dev = format!("/sys/class/input/{n}/device");
        let name = std::fs::read_to_string(format!("{dev}/name")).ok();
        let vendor = std::fs::read_to_string(format!("{dev}/id/vendor")).ok();
        let product = std::fs::read_to_string(format!("{dev}/id/product")).ok();
        let abs_caps = std::fs::read_to_string(format!("{dev}/capabilities/abs")).ok();
        let rel_caps = std::fs::read_to_string(format!("{dev}/capabilities/rel")).ok();
        matches_evdev_sysfs(vendor.as_deref(), product.as_deref(), name.as_deref(), abs_caps.as_deref(), rel_caps.as_deref()).then(|| format!("/dev/input/{n}"))
    })
}

fn find_joydev() -> Option<(String, Vec<u32>)> {
    let mut js: Vec<String> = std::fs::read_dir("/sys/class/input").ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.starts_with("js")).collect();
    js.sort();
    js.into_iter().find_map(|n| {
        let dev = format!("/sys/class/input/{n}/device");
        let name = std::fs::read_to_string(format!("{dev}/name")).ok()?;
        let vendor = std::fs::read_to_string(format!("{dev}/id/vendor")).ok();
        let product = std::fs::read_to_string(format!("{dev}/id/product")).ok();
        let matched = match (vendor.as_deref().and_then(parse_hex_u16), product.as_deref().and_then(parse_hex_u16)) {
            (Some(v), Some(p)) => is_spacemouse_ids(v, p, Some(&name)),
            _ => !name.to_ascii_lowercase().contains("cadmouse") && name.contains("3Dconnexion"),
        };
        matched.then_some(())?;
        let key_caps = std::fs::read_to_string(format!("{dev}/capabilities/key")).ok()?;
        Some((format!("/dev/input/{n}"), buttons(&key_caps)))
    })
}

/// Linux's key bitmap is 64-bit words, highest first; joystick indices count from BTN_MISC (0x100), then the codes below; 3Dconnexion button n is code 0xff + n.
pub(crate) fn buttons(caps: &str) -> Vec<u32> {
    let words: Vec<u64> = caps.split_whitespace().rev().map(|w| u64::from_str_radix(w, 16).unwrap_or(0)).collect();
    let n = 64 * words.len();
    (0x100..n).chain(0..n.min(0x100)).filter(|&c| words[c / 64] >> (c % 64) & 1 == 1).map(|c| if c > 0xff { c as u32 - 0xff } else { 0 }).collect()
}

pub(crate) fn joydev_event(e: &[u8; 8], buttons: &[u32], sh: &mut Shared) -> bool {
    let v = i16::from_le_bytes([e[4], e[5]]);
    let (kind, i) = (e[6], e[7] as usize);
    match kind & 0x7f {
        1 if v == 1 && kind & 0x80 == 0 => sh.pressed.extend(buttons.get(i).filter(|&&b| b != 0)),
        2 if i < 6 => sh.axes[i] = (f64::from(v) / 32767.0).clamp(-1.0, 1.0),
        _ => return false,
    }
    true
}

/// Per-axis normalization range derived from `EVIOCGABS` (defaults to `[-350, 350]`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct AbsRange {
    pub center: f64,
    pub half_span: f64,
}

impl Default for AbsRange {
    fn default() -> Self {
        Self { center: 0.0, half_span: 350.0 }
    }
}

impl AbsRange {
    pub(crate) fn from_min_max(min: i32, max: i32) -> Self {
        if max > min {
            let min = f64::from(min);
            let max = f64::from(max);
            Self { center: 0.5 * (min + max), half_span: 0.5 * (max - min) }
        } else {
            Self::default()
        }
    }

    pub(crate) fn normalize(self, value: i32) -> f64 {
        ((f64::from(value) - self.center) / self.half_span).clamp(-1.0, 1.0)
    }
}

/// Stateful Linux evdev decoder handling `EV_ABS`, `EV_REL` (with Linux zero-drop recovery), `EV_KEY`, and `EV_SYN`.
pub(crate) struct EvdevState {
    pub axes: [f64; 6],
    abs_ranges: [AbsRange; 6],
    rel_pending: [f64; 6],
    rel_seen_mask: u8,
    rel_active: [bool; 6],
    rel_last_at: [Option<Instant>; 6],
    abs_dirty: bool,
}

impl EvdevState {
    pub(crate) fn new(abs_ranges: [AbsRange; 6]) -> Self {
        Self { axes: [0.0; 6], abs_ranges, rel_pending: [0.0; 6], rel_seen_mask: 0, rel_active: [false; 6], rel_last_at: [None; 6], abs_dirty: false }
    }

    pub(crate) fn any_rel_active(&self) -> bool {
        self.rel_active.iter().any(|&a| a)
    }

    /// Processes one `InputEvent`. Returns `true` when `axes` or `pressed_out` changed and should be published.
    pub(crate) fn push(&mut self, ev: InputEvent, now: Instant, pressed_out: &mut Vec<u32>) -> bool {
        match ev.type_ {
            EV_ABS if (ev.code as usize) < 6 => {
                let idx = ev.code as usize;
                let next = self.abs_ranges[idx].normalize(ev.value);
                if next != self.axes[idx] {
                    self.axes[idx] = next;
                    self.abs_dirty = true;
                }
                self.rel_active[idx] = false;
                self.rel_last_at[idx] = None;
                false
            }
            EV_REL if (ev.code as usize) < 6 => {
                let idx = ev.code as usize;
                self.rel_pending[idx] = (f64::from(ev.value) * HID_AXIS_SCALE).clamp(-1.0, 1.0);
                self.rel_seen_mask |= 1u8 << idx;
                self.rel_active[idx] = true;
                self.rel_last_at[idx] = Some(now);
                false
            }
            EV_KEY if ev.value == 1 && ev.code > 0xff => {
                pressed_out.push(u32::from(ev.code) - 0xff);
                true
            }
            EV_SYN if ev.code == SYN_REPORT => {
                let mut changed = self.abs_dirty;
                self.abs_dirty = false;
                let mask = self.rel_seen_mask;
                self.rel_seen_mask = 0;
                // Translation group (0..3) and rotation group (3..6) may arrive in separate SYN_REPORT packets
                // on wired split-report devices, so only clear omitted axes within a group that reported.
                for group in [0usize..3, 3usize..6] {
                    let group_bits: u8 = group.clone().fold(0, |acc, i| acc | (1u8 << i));
                    if (mask & group_bits) == 0 {
                        continue;
                    }
                    for i in group {
                        let next = if (mask & (1u8 << i)) != 0 {
                            self.rel_pending[i]
                        } else if self.rel_active[i] {
                            self.rel_active[i] = false;
                            self.rel_last_at[i] = None;
                            0.0
                        } else {
                            continue;
                        };
                        if next != self.axes[i] {
                            self.axes[i] = next;
                            changed = true;
                        }
                    }
                }
                changed
            }
            _ => false,
        }
    }

    /// Zeroes any `EV_REL` axis that has not received a kernel event within `REL_IDLE_TIMEOUT`.
    pub(crate) fn expire_idle_rel(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for i in 0..6 {
            if self.rel_active[i] && self.rel_last_at[i].is_some_and(|t| now.saturating_duration_since(t) >= REL_IDLE_TIMEOUT) {
                self.rel_active[i] = false;
                self.rel_last_at[i] = None;
                if self.axes[i] != 0.0 {
                    self.axes[i] = 0.0;
                    changed = true;
                }
            }
        }
        changed
    }
}

struct EvdevGrabGuard {
    fd: RawFd,
    grabbed: bool,
}

impl EvdevGrabGuard {
    fn acquire(fd: RawFd) -> Self {
        // SAFETY: `EVIOCGRAB` takes a non-zero integer value to grab the evdev device exclusively.
        let ok = unsafe { ioctl(fd, EVIOCGRAB, 1usize) } == 0;
        Self { fd, grabbed: ok }
    }
}

impl Drop for EvdevGrabGuard {
    fn drop(&mut self) {
        if self.grabbed {
            // SAFETY: `EVIOCGRAB` with 0 releases the exclusive grab before closing the fd.
            let _ = unsafe { ioctl(self.fd, EVIOCGRAB, 0usize) };
        }
    }
}

fn query_abs_ranges(fd: RawFd) -> [AbsRange; 6] {
    std::array::from_fn(|code| {
        let mut info = InputAbsInfo::default();
        // SAFETY: `EVIOCGABS(code)` writes a single `InputAbsInfo` struct for axis `code`.
        let r = unsafe { ioctl(fd, EVIOCGABS_BASE + code as std::ffi::c_ulong, &mut info as *mut InputAbsInfo) };
        if r == 0 { AbsRange::from_min_max(info.minimum, info.maximum) } else { AbsRange::default() }
    })
}

fn read_evdev(path: &str, s: &Weak<Mutex<Shared>>, focus: &FocusState, wake_pipe: Option<&WakePipe>, wake: &impl Fn()) -> bool {
    let Ok(mut file) = std::fs::OpenOptions::new().read(true).custom_flags(O_NONBLOCK | O_CLOEXEC).open(path) else {
        return false;
    };
    let ranges = query_abs_ranges(file.as_raw_fd());
    // Declared after `file`, so it drops first: the ungrab runs on our still-open fd, never on a
    // closed descriptor number another thread may already have reused.
    let grab = EvdevGrabGuard::acquire(file.as_raw_fd());
    set_status(s, Status { connected: true, grabbed: grab.grabbed }, wake);
    read_evdev_file(&mut file, ranges, s, focus, wake_pipe, wake);
    drop(grab);
    true
}

fn read_evdev_file(file: &mut std::fs::File, ranges: [AbsRange; 6], s: &Weak<Mutex<Shared>>, focus: &FocusState, wake_pipe: Option<&WakePipe>, wake: &impl Fn()) {
    const EV_SIZE: usize = std::mem::size_of::<InputEvent>();
    let mut state = EvdevState::new(ranges);
    let mut buf = [0u8; EV_SIZE * 64];
    let mut pressed = Vec::new();

    loop {
        if s.strong_count() == 0 || !focus.get() {
            return;
        }
        match file.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                let now = Instant::now();
                let mut changed = false;
                for chunk in buf[..n].as_chunks::<EV_SIZE>().0 {
                    // SAFETY: `chunk` has exact length `size_of::<InputEvent>()`; `read_unaligned` handles alignment.
                    let ev = unsafe { std::ptr::read_unaligned(chunk.as_ptr().cast::<InputEvent>()) };
                    changed |= state.push(ev, now, &mut pressed);
                }
                if changed || !pressed.is_empty() {
                    let Some(strong) = s.upgrade() else { return };
                    {
                        let mut sh = strong.lock().unwrap();
                        sh.axes = state.axes;
                        sh.pressed.append(&mut pressed);
                    }
                    wake();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if state.expire_idle_rel(Instant::now()) {
                    let Some(strong) = s.upgrade() else { return };
                    strong.lock().unwrap().axes = state.axes;
                    wake();
                }
                if s.strong_count() == 0 || !focus.get() {
                    return;
                }
                let timeout_ms = if state.any_rel_active() { ACTIVE_REL_POLL_MS } else { IDLE_POLL_MS };
                if !poll_device_and_wake(file.as_raw_fd(), wake_pipe, timeout_ms) {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

fn read_joydev(path: &str, buttons: &[u32], s: &Weak<Mutex<Shared>>, focus: &FocusState, wake_pipe: Option<&WakePipe>, wake: &impl Fn()) {
    let Ok(f) = std::fs::OpenOptions::new().read(true).custom_flags(O_NONBLOCK | O_CLOEXEC).open(path) else {
        return;
    };
    set_status(s, Status { connected: true, grabbed: false }, wake);
    read_joydev_file(f, buttons, s, focus, wake_pipe, wake);
}

fn read_joydev_file(mut f: std::fs::File, buttons: &[u32], s: &Weak<Mutex<Shared>>, focus: &FocusState, wake_pipe: Option<&WakePipe>, wake: &impl Fn()) {
    let mut buf = [0u8; 8 * 32];
    loop {
        if s.strong_count() == 0 || !focus.get() {
            return;
        }
        match f.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                let Some(strong) = s.upgrade() else { return };
                let mut said = false;
                {
                    let mut sh = strong.lock().unwrap();
                    for e in buf[..n].as_chunks::<8>().0 {
                        said |= joydev_event(e, buttons, &mut sh);
                    }
                }
                if said {
                    wake();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if s.strong_count() == 0 || !focus.get() {
                    return;
                }
                if !poll_device_and_wake(f.as_raw_fd(), wake_pipe, IDLE_POLL_MS) {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

fn poll_device_and_wake(dev_fd: RawFd, wake_pipe: Option<&WakePipe>, timeout_ms: i32) -> bool {
    let mut fds = [PollFd { fd: dev_fd, events: POLLIN, revents: 0 }, PollFd { fd: wake_pipe.map_or(-1, WakePipe::raw_fd), events: POLLIN, revents: 0 }];
    let nfds = if wake_pipe.is_some() { 2 } else { 1 };
    // SAFETY: `fds` has at least `nfds` valid `PollFd` entries for the duration of `poll`.
    let r = unsafe { poll(fds.as_mut_ptr(), nfds, timeout_ms) };
    if r < 0 {
        return std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted;
    }
    if nfds == 2
        && (fds[1].revents & POLLIN) != 0
        && let Some(pipe) = wake_pipe
    {
        pipe.drain();
    }
    (fds[0].revents & (POLLERR | POLLHUP | POLLNVAL)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};

    const F_GETFD: i32 = 1;
    unsafe extern "C" {
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    }

    #[test]
    fn buttons_of_the_pro_wireless() {
        assert_eq!(buttons("7c0f137 0 0 0 0"), [1, 2, 3, 5, 6, 9, 13, 14, 15, 16, 23, 24, 25, 26, 27]);
    }

    #[test]
    fn joystick_events_become_axes_and_presses() {
        let b = buttons("7c0f137 0 0 0 0");
        let mut sh = Shared::default();
        let ev = |v: i16, kind: u8, i: u8| {
            let v = v.to_le_bytes();
            [0, 0, 0, 0, v[0], v[1], kind, i]
        };
        assert!(joydev_event(&ev(32767, 2, 5), &b, &mut sh) && joydev_event(&ev(-16384, 2, 0), &b, &mut sh));
        assert_eq!(sh.axes[5], 1.0);
        assert!((sh.axes[0] + 0.5).abs() < 1e-4);
        assert!(joydev_event(&ev(1, 1, 1), &b, &mut sh));
        joydev_event(&ev(0, 1, 1), &b, &mut sh);
        joydev_event(&ev(1, 0x81, 2), &b, &mut sh);
        assert_eq!(sh.pressed, [2]);
        assert!(!joydev_event(&ev(100, 2, 7), &b, &mut sh));
    }

    #[test]
    fn evdev_sysfs_filter_requires_6dof_and_excludes_cadmouse_and_logitech_2d() {
        // SpaceMouse Pro Wireless: vendor 0x256f, 6-DOF abs axes (0x3f = X..RZ)
        assert!(matches_evdev_sysfs(Some("256f\n"), Some("c632\n"), Some("3Dconnexion SpaceMouse Pro Wireless\n"), Some("3f\n"), Some("0\n")));
        // Wired SpaceNavigator: vendor 0x046d, product 0xc626, 6-DOF rel axes (0x3f)
        assert!(matches_evdev_sysfs(Some("046d\n"), Some("c626\n"), Some("3Dconnexion SpaceNavigator\n"), None, Some("3f\n")));
        // 3Dconnexion CadMouse (only REL_X, REL_Y, REL_WHEEL = 0x103 -> no RX/RY/RZ bits 0x38)
        assert!(!matches_evdev_sysfs(Some("256f\n"), Some("c651\n"), Some("3Dconnexion CadMouse Wireless\n"), None, Some("103\n")));
        // Regular Logitech 2D mouse
        assert!(!matches_evdev_sysfs(Some("046d\n"), Some("c52b\n"), Some("Logitech USB Receiver\n"), None, Some("103\n")));
        // Regular Logitech mouse even if claiming abs axes
        assert!(!matches_evdev_sysfs(Some("046d\n"), Some("c092\n"), Some("Logitech G203\n"), Some("3f\n"), None));
    }

    #[test]
    fn evdev_abs_rel_syn_and_idle_timeout_behave_cleanly() {
        let ranges = [
            AbsRange::from_min_max(-350, 350),
            AbsRange::from_min_max(-500, 500),
            AbsRange::from_min_max(-350, 350),
            AbsRange::from_min_max(-350, 350),
            AbsRange::from_min_max(-350, 350),
            AbsRange::from_min_max(-350, 350),
        ];
        let mut st = EvdevState::new(ranges);
        let mut pressed = Vec::new();
        let t0 = Instant::now();

        // EV_ABS normalizes by axis range and commits on SYN_REPORT
        assert!(!st.push(InputEvent { type_: EV_ABS, code: 0, value: 175, ..Default::default() }, t0, &mut pressed));
        assert!(!st.push(InputEvent { type_: EV_ABS, code: 1, value: -250, ..Default::default() }, t0, &mut pressed));
        assert!(st.push(InputEvent { type_: EV_SYN, code: SYN_REPORT, value: 0, ..Default::default() }, t0, &mut pressed));
        assert!((st.axes[0] - 0.5).abs() < 1e-6);
        assert!((st.axes[1] + 0.5).abs() < 1e-6);

        // EV_ABS explicitly zeroes on 0
        st.push(InputEvent { type_: EV_ABS, code: 0, value: 0, ..Default::default() }, t0, &mut pressed);
        assert!(st.push(InputEvent { type_: EV_SYN, code: SYN_REPORT, value: 0, ..Default::default() }, t0, &mut pressed));
        assert_eq!(st.axes[0], 0.0);

        // EV_REL split groups: translation (X, Y) followed by rotation (RZ) preserves both
        st.push(InputEvent { type_: EV_REL, code: 0, value: 350, ..Default::default() }, t0, &mut pressed);
        st.push(InputEvent { type_: EV_REL, code: 1, value: -175, ..Default::default() }, t0, &mut pressed);
        assert!(st.push(InputEvent { type_: EV_SYN, code: SYN_REPORT, value: 0, ..Default::default() }, t0, &mut pressed));
        assert_eq!(st.axes[0], 1.0);
        assert!((st.axes[1] + 0.5).abs() < 1e-6);

        let t1 = t0 + Duration::from_millis(8);
        st.push(InputEvent { type_: EV_REL, code: 5, value: 350, ..Default::default() }, t1, &mut pressed);
        assert!(st.push(InputEvent { type_: EV_SYN, code: SYN_REPORT, value: 0, ..Default::default() }, t1, &mut pressed));
        // Translation axes preserved when rotation group reports
        assert_eq!(st.axes[0], 1.0);
        assert_eq!(st.axes[5], 1.0);

        // Next translation report omits X (kernel dropped REL_X=0) while keeping Y -> X zeroes immediately!
        let t2 = t1 + Duration::from_millis(8);
        st.push(InputEvent { type_: EV_REL, code: 1, value: -175, ..Default::default() }, t2, &mut pressed);
        assert!(st.push(InputEvent { type_: EV_SYN, code: SYN_REPORT, value: 0, ..Default::default() }, t2, &mut pressed));
        assert_eq!(st.axes[0], 0.0);
        assert!((st.axes[1] + 0.5).abs() < 1e-6);
        assert_eq!(st.axes[5], 1.0);

        // When cap is fully released, no EV_REL arrives: idle timeout zeroes remaining EV_REL axes
        assert!(!st.expire_idle_rel(t2 + Duration::from_millis(20)));
        assert!(st.expire_idle_rel(t2 + REL_IDLE_TIMEOUT + Duration::from_millis(5)));
        assert_eq!(st.axes, [0.0; 6]);
        assert!(!st.any_rel_active());

        // EV_KEY maps 0xff + n directly to 1-based button code, ignoring release (0) and repeat (2)
        assert!(st.push(InputEvent { type_: EV_KEY, code: 0x101, value: 1, ..Default::default() }, t2, &mut pressed)); // button 2 (Fit)
        assert!(!st.push(InputEvent { type_: EV_KEY, code: 0x101, value: 2, ..Default::default() }, t2, &mut pressed));
        assert!(!st.push(InputEvent { type_: EV_KEY, code: 0x101, value: 0, ..Default::default() }, t2, &mut pressed));
        assert!(st.push(InputEvent { type_: EV_KEY, code: 0x11a, value: 1, ..Default::default() }, t2, &mut pressed)); // button 27 (LockRotation)
        assert_eq!(pressed, vec![2, 27]);
    }

    #[test]
    fn evdev_reader_releases_immediately_on_blur() {
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { pipe2(fds.as_mut_ptr(), O_NONBLOCK | O_CLOEXEC) }, 0);
        let (rx, mut tx) = unsafe { (std::fs::File::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) };

        let shared = Arc::new(Mutex::new(Shared::default()));
        shared.lock().unwrap().set_focused(true);
        let focus = Arc::clone(&shared.lock().unwrap().focus);
        let wake_pipe = WakePipe::new().unwrap();
        focus.set_waker(wake_pipe.notifier());

        let weak = Arc::downgrade(&shared);
        let woke = Arc::new(AtomicBool::new(false));
        let w = Arc::clone(&woke);
        let focus_t = Arc::clone(&focus);
        let handle = std::thread::spawn(move || {
            let wake = move || w.store(true, Ordering::Release);
            let mut rx = rx;
            read_evdev_file(&mut rx, [AbsRange::default(); 6], &weak, &focus_t, Some(&wake_pipe), &wake);
            // The reader returns on blur without closing its device: the caller's grab guard still
            // ungrabs a live descriptor.
            // SAFETY: `F_GETFD` only queries descriptor flags of an fd we own.
            assert!(unsafe { fcntl(rx.as_raw_fd(), F_GETFD) } >= 0, "reader closed the device before ungrab");
        });

        let events = [InputEvent { type_: EV_ABS, code: 5, value: 350, ..Default::default() }, InputEvent { type_: EV_SYN, code: SYN_REPORT, value: 0, ..Default::default() }];
        // SAFETY: `InputEvent` is `#[repr(C)]` plain data; casting to bytes for pipe write.
        let bytes = unsafe { std::slice::from_raw_parts(events.as_ptr().cast::<u8>(), std::mem::size_of_val(&events)) };
        tx.write_all(bytes).unwrap();

        let t = Instant::now();
        while !woke.load(Ordering::Acquire) {
            assert!(t.elapsed().as_secs() < 2, "evdev reader never processed event");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(shared.lock().unwrap().axes[5], 1.0);

        // Blurring must wake the poll immediately and exit the evdev reader loop (releasing EVIOCGRAB)
        let blur_at = Instant::now();
        shared.lock().unwrap().set_focused(false);
        handle.join().unwrap();
        assert!(blur_at.elapsed() < Duration::from_secs(1), "blur took too long to release evdev reader");
        drop(tx);
    }

    #[test]
    fn the_reader_ends_when_let_go_of() {
        let held = Arc::new(());
        let h = held.clone();
        let shared = spawn(move || {
            let _ = &h;
        });
        assert_eq!(Arc::strong_count(&held), 2);
        drop(shared);
        let t = Instant::now();
        while Arc::strong_count(&held) > 1 {
            assert!(t.elapsed().as_secs() < 5, "the watcher thread still holds the wake closure");
            std::thread::sleep(Duration::from_millis(10));
        }

        let mut fds = [0i32; 2];
        assert_eq!(unsafe { pipe2(fds.as_mut_ptr(), O_NONBLOCK | O_CLOEXEC) }, 0);
        let (rx, mut tx) = unsafe { (std::fs::File::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) };

        let shared = Arc::new(Mutex::new(Shared::default()));
        shared.lock().unwrap().set_focused(true);
        let focus = Arc::clone(&shared.lock().unwrap().focus);
        let weak = Arc::downgrade(&shared);
        let woke = Arc::new(AtomicBool::new(false));
        let w = woke.clone();
        let reader_held = Arc::new(());
        let rh = reader_held.clone();
        let handle = std::thread::spawn(move || {
            let wake = move || {
                let _ = &rh;
                w.store(true, Ordering::Release);
            };
            read_joydev_file(rx, &[], &weak, &focus, None, &wake);
        });
        let v = 16384i16.to_le_bytes();
        tx.write_all(&[0, 0, 0, 0, v[0], v[1], 2, 0]).unwrap();
        let t = Instant::now();
        while !woke.load(Ordering::Acquire) {
            assert!(t.elapsed().as_secs() < 2, "reader never processed the first event");
            std::thread::sleep(Duration::from_millis(2));
        }
        drop(shared);
        let t = Instant::now();
        while Arc::strong_count(&reader_held) > 1 {
            assert!(t.elapsed().as_secs() < 5, "the idle device reader still holds the wake closure");
            std::thread::sleep(Duration::from_millis(10));
        }
        handle.join().unwrap();
        drop(tx);
    }
}
