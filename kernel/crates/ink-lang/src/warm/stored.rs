//! A load after its imports or a wired model after its forms, kept for a later process.
//!
//! The same copy, under the same settings and held to the same reads as one in memory (`Kept`), written
//! by `ink_core::save`. Kept for slow loads (`SLOW`), the last over the one before,
//! pruned with the rest of the cache.

use super::*;
use ink_core::saved;
use ink_kernel::cache::Parts;
use std::cell::RefCell;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

const KIND: &str = "loads";
/// What the imports take to load before they are worth writing.
const SLOW: Duration = Duration::from_millis(100);
/// How long before a process writes one file's load again: a file saved every few seconds is loaded by the
/// program it is open in, which holds its own copies.
const AGAIN: Duration = Duration::from_secs(20);

#[cfg(test)]
thread_local! {
    /// This thread's loads write what they keep, however quick, and read it: its tests alone.
    pub(crate) static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

thread_local! {
    static STORING: RefCell<Option<Storing>> = const { RefCell::new(None) };
}

/// A load, and what it writes as it goes on: written by its end, which waits for it.
pub(crate) struct Storing {
    began: SystemTime,
    writes: Option<JoinHandle<()>>,
}

pub(crate) struct Ends(Option<Storing>);

impl Storing {
    #[allow(clippy::new_ret_no_self)]
    pub(crate) fn new() -> Ends {
        Ends(STORING.replace(Some(Storing { began: SystemTime::now(), writes: None })))
    }

    /// For what is kept once a load that began then is over.
    pub(crate) fn since(began: SystemTime) -> Ends {
        Ends(STORING.replace(Some(Storing { began, writes: None })))
    }

    /// When this thread's load began.
    pub(super) fn began() -> SystemTime {
        STORING.with_borrow(|s| s.as_ref().map_or(SystemTime::UNIX_EPOCH, |s| s.began))
    }
}

impl Drop for Ends {
    fn drop(&mut self) {
        if let Some(writes) = STORING.replace(self.0.take()).and_then(|s| s.writes) {
            _ = writes.join();
        }
    }
}

/// Read first: whether the rest is of any use, and how many parts its files are in, and the bytes records are read from.
type Head = (Past, (usize, usize));

/// Its files read back in so many parts, each on a thread of its own.
const FILES: usize = 4;
/// The parts before the files': the head, the functions, the rest of the document but its graph.
const FIXED: usize = 3;

/// Times are kept to the nanosecond from 1970: one before that is no stamp.
impl Save for Seen {
    fn save(&self, w: &mut Saver) {
        saved!(to w; self.path, self.real, self.content);
        let since = |t: SystemTime| t.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| (d.as_secs(), d.subsec_nanos()));
        self.stamp.and_then(|s| Some((s.len, since(s.modified)?, since(s.changed)?, s.file))).save(w);
    }
    fn load(r: &mut Loader) -> Option<Seen> {
        let (path, real, content) = Save::load(r)?;
        let at = |(secs, nanos): (u64, u32)| SystemTime::UNIX_EPOCH.checked_add(Duration::new(secs, nanos));
        let stamp = Option::<(u64, (u64, u32), (u64, u32), (u64, u64))>::load(r)?;
        let stamp = stamp.and_then(|(len, modified, changed, file)| Some(Stamp { len, modified: at(modified)?, changed: at(changed)?, file }));
        Some(Seen { path, real, content, stamp })
    }
}

/// Where the load `key` is kept: of the code that made it, by all but what `Kept::fits` looks through.
fn place(key: &Key, registry: &'static Registry) -> Option<u128> {
    #[cfg(test)]
    if !ON.get() {
        return None;
    }
    let Key {
        registry: _,
        path,
        real,
        name,
        base,
        dirs,
        given_dirs,
        project,
        overrides: _,
        given: _,
        claim_materials: _,
        drawing,
        pose_wires,
        unwired,
        record_construction,
        coordinates_of: _,
        states,
        sweep,
        weighing,
        as_measured,
        // (Looked through, as what is given: a load that hangs its wires another way does not start from it.)
        downs: _,
    } = key;
    // (Each param swept, or configuration a mass is published for, is a load of its own: a file for each would fill the cache.)
    if *record_construction || *weighing || sweep.is_some() {
        return None;
    }
    let mut w = Saver::new(registry);
    ink_core::saved!(to &mut w; path, real, name, base, dirs, given_dirs);
    project.as_ref().map(|p| p.to_path_buf()).save(&mut w);
    // Not only the folders imports are found in: the server parts are asked of, and which state of its catalog is kept.
    ink_core::saved!(to &mut w; drawing, pose_wires, unwired, states, as_measured, load::imports_rest_on(path));
    let mut fp = graph::Fingerprint::default();
    fp.str("a load after its imports").raw(&w.done().ok()?);
    Some(cache::key(registry.code().or_else(cache::program)?, fp.value()))
}

/// The file `m`'s load is kept in, as its tests load it.
#[cfg(test)]
pub(crate) fn kept_file(m: &Path) -> Option<PathBuf> {
    let k = kept().iter().rev().find(|k| !k.whole && k.key.path == m).cloned()?;
    let place = place(&k.key, k.doc.lock().unwrap().registry)?;
    Some(cache::root().join(KIND).join(format!("{place:032x}.json.z")))
}

/// Writes `k`, this load after its imports, on another thread, where it is worth a later process's while.
pub(super) fn store(k: &std::sync::Arc<Kept>, registry: &'static Registry) {
    static WROTE: Mutex<Vec<(u128, Instant)>> = Mutex::new(Vec::new());
    // (Not one that only finds how the machine stands: it guesses its wires, whoever's they are.)
    if k.key.downs == super::hung::Downs::Finding || k.nodes > NODES || !k.key.plain_so_far(&k.past) {
        return;
    }
    STORING.with_borrow_mut(|s| {
        let Some(s) = s else { return };
        let slow = if cfg!(test) { Duration::ZERO } else { SLOW };
        if s.began.elapsed().is_ok_and(|took| took < slow) {
            return;
        }
        let Some(place) = place(&k.key, registry) else { return };
        if !cfg!(test) {
            let mut wrote = WROTE.lock().unwrap_or_else(|e| e.into_inner());
            wrote.retain(|w| w.1.elapsed() < AGAIN);
            if wrote.iter().any(|w| w.0 == place) {
                return;
            }
            wrote.push((place, Instant::now()));
        }
        let k = k.clone();
        s.writes = std::thread::Builder::new().name("ink-keep".into()).spawn(move || _ = write(&k, registry, place)).ok();
    });
}

fn write(k: &Kept, registry: &'static Registry, place: u128) -> Option<()> {
    let doc = k.doc.lock().unwrap_or_else(|e| e.into_inner());
    let (graph, rest, blobs) = std::thread::scope(|s| {
        let graph = s.spawn({
            let g = &doc.g;
            move || g.save()
        });
        let mut w = Saver::new(registry);
        doc.save(&mut w);
        (graph.join().ok().flatten(), w.done(), w.blobs)
    });
    let (graph, rest) = (graph?, rest.ok()?);
    let part = |write: &dyn Fn(&mut Saver)| {
        let mut w = Saver::new(registry);
        write(&mut w);
        w.done().ok()
    };
    let functions = part(&|w| saved!(to w; doc.fns, doc.arg_defs))?;
    let files = doc.files.chunks(doc.files.len().div_ceil(FILES)).map(|of| part(&|w| of.to_vec().save(w))).collect::<Option<Vec<_>>>()?;
    drop(doc);
    let head = part(&|w| {
        k.past.save(w);
        (files.len(), blobs.len()).save(w);
    })?;
    let fixed: [&[u8]; FIXED] = [&head, &functions, &rest];
    let parts: Vec<&[u8]> = fixed.into_iter().chain(files.iter().map(|f| &f[..])).chain(blobs.iter().map(|b| &b[..])).chain(graph.iter().map(|g| &g[..])).collect();
    Parts::store(KIND, place, &parts);
    Some(())
}

/// How a file's assemblies stand (`hung::Downs`), as a load that ended well found it. Only this
/// record may outlive a change of paint. The document and its claims still run from the new text.
pub(crate) struct Stood {
    plain: u128,
    surrounded: u128,
    paint: u128,
}

const STOOD: &str = "stands";

/// Keep every parsed atom (including a number's exact value and unit), without file positions.
/// One literal in a top-level form may vary: a value claim's numeric limit, or a body's hex
/// paint. Keep paint separately, to compare too if the load read it as data.
fn standing_inputs(origin: &Origin, w: &mut Saver) -> Option<u128> {
    fn put(e: &Sexp, omit: Option<&Sexp>, w: &mut Saver) {
        if omit.is_some_and(|o| std::ptr::eq(e, o)) {
            2u8.save(w);
        } else if let Some(xs) = e.list() {
            1u8.save(w);
            xs.len().save(w);
            for x in xs {
                put(x, omit, w);
            }
        } else {
            0u8.save(w);
            e.k.save(w);
        }
    }
    let forms = load::parse_source(&origin.path, Doc::content_key(origin.src.as_bytes()), &origin.src).ok()?;
    let mut paint = graph::Fingerprint::default();
    forms.len().save(w);
    for f in forms.iter() {
        let omit = match f.head_args() {
            Some(("body", [_, clauses @ ..])) => clauses.iter().find_map(|c| {
                let ("attr", [k, v]) = c.head_args()? else { return None };
                let SK::Str(s) = &v.k else { return None };
                if k.sym() != Some("color") || !s.strip_prefix('#').is_some_and(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit())) {
                    return None;
                }
                paint.str(s);
                Some(v)
            }),
            Some(("require", [_, claim, ..])) => match claim.head_args() {
                Some(("value", [_, _, limit])) if matches!(limit.k, SK::Num(_, None, _)) => Some(limit),
                _ => None,
            },
            _ => None,
        };
        put(f, omit, w);
    }
    Some(paint.value())
}

impl Stood {
    #[cfg(test)]
    pub(crate) fn file(&self) -> PathBuf {
        cache::root().join(STOOD).join(format!("{:032x}.json.z", self.surrounded))
    }

    pub(crate) fn of(origin: &Origin, overrides: &[(String, Given)], d: &Doc) -> Option<Stood> {
        let registry = d.registry;
        #[cfg(test)]
        if !ON.get() {
            return None;
        }
        if !origin.from_file || origin.member.is_some() || origin.weighing.is_some() || origin.sweep.is_some() || !cache::enabled() {
            return None;
        }
        let _dirs = load::ImportDirs::set(&origin.import_dirs, origin.project.as_ref(), &origin.base);
        let mut w = Saver::new(registry);
        let paint = standing_inputs(origin, &mut w)?;
        saved!(to &mut w; origin.path, real(&origin.path), origin.base, import_dirs(), origin.import_dirs, origin.as_measured, load::imports_rest_on(&origin.path));
        origin.project.as_ref().map(|p| p.to_path_buf()).save(&mut w);
        let mut fp = graph::Fingerprint::default();
        fp.str("how its assemblies stand").str(&format!("{overrides:?}")).raw(&w.done().ok()?);
        // Keep sharing bare placements between drawings, first pictures and models. Only
        // a round with fields needs the settings under which those fields were built.
        let code = registry.code().or_else(cache::program)?;
        let plain = cache::key(code, fp.value());
        let mut mode = Saver::new(registry);
        saved!(to &mut mode; (origin.read_as as u8), origin.record_construction, d.coordinates_of, d.states);
        let surrounded = cache::key(code, fp.raw(&mode.done().ok()?).value());
        Some(Stood { plain, surrounded, paint })
    }

    pub(crate) fn read(&self, registry: &'static Registry) -> Option<(crate::hung::Downs, Told)> {
        // A stale record from before an imported part moved away must not hide a good bare placement.
        [self.surrounded, self.plain].into_iter().find_map(|key| self.read_at(key, registry))
    }

    pub(crate) fn has_surroundings(&self, registry: &'static Registry) -> bool {
        // Only deciding whether to start a preview. Check the file length, header and
        // inputs here. The drawing itself verifies the fields as it loads them.
        let Some(header) = Parts::open(STOOD, self.surrounded).and_then(|file| file.read(0)) else { return false };
        self.placements(&mut Loader::new(&header, registry)).is_some()
    }

    fn placements(&self, r: &mut Loader) -> Option<crate::hung::Downs> {
        if Option::<u128>::load(r)?.is_some_and(|paint| paint != self.paint) {
            return None;
        }
        let (reads, downs): (Vec<Seen>, crate::hung::Downs) = Save::load(r)?;
        let asks_again = load::asks_again_of().is_some_and(|dir| reads.iter().any(|r| r.real.starts_with(&dir)));
        (!asks_again && all_unchanged(&reads)).then_some(downs)
    }

    fn read_at(&self, key: u128, registry: &'static Registry) -> Option<(crate::hung::Downs, Told)> {
        let file = Parts::open(STOOD, key)?;
        let kept = file.read(0)?;
        let mut r = Loader::new(&kept, registry);
        let downs = self.placements(&mut r)?;
        let mut start = 1;
        let mut round = Vec::new();
        for _ in 0..usize::load(&mut r)? {
            round.push(Arc::new(crate::hung::Round::read(&mut r, &file, &mut start)?));
        }
        r.is_done().then_some((downs, (HashMap::new(), round)))
    }

    pub(crate) fn keep(&self, d: &Doc, downs: &crate::hung::Downs, outside: &[Arc<crate::hung::Round>], began: SystemTime, read_color: bool) {
        let _storing = Storing::since(began);
        let mut w = Saver::new(d.registry);
        read_color.then_some(self.paint).save(&mut w);
        saved!(to &mut w; reads_of(d), downs, outside.len());
        let mut graphs = Vec::new();
        // Keep even an empty round: it tells lie_as_well what the wire was laid round
        // before another wire appeared beside it.
        for round in outside {
            if round.keep(&mut w, &mut graphs).is_none() {
                return;
            }
        }
        if let Ok(head) = w.done() {
            let parts: Vec<_> = std::iter::once(head.as_slice()).chain(graphs.iter().map(Vec::as_slice)).collect();
            Parts::store(STOOD, if graphs.is_empty() { self.plain } else { self.surrounded }, &parts);
        }
    }
}

// The automatic check builds the model twice (also with joint coordinates), then
// mass builds it again. Share only the state before packages and checks run. Keep
// one slot per mode, replacing the last edit, separate from the imports.
fn wired_place(key: &Key, registry: &'static Registry) -> Option<u128> {
    let slot = match key.coordinates_of.as_deref() {
        None => "wired model",
        Some("root") => "wired model with root coordinates",
        _ => return None,
    };
    Some(cache::key(place(key, registry)?, graph::Fingerprint::default().str(slot).value()))
}

pub(crate) fn keep_finished(k: Arc<Kept>, registry: &'static Registry) {
    if ONE_SHOT.get().is_none() {
        admit(k);
    } else if let Some(place) = wired_place(&k.key, registry) {
        _ = write(&k, registry, place);
    }
}

impl Doc {
    fn wired(&self, key: &Key) -> bool {
        !key.states
            && !key.claim_materials
            && self.overrides.is_empty()
            && matches!(key.downs, hung::Downs::Known(_, hung::Lay::All | hung::Lay::But(_)))
            && self.source.as_ref().is_some_and(|o| o.read_as == As::Model && o.tilts.is_empty())
    }

    pub(super) fn keep_wired(&self, key: &Key) -> bool {
        ONE_SHOT.get() == Some(true)
            && self.wired(key)
            && wired_place(key, self.registry).is_some()
            && (cfg!(test) || Storing::began().elapsed().is_ok_and(|t| t >= SLOW))
            && self.assemblies.iter().any(|a| !a.free_wires.is_empty())
            && !self.assemblies.iter().flat_map(|a| &a.wirings).flat_map(|w| &w.wires).any(|w| w.refused.is_some())
    }

    pub(super) fn stored_wired(&self, key: &Key, origin: &Origin) -> Option<Doc> {
        if !self.wired(key) {
            return None;
        }
        let mut paint = None;
        let (mut d, past) = self.stored(wired_place(key, self.registry)?, |past| {
            if past.hung.as_ref() != Some(&key.downs) {
                return false;
            }
            if past.text == origin.src {
                return true;
            }
            paint = paint_changes(&past.text, origin, false);
            paint.is_some()
        })?;
        if let Some(changes) = paint {
            d.repaint(changes, origin)?;
        }
        origin.polygons.partial.store(true, Relaxed);
        d.source = Some(origin.clone());
        d.resumed = past.run;
        d.settle_wanted();
        Some(d)
    }

    /// Becomes this file's load after its imports as another process kept it, if one did that fits: the forms it ran.
    pub(super) fn resume_stored(&mut self, key: &Key, src: &str) -> usize {
        let Some(place) = place(key, self.registry) else { return 0 };
        let Some((d, past)) = self.stored(place, |past| key.plain_so_far(past) && past.begins(&self.files[ROOT as usize], src)) else { return 0 };
        let run = past.run;
        // A coordinate reload can start here just as it can after a cold load's imports.
        if ONE_SHOT.get() == Some(true) && key.coordinates_of.is_none() && d.g.nodes.len() <= NODES {
            let polygons = profile::Solved::default();
            polygons.partial.store(true, Relaxed);
            let nodes = d.g.nodes.len();
            admit(Arc::new(Kept { key: key.clone(), told: Default::default(), whole: false, past, polygons, nodes, doc: Mutex::new(d.clone()) }));
        }
        if let Some(o) = &self.source {
            o.polygons.partial.store(true, Relaxed);
        }
        self.start_from(d);
        run
    }

    fn stored(&self, place: u128, accepts: impl FnOnce(&Past) -> bool) -> Option<(Doc, Past)> {
        let registry = self.registry;
        let parts = Parts::open(KIND, place)?;
        let head = parts.read(0)?;
        let (past, (files, records)) = Head::load(&mut Loader::new(&head, registry))?;
        if !accepts(&past) {
            return None;
        }
        if let Some(dir) = load::asks_again_of()
            && past.reads.iter().any(|r| r.real.starts_with(&dir))
        {
            return None;
        }
        let (blobs, graph) = (FIXED + files, FIXED + files + records);
        // Read as the files are looked at, and given up where one has changed.
        let changed = AtomicBool::new(false);
        let part = |i: usize| if changed.load(Relaxed) { None } else { parts.read(i) };
        fn whole<T: Save>(bytes: Vec<u8>, registry: &'static Registry) -> Option<T> {
            let mut r = Loader::new(&bytes, registry);
            T::load(&mut r).filter(|_| r.is_done())
        }
        let d = std::thread::scope(|s| {
            let (part, parts, changed) = (&part, &parts, &changed);
            let looked = s.spawn(|| {
                let same = past.holds();
                changed.store(!same, Relaxed);
                same
            });
            let graph = s.spawn(move || Graph::load(&|i, bytes: &mut Vec<u8>| if changed.load(Relaxed) { None } else { parts.read_over(graph + i, bytes) }));
            let files: Vec<_> = (FIXED..blobs).map(|i| s.spawn(move || whole::<Vec<Arc<SourceFile>>>(part(i)?, registry))).collect();
            let functions = s.spawn(|| whole(part(1)?, registry));
            let of = s.spawn(|| (0..records).map(|i| parts.read_shared(blobs + i)).collect::<Option<Vec<_>>>());
            let rest = part(2)?;
            let of = std::cell::LazyCell::new(|| of.join().ok().flatten().unwrap_or_default());
            let mut d = Doc::load(registry, Loader::new(&rest, registry).over(|| graph.join().ok()?, move |i| of.get(i).cloned()))?;
            d.files = files.into_iter().map(|f| f.join().ok()?).collect::<Option<Vec<_>>>()?.into_iter().flatten().collect();
            (d.fns, d.arg_defs) = functions.join().ok()??;
            looked.join().ok()?.then_some(d)
        })?;
        Some((d, past))
    }
}
