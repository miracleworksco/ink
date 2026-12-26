//! How much memory there is to use, and one count of what the searches hold.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Bytes a process may still take: what `INK_MEMORY` says, or what the system has left with its swap. None where it does
/// not tell.
pub fn available() -> Option<f64> {
    if let Ok(v) = std::env::var("INK_MEMORY") {
        match bytes(&v) {
            Some(b) => return Some(b),
            None => eprintln!("ink: INK_MEMORY '{v}' is not a size (bytes, or a number with K, M or G: 8G, 512MB); it is not used"),
        }
    }
    system_available(true)
}

pub fn system_available(with_swap: bool) -> Option<f64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb = |key: &str| meminfo.lines().find_map(|l| l.strip_prefix(key)).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<f64>().ok()).map(|k| k * 1024.0);
    let swap = if with_swap { kb("SwapFree:").unwrap_or(0.0) } else { 0.0 };
    let mut least = kb("MemAvailable:")? + swap;
    // cgroup v2: "0::/path"; each group from it up to the root may cap it.
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    if let Some(path) = cgroup.lines().find_map(|l| l.strip_prefix("0::")) {
        let mut dir = std::path::PathBuf::from("/sys/fs/cgroup").join(path.trim_start_matches('/'));
        loop {
            let read = |f: &str| std::fs::read_to_string(dir.join(f)).ok().map(|s| s.trim().to_string());
            let num = |f: &str| read(f).and_then(|v| v.parse::<f64>().ok());
            if let Some(max) = num("memory.max") {
                let anon = read("memory.stat").and_then(|st| st.lines().find_map(|l| l.strip_prefix("anon ")).and_then(|v| v.trim().parse::<f64>().ok()));
                let held = anon.or_else(|| num("memory.current")).unwrap_or(0.0);
                // "max" does not parse: swap is not capped here.
                let swap_left = num("memory.swap.max").map_or(swap, |m| (m - num("memory.swap.current").unwrap_or(0.0)).clamp(0.0, swap));
                least = least.min((max - held).max(0.0) + swap_left);
            }
            if !dir.pop() || !dir.starts_with("/sys/fs/cgroup") {
                break;
            }
        }
    }
    Some(least)
}

fn bytes(v: &str) -> Option<f64> {
    let t = v.trim().to_ascii_uppercase();
    let t = t.strip_suffix("IB").or_else(|| t.strip_suffix('B')).unwrap_or(&t).trim_end();
    let (num, scale) = match t.chars().last()? {
        'K' => (&t[..t.len() - 1], 1024.0),
        'M' => (&t[..t.len() - 1], 1024.0 * 1024.0),
        'G' => (&t[..t.len() - 1], 1024.0 * 1024.0 * 1024.0),
        'T' => (&t[..t.len() - 1], 1024.0f64.powi(4)),
        _ => (t, 1.0),
    };
    num.trim().parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0).map(|x| x * scale)
}

/// The most the searches may hold together of what they could work out again, and that where the system does not tell what it
/// has: a third of it, so a model, its answers and other programs have the rest.
const MOST: usize = 4 << 30;
const UNTOLD: usize = 1 << 30;

fn room() -> usize {
    static ROOM: OnceLock<usize> = OnceLock::new();
    *ROOM.get_or_init(|| {
        match std::env::var_os("INK_MEMORY") {
            Some(_) => available(),
            None => system_available(false),
        }
        .map_or(UNTOLD, |have| ((have / 3.0) as usize).clamp(128 << 20, MOST))
    })
}

static HELD: AtomicUsize = AtomicUsize::new(0);

/// Bytes held of the room there is, given back when dropped.
pub struct Held(usize);

impl Held {
    /// None where there is no room for so many more.
    pub fn new(bytes: usize) -> Option<Held> {
        if HELD.fetch_add(bytes, Relaxed) + bytes > room() {
            HELD.fetch_sub(bytes, Relaxed);
            return None;
        }
        Some(Held(bytes))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        HELD.fetch_sub(self.0, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_written() {
        let g = 1024.0 * 1024.0 * 1024.0;
        for (v, b) in [("123", 123.0), ("4G", 4.0 * g), ("8GB", 8.0 * g), ("8 GiB", 8.0 * g), ("1.5M", 1.5 * 1024.0 * 1024.0), ("512mb", 512.0 * 1024.0 * 1024.0)] {
            assert_eq!(bytes(v), Some(b), "{v}");
        }
        for v in ["x", "8GX", "", "-1G"] {
            assert_eq!(bytes(v), None, "{v}");
        }
    }

    #[test]
    fn what_is_held_is_given_back() {
        let held = Held::new(1 << 20).expect("room for a megabyte");
        assert!(Held::new(usize::MAX / 2).is_none());
        let with = HELD.load(Relaxed);
        drop(held);
        assert!(HELD.load(Relaxed) < with);
    }
}
