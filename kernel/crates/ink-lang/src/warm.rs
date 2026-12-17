//! A file loaded again picks up where its last load stood.
//!
//! A load of a file keeps two copies of its document: one as it stood after the file's last
//! top-level `import` (most of a large assembly's load: every part it imports, read and built),
//! and one as it stood after all its forms, before its packages finish it (`Package::finish`,
//! which may keep the load's source: `Reader::reloader`). A later load of the same file, under
//! the same settings, whose every file read reads the same (byte for byte, at the same real path,
//! and each file then absent still absent) starts from one: from the copy after its forms where
//! the file's text is the same, its packages finishing it again; else from the copy after its
//! imports where its text up to there is the same, running only the rest of the file. What it
//! makes is what a load from the start makes: the same steps, from the same state, on the same
//! inputs. A load with coordinates of an assembly (`Reload::with_coordinates`) steps otherwise
//! only from where that assembly is built (`building_target`), so it starts from the copy after
//! the imports of a load without them (and that one from its copy) where no import built an
//! assembly of either's name (as states, `Reload::with_states`, it differs from the start), and
//! whether either claims materials. `INK_NO_CACHE` turns it off.

use super::*;
use rayon::prelude::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// The file whose load this is: the first after `std` (`Doc::empty`).
pub(super) const ROOT: u32 = 1;

/// Copies kept at most: two a file (after its imports, and finished), for the files of a
/// project opened in turn. (More under test, where loads of other tests run between a test's.)
pub(super) const MOST: usize = if cfg!(test) { 512 } else { 16 };

/// Graph nodes the copies kept hold at most, together: what bounds their memory (a node and
/// what is kept with it, about 150 bytes: some 1.8 GB). A large assembly's two copies (1.7
/// million nodes each) fit three times over; a copy larger than all of it is not kept.
pub(super) const NODES: usize = 12_000_000;

#[cfg(test)]
thread_local! {
    /// This thread's loads neither keep nor start from a copy: the loads from the start they are checked against.
    pub(super) static COLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Everything a load's start depends on besides its file's text and the files it reads.
#[derive(Clone, PartialEq)]
pub(super) struct Key {
    registry: usize,
    path: PathBuf,
    real: PathBuf,
    name: String,
    base: PathBuf,
    dirs: Vec<PathBuf>,
    given_dirs: Vec<PathBuf>,
    overrides: String,
    claim_materials: bool,
    drawing: bool,
    coordinates_of: Option<String>,
    states: bool,
}

impl Key {
    /// The same load's forms but for the assembly it holds coordinates of (not as states: a
    /// package's form reads that as it loads, `Doc::states`), and whether its materials are
    /// claimed: only the checks after its forms read that (`check_conditions`, its views).
    fn plain(&self) -> Key {
        Key { coordinates_of: None, claim_materials: false, ..self.clone() }
    }
}

#[cfg(unix)]
type FileStamp = (u64, u64, u64, std::time::SystemTime, i64, i64);
#[cfg(not(unix))]
type FileStamp = (u64, std::time::SystemTime);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino(), meta.len(), meta.modified().ok()?, meta.ctime(), meta.ctime_nsec()))
    }
    #[cfg(not(unix))]
    {
        Some((meta.len(), meta.modified().ok()?))
    }
}

fn stamp_old_enough(stamp: &FileStamp) -> bool {
    let now = std::time::SystemTime::now();
    #[cfg(unix)]
    {
        let mtime_ok = now.duration_since(stamp.3).is_ok_and(|d| d.as_secs() >= 2);
        let ctime = std::time::UNIX_EPOCH + std::time::Duration::new(stamp.4.max(0) as u64, stamp.5.max(0) as u32);
        let ctime_ok = now.duration_since(ctime).is_ok_and(|d| d.as_secs() >= 2);
        mtime_ok && ctime_ok
    }
    #[cfg(not(unix))]
    {
        now.duration_since(stamp.1).is_ok_and(|d| d.as_secs() >= 2)
    }
}

pub(super) struct Kept {
    key: Key,
    /// After all the file's forms (`Doc::finished`), not after its imports.
    whole: bool,
    /// The file's text before the first form not run: all of it, after all its forms.
    text: String,
    /// Its top-level forms run.
    run: usize,
    /// Each name looked up among the file's later definitions (`SourceFile::ahead`,
    /// `declared`) while they ran, with what it found: the rest of the file can change those.
    asked: Vec<(String, Option<u32>, bool)>,
    /// Each file read but the file itself, its real path, its content key (`None`: absent), and metadata stamp.
    reads: Vec<(PathBuf, PathBuf, Option<u128>, Option<FileStamp>)>,
    /// The assemblies built where they are defined (`Doc::defined`): a load with coordinates of
    /// none of them steps as a load without, as far as this copy.
    defined: Vec<String>,
    polygons: profile::Solved,
    /// Its graph's nodes: its share of `NODES`.
    nodes: usize,
    doc: Mutex<Doc>,
}

/// The copies kept, the last used last.
static KEPT: Mutex<Vec<std::sync::Arc<Kept>>> = Mutex::new(Vec::new());

pub(super) fn kept() -> std::sync::MutexGuard<'static, Vec<std::sync::Arc<Kept>>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

static WHOLE: AtomicU64 = AtomicU64::new(0);
static RESUMED: AtomicU64 = AtomicU64::new(0);
static COLD_LOADS: AtomicU64 = AtomicU64::new(0);

/// What the process's warm loads have done: loads of a file that started from a copy of a load
/// of it after all its forms (`whole`) or after its imports (`resumed`), loads from the start
/// that could have started from one (`cold`), and the copies held now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WarmStats {
    pub whole: u64,
    pub resumed: u64,
    pub cold: u64,
    pub kept: usize,
    pub kept_nodes: usize,
}

/// This process's warm-load counts, and what its cache holds.
pub fn warm_stats() -> WarmStats {
    let all = kept();
    WarmStats {
        whole: WHOLE.load(Ordering::Relaxed),
        resumed: RESUMED.load(Ordering::Relaxed),
        cold: COLD_LOADS.load(Ordering::Relaxed),
        kept: all.len(),
        kept_nodes: all.iter().map(|k| k.nodes).sum(),
    }
}

/// Drops the copies kept of loads of `path` (as given or its real path), or every copy for
/// `None`: their memory back, and the next load of each from the start.
pub fn forget_warm(path: Option<&Path>) {
    let real = path.map(canonical);
    // Freed with the cache unlocked: a document takes a while to free.
    let gone: Vec<_> = kept().extract_if(.., |k| path.is_none_or(|p| k.key.path == p || real.as_deref() == Some(k.key.real.as_path()))).collect();
    drop(gone);
}

/// `k` kept, the last used; another copy of the same kind of the same load, and the least
/// recently used past `MOST` or `NODES`, dropped.
fn admit(k: std::sync::Arc<Kept>) {
    if k.nodes > NODES {
        return;
    }
    let gone = {
        let mut all = kept();
        let mut gone: Vec<_> = all.extract_if(.., |o| o.key == k.key && o.whole == k.whole).collect();
        while !all.is_empty() && (all.len() >= MOST || all.iter().map(|o| o.nodes).sum::<usize>() + k.nodes > NODES) {
            gone.push(all.remove(0));
        }
        all.push(k);
        gone
    };
    // Freed off this load's path: a document takes a while to free.
    if !gone.is_empty() {
        std::thread::spawn(move || drop(gone));
    }
}

impl Kept {
    /// A load under `key` stands where this copy does after the same forms: its key's, or one
    /// the same but for coordinates (`plain`), where neither load's coordinates are of an
    /// assembly built by then (`building_target`: the one step coordinates change).
    fn fits(&self, key: &Key) -> bool {
        let plain_so_far = |k: &Key| k.coordinates_of.as_ref().is_none_or(|t| !self.defined.contains(t));
        self.key == *key || (self.key.plain() == key.plain() && plain_so_far(&self.key) && plain_so_far(key))
    }
}

/// The copies of `key`'s loads, used now: kept longest.
fn used(key: &Key) {
    let mut all = kept();
    let mut mine: Vec<_> = all.extract_if(.., |o| o.key == *key).collect();
    all.append(&mut mine);
}

/// Each file read but the root, once, with its real path.
fn reads_of(d: &Doc) -> Vec<(PathBuf, PathBuf, Option<u128>, Option<FileStamp>)> {
    // Each once (a family's index is read for each member): a path read at two contents is
    // two entries, which no later load matches.
    let mut reads: Vec<_> = d.files_to_watch().skip(1).cloned().collect();
    reads.sort();
    reads.dedup();
    // Resolve canonical paths on the load's thread so `LOADING`'s canonical cache hits in O(1).
    let with_real: Vec<(PathBuf, PathBuf, Option<u128>)> = reads
        .into_iter()
        .map(|(p, k)| {
            let r = real(&p);
            (p, r, k)
        })
        .collect();
    with_real
        .into_par_iter()
        .map(|(p, r, k)| {
            let s = k.and_then(|_| file_stamp(&p));
            (p, r, k, s)
        })
        .collect()
}

/// The real path of a file, absent or not (`canonical`).
fn real(path: &Path) -> PathBuf {
    canonical(path)
}

fn unchanged((path, was_real, key, saved_stamp): &(PathBuf, PathBuf, Option<u128>, Option<FileStamp>)) -> bool {
    match key {
        Some(_) => {
            if let Some(saved) = saved_stamp
                && let Some(now_stamp) = file_stamp(path)
                && now_stamp == *saved
                && stamp_old_enough(&now_stamp)
            {
                return real(path) == *was_real;
            }
            std::fs::read(path).ok().map(|b| Doc::content_key(&b)) == *key && real(path) == *was_real
        }
        // Absent as `import_path` and `member_of` see it: nothing there, not even a directory.
        None => std::fs::metadata(path).is_err() && real(path) == *was_real,
    }
}

/// The byte offset of `(line, col)` (both from 1, `col` in characters) in `src`.
fn offset(src: &str, line: u32, col: u32) -> usize {
    let (mut l, mut c) = (1, 1);
    for (i, ch) in src.char_indices() {
        if (l, c) == (line, col) {
            return i;
        }
        if ch == '\n' {
            (l, c) = (l + 1, 1);
        } else {
            c += 1;
        }
    }
    src.len()
}

impl Doc {
    /// What a load of `origin` keeps and starts from: none for a family member or a source not
    /// read from a file, or with `INK_NO_CACHE`.
    pub(super) fn warm_key(&self, origin: &Origin) -> Option<Key> {
        #[cfg(test)]
        if COLD.get() {
            return None;
        }
        (origin.from_file && origin.member.is_none() && ink_kernel::cache::enabled()).then(|| Key {
            registry: self.registry as *const Registry as usize,
            path: origin.path.clone(),
            real: real(&origin.path),
            name: origin.name.clone(),
            base: origin.base.clone(),
            dirs: import_dirs(),
            given_dirs: origin.import_dirs.clone(),
            overrides: format!("{:?}", self.overrides),
            claim_materials: self.claim_materials,
            drawing: self.drawing.is_some(),
            coordinates_of: self.coordinates_of.clone(),
            states: self.states,
        })
    }

    /// A name looked up among the loaded file's own later definitions.
    pub(super) fn asked_ahead(&self, name: &str) {
        if self.scope.file == ROOT && !self.root_asked.borrow().contains(name) {
            self.root_asked.borrow_mut().insert(name.to_string());
        }
    }

    /// A copy of a load after all its forms that fits a load of `origin` under `key`, if one is
    /// kept: the same file, text and settings, every file it read reading the same.
    pub(super) fn finished(key: &Key, origin: &Origin) -> Option<Doc> {
        let k = kept().iter().rev().find(|k| k.whole && k.key == *key && k.text == origin.src).cloned()?;
        if !k.reads.par_iter().all(unchanged) {
            return None;
        }
        let mut d = k.doc.lock().unwrap_or_else(|e| e.into_inner()).clone();
        used(key);
        // This load's own source, with what the copy's had solved.
        k.polygons.copy_into(&origin.polygons);
        d.source = Some(origin.clone());
        d.resumed = k.run;
        WHOLE.fetch_add(1, Ordering::Relaxed);
        Some(d)
    }

    /// A load that could have started from a copy counted: from one after its imports, or from the start.
    pub(super) fn count_warm(&self) {
        (if self.resumed == 0 { &COLD_LOADS } else { &RESUMED }).fetch_add(1, Ordering::Relaxed);
    }

    /// A copy of this load after all its forms kept, for a load of the same text to start from.
    pub(super) fn keep_finished(&mut self, key: Key) {
        if !self.refused.is_empty() || self.holds_source {
            return;
        }
        let Some(source) = self.source.take() else { return };
        let polygons = profile::Solved::default();
        source.polygons.copy_into(&polygons);
        let (reads, text, run, nodes) = (reads_of(self), source.src.clone(), self.root_forms, self.g.nodes.len());
        let doc = self.clone();
        self.source = Some(source);
        let defined = doc.defined.clone();
        admit(std::sync::Arc::new(Kept { key, whole: true, text, run, asked: Vec::new(), reads, defined, polygons, nodes, doc: Mutex::new(doc) }));
    }

    /// The loaded file's forms, run from where a kept copy stands when one fits, and a copy
    /// kept after its last import.
    pub(super) fn run_root(&mut self, forms: &[Sexp], base: &Path, src: &str) -> R<()> {
        self.root_forms = forms.len();
        let Some(key) = self.warm.take() else { return self.run_forms(forms, base) };
        let Some(upto) = forms.iter().rposition(|f| f.list().and_then(|l| l.first()).and_then(Sexp::sym) == Some("import")).map(|i| i + 1) else {
            return self.run_forms(forms, base);
        };
        let from = self.resume(&key, src);
        (self.resumed, self.root_forms) = (from, forms.len());
        if from < upto {
            self.run_forms(&forms[from..upto], base)?;
            if self.refused.is_empty() && !self.holds_source {
                self.keep(key, forms, src, upto);
            }
        }
        self.run_forms(&forms[from.max(upto)..], base)
    }

    /// Becomes the kept copy that fits this load, if one does: the forms it ran.
    fn resume(&mut self, key: &Key, src: &str) -> usize {
        let Some(k) = kept().iter().rev().find(|k| !k.whole && k.fits(key) && src.starts_with(&k.text)).cloned() else { return 0 };
        let root = &self.files[ROOT as usize];
        if !k.asked.iter().all(|(n, ahead, declared)| root.ahead.get(n) == ahead.as_ref() && root.declared.contains(n) == *declared) {
            return 0;
        }
        if !k.reads.par_iter().all(unchanged) {
            return 0;
        }
        let mut d = k.doc.lock().unwrap_or_else(|e| e.into_inner()).clone();
        used(&k.key);
        // This load's own, where the copy has its file's last text, and its settings (`Key::plain`).
        d.source = self.source.take();
        (d.coordinates_of, d.states, d.claim_materials) = (self.coordinates_of.take(), self.states, self.claim_materials);
        d.files_read[0] = std::mem::take(&mut self.files_read[0]);
        d.sources_read[0] = self.sources_read[0];
        let (mine, root) = (Arc::make_mut(&mut self.files[ROOT as usize]), d.file_mut(ROOT));
        root.ahead = std::mem::take(&mut mine.ahead);
        root.declared = std::mem::take(&mut mine.declared);
        if let Some(o) = &d.source {
            k.polygons.copy_into(&o.polygons);
        }
        *self = d;
        k.run
    }

    fn keep(&mut self, key: Key, forms: &[Sexp], src: &str, run: usize) {
        let text = forms.get(run).map_or(src, |f| &src[..offset(src, f.line, f.col)]).to_string();
        let root = &self.files[ROOT as usize];
        let asked = self.root_asked.borrow().iter().map(|n| (n.clone(), root.ahead.get(n).copied(), root.declared.contains(n))).collect();
        let reads = reads_of(self);
        let polygons = profile::Solved::default();
        if let Some(o) = &self.source {
            o.polygons.copy_into(&polygons);
        }
        // Its parses only spare parsing a text twice in one load; its source is each load's own.
        let (parsed, source) = (std::mem::take(&mut self.parsed), self.source.take());
        let doc = self.clone();
        (self.parsed, self.source) = (parsed, source);
        let (nodes, defined) = (doc.g.nodes.len(), doc.defined.clone());
        admit(std::sync::Arc::new(Kept { key, whole: false, text, run, asked, reads, defined, polygons, nodes, doc: Mutex::new(doc) }));
    }
}
