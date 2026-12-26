use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How often the files are looked at: seldom, and once one has changed often, till it is as it was for `STEADY`; and never
/// so often that looking takes more than a `SHARE`th of the time (many files, or a slow disk).
pub const EVERY: Duration = Duration::from_millis(100);
const SOON: Duration = Duration::from_millis(20);
const SHARE: u32 = 50;
/// How long a file is to be left as it is before it is read: an editor writes one in a few milliseconds. What is saved
/// just after is read with it all the same (`Viewport`'s `SAVES`).
pub const STEADY: Duration = Duration::from_millis(60);
const MAX_CONTENT_CHECK_BYTES: u64 = 16 << 20;

pub type FileStamp = (u64, SystemTime, u64, u64, u32, i64, i64);
/// Target file metadata, plus the symlink's own metadata when the watched path is a symlink.
pub type Stamp = Option<(FileStamp, Option<FileStamp>)>;

/// Content identity from `ink::lang::Doc::files_read()` so unchanged saves (`touch`, no-op format)
/// do not trigger a kernel reload or discard a background fit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Any,
    Key { key: u128, target: Option<PathBuf> },
}

/// Metadata state paired with `Content` when a revision was recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loaded {
    /// Metadata stamp verified to match `Content` (or `None` when absent).
    Verified(Stamp),
    /// Post-load disk state did not match the kernel's content key; never take the metadata fast path.
    Stale,
}

pub type Entry = (PathBuf, Loaded, Content);

pub fn stamp_of(m: &std::fs::Metadata) -> Option<FileStamp> {
    #[cfg(unix)]
    let (dev, ino, mode, ctime, ctime_nsec) = {
        use std::os::unix::fs::MetadataExt;
        (m.dev(), m.ino(), m.mode(), m.ctime(), m.ctime_nsec())
    };
    #[cfg(not(unix))]
    let (dev, ino, mode, ctime, ctime_nsec) = (0, 0, 0, 0, 0);
    Some((m.len(), m.modified().ok()?, dev, ino, mode, ctime, ctime_nsec))
}

pub fn stamp(f: &Path) -> Stamp {
    let lm = std::fs::symlink_metadata(f).ok()?;
    if lm.file_type().is_symlink() {
        let m = std::fs::metadata(f).ok()?;
        Some((stamp_of(&m)?, Some(stamp_of(&lm)?)))
    } else {
        Some((stamp_of(&lm)?, None))
    }
}

fn open_nonblocking_readonly(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64", target_arch = "arm", target_arch = "riscv64")))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0o4000); // O_NONBLOCK
    }
    #[cfg(any(target_vendor = "apple", target_os = "freebsd", target_os = "netbsd", target_os = "openbsd"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0x0004); // O_NONBLOCK
    }
    opts.open(path)
}

/// Streams a regular file in fixed 64 KiB chunks without blocking on FIFOs/devices,
/// returning its `Doc::content_key`-equivalent fingerprint if its opened inode matches `expected`.
fn content_key_matching(path: &Path, expected: FileStamp, max_bytes: Option<u64>) -> Option<u128> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || max_bytes.is_some_and(|cap| meta.len() > cap) {
        return None;
    }
    let file = open_nonblocking_readonly(path).ok()?;
    let fd_meta = file.metadata().ok()?;
    if !fd_meta.is_file() || max_bytes.is_some_and(|cap| fd_meta.len() > cap) || stamp_of(&fd_meta) != Some(expected) {
        return None;
    }
    let expected_len = fd_meta.len();
    let limit = max_bytes.map_or(expected_len, |cap| cap.min(expected_len));
    let mut limited = file.take(limit.saturating_add(1));
    let mut fp = ink_core::graph::Fingerprint::default();
    fp.word(expected_len);
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        match limited.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                total = total.saturating_add(n as u64);
                if total > expected_len {
                    return None;
                }
                fp.raw(&buf[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    if total != expected_len {
        return None;
    }
    if stamp_of(&limited.into_inner().metadata().ok()?) != Some(expected) {
        return None;
    }
    Some(fp.value())
}

enum Check {
    Unchanged,
    Changed,
    Raced,
}

fn check_steady_with_cap(path: &Path, expected: &Stamp, content: &Content, max_bytes: Option<u64>) -> Check {
    if stamp(path) != *expected {
        return Check::Raced;
    }
    match content {
        Content::Any => Check::Changed,
        Content::Key { key, target } => {
            let (Some(exp), Some(tgt)) = (*expected, target.as_deref()) else {
                return Check::Changed;
            };
            if path.canonicalize().ok().as_deref() != Some(tgt) {
                return if stamp(path) != *expected { Check::Raced } else { Check::Changed };
            }
            let got = content_key_matching(path, exp.0, max_bytes);
            if stamp(path) != *expected {
                return Check::Raced;
            }
            let Some(got) = got else {
                return Check::Changed;
            };
            if path.canonicalize().ok().as_deref() != Some(tgt) {
                return if stamp(path) != *expected { Check::Raced } else { Check::Changed };
            }
            if got == *key { Check::Unchanged } else { Check::Changed }
        }
    }
}

fn check_steady(path: &Path, expected: &Stamp, content: &Content) -> Check {
    check_steady_with_cap(path, expected, content, Some(MAX_CONTENT_CHECK_BYTES))
}

fn verified_loaded(path: &Path, content: &Content) -> Loaded {
    let now = stamp(path);
    match check_steady_with_cap(path, &now, content, None) {
        Check::Unchanged => Loaded::Verified(now),
        Check::Changed | Check::Raced => Loaded::Stale,
    }
}

/// A check can read files that the scene never opened. Verify the bytes the
/// check used before trusting the fast metadata path, even for a late result.
pub fn as_read((path, key): (PathBuf, Option<u128>), failed: bool) -> Entry {
    let Some(key) = key else {
        // A family index is optional. A directory at its path is not an
        // index, but creating a file there must still retire the answer.
        let now = stamp(&path);
        let index = path.file_name().is_some_and(|n| n == ink::lang::family::INDEX);
        let unavailable = now.is_none() || (index && !path.is_file()) || (failed && (!path.is_file() || open_nonblocking_readonly(&path).is_err()));
        let loaded = if unavailable { Loaded::Verified(now) } else { Loaded::Stale };
        return (path, loaded, Content::Any);
    };
    let content = Content::Key { key, target: path.canonicalize().ok() };
    let loaded = verified_loaded(&path, &content);
    (path, loaded, content)
}

/// True when `path` still matches `loaded` (fast metadata check) or its bytes and target still match `content`.
pub fn is_unchanged(path: &Path, loaded: Loaded, content: &Content) -> bool {
    let now = stamp(path);
    if loaded == Loaded::Verified(now) {
        return true;
    }
    matches!(check_steady(path, &now, content), Check::Unchanged)
}

pub struct Watch {
    files: Vec<PathBuf>,
    loaded: Vec<Loaded>,
    content: Vec<Content>,
    seen: Vec<Stamp>,
    since: Instant,
    /// To look at them all, last time.
    took: Duration,
}

impl Watch {
    pub fn file(path: &Path) -> Watch {
        let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
        Watch::new(vec![(path.to_path_buf(), Loaded::Verified(stamp(path)), Content::Any), (dir.to_path_buf(), Loaded::Verified(stamp(dir)), Content::Any)])
    }

    pub fn new(entries: Vec<Entry>) -> Watch {
        let mut files = Vec::with_capacity(entries.len());
        let mut loaded = Vec::with_capacity(entries.len());
        let mut content = Vec::with_capacity(entries.len());
        for (f, s, c) in entries {
            files.push(f);
            loaded.push(s);
            content.push(c);
        }
        let seen = files.iter().map(|f| stamp(f)).collect();
        Watch { files, loaded, content, seen, since: Instant::now(), took: Duration::ZERO }
    }

    pub(crate) fn extend(&mut self, entries: Vec<Entry>) {
        // A load failed: clear cached content keys so restoring the last good bytes retriggers reload.
        for content in &mut self.content {
            if matches!(content, Content::Key { .. }) {
                *content = Content::Any;
            }
        }
        for (file, loaded, content) in entries {
            if let Some(i) = self.files.iter().position(|f| f == &file) {
                if loaded == Loaded::Stale {
                    self.loaded[i] = Loaded::Stale;
                    self.content[i] = Content::Any;
                }
            } else {
                self.seen.push(stamp(&file));
                self.files.push(file);
                self.loaded.push(loaded);
                self.content.push(content);
            }
        }
    }

    /// How long till they are to be looked at again.
    pub fn every(&self) -> Duration {
        (if self.since.elapsed() < STEADY + EVERY { SOON } else { EVERY }).max(self.took * SHARE)
    }

    pub fn poll(&mut self) -> bool {
        let began = Instant::now();
        let now: Vec<Stamp> = self.files.iter().map(|f| stamp(f)).collect();
        self.took = began.elapsed();
        if now != self.seen {
            (self.seen, self.since) = (now, Instant::now());
            return false;
        }
        let dirty = self.loaded.iter().zip(&self.seen).any(|(l, s)| *l != Loaded::Verified(*s));
        if dirty && self.since.elapsed() >= STEADY {
            let mut unchanged = Vec::new();
            let mut changed = Vec::new();
            for i in 0..self.files.len() {
                if self.loaded[i] == Loaded::Verified(self.seen[i]) {
                    continue;
                }
                match check_steady(&self.files[i], &self.seen[i], &self.content[i]) {
                    Check::Unchanged => unchanged.push(i),
                    Check::Changed => changed.push(i),
                    Check::Raced => {
                        for j in unchanged {
                            self.loaded[j] = Loaded::Verified(self.seen[j]);
                        }
                        self.seen = self.files.iter().map(|f| stamp(f)).collect();
                        self.since = Instant::now();
                        return false;
                    }
                }
            }
            for i in unchanged {
                self.loaded[i] = Loaded::Verified(self.seen[i]);
            }
            for &i in &changed {
                self.loaded[i] = Loaded::Verified(self.seen[i]);
                self.content[i] = Content::Any;
            }
            return !changed.is_empty();
        }
        false
    }
}

pub fn of(file: &Path, rested_on: Vec<(PathBuf, Option<std::fs::Metadata>)>, keys: &[(PathBuf, Option<u128>)], entry_target: Option<&Path>) -> Vec<Entry> {
    of_with_cap(file, rested_on, keys, entry_target, MAX_CONTENT_CHECK_BYTES)
}

fn of_with_cap(file: &Path, rested_on: Vec<(PathBuf, Option<std::fs::Metadata>)>, keys: &[(PathBuf, Option<u128>)], entry_target: Option<&Path>, max_bytes: u64) -> Vec<Entry> {
    let real = |f: &Path| f.canonicalize().unwrap_or_else(|_| f.to_path_buf());
    let own_path = file.to_path_buf();
    let mut seen_paths = std::collections::HashSet::new();
    let mut seen_canon = std::collections::HashSet::new();
    let mut out: Vec<Entry> = rested_on
        .into_iter()
        .enumerate()
        .filter(|(_, (f, _))| seen_paths.insert(f.clone()))
        .map(|(idx, (f, m))| {
            seen_canon.insert(real(&f));
            let expected_target = || {
                if f == own_path { entry_target.map(Path::to_path_buf).or_else(|| f.canonicalize().ok()) } else { f.canonicalize().ok() }
            };
            let meta_loaded = |m: Option<std::fs::Metadata>| {
                if f == own_path && entry_target.is_some_and(|t| f.canonicalize().ok().as_deref() != Some(t)) {
                    return Loaded::Stale;
                }
                let target_stamp = m.as_ref().and_then(stamp_of);
                match std::fs::symlink_metadata(&f).ok() {
                    Some(lm) if lm.file_type().is_symlink() => {
                        if target_stamp.is_some() && std::fs::metadata(&f).ok().as_ref().and_then(stamp_of) == target_stamp {
                            Loaded::Verified(target_stamp.zip(stamp_of(&lm)).map(|(t, l)| (t, Some(l))))
                        } else {
                            Loaded::Stale
                        }
                    }
                    _ => Loaded::Verified(target_stamp.map(|t| (t, None))),
                }
            };
            let key = keys.get(idx).filter(|(kf, _)| kf == &f).or_else(|| keys.iter().find(|(kf, _)| kf == &f)).and_then(|(_, k)| *k);
            // Match the kernel's metadata cache for family indexes. Paths without a
            // content key (including absent imports) also use metadata alone.
            let (loaded, content) = match key {
                Some(key) if f.file_name().is_none_or(|n| n != ink::lang::family::INDEX) => {
                    let keyed = Content::Key { key, target: expected_target() };
                    let loaded = verified_loaded(&f, &keyed);
                    // Files above the UI-thread read cap still verify against `key` here on the load thread,
                    // then fall back to metadata-only tracking so `poll()` never reads large files synchronously.
                    let over_cap = matches!(loaded, Loaded::Verified(Some(((len, ..), _))) if len > max_bytes);
                    (loaded, if over_cap { Content::Any } else { keyed })
                }
                _ => (meta_loaded(m), Content::Any),
            };
            (f, loaded, content)
        })
        .collect();
    let own_is_symlink = std::fs::symlink_metadata(&own_path).ok().is_some_and(|m| m.file_type().is_symlink());
    let own_real = real(&own_path);
    let missing_own = if own_is_symlink { !seen_paths.contains(&own_path) } else { !seen_paths.contains(&own_path) && !seen_canon.contains(&own_real) };
    if missing_own {
        let loaded = if entry_target.is_some_and(|t| own_path.canonicalize().ok().as_deref() != Some(t)) { Loaded::Stale } else { Loaded::Verified(stamp(&own_path)) };
        out.insert(0, (own_path, loaded, Content::Any));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(w: &mut Watch) -> bool {
        let began = Instant::now();
        while began.elapsed() < STEADY * 4 {
            if w.poll() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    fn read(files: &[&PathBuf]) -> Vec<(PathBuf, Option<std::fs::Metadata>)> {
        files.iter().map(|f| ((*f).clone(), std::fs::metadata(f).ok())).collect()
    }

    #[test]
    fn a_save_is_taken_once_when_the_files_stay_put() {
        let dir = std::env::temp_dir().join(format!("wfh-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (main, part, absent) = (dir.join("a.ink"), dir.join("part.ink"), dir.join("later.ink"));
        std::fs::write(&main, "(body a)").unwrap();
        std::fs::write(&part, "(body p)").unwrap();
        let files = of(&main, read(&[&part, &absent, &part]), &[], None);
        assert_eq!(files.len(), 3, "each once: {files:?}");
        let mut w = Watch::new(files);
        assert!(!settle(&mut w), "nothing changed");
        std::fs::write(&main, "(bo").unwrap();
        assert!(!w.poll(), "not taken the moment it is seen");
        std::thread::sleep(STEADY / 4);
        std::fs::write(&main, "(body a2)").unwrap();
        assert!(settle(&mut w));
        assert_eq!(std::fs::read_to_string(&main).unwrap(), "(body a2)");
        assert!(!settle(&mut w), "taken once");
        std::fs::write(&part, "(body p2 longer)").unwrap();
        assert!(settle(&mut w), "an import's save");
        std::fs::write(&absent, "(body new)").unwrap();
        assert!(settle(&mut w), "a file looked for and absent, there now");
        #[cfg(unix)]
        {
            let tmp = dir.join("a.ink.tmp");
            std::fs::write(&tmp, "(body a3)").unwrap();
            std::fs::rename(&tmp, &main).unwrap();
            assert!(settle(&mut w), "a save renamed over the file, its length the same");
        }
        w = Watch::new(of(&main, Vec::new(), &[], None));
        std::fs::write(&part, "(body p3 longer still)").unwrap();
        assert!(!settle(&mut w), "a file the load no longer rests on");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_save_while_the_model_is_made_is_taken() {
        let dir = std::env::temp_dir().join(format!("wfh-watch-mid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (main, part) = (dir.join("a.ink"), dir.join("part.ink"));
        std::fs::write(&main, "(body a)").unwrap();
        std::fs::write(&part, "(body p)").unwrap();
        let as_read = of(&main, read(&[&main]), &[], None);
        std::fs::write(&main, "(body a, saved while the boxes are made)").unwrap();
        let mut w = Watch::new(as_read);
        assert!(settle(&mut w), "a save during the first load");
        let as_read = of(&main, read(&[&main, &part]), &[], None);
        std::fs::write(&part, "(body p, saved while the boxes are made)").unwrap();
        w = Watch::new(as_read);
        assert!(settle(&mut w), "a save of a newly imported file during a reload");
        assert!(!settle(&mut w), "taken once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unchanged_bytes_with_new_stamp_skip_reload() {
        let dir = std::env::temp_dir().join(format!("wfh-watch-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("a.ink");
        let body = b"(body a)";
        std::fs::write(&main, body).unwrap();
        let key = ink::lang::Doc::content_key(body);
        let entries = of(&main, read(&[&main]), &[(main.clone(), Some(key))], None);
        let mut w = Watch::new(entries);
        // Atomic rename with identical bytes changes inode/mtime but keeps the same content key.
        let tmp = dir.join("a.ink.tmp");
        std::fs::write(&tmp, body).unwrap();
        std::fs::rename(&tmp, &main).unwrap();
        assert!(!settle(&mut w), "identical bytes should not trigger a reload");
        // Now change one byte: must trigger reload.
        std::fs::write(&main, b"(body b)").unwrap();
        assert!(settle(&mut w), "changed bytes must trigger a reload");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn undoing_a_bad_save_after_failed_reload_retriggers() {
        let dir = std::env::temp_dir().join(format!("wfh-watch-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("a.ink");
        let good = b"(body a)";
        let bad = b"(body broken";
        std::fs::write(&main, good).unwrap();
        let key = ink::lang::Doc::content_key(good);
        let mut w = Watch::new(of(&main, read(&[&main]), &[(main.clone(), Some(key))], None));
        // Save a broken version: poll triggers a reload.
        std::fs::write(&main, bad).unwrap();
        assert!(settle(&mut w), "bad save must trigger reload");
        // Reload fails and extends the watch.
        w.extend(vec![(main.clone(), Loaded::Verified(stamp(&main)), Content::Any)]);
        // Restoring the previously good bytes must still trigger a reload to clear the error.
        std::fs::write(&main, good).unwrap();
        assert!(settle(&mut w), "undoing bad save back to last good bytes must trigger reload");
        // Extending an already-watched path with `Loaded::Stale` must schedule a retry even if stamps did not change.
        w.extend(vec![(main.clone(), Loaded::Stale, Content::Any)]);
        assert!(settle(&mut w), "stale retry marker on already-watched path must trigger reload");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mid_load_edits_are_not_masked() {
        let dir = std::env::temp_dir().join(format!("wfh-watch-gap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("a.ink");
        let v1 = b"(body v1)";
        let v2 = b"(body v2 edited during load)";
        // Kernel read v1; before watch::of runs, main is edited to v2.
        let key_v1 = ink::lang::Doc::content_key(v1);
        std::fs::write(&main, v2).unwrap();
        let entries = of(&main, read(&[&main]), &[(main.clone(), Some(key_v1))], None);
        assert!(!is_unchanged(&entries[0].0, entries[0].1, &entries[0].2), "mid-load edit must not look current");
        let mut w = Watch::new(entries);
        assert!(settle(&mut w), "mid-load edit must trigger reload");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn retargeting_symlink_with_identical_bytes_triggers_reload() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("wfh-watch-sym-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a_dir, b_dir) = (dir.join("proj_a"), dir.join("proj_b"));
        std::fs::create_dir_all(&a_dir).unwrap();
        std::fs::create_dir_all(&b_dir).unwrap();
        let body = b"(body same)";
        let (a_main, b_main, link) = (a_dir.join("main.ink"), b_dir.join("main.ink"), dir.join("current.ink"));
        std::fs::write(&a_main, body).unwrap();
        std::fs::write(&b_main, body).unwrap();
        symlink(&a_main, &link).unwrap();
        let key = ink::lang::Doc::content_key(body);
        let mut w = Watch::new(of(&link, read(&[&link]), &[(link.clone(), Some(key))], link.canonicalize().ok().as_deref()));
        assert!(!settle(&mut w), "steady symlink should not reload");
        let tmp_link = dir.join("current.ink.tmp");
        symlink(&b_main, &tmp_link).unwrap();
        std::fs::rename(&tmp_link, &link).unwrap();
        assert!(settle(&mut w), "retargeting symlink to a different project tree must trigger reload even with identical bytes");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn fifo_does_not_block_content_check() {
        let dir = std::env::temp_dir().join(format!("wfh-watch-fifo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("a.ink");
        let body = b"(body a)";
        std::fs::write(&main, body).unwrap();
        let key = ink::lang::Doc::content_key(body);
        let entries = of(&main, read(&[&main]), &[(main.clone(), Some(key))], None);
        std::fs::remove_file(&main).unwrap();
        let status = std::process::Command::new("mkfifo").arg(&main).status().unwrap();
        assert!(status.success(), "mkfifo failed");
        assert!(!is_unchanged(&entries[0].0, entries[0].1, &entries[0].2), "FIFO must report changed without blocking");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_over_cap_fall_back_without_reload_loop() {
        let dir = std::env::temp_dir().join(format!("wfh-watch-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let main = dir.join("big.ink");
        let body = b"(body larger-than-test-cap)";
        std::fs::write(&main, body).unwrap();
        let key = ink::lang::Doc::content_key(body);
        let entries = of_with_cap(&main, read(&[&main]), &[(main.clone(), Some(key))], None, 8);
        assert_eq!(entries[0].2, Content::Any);
        assert!(is_unchanged(&entries[0].0, entries[0].1, &entries[0].2), "steady over-cap file must stay current");
        let mut w = Watch::new(entries);
        assert!(!settle(&mut w), "steady over-cap file must not reload indefinitely");
        std::fs::write(&main, b"(body edited-big)").unwrap();
        assert!(settle(&mut w), "editing over-cap file must still reload");
        // Mid-load save that grows past the cap must NOT be accepted as the baseline for the old key.
        let small_key = ink::lang::Doc::content_key(b"(body s)");
        let stale_entries = of_with_cap(&main, read(&[&main]), &[(main.clone(), Some(small_key))], None, 8);
        assert!(!is_unchanged(&stale_entries[0].0, stale_entries[0].1, &stale_entries[0].2), "mid-load over-cap save must not look current");
        let mut w = Watch::new(stale_entries);
        assert!(settle(&mut w), "mid-load over-cap save must trigger reload");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn mid_load_symlink_retarget_and_aliases_are_caught() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("wfh-watch-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a_dir, b_dir) = (dir.join("proj_a"), dir.join("proj_b"));
        std::fs::create_dir_all(&a_dir).unwrap();
        std::fs::create_dir_all(&b_dir).unwrap();
        let body = b"(body same)";
        let (a_main, b_main, link, alias) = (a_dir.join("main.ink"), b_dir.join("main.ink"), dir.join("current.ink"), dir.join("alias.ink"));
        std::fs::write(&a_main, body).unwrap();
        std::fs::write(&b_main, body).unwrap();
        symlink(&a_main, &link).unwrap();
        let pre_load_target = link.canonicalize().unwrap();
        // Retarget symlink during load before watch::of runs.
        let tmp_link = dir.join("current.ink.tmp");
        symlink(&b_main, &tmp_link).unwrap();
        std::fs::rename(&tmp_link, &link).unwrap();
        let key = ink::lang::Doc::content_key(body);
        let entries = of(&link, read(&[&link]), &[(link.clone(), Some(key))], Some(&pre_load_target));
        assert!(!is_unchanged(&entries[0].0, entries[0].1, &entries[0].2), "mid-load symlink retarget must not look current");
        let mut w = Watch::new(entries);
        assert!(settle(&mut w), "mid-load symlink retarget must trigger reload");

        // Alias symlink pointing at the same canonical file must not be dropped by dedup.
        symlink(&b_main, &alias).unwrap();
        let entries = of(&b_main, read(&[&b_main, &alias]), &[(b_main.clone(), Some(key)), (alias.clone(), Some(key))], b_main.canonicalize().ok().as_deref());
        assert_eq!(entries.len(), 2, "distinct symlink alias must survive dedup");
        let mut w = Watch::new(entries);
        let tmp_alias = dir.join("alias.ink.tmp");
        symlink(&a_main, &tmp_alias).unwrap();
        std::fs::rename(&tmp_alias, &alias).unwrap();
        assert!(settle(&mut w), "retargeting alias symlink must trigger reload");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_entry_path_and_chmod_restore_work() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wfh-watch-unix-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let non_utf8 = dir.join(OsStr::from_bytes(b"part-\xff.ink"));
        let body = b"(body raw)";
        let key = match std::fs::write(&non_utf8, body) {
            Ok(()) => Some(ink::lang::Doc::content_key(body)),
            // APFS rejects this filename with EILSEQ. Watch the failed entry.
            #[cfg(target_os = "macos")]
            Err(e) if e.raw_os_error() == Some(92) => None,
            Err(e) => panic!("{e}"),
        };
        let entries = of(&non_utf8, read(&[&non_utf8]), &[(non_utf8.clone(), key)], non_utf8.canonicalize().ok().as_deref());
        assert_eq!(entries.len(), 1, "non-UTF-8 entry path must not be duplicated");
        let mut w = Watch::new(entries);
        assert!(!settle(&mut w), "steady non-UTF-8 entry path must not reload");

        // Restoring read permission via chmod must trigger reload on a metadata-watched failed entry.
        let locked = dir.join("locked.ink");
        std::fs::write(&locked, body).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let mut w = Watch::new(vec![(locked.clone(), Loaded::Verified(stamp(&locked)), Content::Any)]);
        assert!(!settle(&mut w), "unchanged locked file should stay steady");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(settle(&mut w), "chmod restoring access must trigger reload");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chunked_hash_matches_doc_content_key_and_family_entries_stay_steady() {
        let dir = std::env::temp_dir().join(format!("wfh-watch-chunk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Multi-chunk (> 64 KiB) file must match `Doc::content_key` identically.
        let big = dir.join("chunked.ink");
        let payload: Vec<u8> = (0..150_000u32).map(|i| (i.wrapping_mul(31) ^ (i >> 7)) as u8).collect();
        std::fs::write(&big, &payload).unwrap();
        let expected_key = ink::lang::Doc::content_key(&payload);
        let st = stamp(&big).unwrap().0;
        assert_eq!(content_key_matching(&big, st, None), Some(expected_key));
        // Existing `families.json/` dir, cached `families.json`, and existing physical `member.ink`
        // recorded with `None` all track by metadata and stay steady without reload loops.
        let fam_dir = dir.join("families.json");
        std::fs::create_dir_all(&fam_dir).unwrap();
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let fam_file = sub.join("families.json");
        let member_file = sub.join("member.ink");
        std::fs::write(&fam_file, br#"{"widget":{"members":{"member":{}}}}"#).unwrap();
        std::fs::write(&member_file, b"(body m)").unwrap();
        let stale_key = ink::lang::Doc::content_key(b"{}");
        let entries = of(
            &big,
            read(&[&big, &fam_dir, &fam_file, &member_file]),
            &[(big.clone(), Some(expected_key)), (fam_dir.clone(), None), (fam_file.clone(), Some(stale_key)), (member_file.clone(), None)],
            None,
        );
        assert_eq!(entries[1].2, Content::Any);
        assert_eq!(entries[2].2, Content::Any);
        assert_eq!(entries[3].2, Content::Any);
        let mut w = Watch::new(entries);
        assert!(!settle(&mut w), "family index and None-keyed entries must not reload-loop");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
