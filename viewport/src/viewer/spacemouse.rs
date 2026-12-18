use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct Shared {
    pub axes: [f64; 6],
    pub pressed: Vec<u32>,
}

#[cfg(target_os = "linux")]
pub fn spawn(wake: impl Fn() + Send + 'static) -> Arc<Mutex<Shared>> {
    let shared = Arc::new(Mutex::new(Shared::default()));
    let s = Arc::downgrade(&shared);
    std::thread::spawn(move || {
        while s.strong_count() > 0 {
            if let Some((path, buttons)) = find() {
                read(&path, &buttons, &s, &wake);
                let Some(s) = s.upgrade() else { return };
                s.lock().unwrap().axes = [0.0; 6];
                wake();
            }
            for _ in 0..(2000 / IDLE_MOST.as_millis()) {
                if s.strong_count() == 0 {
                    return;
                }
                std::thread::sleep(IDLE_MOST);
            }
        }
    });
    shared
}

#[cfg(target_os = "linux")]
const IDLE_MOST: std::time::Duration = std::time::Duration::from_millis(50);

#[cfg(not(target_os = "linux"))]
pub fn spawn(_wake: impl Fn() + Send + 'static) -> Arc<Mutex<Shared>> {
    Arc::default()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn find() -> Option<(String, Vec<u32>)> {
    let mut js: Vec<String> = std::fs::read_dir("/sys/class/input").ok()?.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.starts_with("js")).collect();
    js.sort();
    js.into_iter().find_map(|n| {
        let dev = format!("/sys/class/input/{n}/device");
        std::fs::read_to_string(format!("{dev}/name")).ok()?.contains("3Dconnexion").then_some(())?;
        Some((format!("/dev/input/{n}"), buttons(&std::fs::read_to_string(format!("{dev}/capabilities/key")).ok()?)))
    })
}

/// Linux's key bitmap is 64-bit words, highest first; joystick indices count from BTN_MISC (0x100), then the codes below; 3Dconnexion button n is code 0xff + n.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn buttons(caps: &str) -> Vec<u32> {
    let words: Vec<u64> = caps.split_whitespace().rev().map(|w| u64::from_str_radix(w, 16).unwrap_or(0)).collect();
    let n = 64 * words.len();
    (0x100..n).chain(0..n.min(0x100)).filter(|&c| words[c / 64] >> (c % 64) & 1 == 1).map(|c| if c > 0xff { c as u32 - 0xff } else { 0 }).collect()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn event(e: &[u8; 8], buttons: &[u32], sh: &mut Shared) -> bool {
    let v = i16::from_le_bytes([e[4], e[5]]);
    let (kind, i) = (e[6], e[7] as usize);
    match kind & 0x7f {
        1 if v == 1 && kind & 0x80 == 0 => sh.pressed.extend(buttons.get(i).filter(|&&b| b != 0)),
        2 if i < 6 => sh.axes[i] = (v as f64 / 32767.0).clamp(-1.0, 1.0),
        _ => return false,
    }
    true
}

#[cfg(target_os = "linux")]
fn read(path: &str, buttons: &[u32], s: &std::sync::Weak<Mutex<Shared>>, wake: &impl Fn()) {
    use std::os::unix::fs::OpenOptionsExt;
    const O_NONBLOCK: i32 = 0o4000;
    let Ok(f) = std::fs::OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path) else { return };
    read_file(f, buttons, s, wake);
}

#[cfg(target_os = "linux")]
fn read_file(mut f: std::fs::File, buttons: &[u32], s: &std::sync::Weak<Mutex<Shared>>, wake: &impl Fn()) {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    const POLLIN: i16 = 0x0001;
    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    }
    let mut buf = [0u8; 8 * 32];
    let timeout_ms = IDLE_MOST.as_millis() as i32;
    loop {
        match f.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                let Some(s) = s.upgrade() else { return };
                let mut said = false;
                {
                    let mut sh = s.lock().unwrap();
                    for e in buf[..n].as_chunks::<8>().0 {
                        said |= event(e, buttons, &mut sh);
                    }
                }
                if said {
                    wake();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if s.strong_count() == 0 {
                    return;
                }
                let mut pfd = PollFd { fd: f.as_raw_fd(), events: POLLIN, revents: 0 };
                // SAFETY: `pfd` is a valid single-element PollFd array for the duration of the call.
                let r = unsafe { poll(&mut pfd, 1, timeout_ms) };
                if r < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    return;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(event(&ev(32767, 2, 5), &b, &mut sh) && event(&ev(-16384, 2, 0), &b, &mut sh));
        assert_eq!(sh.axes[5], 1.0);
        assert!((sh.axes[0] + 0.5).abs() < 1e-4);
        assert!(event(&ev(1, 1, 1), &b, &mut sh));
        event(&ev(0, 1, 1), &b, &mut sh);
        event(&ev(1, 0x81, 2), &b, &mut sh);
        assert_eq!(sh.pressed, [2]);
        assert!(!event(&ev(100, 2, 7), &b, &mut sh));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn the_reader_ends_when_let_go_of() {
        use std::io::Write;
        use std::os::fd::FromRawFd;
        use std::sync::atomic::{AtomicBool, Ordering};

        let held = Arc::new(());
        let h = held.clone();
        let shared = spawn(move || {
            let _ = &h;
        });
        assert_eq!(Arc::strong_count(&held), 2);
        drop(shared);
        let t = std::time::Instant::now();
        while Arc::strong_count(&held) > 1 {
            assert!(t.elapsed().as_secs() < 5, "the watcher thread still holds the wake closure");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        const O_NONBLOCK: i32 = 0o4000;
        const O_CLOEXEC: i32 = 0o2000000;
        unsafe extern "C" {
            fn pipe2(fds: *mut i32, flags: i32) -> i32;
        }
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { pipe2(fds.as_mut_ptr(), O_NONBLOCK | O_CLOEXEC) }, 0);
        let (rx, mut tx) = unsafe { (std::fs::File::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) };

        let shared = Arc::new(Mutex::new(Shared::default()));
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
            read_file(rx, &[], &weak, &wake);
        });
        let v = 16384i16.to_le_bytes();
        tx.write_all(&[0, 0, 0, 0, v[0], v[1], 2, 0]).unwrap();
        let t = std::time::Instant::now();
        while !woke.load(Ordering::Acquire) {
            assert!(t.elapsed().as_secs() < 2, "reader never processed the first event");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        drop(shared);
        let t = std::time::Instant::now();
        while Arc::strong_count(&reader_held) > 1 {
            assert!(t.elapsed().as_secs() < 5, "the idle device reader still holds the wake closure");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        handle.join().unwrap();
        drop(tx);
    }
}
