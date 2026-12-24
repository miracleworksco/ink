//! Opening an Ink file on the CPU into an assembly, per-part bounds, and a scene bundle.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Instant, SystemTime};

use axum::body::Bytes;
use ink_viewport::bundle::Frame;
use ink_viewport::ink_open::cache::BodyKeys;
use ink_viewport::ink_open::{self, BodyCache, Given, OpenFailure, OpenProgress, Opened, Options as OpenOptions, Sweep};
use ink_viewport::lit::looks::Tables;
use ink_viewport::motion::Table;
use ink_viewport::scene::{GeoPatch, Scene};
use ink_viewport::viewer::watch;

use crate::assembly::{self, Assembly, PlacedPart};
use crate::dto::StudyDto;
use crate::engine::loader::SETTLE_SECONDS;

/// Patches in a row at most before a scene is built whole again (each keeps the words of the
/// bodies it built again, unread).
const MOST_PATCHES: usize = 16;

/// How a client reads `/bundle` (its query, `http::handle_bundle_with_headers`): `plain` frames,
/// as a reader on this machine takes them (deflating costs it more than the bytes saved), else
/// gzipped; and whether it keeps its motion's tables across a delta that says `motion_kept`
/// (`bundle::encode_delta`). Each off for a client that does not say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Reads {
    pub(crate) plain: bool,
    pub(crate) keeps_motion: bool,
}

impl Reads {
    fn frame(self) -> Frame {
        if self.plain { Frame::Plain } else { Frame::Gzipped }
    }
}

/// Result of encoding a bundle or delta from a `Shown` revision.
pub(crate) enum BundleResult {
    Ready(Result<Bytes, String>),
    /// The revision's `Scene` was handed off without cloning to the next patching revision.
    Superseded,
}

enum DeltaState {
    /// With the motion table the client holds as `base`'s.
    Pending { base: u64, patch: GeoPatch, held: Option<Table> },
    /// For a client reading as `reads`: another is sent the bundle.
    Encoded { base: u64, reads: Reads, bytes: Result<Bytes, String> },
}

/// The scene a revision of the bundle shows, kept to be patched by the next reload, and encoded
/// (whole, or as the delta from the revision it patched) only when a client asks or when warmed.
pub(crate) struct Shown {
    pub(crate) revision: u64,
    /// Lock ordering: always acquire `delta` before `drawn.scene` (never the reverse).
    delta: Mutex<Option<DeltaState>>,
    patches: usize,
    /// What it draws: shared by each revision showing it again (`again`).
    drawn: Arc<Drawn>,
}

/// A scene and its bundle, the same whichever revision shows it.
struct Drawn {
    /// Held until moved into a subsequent patching reload (`take_or_clone_scene`).
    /// `RwLock` allows concurrent plain/gzip bundle encodes without blocking each other.
    scene: RwLock<Option<Scene>>,
    tables: Tables,
    motion: Option<Table>,
    shape_reads_time: bool,
    labels: Vec<String>,
    name: String,
    keys: BodyKeys,
    /// The bundle gzipped, and plain (`Reads::plain`).
    whole: [OnceLock<Result<Bytes, String>>; 2],
    #[cfg(test)]
    encodes: std::sync::atomic::AtomicUsize,
}

impl Shown {
    pub(crate) fn shape_reads_time(&self) -> bool {
        self.drawn.shape_reads_time
    }

    pub(crate) fn motion(&self) -> Option<&Table> {
        self.drawn.motion.as_ref()
    }

    /// The bundle (`INKB`), or `Superseded` if this revision's `Scene` was handed off to its successor.
    pub(crate) fn whole_or_superseded(&self, reads: Reads) -> BundleResult {
        let d = &*self.drawn;
        let whole = &d.whole[reads.plain as usize];
        if let Some(cached) = whole.get() {
            return BundleResult::Ready(cached.clone());
        }
        let guard = d.scene.read().unwrap();
        if let Some(cached) = whole.get() {
            return BundleResult::Ready(cached.clone());
        }
        let Some(scene) = guard.as_ref() else {
            return BundleResult::Superseded;
        };
        let encoded = whole.get_or_init(|| {
            #[cfg(test)]
            d.encodes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            ink_viewport::bundle::encode(&d.name, &d.labels, scene, &d.tables, d.motion.as_ref(), reads.frame()).map(|(b, _)| Bytes::from(b))
        });
        BundleResult::Ready(encoded.clone())
    }

    /// The bundle (`INKB`, gzipped), for callers that own a live `Shown` (such as `target_bundle` and tests).
    pub(crate) fn whole(&self) -> Result<Bytes, String> {
        match self.whole_or_superseded(Reads::default()) {
            BundleResult::Ready(res) => res,
            BundleResult::Superseded => Err("scene revision superseded".into()),
        }
    }

    /// The delta (`INKD`) from revision `base`, if this revision patched it (and its delta was not
    /// encoded already for a client reading otherwise).
    pub(crate) fn delta_from(&self, base: u64, reads: Reads) -> Option<BundleResult> {
        let mut guard = self.delta.lock().unwrap();
        match guard.as_ref()? {
            DeltaState::Encoded { base: from, reads: r, bytes } => (*from == base && *r == reads).then(|| BundleResult::Ready(bytes.clone())),
            DeltaState::Pending { base: from, .. } if *from != base => None,
            DeltaState::Pending { base: from, patch, held } => {
                let from = *from;
                let d = &*self.drawn;
                let scene_guard = d.scene.read().unwrap();
                let Some(scene) = scene_guard.as_ref() else {
                    return Some(BundleResult::Superseded);
                };
                let held = reads.keeps_motion.then_some(held.as_ref());
                let res =
                    ink_viewport::bundle::encode_delta(from, self.revision, patch, &d.name, &d.labels, scene, &d.tables, d.motion.as_ref(), held, reads.frame()).map(Bytes::from);
                drop(scene_guard);
                // Drop `GeoPatch` immediately now that the delta is encoded.
                *guard = Some(DeltaState::Encoded { base: from, reads, bytes: res.clone() });
                Some(BundleResult::Ready(res))
            }
        }
    }

    /// Encodes off the hot path what a client reading as `reads` asks next: a pending `INKD` delta
    /// (its `GeoPatch` freed), else the bundle.
    pub(crate) fn warm(&self, reads: Reads) {
        let base = match self.delta.lock().unwrap().as_ref() {
            Some(DeltaState::Pending { base, .. }) => Some(*base),
            _ => None,
        };
        match base {
            Some(base) => drop(self.delta_from(base, reads)),
            None => drop(self.whole_or_superseded(reads)),
        }
    }

    fn has_pending_delta(&self) -> bool {
        matches!(*self.delta.lock().unwrap(), Some(DeltaState::Pending { .. }))
    }

    /// Moves the underlying `Scene` into a patching reload when no `Recent` entry shares `drawn`,
    /// no other worker holds this `Arc<Shown>` (only `g.shown` + this worker), and no pending
    /// delta still needs it; otherwise clones it.
    fn take_or_clone_scene(prev: &Arc<Shown>) -> Option<(Scene, bool)> {
        let delta_pending = prev.has_pending_delta();
        let can_take = !delta_pending && Arc::strong_count(prev) == 2 && Arc::strong_count(&prev.drawn) == 1;
        if can_take { prev.drawn.scene.write().unwrap().take().map(|s| (s, true)) } else { prev.drawn.scene.read().unwrap().clone().map(|s| (s, false)) }
    }

    /// The same scene to show as a revision of its own: sent whole (its bundle encoded once).
    pub(crate) fn again(&self) -> Shown {
        Shown { revision: 0, delta: Mutex::new(None), patches: 0, drawn: self.drawn.clone() }
    }

    /// Whether its scene is still its own, not patched into the next.
    pub(crate) fn drawable(&self) -> bool {
        self.drawn.scene.read().unwrap().is_some()
    }

    #[cfg(test)]
    pub(crate) fn is_whole_warmed(&self, reads: Reads) -> bool {
        self.drawn.whole[reads.plain as usize].get().is_some()
    }
}

/// Per-part world-space axis-aligned bounding boxes `(min, max)` keyed by part ID.
pub(crate) type PartBounds = HashMap<String, ([f32; 3], [f32; 3])>;

pub(crate) struct LoadedGeometry {
    pub(crate) path: PathBuf,
    pub(crate) assembly: Arc<Assembly>,
    pub(crate) studies: Arc<Vec<StudyDto>>,
    pub(crate) part_bounds: Arc<PartBounds>,
    pub(crate) watched: Arc<Vec<watch::Entry>>,
    pub(crate) boxes: usize,
    pub(crate) pending_bodies: usize,
    pub(crate) load_ms: u64,
    /// Its scene, its `revision` set when it is shown.
    pub(crate) shown: Shown,
}

impl LoadedGeometry {
    /// Fitted whole: no body waits for a background fit.
    pub(crate) fn exact(&self) -> bool {
        self.pending_bodies == 0
    }

    /// The same, to show again (O(1): shares immutable assembly, bounds, watched list, and drawn scene).
    pub(crate) fn again(&self) -> LoadedGeometry {
        PreviewMeta::from_loaded(self).with_shown(self.boxes, self.shown.again())
    }

    /// Every file it read reads as it did (`all_unchanged`).
    pub(crate) fn unchanged(&self) -> bool {
        all_unchanged(&self.watched)
    }
}

/// Some file was read, and every one reads as it did (`watch::is_unchanged`, as a live reload asks).
pub(crate) fn all_unchanged(watched: &[watch::Entry]) -> bool {
    !watched.is_empty() && watched.iter().all(|(p, loaded, content)| watch::is_unchanged(p, *loaded, content))
}

/// Models opened lately, fitted whole: one opened again, every file it read unchanged, is shown
/// again as it was, not loaded. Each holds its scene and bundle (tens of MB for a large assembly).
const RECENT: usize = 4;

/// What the viewer gives an open beyond its file (`POST /params`, `POST /params/sweep`): values for
/// its params, and one param swept as the timeline (`ink_open::Sweep`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct OpenInputs {
    /// Canonical, as `ink check` reports them. Empty: the file's own values.
    pub(crate) params: BTreeMap<String, f64>,
    /// The canonical unit a client named for a value: a param written in another unit, or of a
    /// quantity besides length and angle, takes one (as `--param` does).
    pub(crate) units: BTreeMap<String, String>,
    pub(crate) sweep: Option<Sweep>,
}

impl OpenInputs {
    /// The file's own values: nothing given, nothing swept.
    pub(crate) fn is_file(&self) -> bool {
        self.params.is_empty() && self.sweep.is_none()
    }

    pub(crate) fn given(&self) -> Result<Vec<(String, Given)>, String> {
        self.params.iter().map(|(k, &v)| Ok((k.clone(), ink_open::given(v, self.units.get(k).map(String::as_str)).map_err(|e| format!("param {k}: {e}"))?))).collect()
    }

    fn options(&self, target: Option<&str>) -> Result<OpenOptions, OpenFailure> {
        let params = self.given().map_err(|message| OpenFailure { message, files: Vec::new() })?;
        Ok(OpenOptions { fit_seconds: 0.0, target: target.map(str::to_string), params, sweep: self.sweep.clone(), ..Default::default() })
    }

    /// Opens of one file and target with the same inputs, bit for bit, draw the same.
    pub(crate) fn key(&self) -> InputsKey {
        let params = self.params.iter().map(|(k, v)| (k.clone(), v.to_bits(), self.units.get(k).cloned())).collect();
        InputsKey(params, self.sweep.as_ref().map(|s| (s.name.clone(), [s.lo, s.hi, s.t].map(f64::to_bits))))
    }
}

/// `OpenInputs`, as `Recent` tells its opens apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct InputsKey(Vec<(String, u64, Option<String>)>, Option<(String, [u64; 3])>);

/// The models opened lately, by file, target and inputs, the last opened last: going back to the
/// file's values, or arming a sweep again, shows one again at once.
#[derive(Default)]
pub(crate) struct Recent(Vec<(PathBuf, Option<String>, InputsKey, LoadedGeometry)>);

impl Recent {
    /// A copy of `loaded` kept, opened as `path` for `target` with `inputs`, when fitted whole.
    /// The oldest goes to make room, never the file's own values while it is previewed at others:
    /// however many values a drag tries, Reset shows the file again at once.
    pub(crate) fn keep(&mut self, path: &Path, target: Option<&str>, inputs: &InputsKey, loaded: &LoadedGeometry) {
        if !loaded.exact() {
            return;
        }
        self.forget(path, target, inputs);
        if self.0.len() >= RECENT {
            let own = InputsKey::default();
            let pinned = |(p, t, k, _): &(PathBuf, Option<String>, InputsKey, LoadedGeometry)| *inputs != own && p == path && t.as_deref() == target && *k == own;
            let oldest = self.0.iter().position(|e| !pinned(e)).unwrap_or(0);
            self.0.remove(oldest);
        }
        self.0.push((path.to_path_buf(), target.map(str::to_string), inputs.clone(), loaded.again()));
    }

    /// A copy of the one kept of `path` for `target` with `inputs`: whether the files it read
    /// still read the same is the caller's to ask (`LoadedGeometry::unchanged`), with the engine unlocked.
    pub(crate) fn get(&self, path: &Path, target: Option<&str>, inputs: &InputsKey) -> Option<LoadedGeometry> {
        self.0.iter().find(|(p, t, k, _)| p == path && t.as_deref() == target && k == inputs).map(|(.., l)| l.again())
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn forget(&mut self, path: &Path, target: Option<&str>, inputs: &InputsKey) {
        self.0.retain(|(p, t, k, _)| !(p == path && t.as_deref() == target && k == inputs));
    }

    /// Evicts every cached entry whose root path or watched dependency list touches `changed`
    /// (e.g. when an imported helper `.ink` file changes on disk), freeing stale scene buffers.
    pub(crate) fn forget_matching(&mut self, path: &Path, changed: &[PathBuf]) {
        self.0.retain(|(p, _, _, loaded)| p != path && !changed.iter().any(|c| p == c || loaded.watched.iter().any(|(w, ..)| w == c)));
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

/// Standalone target bundles have no subsequent revision to refine them.
pub(crate) fn load_ink_exact(path: &Path, target: Option<&str>, cache: &BodyCache) -> Result<LoadedGeometry, String> {
    let t0 = SystemTime::now();
    let entry_target = path.canonicalize().ok();
    let opts = OpenOptions { fit_seconds: 0.0, target: target.map(str::to_string), ..Default::default() };
    let opened = ink_open::open_cached(path, &opts, Some(cache))?;
    finish_opened(path, opened, entry_target.as_deref(), t0, None, None, None).map_err(|e| e.message)
}

/// Lightweight metadata carried across progressive preview batches without cloning `Shown`
/// (which would bump `Arc::strong_count(&shown.drawn)` to 2 and force a full `Scene` clone on
/// refinement instead of zero-copy handoff).
struct PreviewMeta {
    path: PathBuf,
    assembly: Arc<Assembly>,
    studies: Arc<Vec<StudyDto>>,
    part_bounds: Arc<PartBounds>,
    watched: Arc<Vec<watch::Entry>>,
    pending_bodies: usize,
    load_ms: u64,
}

impl PreviewMeta {
    fn from_loaded(loaded: &LoadedGeometry) -> Self {
        Self {
            path: loaded.path.clone(),
            assembly: loaded.assembly.clone(),
            studies: loaded.studies.clone(),
            part_bounds: loaded.part_bounds.clone(),
            watched: loaded.watched.clone(),
            pending_bodies: loaded.pending_bodies,
            load_ms: loaded.load_ms,
        }
    }

    fn with_shown(&self, boxes: usize, shown: Shown) -> LoadedGeometry {
        LoadedGeometry {
            path: self.path.clone(),
            assembly: self.assembly.clone(),
            studies: self.studies.clone(),
            part_bounds: self.part_bounds.clone(),
            watched: self.watched.clone(),
            boxes,
            pending_bodies: self.pending_bodies,
            load_ms: self.load_ms,
            shown,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn load_progressive(
    path: &Path,
    target: Option<&str>,
    inputs: &OpenInputs,
    cache: &BodyCache,
    cancel: &Arc<AtomicBool>,
    prev: Option<&Arc<Shown>>,
    prev_watched: &[watch::Entry],
    on_progress: &(dyn Fn(OpenProgress) + Sync),
    seconds: f64,
    mut publish: impl FnMut(LoadedGeometry) -> Result<Arc<Shown>, String> + Send,
) -> Result<LoadedGeometry, OpenFailure> {
    let t0 = SystemTime::now();
    let entry_target = path.canonicalize().ok();
    let opts = inputs.options(target)?;
    let mut preview: Option<(Arc<Shown>, PreviewMeta)> = None;
    // The picture it was last left as, its files unchanged since: shown as one still to be made exact, which
    // the load behind it does. Nothing that load has on the way is better.
    let kept = prev.is_none().then(|| ink_open::open_kept(path, &opts, cache)).flatten();
    // (One that cannot be drawn is as none.)
    let kept = kept.and_then(|opened| {
        let made = finish_opened(path, opened, entry_target.as_deref(), t0, None, None, Some(&**cancel));
        made.inspect_err(|e| eprintln!("ink: the picture kept was not drawn ({}), so the model is loaded", e.message)).ok()
    });
    let showing_kept = kept.is_some();
    if let Some(loaded) = kept {
        let meta = PreviewMeta::from_loaded(&loaded);
        let shown = publish(loaded).map_err(|message| OpenFailure { message, files: Vec::new() })?;
        preview = Some((shown, meta));
    }
    let mut before = None;
    let mut show = |frame: ink_open::PreviewFrame| {
        let loaded = match frame {
            ink_open::PreviewFrame::First(opened) => {
                // What was shown stays whole beside a guess, for the engine to show again should the model fail.
                before = before.take().or_else(|| prev.filter(|_| opened.guessed > 0).map(|p| p.drawn.clone()));
                let (base, watched) = base_of(&preview, prev, prev_watched);
                finish_opened(path, *opened, entry_target.as_deref(), t0, base, Some(watched), Some(&**cancel)).map_err(|e| e.message)?
            }
            ink_open::PreviewFrame::Fitted(batch) => {
                let Some((base, meta)) = &preview else { return Ok(()) };
                if base.patches + 1 >= MOST_PATCHES || cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let d = &base.drawn;
                let Some(mut scene) = d.scene.read().unwrap().clone() else { return Ok(()) };
                let mut keys = d.keys.clone();
                let Some(patch) = batch.append(&mut scene, &mut keys) else { return Ok(()) };
                let boxes = scene.boxes;
                let drawn = Arc::new(Drawn {
                    scene: RwLock::new(Some(scene)),
                    tables: d.tables.clone(),
                    motion: None,
                    shape_reads_time: d.shape_reads_time,
                    labels: d.labels.clone(),
                    name: d.name.clone(),
                    keys,
                    whole: Default::default(),
                    #[cfg(test)]
                    encodes: Default::default(),
                });
                let delta = Mutex::new(Some(DeltaState::Pending { base: base.revision, patch, held: d.motion.clone() }));
                let shown = Shown { revision: 0, delta, patches: base.patches + 1, drawn };
                meta.with_shown(boxes, shown)
            }
        };
        let meta = PreviewMeta::from_loaded(&loaded);
        preview = Some((publish(loaded)?, meta));
        Ok(())
    };
    let open = |guess, show: &mut (dyn FnMut(ink_open::PreviewFrame) -> Result<(), String> + Send)| {
        ink_open::open_progressive_tracked(path, &opts, cache, guess, seconds, cancel, on_progress, show)
    };
    let opened = if showing_kept {
        open(None, &mut |_| Ok(()))?
    } else if seconds >= SETTLE_SECONDS || inputs.sweep.is_some() {
        // No preview is wanted, or the model's own load may refuse the sweep: no guess.
        open(None, &mut show)?
    } else {
        // Loose wires that have not settled are first drawn where they may come to rest. The model itself is opened beside
        // that, from when the first of them is guessed.
        let (tell, told) = std::sync::mpsc::channel();
        let guessing: ink_open::Guessing = Arc::new({
            let tell = tell.clone();
            move || _ = tell.send(true)
        });
        // Set once there is some of the model itself, or it has failed: no guess is shown after that.
        let settled = AtomicBool::new(false);
        std::thread::scope(|s| {
            // (`tell` goes with the guess, also where that panics: the model waits for no more word then.)
            let (open, settled, tell) = (&open, &settled, tell);
            let model = s.spawn(move || {
                let over = || settled.store(true, Ordering::Relaxed);
                told.recv().is_ok_and(|guessed| guessed).then(|| {
                    let there = &mut |_: ink_open::PreviewFrame| {
                        over();
                        Ok(())
                    };
                    open(None, there).inspect_err(|_| over())
                })
            });
            // (The parts first: till they are fitted the wires settle one job at a time.)
            let hold = ink_open::ink::lang::HoldAhead::new();
            let guess = open(Some(guessing), &mut |frame| {
                if matches!(&frame, ink_open::PreviewFrame::First(o) if o.guessed > 0) {
                    _ = tell.send(true);
                }
                if settled.load(Ordering::Relaxed) { Err("the model itself is there".to_string()) } else { show(frame) }
            });
            drop(hold);
            let guessed = guess.as_ref().is_ok_and(|o| o.guessed > 0);
            _ = tell.send(guessed);
            let guess = if guessed {
                if let Ok(opened) = guess
                    && !settled.load(Ordering::Relaxed)
                {
                    _ = show(ink_open::PreviewFrame::First(Box::new(opened)));
                }
                None
            } else {
                Some(guess)
            };
            // Whatever ended the guess, the model's own open says how it went.
            let model = model.join().unwrap_or_else(|_| Some(Err(OpenFailure { message: format!("opening {} panicked", path.display()), files: Vec::new() })));
            model.or(guess).expect("the model is opened behind a guess")
        })?
    };
    let (base, watched) = base_of(&preview, prev, prev_watched);
    finish_opened(path, opened, entry_target.as_deref(), t0, base, Some(watched), Some(&**cancel))
}

/// What a picture is drawn over: the last one up, else what was shown before this load.
fn base_of<'a>(preview: &'a Option<(Arc<Shown>, PreviewMeta)>, prev: Option<&'a Arc<Shown>>, prev_watched: &'a [watch::Entry]) -> (Option<&'a Arc<Shown>>, &'a [watch::Entry]) {
    preview.as_ref().map_or((prev, prev_watched), |(shown, meta)| (Some(shown), meta.watched.as_slice()))
}

/// Builds the watched file table, reusing verified `Content::Key` stamps from `prev_watched` when
/// both the kernel's content key and the on-disk file stamp still match (avoiding re-reading and
/// re-hashing hundreds of unchanged imported files on every hot-reload).
fn build_watched(
    path: &Path,
    files: Vec<(PathBuf, Option<std::fs::Metadata>)>,
    file_keys: &[(PathBuf, Option<u128>)],
    entry_target: Option<&Path>,
    prev_watched: Option<&[watch::Entry]>,
) -> Vec<watch::Entry> {
    let Some(prev) = prev_watched.filter(|p| !p.is_empty()) else {
        return watch::of(path, files, file_keys, entry_target);
    };
    let mut prev_map: HashMap<&Path, (watch::Stamp, u128, &Option<PathBuf>)> = HashMap::with_capacity(prev.len());
    for (p, loaded, content) in prev {
        if let (watch::Loaded::Verified(stamp), watch::Content::Key { key, target }) = (loaded, content)
            && stamp.is_some()
        {
            prev_map.entry(p.as_path()).or_insert((*stamp, *key, target));
        }
    }
    if prev_map.is_empty() {
        return watch::of(path, files, file_keys, entry_target);
    }

    let own_is_symlink = std::fs::symlink_metadata(path).ok().is_some_and(|m| m.file_type().is_symlink());
    let own_real = (!own_is_symlink).then(|| entry_target.map(Path::to_path_buf).or_else(|| path.canonicalize().ok())).flatten();

    let mut seen_paths: HashSet<PathBuf> = HashSet::with_capacity(files.len());
    let mut reused: Vec<watch::Entry> = Vec::with_capacity(files.len());
    let mut reused_paths: HashSet<PathBuf> = HashSet::with_capacity(files.len());
    let mut unmatched_files: Vec<(PathBuf, Option<std::fs::Metadata>)> = Vec::new();
    let mut unmatched_keys: Vec<(PathBuf, Option<u128>)> = Vec::new();
    let mut key_map: Option<HashMap<&Path, Option<u128>>> = None;
    let mut own_covered = false;

    for (idx, (f, meta)) in files.into_iter().enumerate() {
        if !seen_paths.insert(f.clone()) {
            continue;
        }
        let key = if let Some((_, k)) = file_keys.get(idx).filter(|(kf, _)| kf == &f) {
            *k
        } else {
            let map = key_map.get_or_insert_with(|| {
                let mut m = HashMap::with_capacity(file_keys.len());
                for (kf, k) in file_keys {
                    m.entry(kf.as_path()).or_insert(*k);
                }
                m
            });
            map.get(f.as_path()).copied().flatten()
        };
        if let Some(k) = key
            && f.file_name().is_none_or(|n| n != "families.json")
            && let Some(&(prev_stamp, prev_key, prev_target)) = prev_map.get(f.as_path())
            && prev_key == k
            && (f != path || entry_target.is_none() || prev_target.as_deref() == entry_target)
            && watch::stamp(&f) == prev_stamp
        {
            if f == path || (!own_is_symlink && own_real.is_some() && prev_target.as_deref() == own_real.as_deref()) {
                own_covered = true;
            }
            reused_paths.insert(f.clone());
            reused.push((f, watch::Loaded::Verified(prev_stamp), watch::Content::Key { key: k, target: prev_target.clone() }));
            continue;
        }
        if key.is_some() {
            unmatched_keys.push((f.clone(), key));
        }
        unmatched_files.push((f, meta));
    }

    if unmatched_files.is_empty() && own_covered {
        return reused;
    }

    let mut fresh = watch::of(path, unmatched_files, &unmatched_keys, entry_target);
    if own_covered {
        fresh.retain(|(f, _, _)| !reused_paths.contains(f));
    }
    // Place newly verified (recently edited) entries first so `unchanged()` short-circuits fast.
    fresh.extend(reused);
    fresh
}

fn finish_opened(
    path: &Path,
    mut opened: Opened,
    entry_target: Option<&Path>,
    t0: SystemTime,
    prev: Option<&Arc<Shown>>,
    prev_watched: Option<&[watch::Entry]>,
    cancel: Option<&AtomicBool>,
) -> Result<LoadedGeometry, OpenFailure> {
    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire)) {
        return Err(OpenFailure { message: "cancelled".into(), files: Vec::new() });
    }
    let timing = std::env::var_os("INK_ENGINE_TIMING").is_some();
    let t_finish = Instant::now();
    let studies: Vec<StudyDto> = opened.document_studies.iter().map(|s| StudyDto { name: s.name.clone(), kind: s.kind }).collect();
    // (A kept picture waits for the load behind it as for one body more: neither is exact.)
    let pending_bodies = opened.fit.pending + opened.checking as usize;
    let sources = opened.sources;
    let file_keys = std::mem::take(&mut opened.file_keys);
    let t_watch = Instant::now();
    let watched = build_watched(path, std::mem::take(&mut opened.files), &file_keys, entry_target, prev_watched);
    let failed = |message| OpenFailure { message, files: watched.clone() };
    let watch_ms = t_watch.elapsed().as_secs_f64() * 1e3;

    let names = std::mem::take(&mut opened.labels);
    let mut placed_on = std::mem::take(&mut opened.placed_on);
    let mut products = std::mem::take(&mut opened.products);
    let undrawn = std::mem::take(&mut opened.undrawn);
    let what = std::mem::take(&mut opened.what);
    let inst_body: Vec<u32> = opened.dump.instances.iter().map(|i| i.body).collect();
    let body_sizes: Vec<[f32; 3]> = opened.dump.bodies.iter().map(|b| [b.hi[0] - b.lo[0], b.hi[1] - b.lo[1], b.hi[2] - b.lo[2]]).collect();
    let body_looks = opened.looks.clone();
    let body_info = std::mem::take(&mut opened.body_info);
    // Only the time inputs of the body-local fields affect volume. Placement
    // tracks and animated paint have their own programs.
    let shape_reads_time = opened.shapes.parts.iter().any(|p| !p.formula.frontier.is_empty() || p.own.iter().any(|f| !f.frontier.is_empty()));
    // The still preview is sampled at t0. A refinement keeps the playhead. Shapes that move with
    // no part placed moving (a swept wall) play over their own span.
    let time_span = opened
        .motion
        .as_ref()
        .and_then(|m| Some((m.times[0], *m.times.last()?)))
        .or_else(|| (pending_bodies > 0).then_some((opened.shapes.t0, opened.shapes.t0)))
        .or_else(|| shape_reads_time.then_some((opened.shapes.t0, opened.shapes.t1)));

    // Validate motion instance count before potentially taking `prev`'s `Scene`.
    if let Some(m) = &opened.motion {
        m.check_count(opened.dump.instances.len()).map_err(failed)?;
    }

    let keys = opened.keys.clone();
    let t_prev = Instant::now();
    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire)) {
        return Err(OpenFailure { message: "cancelled".into(), files: Vec::new() });
    }
    let prev = prev.filter(|p| p.patches + 1 < MOST_PATCHES && p.drawn.keys.changed(&keys).is_some());
    let mut scene_stolen = false;
    let prev_scene = prev.and_then(|p| {
        let (scene, stolen) = Shown::take_or_clone_scene(p)?;
        scene_stolen = stolen;
        Some((scene, &p.drawn.keys))
    });
    let prev_ms = t_prev.elapsed().as_secs_f64() * 1e3;

    let t_scene = Instant::now();
    let (scene, tables, motion, patch) = opened.scene_after(prev_scene).map_err(failed)?;
    let scene_ms = t_scene.elapsed().as_secs_f64() * 1e3;
    let (delta_state, patches) = match (patch, prev) {
        (Some(patch), Some(p)) => (Some(DeltaState::Pending { base: p.revision, patch, held: p.drawn.motion.clone() }), p.patches + 1),
        _ => (None, 0),
    };
    let boxes = scene.boxes;
    let model_name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("model").to_string();

    let t_asm = Instant::now();
    let mut inst_bounds: Vec<Option<([f32; 3], [f32; 3])>> = vec![None; scene.inst_body.len()];
    for n in scene.tlas.iter().filter(|n| n.b == u32::MAX && n.hi[0] >= n.lo[0]) {
        if let Some(slot) = inst_bounds.get_mut(n.a as usize) {
            *slot = Some((n.lo, n.hi));
        }
    }
    let origins: Vec<[f32; 3]> = scene.xf.iter().map(|x| [x[3], x[7], x[11]]).collect();

    let placed: Vec<PlacedPart> = inst_body
        .iter()
        .enumerate()
        .map(|(i, &body)| {
            let look = body_looks.get(body as usize).copied().unwrap_or([0.5, 0.5, 0.5, 0.0, 0.5, 0.0]);
            let at = origins.get(i).copied().unwrap_or_default();
            let (lo, hi) = inst_bounds.get(i).copied().flatten().unwrap_or((at, at));
            let info = body_info.get(body as usize);
            PlacedPart {
                path: names.get(i).cloned().unwrap_or_else(|| format!("part {i}")),
                body,
                body_name: info.map(|b| b.name.clone()),
                def_key: info.map(|b| b.def_key.clone()),
                local_size: body_sizes.get(body as usize).copied().unwrap_or([0.0; 3]),
                material: info.and_then(|b| b.material.clone()),
                density_kg_m3: info.and_then(|b| b.density_kg_m3),
                lo,
                hi,
                color: [look[0], look[1], look[2]],
                catalog: info.and_then(|b| b.catalog.clone()),
                frames: info.map(|b| b.frames.clone()).unwrap_or_default(),
                placed_on: placed_on.get_mut(i).map(std::mem::take).unwrap_or_default(),
                product: products.get_mut(i).and_then(Option::take),
            }
        })
        .collect();

    let raw_bounds: Vec<([f32; 3], [f32; 3])> = placed.iter().map(|p| (p.lo, p.hi)).collect();
    let mut asm = assembly::from_placed_parts(path, placed, time_span);
    asm.bounds = (scene.hi[0] >= scene.lo[0]).then_some((scene.lo, scene.hi));
    asm.what = what;
    asm.sources = Some(sources);
    asm.set_undrawn(&undrawn);

    let mut part_bounds = HashMap::with_capacity(asm.parts.len());
    for (part, b) in asm.parts.iter().zip(raw_bounds) {
        part_bounds.insert(part.id.clone(), b);
    }
    let asm_ms = t_asm.elapsed().as_secs_f64() * 1e3;

    if timing {
        let scene_mb = ((scene.meta.len() + scene.tree.len() + scene.surf.len()) * 4) as f64 / (1024.0 * 1024.0);
        eprintln!(
            "[timing:finish_opened] watched_files={} watch={watch_ms:.2}ms prev_scene={prev_ms:.2}ms (stolen={scene_stolen}) scene_after={scene_ms:.2}ms (patched={}) asm={asm_ms:.2}ms (parts={}) total_finish={:.2}ms scene_geo={scene_mb:.2}MiB",
            watched.len(),
            delta_state.is_some(),
            asm.parts.len(),
            t_finish.elapsed().as_secs_f64() * 1e3,
        );
    }

    let drawn = Arc::new(Drawn {
        scene: RwLock::new(Some(scene)),
        tables,
        motion,
        shape_reads_time,
        labels: names,
        name: model_name,
        keys,
        whole: Default::default(),
        #[cfg(test)]
        encodes: Default::default(),
    });
    let shown = Shown { revision: 0, delta: Mutex::new(delta_state), patches, drawn };
    let load_ms = t0.elapsed().map(|d| d.as_millis() as u64).unwrap_or(0);
    Ok(LoadedGeometry {
        path: path.to_path_buf(),
        assembly: Arc::new(asm),
        studies: Arc::new(studies),
        part_bounds: Arc::new(part_bounds),
        watched: Arc::new(watched),
        boxes,
        pending_bodies,
        load_ms,
        shown,
    })
}

#[test]
fn concurrent_warm_and_fetch_encode_once_per_format() {
    let dir = std::env::temp_dir().join(format!("ink-bundle-race-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("part.ink");
    std::fs::write(&path, r#"(import "std") (body root (shape (box 10 10 10)))"#).unwrap();
    let shown = load_ink_exact(&path, None, &BodyCache::new()).unwrap().shown;
    let start = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        for i in 0..8 {
            let (start, shown) = (&start, &shown);
            scope.spawn(move || {
                start.wait();
                let reads = Reads { plain: i % 2 == 0, ..Default::default() };
                if i < 2 {
                    shown.warm(reads);
                } else {
                    assert!(matches!(shown.whole_or_superseded(reads), BundleResult::Ready(Ok(_))));
                }
            });
        }
    });
    assert_eq!(shown.drawn.encodes.load(std::sync::atomic::Ordering::Relaxed), 2);
    std::fs::remove_dir_all(dir).unwrap();
}
