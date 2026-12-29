//! A file loaded again picks up where its last load stood.
//!
//! A load of a file keeps two copies of its document: one as it stood after the file's last
//! top-level `import` (most of a large assembly's load: every part it imports, read and built),
//! and one as it stood after all its forms, before its packages finish it (`Package::finish`,
//! which may keep the load's source: `Reader::reloader`). A later load of the same file, under
//! the same settings, whose every file read reads the same (byte for byte, at the same real path,
//! and each file then absent still absent) starts from one: from the copy after its forms where
//! the file's forms are the same (up to unread paint, and for live drawings only, skipped
//! limits, see `drawing_inputs`), its packages finishing it again; else from the copy after its
//! imports where its text up to there is the same, running only the rest of the file. What it
//! makes is what a load from the start makes: the same steps, from the same state, on the same
//! inputs. A load with coordinates of an assembly (`Reload::with_coordinates`) steps otherwise
//! only from where that assembly is built (`building_target`), so it starts from the copy after
//! the imports of a load without them (and that one from its copy) where no import built an
//! assembly of either's name (as states, `Reload::with_states`, it differs from the start), and
//! whether either claims materials. Nor does a param's value given (`--param`) change what the imports
//! make where none of them declares it (`Key::given`). The copy after a slow load's imports is written to disk too,
//! for other processes (`stored`). `INK_NO_CACHE` turns it all off.

use super::*;
use load::Stamp;
use rayon::prelude::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

pub(super) mod stored;

thread_local! {
    /// Standalone commands hold no finished copy in memory. Some reload with coordinates.
    pub(super) static ONE_SHOT: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// On a thread dedicated to one command, keep only what its coordinate reload can reuse.
/// The engine and the MCP worker answer more than one request and keep both copies.
pub fn single_command(reload_coordinates: bool) {
    ONE_SHOT.set(Some(reload_coordinates));
}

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
    project: Option<Arc<Path>>,
    overrides: String,
    /// The params given values, where only a param of one's name reads that: not at a case, which every text
    /// param asks of, nor behind a namespace, which its whole file may (`draw_import`).
    given: Option<Vec<String>>,
    claim_materials: bool,
    drawing: bool,
    pose_wires: bool,
    /// Its assemblies' wires are left out (`Reload::unwired`): no other load may start from such a copy.
    unwired: bool,
    record_construction: bool,
    coordinates_of: Option<String>,
    states: bool,
    sweep: Option<Sweeping>,
    weighing: bool,
    as_measured: bool,
    pub(super) downs: super::hung::Downs,
}

impl Key {
    /// The same load's forms but for the assembly it holds coordinates of (not as states: a
    /// package's form reads that as it loads, `Doc::states`), and whether its materials are
    /// claimed: only the checks after its forms read that (`check_conditions`, its views). And but for the
    /// params it is given, and which way its assemblies hang.
    fn plain(&self) -> Key {
        Key { coordinates_of: None, claim_materials: false, overrides: String::new(), given: None, downs: Default::default(), ..self.clone() }
    }

    /// Whether its steps as far as a copy were those of a load without coordinates or params given: the copy
    /// built no assembly it holds coordinates of, declared no param it is given, and hung no wires another way.
    fn plain_so_far(&self, past: &Past) -> bool {
        past.hung.as_ref().is_none_or(|d| *d == self.downs)
            && self.coordinates_of.as_ref().is_none_or(|t| !past.defined.contains(t))
            && self.given.as_ref().is_some_and(|g| g.iter().all(|n| !past.declared.contains(n)))
    }
}

/// Whether a file with this stamp was last changed well before `now`: changed after, it would have another.
fn stamp_old_enough(stamp: &Stamp, now: std::time::SystemTime) -> bool {
    [stamp.modified, stamp.changed].iter().all(|t| now.duration_since(*t).is_ok_and(|d| d.as_secs() >= 2))
}

ink_core::saved! {
/// How far a copy's load had come, and what it had read: what a load that starts from it must have in common.
struct Past {
    /// The file's text before the first form not run: all of it, after all its forms.
    text: String,
    /// Its top-level forms run.
    run: usize,
    /// Each name looked up among the file's later definitions (`SourceFile::ahead`,
    /// `declared`) while they ran, with what it found: the rest of the file can change those.
    asked: Vec<(String, Option<u32>, bool)>,
    /// Each file read but the file itself.
    reads: Vec<Seen>,
    /// The assemblies built where they are defined (`Doc::defined`): a load with coordinates of
    /// none of them steps as a load without, as far as this copy.
    defined: Vec<String>,
    /// The params declared by then in no namespace (`Key::plain_so_far`).
    declared: Vec<String>,
    /// Which way its wires hang, where it has any (`Doc::downs`).
    hung: Option<super::hung::Downs>,
}
}

struct Seen {
    path: PathBuf,
    real: PathBuf,
    /// Its content key. `None`: absent.
    content: Option<u128>,
    stamp: Option<Stamp>,
}

impl Past {
    /// Whether a file of this text, that defines what `root` does, begins as this one did.
    fn begins(&self, root: &SourceFile, src: &str) -> bool {
        src.starts_with(&self.text) && self.asked.iter().all(|(n, ahead, declared)| root.ahead.get(n) == ahead.as_ref() && root.declared.contains(n) == *declared)
    }

    /// Whether every file it read reads the same.
    fn holds(&self) -> bool {
        all_unchanged(&self.reads)
    }
}

fn all_unchanged(reads: &[Seen]) -> bool {
    let (next, same) = (AtomicUsize::new(0), AtomicBool::new(true));
    ink_core::save::threads(reads.len() / 64, || {
        while let Some(r) = reads.get(next.fetch_add(1, Relaxed)).filter(|_| same.load(Relaxed)) {
            if !unchanged(r) {
                same.store(false, Relaxed);
            }
        }
    });
    same.into_inner()
}

/// How its assemblies turn, and what is round them, as a load is told with `Origin::downs`: that has only their keys.
type Told = (HashMap<String, std::sync::Arc<super::hung::Tilt>>, Vec<std::sync::Arc<super::hung::Round>>);

pub(super) struct Kept {
    key: Key,
    told: Told,
    /// After all the file's forms (`Doc::finished`), not after its imports.
    whole: bool,
    past: Past,
    polygons: profile::Solved,
    /// Its graph's nodes: its share of `NODES`.
    nodes: usize,
    doc: Mutex<Doc>,
}

impl Kept {
    /// After all its forms, its wires hanging as the design places them.
    pub(super) fn laid(&self) -> bool {
        self.whole && matches!(self.key.downs, super::hung::Downs::Known(..))
    }
}

#[cfg(test)]
impl Kept {
    pub(super) fn path(&self) -> &Path {
        &self.key.path
    }
    pub(super) fn stamps(&self) -> impl Iterator<Item = &Option<Stamp>> {
        self.past.reads.iter().map(|r| &r.stamp)
    }
}

/// The copies kept, the last used last.
static KEPT: Mutex<Vec<std::sync::Arc<Kept>>> = Mutex::new(Vec::new());

pub(super) fn kept() -> std::sync::MutexGuard<'static, Vec<std::sync::Arc<Kept>>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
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
pub(super) fn admit(k: Arc<Kept>) {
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
    /// the same but for coordinates and params given (`plain`), where neither's changed a step by then.
    fn fits(&self, key: &Key) -> bool {
        let plain_so_far = |k: &Key| k.plain_so_far(&self.past);
        self.key == *key || (self.key.plain() == key.plain() && plain_so_far(&self.key) && plain_so_far(key))
    }
}

/// The copies of `key`'s loads, used now: kept longest.
fn used(key: &Key) {
    let mut all = kept();
    let mut mine: Vec<_> = all.extract_if(.., |o| o.key == *key).collect();
    all.append(&mut mine);
}

/// Each file read but the root, once.
fn reads_of(d: &Doc) -> Vec<Seen> {
    // Each once (a family's index is read for each member): a path read at two contents is
    // two entries, which no later load matches.
    let mut reads: Vec<_> = d.files_to_watch().skip(1).cloned().collect();
    reads.sort();
    reads.dedup();
    // A file changed since the load began may be stamped as it is now and known by what it held: its bytes are
    // compared each time instead.
    let began = stored::Storing::began();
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
        .map(|(path, real, content)| {
            let stamp = content.and_then(|_| load::stamp(&path).ok().flatten()).filter(|s| stamp_old_enough(s, began));
            Seen { path, real, content, stamp }
        })
        .collect()
}

/// The real path of a file, absent or not (`canonical`).
fn real(path: &Path) -> PathBuf {
    canonical(path)
}

fn unchanged(Seen { path, real: was_real, content: key, stamp: saved_stamp }: &Seen) -> bool {
    match key {
        Some(_) => {
            if let Some(saved) = saved_stamp
                && let Some(now_stamp) = load::stamp(path).ok().flatten()
                && now_stamp == *saved
                && stamp_old_enough(&now_stamp, std::time::SystemTime::now())
            {
                return real(path) == *was_real;
            }
            load::read_file(path).ok().map(|b| Doc::content_key(&b)) == *key && real(path) == *was_real
        }
        // Absent as `import_path` and `member_of` see it: nothing there, not even a directory.
        None => std::fs::metadata(path).is_err() && real(path) == *was_real,
    }
}

/// Compare the parsed forms including every location. A direct body declaration keeps
/// no definition to run again (`top_def`). Collect its literal hex paint separately
/// for `repaint`. When the drawing skipped every requirement, changing a numeric
/// limit cannot change that decision (`claim_has_no_reads`). BuiltIn never parses.
fn drawing_inputs(text: &str, limits: bool) -> Option<(Vec<u8>, Vec<(String, String)>)> {
    fn args(f: &mut Sexp) -> Option<&mut [Sexp]> {
        let SK::List(xs) = &mut f.k else { return None };
        Arc::get_mut(xs)?.get_mut(1..)
    }
    let mut forms = parse(text).ok()?;
    let mut colors = Vec::new();
    for form in &mut forms {
        match form.head_args() {
            Some(("body", [name, ..])) if name.sym().is_some() => {
                let name = name.sym()?.to_owned();
                for c in &mut args(form)?[1..] {
                    if let Some(("attr", [key, Sexp { k: SK::Str(s), .. }])) = c.head_args()
                        && key.sym() == Some("color")
                        && s.strip_prefix('#').is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
                    {
                        colors.push((name, s.clone()));
                        args(c)?[1].k = SK::BuiltIn("paint".into());
                        break;
                    }
                }
            }
            Some(("require", [_, claim, ..])) if limits && matches!(claim.head_args(), Some(("value", [_, _, Sexp { k: SK::Num(_, None, _), .. }]))) => {
                args(&mut args(form)?[1])?[2].k = SK::BuiltIn("limit".into());
            }
            _ => {}
        }
    }
    let mut w = Saver::new(&());
    forms.save(&mut w);
    if !w.blobs.is_empty() {
        return None;
    }
    Some((w.done().ok()?, colors))
}

/// Compare before reading the graph. Only a live drawing may skip numeric limits.
fn paint_changes(previous: &str, origin: &Origin, limits: bool) -> Option<Vec<(String, String)>> {
    let (before, old) = drawing_inputs(previous, limits)?;
    let (after, new) = drawing_inputs(&origin.src, limits)?;
    (before == after).then(|| new.into_iter().zip(old).filter_map(|(now, was)| (now != was).then_some(now)).collect())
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
            project: origin.project.clone(),
            overrides: format!("{:?}", self.overrides),
            given: self.overrides.iter().map(|(n, g)| (g.case.is_none() && !n.contains('.')).then(|| n.clone())).collect(),
            claim_materials: self.claim_materials,
            drawing: self.drawing.is_some(),
            pose_wires: self.pose_wires(),
            unwired: self.unwired(),
            record_construction: self.construction.is_some(),
            coordinates_of: self.coordinates_of.clone(),
            states: self.states,
            sweep: origin.sweep.clone(),
            weighing: origin.weighing.is_some(),
            as_measured: origin.as_measured,
            downs: origin.downs.clone(),
        })
    }

    /// A name looked up among the loaded file's own later definitions.
    pub(super) fn asked_ahead(&self, name: &str) {
        if self.scope.file == ROOT && !self.root_asked.borrow().contains(name) {
            self.root_asked.borrow_mut().insert(name.to_string());
        }
    }

    /// Which way the wires hang in the copy kept of this very load, after all its forms, but for its having been told
    /// that, and what it was told with it.
    pub(super) fn hung_kept(key: &Key, origin: &Origin) -> Option<(super::hung::Downs, Told)> {
        // (One with the wires laid of what the design places nowhere was asked for: it is no other load's.)
        let asked = |k: &Kept| matches!(k.key.downs, super::hung::Downs::Known(_, super::hung::Lay::Asked));
        let told = |k: &Kept| k.laid() && !asked(k) && k.past.text == origin.src && Key { downs: key.downs.clone(), ..k.key.clone() } == *key;
        let k = kept().iter().rev().find(|k| told(k)).cloned()?;
        k.past.holds().then(|| (k.key.downs.clone(), k.told.clone()))
    }

    /// Only a settled live drawing may answer an edit from memory. On the first pass a changed file can
    /// have known stands only when `Stood` independently verified them against the new inputs.
    pub(super) fn finished(&self, key: &Key, origin: &Origin, first: bool) -> Option<Doc> {
        if ONE_SHOT.get().is_some() {
            return self.stored_wired(key, origin);
        }
        let k = kept().iter().rev().find(|k| k.whole && k.key == *key).cloned()?;
        let edited = k.past.text != origin.src;
        if edited && !(first && k.laid() && key.drawing && matches!(origin.read_as, As::Live | As::Guess) && key.sweep.is_none() && !key.record_construction) {
            return None;
        }
        if !k.past.holds() {
            return None;
        }
        let doc = k.doc.lock().unwrap_or_else(|e| e.into_inner());
        let mut d = if edited {
            let changes = paint_changes(&k.past.text, origin, doc.requires.is_empty())?;
            let mut d = doc.clone();
            d.repaint(changes, origin)?;
            d
        } else {
            doc.clone()
        };
        d.drawing_copy = Some(doc.id.0);
        drop(doc);
        used(key);
        // This load's own source, with what the copy's had solved.
        k.polygons.copy_into(&origin.polygons);
        d.source = Some(origin.clone());
        d.resumed = k.past.run;
        Some(d)
    }

    fn repaint(&mut self, changes: Vec<(String, String)>, origin: &Origin) -> Option<()> {
        if !changes.is_empty() && self.load_reads.read_color.get() {
            return None;
        }
        if self.assemblies.iter().flat_map(|a| &a.wirings).flat_map(|w| &w.wires).any(|w| w.refused.is_some()) {
            return None;
        }
        for (name, color) in changes {
            // A cable chain copies the link's attributes onto new bodies of its own.
            if self.bodies.iter().any(|b| b.of.as_ref() == Some(&name)) {
                return None;
            }
            let body = self.bodies.get_mut(*self.body_index.get(&name)?)?;
            if body.scope.file != ROOT || body.of.is_some() || !body.params.is_empty() {
                return None;
            }
            let attrs = Arc::make_mut(&mut body.attrs);
            let (_, v) = attrs.iter_mut().find(|(k, _)| k == "color")?;
            *v = look::read(&mut self.g, "color", Value::Str(color)).ok()?;
        }
        // The root is the first read in both lists. All later reads keep their order.
        self.read(&origin.name, Some(&origin.path), origin.src.as_bytes());
        self.files_read.swap_remove(0);
        self.sources_read.swap_remove(0);
        Some(())
    }

    /// Snapshot before packages run, publish once the load has succeeded.
    pub(super) fn finished_copy(&mut self, key: Key) -> Option<Arc<Kept>> {
        // A preview can finish after the settle it started. Never let it
        // replace the settled drawing, even for the next preview.
        if self.g.nodes.len() > NODES || !self.refused.is_empty() || self.holds_source || self.guessed() > 0 {
            return None;
        }
        if ONE_SHOT.get().is_some() && !self.keep_wired(&key) {
            return None;
        }
        let source = self.source.take()?;
        let polygons = profile::Solved::default();
        source.polygons.copy_into(&polygons);
        let (reads, text, run, nodes) = (reads_of(self), source.src.clone(), self.root_forms, self.g.nodes.len());
        let (mut doc, told) = (self.clone(), (source.tilts.clone(), source.round.clone()));
        let hung = if ONE_SHOT.get().is_some() {
            doc.forget_published();
            Some(key.downs.clone())
        } else {
            self.drawing_copy = Some(doc.id.0);
            None
        };
        self.source = Some(source);
        let past = Past { text, run, asked: Vec::new(), reads, defined: doc.defined.clone(), declared: Vec::new(), hung };
        Some(Arc::new(Kept { key, told, whole: true, past, polygons, nodes, doc: Mutex::new(doc) }))
    }

    /// The loaded file's forms, run from where a kept copy stands when one fits, and a copy
    /// kept after its last import.
    pub(super) fn run_root(&mut self, forms: &[Sexp], base: &Path, src: &str) -> R<()> {
        self.root_forms = forms.len();
        let Some(key) = self.warm.take() else { return self.run_forms(forms, base) };
        let Some(upto) = forms.iter().rposition(|f| f.list().and_then(|l| l.first()).and_then(Sexp::sym) == Some("import")).map(|i| i + 1) else {
            return self.run_forms(forms, base);
        };
        let from = match self.resume(&key, src) {
            0 => self.resume_stored(&key, src),
            n => n,
        };
        if from == 0
            && let Some(o) = &self.source
        {
            o.polygons.read_ahead();
        }
        (self.resumed, self.root_forms) = (from, forms.len());
        if from < upto {
            self.run_forms(&forms[from..upto], base)?;
            if self.refused.is_empty() && !self.holds_source && self.guessed() == 0 {
                self.keep(key, forms, src, upto);
            }
        }
        self.run_forms(&forms[from.max(upto)..], base)
    }

    /// Becomes the kept copy that fits this load, if one does: the forms it ran.
    fn resume(&mut self, key: &Key, src: &str) -> usize {
        let root = &self.files[ROOT as usize];
        let Some(k) = kept().iter().rev().find(|k| !k.whole && k.fits(key) && k.past.begins(root, src)).cloned().filter(|k| k.past.holds()) else {
            return 0;
        };
        if let Some(o) = &self.source {
            k.polygons.copy_into(&o.polygons);
        }
        let run = k.past.run;
        // A coordinate reload in a single command can take the copy instead of making a third.
        let d = if ONE_SHOT.get() == Some(true) && key.coordinates_of.is_some() {
            kept().retain(|other| !Arc::ptr_eq(other, &k));
            match Arc::try_unwrap(k) {
                Ok(k) => k.doc.into_inner().unwrap_or_else(|e| e.into_inner()),
                Err(k) => k.doc.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            }
        } else {
            used(&k.key);
            k.doc.lock().unwrap_or_else(|e| e.into_inner()).clone()
        };
        self.start_from(d);
        run
    }

    /// Becomes `d`, a load of this file after its imports.
    fn start_from(&mut self, mut d: Doc) {
        // This load's own, where the copy has its file's last text, and its settings (`Key::plain`).
        d.source = self.source.take();
        (d.coordinates_of, d.states, d.claim_materials) = (self.coordinates_of.take(), self.states, self.claim_materials);
        // At a param's case the copy is this very load's (`Key::given`), and has worked out what the case is (`param_cases`).
        if self.overrides.iter().all(|(_, g)| g.case.is_none()) {
            d.overrides = std::mem::take(&mut self.overrides);
        }
        d.files_read[0] = std::mem::take(&mut self.files_read[0]);
        d.sources_read[0] = self.sources_read[0];
        let (mine, root) = (Arc::make_mut(&mut self.files[ROOT as usize]), d.file_mut(ROOT));
        root.ahead = std::mem::take(&mut mine.ahead);
        root.declared = std::mem::take(&mut mine.declared);
        *self = d;
        self.settle_wanted();
    }

    fn keep(&mut self, key: Key, forms: &[Sexp], src: &str, run: usize) {
        let text = forms.get(run).map_or(src, |f| &src[..offset(src, f.line, f.col)]).to_string();
        let root = &self.files[ROOT as usize];
        let asked = self.root_asked.borrow().iter().map(|n| (n.clone(), root.ahead.get(n).copied(), root.declared.contains(n))).collect();
        self.note_reads(&load::FilesRead::default());
        let reads = reads_of(self);
        let polygons = profile::Solved::default();
        if let Some(o) = &self.source {
            o.polygons.copy_into(&polygons);
        }
        // Its parses only spare parsing a text twice in one load; its source is each load's own.
        let (parsed, source) = (std::mem::take(&mut self.parsed), self.source.take());
        let mut doc = self.clone();
        doc.forget_published();
        (self.parsed, self.source) = (parsed, source);
        let nodes = doc.g.nodes.len();
        let declared = doc.params.iter().map(|p| &p.name).chain(doc.texts.iter().map(|t| &t.name)).filter(|n| !n.contains('.')).cloned().collect();
        let hung = (doc.has_wires() || doc.assemblies.iter().any(|a| a.unlaid)).then(|| key.downs.clone());
        let past = Past { text, run, asked, reads, defined: doc.defined.clone(), declared, hung };
        let kept = std::sync::Arc::new(Kept { key, told: Default::default(), whole: false, past, polygons, nodes, doc: Mutex::new(doc) });
        stored::store(&kept, self.registry);
        admit(kept);
    }
}
