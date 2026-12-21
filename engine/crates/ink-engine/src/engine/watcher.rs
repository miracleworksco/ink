//! Event-driven file watching and burst-save coalescing for `ink-engine`.
//!
//! On Linux, watches the unique parent directories of every file in `watched` and `case_files`
//! via `inotify` (non-recursive, zero new dependencies, zero CPU when idle, sub-millisecond
//! detection latency). Unrelated files in the same directory are filtered out by filename before
//! any stat or content check runs.
//!
//! Rapid bursts of saves (e.g. an editor truncate+write or an AI agent making 5 edits in 50 ms)
//! are coalesced by [`Coalescer`] over a short quiet window ([`COALESCE_QUIET`], capped at
//! [`COALESCE_MAX`]) so only one rebuild runs on the settled final state.
//!
//! A slow safety-net sweep (Linux) or adaptive poll (non-Linux / inotify fallback) handles
//! filesystems that do not deliver local kernel notifications (NFS, FUSE, cross-tree symlink
//! targets).

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
use std::{collections::HashMap, ffi::OsString, path::Path};

use crate::engine::Engine;

/// Quiet window after the last observed filesystem event before starting a reload.
/// Fast enough that single saves begin reloading in ~20 ms (vs 50–100 ms polling),
/// wide enough that rapid multi-write bursts within 50 ms coalesce into one rebuild.
pub(crate) const COALESCE_QUIET: Duration = Duration::from_millis(20);

/// Hard upper bound from the first event in a sustained write stream so continuous
/// edits still make forward progress without starving indefinitely.
pub(crate) const COALESCE_MAX: Duration = Duration::from_millis(90);

/// Safety-net filesystem sweep interval when OS notifications are active.
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
const FALLBACK_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Adaptive poll interval when OS notifications are unavailable.
const NO_OS_WATCH_POLL_INTERVAL: Duration = Duration::from_millis(30);

/// Evidence (`ink check` / `ink mass` / `deferred_evidence`) poll cadence while active.
const EVIDENCE_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Project catalog refresh cadence.
const CATALOG_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Deterministic burst-save coalescer with quiet-window debouncing and a max-wait ceiling.
#[derive(Debug, Default)]
pub(crate) struct Coalescer {
    first_dirty: Option<Instant>,
    last_dirty: Option<Instant>,
    /// Exact paths named by OS events; `None` means a full check of all watched entries is needed.
    dirty_paths: Option<HashSet<PathBuf>>,
    quiet: Duration,
    max_wait: Duration,
}

impl Coalescer {
    pub(crate) fn new(quiet: Duration, max_wait: Duration) -> Self {
        Self { first_dirty: None, last_dirty: None, dirty_paths: Some(HashSet::new()), quiet, max_wait }
    }

    /// Record a filesystem mutation at `now`. Passing `None` forces a full watched-list check.
    pub(crate) fn mark_dirty(&mut self, now: Instant, paths: Option<&[PathBuf]>) {
        if self.first_dirty.is_none() {
            self.first_dirty = Some(now);
            self.dirty_paths = Some(HashSet::new());
        }
        self.last_dirty = Some(now);
        match (&mut self.dirty_paths, paths) {
            (Some(set), Some(list)) if !list.is_empty() => {
                set.extend(list.iter().cloned());
            }
            _ => {
                self.dirty_paths = None;
            }
        }
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.first_dirty.is_some()
    }

    /// Instant at which the current coalesced batch becomes ready to flush.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        let first = self.first_dirty?;
        let last = self.last_dirty?;
        Some((last + self.quiet).min(first + self.max_wait))
    }

    /// Returns `Some(dirty_paths)` once the quiet window or max-wait ceiling has elapsed,
    /// resetting the coalescer for the next burst.
    pub(crate) fn take_ready(&mut self, now: Instant) -> Option<Option<HashSet<PathBuf>>> {
        let due = self.deadline()?;
        if now < due {
            return None;
        }
        self.first_dirty = None;
        self.last_dirty = None;
        Some(self.dirty_paths.take().and_then(|s| (!s.is_empty()).then_some(s)))
    }
}

/// Maps each watched parent directory to `{ filename -> affected watched paths }`.
/// Watching the parent of both the entry path and (for symlinks) its canonical target ensures
/// editing a symlink target directly wakes the watcher and maps straight back to the watched key.
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
pub(crate) fn build_watch_dirs(paths: &[PathBuf]) -> HashMap<PathBuf, HashMap<OsString, Vec<PathBuf>>> {
    let mut dirs: HashMap<PathBuf, HashMap<OsString, Vec<PathBuf>>> = HashMap::new();
    let mut add = |observed: &Path, watched_key: &Path| {
        let parent = observed.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        if let Some(name) = observed.file_name() {
            let entry = dirs.entry(parent.to_path_buf()).or_default().entry(name.to_os_string()).or_default();
            if !entry.iter().any(|p| p == watched_key) {
                entry.push(watched_key.to_path_buf());
            }
        }
    };
    for p in paths {
        add(p, p);
        if std::fs::symlink_metadata(p).ok().is_some_and(|m| m.file_type().is_symlink())
            && let Ok(real) = p.canonicalize()
            && real != *p
        {
            add(&real, p);
        }
    }
    dirs
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
mod os_watch {
    use std::collections::HashMap;
    use std::ffi::{CString, OsStr, OsString};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use tokio::io::unix::AsyncFd;

    const IN_NONBLOCK: i32 = 0o0004000;
    const IN_CLOEXEC: i32 = 0o2000000;

    const IN_MODIFY: u32 = 0x0000_0002;
    const IN_ATTRIB: u32 = 0x0000_0004;
    const IN_CLOSE_WRITE: u32 = 0x0000_0008;
    const IN_MOVED_FROM: u32 = 0x0000_0040;
    const IN_MOVED_TO: u32 = 0x0000_0080;
    const IN_CREATE: u32 = 0x0000_0100;
    const IN_DELETE: u32 = 0x0000_0200;
    const IN_DELETE_SELF: u32 = 0x0000_0400;
    const IN_MOVE_SELF: u32 = 0x0000_0800;
    const IN_Q_OVERFLOW: u32 = 0x0000_4000;
    const IN_IGNORED: u32 = 0x0000_8000;

    const DIR_WATCH_MASK: u32 = IN_MODIFY | IN_ATTRIB | IN_CLOSE_WRITE | IN_MOVED_FROM | IN_MOVED_TO | IN_CREATE | IN_DELETE | IN_DELETE_SELF | IN_MOVE_SELF;

    // SAFETY: Standard Linux libc ABI symbols, always linked via Rust's `std` on Linux.
    unsafe extern "C" {
        fn inotify_init1(flags: i32) -> i32;
        fn inotify_add_watch(fd: i32, pathname: *const std::ffi::c_char, mask: u32) -> i32;
        fn inotify_rm_watch(fd: i32, wd: i32) -> i32;
        fn read(fd: i32, buf: *mut std::ffi::c_void, count: usize) -> isize;
    }

    pub(super) enum OsEvent {
        /// One or more tracked paths inside watched directories changed.
        Paths(Vec<PathBuf>),
        /// Queue overflowed or a watched directory itself was moved/deleted: check all watched entries.
        FullRescan,
    }

    pub(super) struct OsWatcher {
        fd: AsyncFd<OwnedFd>,
        dir_to_wd: HashMap<PathBuf, i32>,
        wd_to_dir: HashMap<i32, PathBuf>,
        dir_files: HashMap<PathBuf, HashMap<OsString, Vec<PathBuf>>>,
        /// Directories that failed to watch (e.g. deleted or watch limit reached) so we know
        /// whether to keep a fast fallback active.
        incomplete: bool,
    }

    impl OsWatcher {
        pub(super) fn new() -> io::Result<Self> {
            // SAFETY: `inotify_init1` returns a fresh fd (>= 0) or -1 on error.
            let raw = unsafe { inotify_init1(IN_NONBLOCK | IN_CLOEXEC) };
            if raw < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `raw` is a newly created valid fd owned exclusively by this struct.
            let owned = unsafe { OwnedFd::from_raw_fd(raw) };
            // `AsyncFd::new` was deprecated in tokio 1.53.3+ in favor of `AsyncFd::register`,
            // which is not available in tokio 1.53.1.
            #[allow(deprecated)]
            let fd = AsyncFd::new(owned)?;
            Ok(Self { fd, dir_to_wd: HashMap::new(), wd_to_dir: HashMap::new(), dir_files: HashMap::new(), incomplete: false })
        }

        pub(super) fn is_incomplete(&self) -> bool {
            self.incomplete
        }

        pub(super) fn sync(&mut self, wanted: HashMap<PathBuf, HashMap<OsString, Vec<PathBuf>>>) {
            let raw_fd = self.fd.get_ref().as_raw_fd();
            let stale: Vec<PathBuf> = self.dir_to_wd.keys().filter(|d| !wanted.contains_key(*d)).cloned().collect();
            for dir in stale {
                if let Some(wd) = self.dir_to_wd.remove(&dir) {
                    self.wd_to_dir.remove(&wd);
                    // SAFETY: `raw_fd` and `wd` belong to this watcher.
                    unsafe {
                        let _ = inotify_rm_watch(raw_fd, wd);
                    }
                }
            }
            let mut incomplete = false;
            for dir in wanted.keys() {
                if self.dir_to_wd.contains_key(dir) {
                    continue;
                }
                match add_watch(raw_fd, dir) {
                    Ok(wd) => {
                        self.dir_to_wd.insert(dir.clone(), wd);
                        self.wd_to_dir.insert(wd, dir.clone());
                    }
                    Err(_) => {
                        incomplete = true;
                    }
                }
            }
            self.dir_files = wanted;
            self.incomplete = incomplete;
        }

        /// Awaits until at least one relevant event arrives for a watched file or directory.
        pub(super) async fn next_event(&mut self) -> io::Result<OsEvent> {
            loop {
                let mut guard = self.fd.readable().await?;
                let mut saw_paths: Vec<PathBuf> = Vec::new();
                let mut full_rescan = false;
                let mut dropped_wds: Vec<i32> = Vec::new();

                let read_res = guard.try_io(|inner| drain_fd(inner.get_ref().as_raw_fd(), &self.wd_to_dir, &self.dir_files, &mut saw_paths, &mut full_rescan, &mut dropped_wds));
                match read_res {
                    Ok(Ok(())) => {
                        for wd in dropped_wds {
                            if let Some(dir) = self.wd_to_dir.remove(&wd) {
                                // A moved directory remains watched by inode. Release it
                                // so sync will bind the replacement at the original path.
                                // SAFETY: wd was registered on this watcher's live fd.
                                unsafe {
                                    inotify_rm_watch(self.fd.get_ref().as_raw_fd(), wd);
                                }
                                self.dir_to_wd.remove(&dir);
                                self.incomplete = true;
                            }
                        }
                        if full_rescan {
                            return Ok(OsEvent::FullRescan);
                        }
                        if !saw_paths.is_empty() {
                            return Ok(OsEvent::Paths(saw_paths));
                        }
                        // All events in this batch were for unrelated files in watched dirs; keep waiting.
                    }
                    Ok(Err(e)) => return Err(e),
                    Err(_would_block) => continue,
                }
            }
        }
    }

    fn add_watch(fd: i32, dir: &Path) -> io::Result<i32> {
        let bytes = dir.as_os_str().as_bytes();
        let cstr = CString::new(bytes).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interior NUL in path"))?;
        // SAFETY: `fd` is a valid inotify fd and `cstr` is a valid NUL-terminated path.
        let wd = unsafe { inotify_add_watch(fd, cstr.as_ptr(), DIR_WATCH_MASK) };
        if wd < 0 { Err(io::Error::last_os_error()) } else { Ok(wd) }
    }

    fn drain_fd(
        fd: i32,
        wd_to_dir: &HashMap<i32, PathBuf>,
        dir_files: &HashMap<PathBuf, HashMap<OsString, Vec<PathBuf>>>,
        saw_paths: &mut Vec<PathBuf>,
        full_rescan: &mut bool,
        dropped_wds: &mut Vec<i32>,
    ) -> io::Result<()> {
        #[repr(align(8))]
        struct AlignedBuf([u8; 8192]);
        let mut buf = AlignedBuf([0u8; 8192]);
        let mut read_any = false;
        loop {
            // SAFETY: `fd` is valid and `buf.0` is writable for `buf.0.len()` bytes.
            let n = unsafe { read(fd, buf.0.as_mut_ptr().cast(), buf.0.len()) };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                if err.kind() == io::ErrorKind::WouldBlock {
                    return if read_any { Ok(()) } else { Err(err) };
                }
                return Err(err);
            }
            if n == 0 {
                return Ok(());
            }
            read_any = true;
            let bytes = &buf.0[..n as usize];
            let mut off = 0usize;
            while off + 16 <= bytes.len() {
                let wd = i32::from_ne_bytes(bytes[off..off + 4].try_into().unwrap());
                let mask = u32::from_ne_bytes(bytes[off + 4..off + 8].try_into().unwrap());
                let len = u32::from_ne_bytes(bytes[off + 12..off + 16].try_into().unwrap()) as usize;
                let end = (off + 16).saturating_add(len).min(bytes.len());
                let name_raw = &bytes[off + 16..end];
                off = end;

                if mask & IN_Q_OVERFLOW != 0 {
                    *full_rescan = true;
                    continue;
                }
                let Some(dir) = wd_to_dir.get(&wd) else { continue };
                if mask & (IN_IGNORED | IN_DELETE_SELF | IN_MOVE_SELF) != 0 {
                    dropped_wds.push(wd);
                    *full_rescan = true;
                    continue;
                }
                let nul_end = name_raw.iter().position(|&b| b == 0).unwrap_or(name_raw.len());
                if nul_end == 0 {
                    *full_rescan = true;
                    continue;
                }
                let name = OsStr::from_bytes(&name_raw[..nul_end]);
                if let Some(mapped) = dir_files.get(dir).and_then(|wanted| wanted.get(name)) {
                    saw_paths.extend(mapped.iter().cloned());
                }
            }
        }
    }
}

/// Runs the engine's background watcher loop until the engine handle is dropped or the runtime exits.
pub(crate) async fn run_watch_loop(engine: Engine) {
    let mut coalescer = Coalescer::new(COALESCE_QUIET, COALESCE_MAX);
    let mut last_catalog = Instant::now();
    let mut last_evidence = Instant::now();
    let mut last_fallback = Instant::now();
    let mut pending_stamps = Vec::new();

    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
    let mut os_watcher = os_watch::OsWatcher::new().ok();

    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
    let sync_watches = |engine: &Engine| -> Vec<PathBuf> {
        let g = engine.inner.lock().unwrap();
        let mut paths = Vec::with_capacity(g.watched.len() + g.case_files.len() + 1);
        for (p, ..) in g.watched.iter().chain(g.case_files.iter()) {
            paths.push(p.clone());
        }
        if paths.is_empty()
            && let Some(file) = &g.file
        {
            paths.push(file.clone());
        }
        paths
    };

    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
    if let Some(w) = &mut os_watcher {
        w.sync(build_watch_dirs(&sync_watches(&engine)));
    }

    loop {
        let now = Instant::now();

        // Polling has no events to extend the quiet window. Recheck the pending edits
        // before flushing, keeping the original first-dirty time for the max-wait cap.
        if !pending_stamps.is_empty() && coalescer.deadline().is_some_and(|due| now >= due) {
            let eng = engine.clone();
            let latest = tokio::task::spawn_blocking(move || eng.dirty_stamps()).await.unwrap_or_default();
            last_fallback = Instant::now();
            if latest != pending_stamps {
                coalescer.mark_dirty(last_fallback, None);
                pending_stamps = latest;
            }
        }
        if let Some(dirty_paths) = coalescer.take_ready(now) {
            pending_stamps.clear();
            let eng = engine.clone();
            let _ = tokio::task::spawn_blocking(move || eng.check_watched_disk(dirty_paths.as_ref())).await;
            last_fallback = Instant::now();
            #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
            if let Some(w) = &mut os_watcher
                && w.is_incomplete()
            {
                w.sync(build_watch_dirs(&sync_watches(&engine)));
            }
            continue;
        }

        // Compute the next timer deadline: coalescer flush, active evidence poll, safety-net
        // disk poll, or 2 s catalog refresh.
        let evidence_active = engine.has_active_evidence();
        let mut next_tick = last_catalog + CATALOG_POLL_INTERVAL;
        if evidence_active {
            next_tick = next_tick.min(last_evidence + EVIDENCE_POLL_INTERVAL);
        }
        let fallback_interval = {
            #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
            {
                if os_watcher.as_ref().is_some_and(|w| !w.is_incomplete()) { FALLBACK_POLL_INTERVAL } else { NO_OS_WATCH_POLL_INTERVAL }
            }
            #[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64"))))]
            {
                NO_OS_WATCH_POLL_INTERVAL
            }
        };
        next_tick = next_tick.min(last_fallback + fallback_interval);
        if let Some(due) = coalescer.deadline() {
            next_tick = next_tick.min(due);
        }
        let sleep_dur = next_tick.saturating_duration_since(now);

        let watch_changed = engine.watch_notify.notified();
        tokio::pin!(watch_changed);

        #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
        let mut resync_os = false;

        #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
        if let Some(w) = &mut os_watcher {
            tokio::select! {
                ev = w.next_event() => {
                    match ev {
                        Ok(os_watch::OsEvent::Paths(paths)) => {
                            coalescer.mark_dirty(Instant::now(), Some(&paths));
                        }
                        Ok(os_watch::OsEvent::FullRescan) => {
                            coalescer.mark_dirty(Instant::now(), None);
                            resync_os = true;
                        }
                        Err(_) => {
                            os_watcher = None;
                        }
                    }
                    if resync_os && let Some(w) = &mut os_watcher {
                        w.sync(build_watch_dirs(&sync_watches(&engine)));
                    }
                    continue;
                }
                _ = &mut watch_changed => {
                    w.sync(build_watch_dirs(&sync_watches(&engine)));
                    continue;
                }
                _ = tokio::time::sleep(sleep_dur) => {}
            }
        } else {
            tokio::select! {
                _ = &mut watch_changed => {
                    continue;
                }
                _ = tokio::time::sleep(sleep_dur) => {}
            }
        }

        #[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64"))))]
        {
            tokio::select! {
                _ = &mut watch_changed => {
                    continue;
                }
                _ = tokio::time::sleep(sleep_dur) => {}
            }
        }

        let now = Instant::now();
        if coalescer.is_dirty() && coalescer.deadline().is_some_and(|d| now >= d) {
            continue;
        }
        if now.duration_since(last_fallback) >= fallback_interval {
            last_fallback = now;
            // On non-Linux (or inotify fallback), probe stamps and feed any changes through the
            // coalescer so burst writes still coalesce even without OS events.
            let eng = engine.clone();
            pending_stamps = tokio::task::spawn_blocking(move || eng.dirty_stamps()).await.unwrap_or_default();
            if !pending_stamps.is_empty() {
                coalescer.mark_dirty(Instant::now(), None);
            }
        }
        if evidence_active && now.duration_since(last_evidence) >= EVIDENCE_POLL_INTERVAL {
            last_evidence = now;
            let eng = engine.clone();
            let _ = tokio::task::spawn_blocking(move || eng.poll_evidence()).await;
        }
        if now.duration_since(last_catalog) >= CATALOG_POLL_INTERVAL {
            last_catalog = now;
            let eng = engine.clone();
            let _ = tokio::task::spawn_blocking(move || eng.poll_catalog()).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalescer_merges_five_rapid_writes_into_one_trigger() {
        let mut c = Coalescer::new(Duration::from_millis(20), Duration::from_millis(90));
        let t0 = Instant::now();
        let file = PathBuf::from("/tmp/model.ink");

        // 5 writes spaced 10 ms apart (0, 10, 20, 30, 40 ms): must stay pending through t=59 ms
        // and fire exactly once at t=60 ms.
        for i in 0..5u64 {
            let t = t0 + Duration::from_millis(i * 10);
            c.mark_dirty(t, Some(std::slice::from_ref(&file)));
            assert!(c.take_ready(t + Duration::from_millis(9)).is_none(), "must not flush mid-burst at step {i}");
        }
        assert!(c.take_ready(t0 + Duration::from_millis(59)).is_none());
        let fired = c.take_ready(t0 + Duration::from_millis(60)).expect("must flush 20 ms after last write");
        assert_eq!(fired.unwrap(), HashSet::from([file]));
        assert!(!c.is_dirty());
        assert!(c.take_ready(t0 + Duration::from_millis(200)).is_none(), "must fire only once");
    }

    #[test]
    fn coalescer_enforces_max_wait_ceiling_under_continuous_writes() {
        let mut c = Coalescer::new(Duration::from_millis(20), Duration::from_millis(90));
        let t0 = Instant::now();
        let file = PathBuf::from("/tmp/stream.ink");
        for step in 0..10u64 {
            let t = t0 + Duration::from_millis(step * 10);
            c.mark_dirty(t, Some(std::slice::from_ref(&file)));
            if step < 9 {
                assert!(c.take_ready(t).is_none());
            } else {
                // t = 90 ms hits COALESCE_MAX even though last_dirty was just updated.
                assert!(c.take_ready(t).is_some(), "must flush at max_wait ceiling");
            }
        }
    }

    #[test]
    fn coalescer_full_rescan_clears_narrow_path_filter() {
        let mut c = Coalescer::new(Duration::from_millis(20), Duration::from_millis(90));
        let t0 = Instant::now();
        c.mark_dirty(t0, Some(&[PathBuf::from("/tmp/a.ink")]));
        c.mark_dirty(t0 + Duration::from_millis(5), None);
        let fired = c.take_ready(t0 + Duration::from_millis(25)).expect("flushed");
        assert!(fired.is_none(), "None path signal must upgrade batch to full rescan");
    }

    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
    #[tokio::test]
    async fn linux_inotify_follows_replaced_parent_directory() {
        let root = std::env::temp_dir().join(format!("ink-inotify-parent-{}", uuid::Uuid::new_v4()));
        let dir = root.join("parts");
        let target = dir.join("model.ink");
        std::fs::create_dir_all(&dir).unwrap();
        let mut w = os_watch::OsWatcher::new().unwrap();
        let dirs = || build_watch_dirs(std::slice::from_ref(&target));
        w.sync(dirs());
        std::fs::rename(&dir, root.join("old")).unwrap();
        std::fs::create_dir(&dir).unwrap();
        assert!(matches!(tokio::time::timeout(Duration::from_secs(1), w.next_event()).await, Ok(Ok(os_watch::OsEvent::FullRescan))));
        w.sync(dirs());
        std::fs::write(&target, "(body b)").unwrap();
        let event = tokio::time::timeout(Duration::from_secs(1), w.next_event()).await;
        std::fs::remove_dir_all(root).unwrap();
        assert!(matches!(event, Ok(Ok(os_watch::OsEvent::Paths(paths))) if paths.contains(&target)));
    }

    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
    #[tokio::test]
    async fn linux_inotify_detects_watched_atomic_save_and_ignores_unrelated_files() {
        let dir = std::env::temp_dir().join(format!("ink-inotify-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("model.ink");
        let noise = dir.join("notes.txt");
        let tmp = dir.join(".tmp-model.ink");
        std::fs::write(&target, "(body a)").unwrap();

        let mut w = os_watch::OsWatcher::new().expect("inotify available on Linux");
        w.sync(build_watch_dirs(std::slice::from_ref(&target)));

        // Unrelated file write must not wake next_event.
        std::fs::write(&noise, "hello").unwrap();
        let unrelated = tokio::time::timeout(Duration::from_millis(40), w.next_event()).await;
        assert!(unrelated.is_err(), "unrelated file in watched dir must be ignored");

        // Atomic rename onto watched file wakes immediately.
        let t0 = Instant::now();
        std::fs::write(&tmp, "(body b)").unwrap();
        std::fs::rename(&tmp, &target).unwrap();
        let ev = tokio::time::timeout(Duration::from_millis(500), w.next_event()).await.expect("inotify woke").expect("ok");
        assert!(t0.elapsed() < Duration::from_millis(100), "inotify detection took {:?}", t0.elapsed());
        match ev {
            os_watch::OsEvent::Paths(paths) => assert!(paths.contains(&target), "got {paths:?}"),
            os_watch::OsEvent::FullRescan => {}
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
