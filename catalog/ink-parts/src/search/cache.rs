use super::{Map, frames, in_catalog, scan};
use ink::InkError;
use ink::graph::{Fingerprint, mix64};
use ink_parts_search::{self as search, Part};
use rayon::prelude::*;
use std::collections::HashMap;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

const INDEX_KIND: &str = "parts-search";
/// The bytes of packs kept, the most lately used first, and always the one just written: a pack
/// for each catalog, or state of one, searched lately.
const PACKS_BYTES: u64 = 1 << 30;

/// The content key of each file shown parts were loaded from, read once an answer (or export)
/// however many parts read it.
type FileKey = Result<u128, std::io::ErrorKind>;
pub(super) type Seen = Mutex<HashMap<PathBuf, Arc<OnceLock<FileKey>>>>;

pub(super) struct Kept {
    root: PathBuf,
    pub(super) since: Since,
    pub(super) catalog: search::Catalog,
    families: Option<Families>,
    loaded: Vec<OnceLock<Map>>,
}

/// Each directory can be scanned independently, except for root files such
/// as held.json and source-tiers.json that apply across the catalog.
#[derive(Default)]
struct Families {
    files: u128,
    dirs: HashMap<String, u128>,
}

impl Families {
    fn reuse(&self, previous: Kept) -> HashMap<String, Vec<Part>> {
        let mut kept = HashMap::new();
        if let Some(old) = previous.families
            && self.files == old.files
        {
            for p in previous.catalog.parts {
                if self.dirs.get(p.family()).is_some_and(|s| old.dirs.get(p.family()) == Some(s)) {
                    kept.entry(p.family().to_string()).or_insert_with(Vec::new).push(p);
                }
            }
        }
        kept
    }
}

impl Kept {
    pub(super) fn now(root: &Path) -> Result<(Arc<Kept>, bool), InkError> {
        static KEPT: Mutex<Option<Arc<Kept>>> = Mutex::new(None);
        let kept = || KEPT.lock().unwrap_or_else(|e| e.into_inner());
        // Rayon reentrancy: never scan or stamp while holding a lock (a waiting
        // thread can be handed that work on its own stack). Two searches may both read.
        let previous = kept().take().filter(|c| c.root == root);
        if let Some(c) = &previous
            && c.since.unchanged(root)
        {
            kept().get_or_insert_with(|| c.clone());
            return Ok((c.clone(), true));
        }
        let (key, before) = search_index_key(root);
        let (c, was) = Kept::read(root, key, before, previous.and_then(Arc::into_inner))?;
        let c = Arc::new(c);
        *kept() = Some(c.clone());
        Ok((c, was))
    }

    /// The catalog read (`before`: its stamps as its index was keyed), and whether from its pack.
    pub(super) fn read(root: &Path, key: Option<u128>, before: Option<Snapshot>, previous: Option<Kept>) -> Result<(Kept, bool), InkError> {
        // Even with no disk cache, check that the scan held still.
        let before = before.or_else(|| snapshot(root));
        let before_timed = before.as_ref().map(|s| s.timed);
        // A long-lived tool can move unchanged records into its next index. Rebuild
        // the word index and drop all loaded models, whose imports may cross families.
        let reuse = before.as_ref().zip(previous).map(|(s, old)| s.families.reuse(old)).unwrap_or_default();
        let (catalog, was, steady) = search_index_at(root, key.and_then(pack_path).as_deref(), before_timed, reuse)?;
        // A catalog changed as it was read (a directory moved away and back) answers this search
        // alone: stamped as none, it is read again for the next.
        let (since, families) = match before {
            Some(s) if steady => (s.since, Some(s.families)),
            _ => (Since::Stamped(None), None),
        };
        let loaded = catalog.parts.iter().map(|_| OnceLock::new()).collect();
        Ok((Kept { root: root.to_path_buf(), since, catalog, families, loaded }, was))
    }

    /// A shown part's params and frames, and whether this answer read them (loaded the part,
    /// or read what a load of it stored: ink's cache, while every file it read is unchanged).
    pub(super) fn loaded(&self, p: &Part, seen: &Seen) -> (Map, bool) {
        let Some(at) = self.catalog.parts.iter().position(|q| std::ptr::eq(q, p)) else { return Default::default() };
        if let Some(m) = self.loaded[at].get() {
            return (m.clone(), false);
        }
        // Loaded before taking the OnceLock, so no load waits on another in the same pool.
        let (m, hash, _, read) = frames::kept_frames(&self.root, p, seen, false);
        let m = if hash.is_none() || frames::outside(&self.root, &read).is_some() { m } else { self.loaded[at].get_or_init(|| m).clone() };
        (m, true)
    }
}

// Neither inotify nor stamps reliably see another machine's writes on a network filesystem.
pub(super) enum Since {
    #[cfg(target_os = "linux")]
    Watched {
        fd: std::os::fd::OwnedFd,
        root_id: (u64, u64),
        entries: u128,
    },
    Stamped(Option<u128>),
}

impl Since {
    #[cfg(test)]
    pub(super) fn now(root: &Path) -> Since {
        snapshot(root).map_or(Self::Stamped(None), |s| s.since)
    }

    pub(super) fn unchanged(&self, root: &Path) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            Since::Watched { fd, root_id, entries } => {
                // A watch catches ordinary writes even on coarse clocks. Also check the
                // stamps: writes through a new hard link can miss the directory entirely.
                if stamp(root, false) != Some(*entries) {
                    return false;
                }
                // Renaming an ancestor leaves the original watch in place on the old tree.
                if !root.symlink_metadata().is_ok_and(|m| (m.dev(), m.ino()) == *root_id) {
                    return false;
                }
                use std::os::fd::AsRawFd;
                let mut b = [0u8; 4096];
                let mut ignored = true;
                loop {
                    // SAFETY: reads into a buffer of the length given.
                    let n = unsafe { libc::read(fd.as_raw_fd(), b.as_mut_ptr().cast(), b.len()) };
                    if n <= 0 {
                        return ignored && n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock;
                    }
                    // struct inotify_event: wd, mask, cookie, len (u32 each), then a NUL-padded name.
                    let mut at = 0;
                    while at + 16 <= n as usize {
                        let len = u32::from_ne_bytes(b[at + 12..at + 16].try_into().unwrap()) as usize;
                        let name = b[at + 16..(at + 16 + len).min(n as usize)].split(|c| *c == 0).next().unwrap_or_default();
                        ignored &= !name.is_empty() && !std::str::from_utf8(name).is_ok_and(in_catalog);
                        at += 16 + len;
                    }
                }
            }
            Since::Stamped(s) => s.is_some() && stamp(root, false) == *s,
        }
    }
}

#[cfg(target_os = "linux")]
fn watch(root: &Path) -> Option<(std::os::fd::OwnedFd, (u64, u64))> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    let meta = root.symlink_metadata().ok()?;
    if !meta.is_dir() {
        return None;
    }
    // SAFETY: a new descriptor, owned here, or -1.
    let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    // SAFETY: `fd >= 0` is a newly created inotify descriptor not owned elsewhere.
    let fd = (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })?;
    add_watch(fd.as_raw_fd(), root)?;
    Some((fd, (meta.dev(), meta.ino())))
}

#[cfg(target_os = "linux")]
fn add_watch(fd: i32, path: &Path) -> Option<()> {
    use std::os::unix::ffi::OsStrExt;
    let mask = libc::IN_MODIFY | libc::IN_ATTRIB | libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: an inotify descriptor and a NUL-terminated path.
    ((unsafe { libc::inotify_add_watch(fd, path.as_ptr(), mask) }) >= 0).then_some(())
}

fn stamp_times(fp: &mut Fingerprint, m: &std::fs::Metadata) -> Option<()> {
    #[cfg(unix)]
    fp.word(m.mtime() as u64).word(m.mtime_nsec() as u64).word(m.ctime() as u64).word(m.ctime_nsec() as u64);
    #[cfg(not(unix))]
    fp.key(m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos());
    Some(())
}

pub(super) fn stamp(dir: &Path, dir_times: bool) -> Option<u128> {
    walk(dir, None, None, dir_times).map(|s| s[usize::from(dir_times)])
}

#[cfg(test)]
pub(super) fn stamps(dir: &Path) -> Option<[u128; 2]> {
    walk(dir, None, None, true)
}

/// The first stamp notices changed entries between queries. The second also
/// includes directory times (moved away and back during a scan) and, for a
/// rebuild or a pack key, the bytes the index depends on.
fn walk(dir: &Path, families: Option<&Mutex<Families>>, _inotify_fd: Option<i32>, content: bool) -> Option<[u128; 2]> {
    let entries = std::fs::read_dir(dir).ok()?.collect::<Result<Vec<_>, _>>().ok()?;
    let [entries_only, timed] = entries
        .par_iter()
        .filter(|e| e.file_name().to_str().is_some_and(in_catalog))
        .map(|e| {
            let mut fp = Fingerprint::default();
            fp.raw(e.file_name().as_encoded_bytes());
            let m = e.metadata().ok()?;
            #[cfg(target_os = "linux")]
            if let Some(fd) = _inotify_fd {
                if m.is_symlink() {
                    return None;
                }
                if m.is_dir() {
                    add_watch(fd, &e.path())?;
                }
            }
            let m = if m.is_symlink() { std::fs::metadata(e.path()).ok()? } else { m };
            #[cfg(unix)]
            fp.word(m.dev()).word(m.ino()).word(m.mode() as u64);
            let mut timed = fp;
            if m.is_dir() {
                let [a, b] = walk(&e.path(), None, _inotify_fd, content)?;
                fp.word(1).key(a);
                timed.word(1).key(b);
            } else {
                for fp in [&mut fp, &mut timed] {
                    stamp_times(fp.word(2).word(m.len()), &m)?;
                }
                // A writable mapping can change bytes without changing either timestamp.
                // Never carry such records across a refresh. Check holds on every query.
                let name = e.file_name();
                let name = name.to_str()?;
                if m.is_file() && (name == "held.json" || (content && (name.ends_with(".ink") || name.ends_with(".json")))) {
                    let sum = checksum(&std::fs::read(e.path()).ok()?);
                    timed.raw(&sum);
                    if name == "held.json" {
                        fp.raw(&sum);
                    }
                }
            }
            if let Some(families) = families {
                let mut f = families.lock().unwrap();
                if m.is_dir() {
                    f.dirs.insert(e.file_name().into_string().ok()?, timed.value());
                } else {
                    f.files = f.files.wrapping_add(timed.value());
                }
            }
            Some([fp.value(), timed.value()])
        })
        .try_reduce(|| [0, 0], |a, b| Some([a[0].wrapping_add(b[0]), a[1].wrapping_add(b[1])]))?;
    let mut fp = Fingerprint::default();
    stamp_times(fp.key(timed), &dir.metadata().ok()?)?;
    Some([entries_only, fp.value()])
}

pub(super) struct Snapshot {
    since: Since,
    pub(super) timed: u128,
    families: Families,
}

pub(super) fn snapshot(root: &Path) -> Option<Snapshot> {
    #[cfg(target_os = "linux")]
    if let Some((fd, root_id)) = watch(root) {
        use std::os::fd::AsRawFd;
        let families = Mutex::default();
        if let Some([entries, timed]) = walk(root, Some(&families), Some(fd.as_raw_fd()), true) {
            return Some(Snapshot { since: Since::Watched { fd, root_id, entries }, timed, families: families.into_inner().unwrap() });
        }
    }
    let families = Mutex::default();
    let [entries, timed] = walk(root, Some(&families), None, true)?;
    Some(Snapshot { since: Since::Stamped(Some(entries)), timed, families: families.into_inner().unwrap() })
}

/// The index's key and the catalog as it was keyed, from one walk.
pub(super) fn search_index_key(root: &Path) -> (Option<u128>, Option<Snapshot>) {
    let mut before = None;
    // Made by this crate's code alone (with ink and parts-search under it):
    // read_parts reads records and parses them, and loads no part in a registry.
    let key = ink::cache::ask(crate::code(), INDEX_KIND, |fp| {
        before = snapshot(root);
        before.as_ref().is_some_and(|s| {
            fp.raw(root.as_os_str().as_encoded_bytes()).key(s.timed);
            true
        })
    });
    (key, before)
}

/// Where the index of a catalog keyed `key` is kept: ink's cache (none under INK_NO_CACHE).
pub(super) fn pack_path(key: u128) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    ink::cache::enabled().then(|| base.join("ink").join(INDEX_KIND).join(format!("{key:032x}.pack")))
}

/// The catalog at `root`, from the pack at `path` if it is one, else read and packed there
/// (`before`: the catalog's stamp as it was keyed); whether from the pack, and whether it held
/// still as it was read (stamped the same after, every file read), as a pack is.
pub(super) fn search_index_at(root: &Path, path: Option<&Path>, before: Option<u128>, reuse: HashMap<String, Vec<Part>>) -> Result<(search::Catalog, bool, bool), InkError> {
    if let Some(c) = path.and_then(read_pack) {
        return Ok((c, true, true));
    }
    let reads = scan::Reads::default();
    // An in-memory refresh should not rewrite the entire pack after every edit.
    // The next cold process will pack the catalog if it still needs this version.
    let cold = reuse.is_empty();
    let mut catalog = search::Catalog::new(scan::read_families(root, &reads, reuse)?);
    // Re-stamped, so a catalog changed as it was read is neither kept nor stored under the old key.
    let steady = !reads.failed.load(Ordering::Relaxed) && before.is_none_or(|b| stamp(root, true) == Some(b));
    if let Some(path) = path
        && cold
        && before.is_some()
        && steady
        && let Some(bytes) = catalog.pack()
        && write_pack(path, &bytes)
        && let Some(packed) = search::Catalog::unpack_known(bytes)
    {
        // Kept as the next process reads it, the pack in place; the records' JSON freed aside.
        let read = std::mem::replace(&mut catalog, packed);
        std::thread::spawn(move || drop(read));
    }
    Ok((catalog, false, steady))
}

/// A pack's bytes, then this of them: a sum of 8-byte words, each mixed with its place, so
/// cores share it.
fn checksum(bytes: &[u8]) -> [u8; 16] {
    const BLOCK: usize = 1 << 20;
    let (a, b) = bytes
        .par_chunks(BLOCK)
        .enumerate()
        .map(|(k, block)| {
            let (words, tail) = block.as_chunks::<8>();
            let mut last = [0u8; 8];
            last[..tail.len()].copy_from_slice(tail);
            let last = (!tail.is_empty()).then_some(&last);
            words.iter().chain(last).enumerate().fold((0u64, 0u64), |(a, b), (i, w)| {
                let (w, i) = (u64::from_le_bytes(*w), (k * BLOCK / 8 + i) as u64);
                (
                    a.wrapping_add(mix64(w ^ i.wrapping_mul(0x9e37_79b9_7f4a_7c15))),
                    b.wrapping_add(mix64(w.rotate_left(32) ^ i.wrapping_mul(0xc2b2_ae3d_27d4_eb4f) ^ 0x2545_f491_4f6c_dd1d)),
                )
            })
        })
        .reduce(|| (0, 0), |x, y| (x.0.wrapping_add(y.0), x.1.wrapping_add(y.1)));
    Fingerprint::default().word(bytes.len() as u64).word(a).word(b).value().to_le_bytes()
}

/// Read on every core, each its own part of the file; none unless whole and as written, or past
/// the packs' budget (no pack kept is).
fn read_pack(path: &Path) -> Option<search::Catalog> {
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut bytes = vec![0u8; usize::try_from(len).ok().filter(|_| len <= PACKS_BYTES)?];
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        const BLOCK: usize = 4 << 20;
        bytes.par_chunks_mut(BLOCK).enumerate().try_for_each(|(i, b)| file.read_exact_at(b, (i * BLOCK) as u64)).ok()?;
    }
    #[cfg(not(unix))]
    std::io::Read::read_exact(&mut &file, &mut bytes).ok()?;
    let body = bytes.len().checked_sub(16)?;
    (checksum(&bytes[..body]) == bytes[body..]).then_some(())?;
    // Used: the newest kept (write_pack), as ink's cache keeps what it reads.
    if let Ok(f) = std::fs::File::options().append(true).open(path) {
        _ = f.set_modified(std::time::SystemTime::now());
    }
    bytes.truncate(body);
    // pack validated the JSON and the checksum covers it. Still check the layout and indices.
    search::Catalog::unpack_known(bytes)
}

/// Written whole then renamed into place, so a reader never sees part of one; then the
/// packs least lately used past PACKS_BYTES are removed.
fn write_pack(path: &Path, bytes: &[u8]) -> bool {
    use std::io::Write;
    let Some(dir) = path.parent() else { return false };
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    let tmp = path.with_extension(format!("{}.{}.tmp", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)));
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.write_all(&checksum(bytes))?;
        std::fs::rename(&tmp, path)
    };
    if write().is_err() {
        _ = std::fs::remove_file(&tmp);
        return false;
    }
    let mut packs: Vec<(std::time::SystemTime, u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "pack"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    packs.sort_by_key(|p| std::cmp::Reverse(p.0));
    let mut kept = 0;
    for (_, len, p) in packs {
        kept += len;
        if kept > PACKS_BYTES && p != path {
            _ = std::fs::remove_file(p);
        }
    }
    true
}
