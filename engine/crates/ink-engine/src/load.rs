//! Opening an Ink file on the CPU into an assembly, per-part bounds, and a scene bundle.

pub(crate) mod history;

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};

use axum::body::Bytes;
use ink_viewport::bundle::Frame;
use ink_viewport::ink_open::cache::BodyKeys;
use ink_viewport::ink_open::{self, BodyCache, Given, OpenFailure, OpenProgress, OpenStage, Opened, Options as OpenOptions, Sweep};
use ink_viewport::lit::looks::Tables;
use ink_viewport::motion::Table;
use ink_viewport::scene::{GeoPatch, Scene};
use ink_viewport::viewer::watch;

use crate::assembly::{self, Assembly, PlacedPart};
use crate::dto::StudyDto;
use crate::engine::loader::SETTLE_SECONDS;

fn words_of(s: &Scene) -> usize {
    s.meta.len() + s.tree.len() + s.surf.len()
}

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

/// A picture that has only been added to since: how much of the scene it had, each of its words where it was.
#[derive(Clone, Copy)]
struct Step {
    revision: u64,
    words: usize,
    ops: usize,
    /// Its motion was that of the one now up.
    same_motion: bool,
}

/// The scene a revision of the bundle shows, kept to be patched by the next reload, and encoded
/// (whole, or as the delta from the revision it patched) only when a client asks or when warmed.
pub(crate) struct Shown {
    /// Only on a finished picture, with every moment found. Never written to disk.
    timeline: Option<u128>,
    /// 0 till it is shown; or, loaded, that of the picture up, which it is again.
    pub(crate) revision: u64,
    /// Lock ordering: always acquire `delta` before `drawn.scene` (never the reverse).
    delta: Mutex<Option<DeltaState>>,
    /// Those it was filled in from, which have all but the words at its end: a client still at one of them is sent those
    /// in one delta.
    steps: Vec<Step>,
    /// Its scene's words, and how many it had when it was last built whole, with those that filled it in since.
    words: (usize, usize),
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
    /// Bodies nothing is drawn of yet.
    lacking: Vec<usize>,
    /// The bundle gzipped, and plain (`Reads::plain`).
    whole: [OnceLock<Result<Bytes, String>>; 2],
    #[cfg(test)]
    encodes: std::sync::atomic::AtomicUsize,
}

impl Drawn {
    /// Whether what `other` draws, made of the same bodies, is this: placed, coloured, named and sized alike.
    fn same_picture(&self, other: &Drawn) -> bool {
        let (a, b) = (self.scene.read().unwrap(), other.scene.read().unwrap());
        let (Some(a), Some(b)) = (a.as_ref(), b.as_ref()) else { return false };
        (a.lo, a.hi, a.cell) == (b.lo, b.hi, b.cell)
            && a.xf == b.xf
            && a.inst_body == b.inst_body
            && (&a.piece_of, &a.hung) == (&b.piece_of, &b.hung)
            && (&self.tables.irec, &self.tables.looks) == (&other.tables.irec, &other.tables.looks)
            && (&self.labels, &self.name, self.shape_reads_time) == (&other.labels, &other.name, other.shape_reads_time)
    }
}

impl Shown {
    /// Whether each part is drawn in its shape, if only roughly.
    pub(crate) fn is_whole(&self) -> bool {
        self.drawn.lacking.is_empty()
    }

    pub(crate) fn has_moving_wires(&self) -> bool {
        self.drawn.scene.read().unwrap().as_ref().is_some_and(|s| s.hung.iter().any(|h| !h.times.is_empty()))
    }

    /// Including those moved by a slider alone, which have no timeline.
    pub(crate) fn has_live_wires(&self) -> bool {
        self.drawn.scene.read().unwrap().as_ref().is_some_and(|s| !s.hung.is_empty())
    }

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
    /// encoded already for a client reading otherwise) or was filled in from it.
    pub(crate) fn delta_from(&self, base: u64, reads: Reads) -> Option<BundleResult> {
        let mut guard = self.delta.lock().unwrap();
        match guard.as_ref()? {
            DeltaState::Encoded { base: from, reads: r, bytes } if (*from, *r) == (base, reads) => Some(BundleResult::Ready(bytes.clone())),
            DeltaState::Pending { base: from, patch, held } if *from == base => {
                let held = reads.keeps_motion.then_some(held.as_ref());
                let res = self.encoded_delta(base, reads, held, |_| Cow::Borrowed(patch));
                if let BundleResult::Ready(bytes) = &res {
                    // Drop `GeoPatch` immediately now that the delta is encoded.
                    *guard = Some(DeltaState::Encoded { base, reads, bytes: bytes.clone() });
                }
                Some(res)
            }
            _ => {
                drop(guard);
                let step = self.steps.iter().find(|s| s.revision == base)?;
                let held = (reads.keeps_motion && step.same_motion).then_some(self.drawn.motion.as_ref());
                Some(self.encoded_delta(base, reads, held, |scene| {
                    let words = &scene.surf[scene.surf.len() - (words_of(scene) - step.words)..];
                    Cow::Owned(GeoPatch { at: step.words as u32, words: words.iter().map(|w| w.to_bits()).collect(), ops: scene.patch_ops[step.ops..].to_vec() })
                }))
            }
        }
    }

    fn encoded_delta<'a>(&self, base: u64, reads: Reads, held: Option<Option<&Table>>, patch: impl FnOnce(&Scene) -> Cow<'a, GeoPatch>) -> BundleResult {
        let d = &*self.drawn;
        let guard = d.scene.read().unwrap();
        let Some(scene) = guard.as_ref() else {
            return BundleResult::Superseded;
        };
        let patch = patch(scene);
        BundleResult::Ready(
            ink_viewport::bundle::encode_delta(base, self.revision, &patch, &d.name, &d.labels, scene, &d.tables, d.motion.as_ref(), held, reads.frame()).map(Bytes::from),
        )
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
        Shown { timeline: self.timeline, revision: 0, delta: Mutex::new(None), steps: Vec::new(), words: self.words, drawn: self.drawn.clone() }
    }

    /// The steps of what this is filled in to, `scene` being its own.
    fn steps_on(&self, scene: &Scene, same_motion: bool) -> Vec<Step> {
        let this = Step { revision: self.revision, words: self.words.0, ops: scene.patch_ops.len(), same_motion };
        self.steps.iter().map(|s| Step { same_motion: s.same_motion && same_motion, ..*s }).chain([this]).collect()
    }

    /// The same with `scene` in place of its own, of the same words: `patch` is empty.
    fn again_with(&self, scene: Scene, patch: GeoPatch) -> Shown {
        let d = &self.drawn;
        let drawn = Drawn {
            scene: RwLock::new(Some(scene)),
            tables: d.tables.clone(),
            motion: d.motion.clone(),
            shape_reads_time: d.shape_reads_time,
            labels: d.labels.clone(),
            name: d.name.clone(),
            keys: d.keys.clone(),
            lacking: d.lacking.clone(),
            whole: Default::default(),
            #[cfg(test)]
            encodes: Default::default(),
        };
        let delta = Mutex::new(Some(DeltaState::Pending { base: self.revision, patch, held: d.motion.clone() }));
        Shown { timeline: None, revision: 0, delta, steps: Vec::new(), words: self.words, drawn: Arc::new(drawn) }
    }

    /// The same as it moves, in the room it moves in, and the boxes it is drawn by.
    pub(crate) fn playing(&self, motion: Table, bounds: ([f32; 3], [f32; 3])) -> Result<Option<(usize, Shown)>, String> {
        let Some(mut scene) = self.drawn.scene.read().unwrap().clone() else { return Ok(None) };
        motion.check_count(scene.xf.len())?;
        (scene.lo, scene.hi) = bounds;
        let (boxes, steps) = (scene.boxes, self.steps_on(&scene, false));
        let patch = GeoPatch { at: words_of(&scene) as u32, words: Vec::new(), ops: Vec::new() };
        let mut shown = Shown { steps, ..self.again_with(scene, patch) };
        Arc::get_mut(&mut shown.drawn).expect("just made").motion = Some(motion);
        Ok(Some((boxes, shown)))
    }

    /// Whether the words patches added to its scene, those of what they replaced unread, are a quarter of what it was built
    /// with: it is then built whole again, so a finished model is no more than it draws.
    fn mostly_patched(&self) -> bool {
        self.words.0 > self.words.1 + self.words.1 / 4
    }

    /// Whether nothing in its scene is there for what a patch replaced.
    #[cfg(test)]
    pub(crate) fn is_all_its_own(&self) -> bool {
        self.words.0 == self.words.1
    }

    /// Whether it draws what `other` does, whatever patches left in its scene that nothing reads.
    #[cfg(test)]
    pub(crate) fn draws_as(&self, other: &Shown) -> bool {
        let (a, b) = (&self.drawn, &other.drawn);
        a.keys.changed(&b.keys).is_some_and(|c| c.is_empty()) && a.motion == b.motion && a.same_picture(b)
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
    /// The actual reads, including files the watcher follows by metadata only.
    pub(crate) reads: Arc<Vec<(PathBuf, Option<u128>)>>,
    pub(crate) boxes: usize,
    pub(crate) pending_bodies: usize,
    /// As another build of Ink left it (`ink_open::Opened::older`): shown, and nothing answered from it.
    pub(crate) older: bool,
    /// It is as it was kept, with nothing of it loaded in this process (`read_behind`).
    pub(crate) kept: bool,
    pub(crate) load_ms: u64,
    /// What its parts list is made of, for the load to make it again once its wires are at rest (`list_wires`).
    pub(crate) placed: Option<Vec<PlacedPart>>,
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

    /// Even an edit undone since the job started could have changed what it read.
    pub(crate) fn original_stamps_match(&self) -> bool {
        !self.watched.is_empty() && self.watched.iter().all(|(p, loaded, _)| *loaded == watch::Loaded::Verified(watch::stamp(p)))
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
        Ok(OpenOptions { fit_seconds: 0.0, pieces: true, target: target.map(str::to_string), params, sweep: self.sweep.clone(), ..Default::default() })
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
    let opts = OpenOptions { fit_seconds: 0.0, pieces: true, target: target.map(str::to_string), ..Default::default() };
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
    reads: Arc<Vec<(PathBuf, Option<u128>)>>,
    pending_bodies: usize,
    older: bool,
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
            reads: loaded.reads.clone(),
            pending_bodies: loaded.pending_bodies,
            older: loaded.older,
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
            reads: self.reads.clone(),
            boxes,
            pending_bodies: self.pending_bodies,
            older: self.older,
            kept: false,
            load_ms: self.load_ms,
            placed: None,
            shown,
        }
    }
}

/// Files whose model is not begun till its guess was shown: on a busy machine it may else be there first, and rightly no guess
/// is shown. The guess is made again after a minute.
#[cfg(test)]
pub(crate) static MODEL_AFTER_GUESS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) static TRIED_GUESS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The least the wires of a guess have to settle before it is made again.
const GUESS_AGAIN: Duration = Duration::from_secs(2);

// A refresh reads the whole design again while the real load is still growing.
// Allow a working set for each, without counting swap. Otherwise keep the first
// picture until the real load replaces it.
fn room_to_refresh(free: Option<f64>, resident: Option<f64>) -> bool {
    free.zip(resident).is_none_or(|(free, resident)| free > 2. * resident)
}

fn resident_bytes() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| Some(line.strip_prefix("VmRSS:")?.split_whitespace().next()?.parse::<f64>().ok()? * 1024.))
}

#[test]
fn only_known_memory_pressure_holds_back_a_repeat_picture() {
    assert!(!room_to_refresh(Some(5.), Some(3.)));
    assert!(room_to_refresh(Some(7.), Some(3.)));
    assert!(room_to_refresh(None, None));
    assert!(room_to_refresh(Some(5.), None));
}

/// Sets its flags when it goes, whether what it went with returned or panicked.
struct Over<'a>([&'a AtomicBool; 2]);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        self.0.iter().for_each(|flag| flag.store(true, Ordering::Relaxed));
    }
}

/// Waits for `long`: false as soon as `over`.
fn pause(long: Duration, over: &AtomicBool) -> bool {
    let until = Instant::now() + long;
    while Instant::now() < until && !over.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(20));
    }
    !over.load(Ordering::Relaxed)
}

/// What is already up while this open runs. Even a whole picture may be a guess.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum OnScreen {
    Other,
    Whole,
    SettledWires,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn load_progressive(
    path: &Path,
    target: Option<&str>,
    inputs: &OpenInputs,
    cache: &BodyCache,
    cancel: &Arc<AtomicBool>,
    prev: Option<&Arc<Shown>>,
    on_screen: OnScreen,
    prev_watched: &[watch::Entry],
    on_progress: &(dyn Fn(OpenProgress) + Sync),
    seconds: f64,
    mut publish: impl FnMut(LoadedGeometry) -> Result<Arc<Shown>, String> + Send,
) -> Result<LoadedGeometry, OpenFailure> {
    let t0 = SystemTime::now();
    let over_whole = on_screen != OnScreen::Other;
    let entry_target = path.canonicalize().ok();
    let opts = OpenOptions { over_whole, unwired: !over_whole, ..inputs.options(target)? };
    let mut preview: Option<(Arc<Shown>, PreviewMeta)> = None;
    // The model as it was last left, its files unchanged since: a load would come to the same. Else it is a picture for the
    // while (`Opened::checking`), and the load behind it makes the model.
    let kept = (!over_whole).then(|| ink_open::open_kept(path, &opts, cache)).flatten();
    let unsettled = kept.as_ref().is_some_and(|o| o.hangs.as_ref().is_some_and(|h| !h.found));
    let whole = kept.as_ref().is_some_and(|o| !o.checking);
    // (One that cannot be drawn is as none.)
    let kept = kept.and_then(|opened| {
        let made = finish_opened(path, opened, entry_target.as_deref(), t0, None, None, Some(&**cancel));
        made.inspect_err(|e| eprintln!("ink: the picture kept was not drawn ({}), so the model is loaded", e.message)).ok()
    });
    let showing_kept = kept.is_some();
    if let Some(loaded) = kept {
        if whole {
            return Ok(LoadedGeometry { kept: true, ..loaded });
        }
        let meta = PreviewMeta::from_loaded(&loaded);
        let shown = publish(loaded).map_err(|message| OpenFailure { message, files: Vec::new() })?;
        preview = Some((shown, meta));
    }
    // (What is kept has its wires in it, as many as were at rest.)
    let opts = OpenOptions { unwired: opts.unwired && !showing_kept, ..opts };
    let mut before = None;
    let mut show = |frame: ink_open::PreviewFrame| {
        let loaded = match frame {
            ink_open::PreviewFrame::First(opened) => {
                // What was shown stays whole beside a guess, for the engine to show again should the model fail.
                before = before.take().or_else(|| prev.filter(|_| opened.guessed > 0).map(|p| p.drawn.clone()));
                let (base, watched) = base_of(&preview, prev, prev_watched);
                let laying = opened.laying;
                let mut unhung = if !over_whole && opened.guessed > 0 { ink_open::Unhung::of(path, &opts, cache, &opened) } else { None };
                let loaded = finish_opened(path, *opened, entry_target.as_deref(), t0, base, Some(watched), Some(&**cancel)).map_err(|e| e.message)?;
                keep(&mut unhung, &loaded.shown, vec![settling(laying)], false);
                loaded
            }
            ink_open::PreviewFrame::Fitted(batch) => {
                let Some((base, meta)) = &preview else { return Ok(()) };
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let d = &base.drawn;
                let Some(mut scene) = d.scene.read().unwrap().clone() else { return Ok(()) };
                let mut keys = d.keys.clone();
                let steps = base.steps_on(&scene, true);
                let Some(patch) = batch.append(&mut scene, &mut keys) else { return Ok(()) };
                let (boxes, words) = (scene.boxes, words_of(&scene));
                // (What fills bodies nothing was drawn of replaces nothing: it is as though they had been built with the rest.)
                let changed = |k: usize| d.keys.bodies[k] != keys.bodies[k];
                let filled = d.lacking.iter().filter(|&&k| changed(k)).count() == (0..keys.bodies.len()).filter(|&k| changed(k)).count();
                let built = base.words.1 + if filled { words - base.words.0 } else { 0 };
                let drawn = Arc::new(Drawn {
                    scene: RwLock::new(Some(scene)),
                    tables: d.tables.clone(),
                    motion: d.motion.clone(),
                    shape_reads_time: d.shape_reads_time,
                    labels: d.labels.clone(),
                    name: d.name.clone(),
                    lacking: d.lacking.iter().copied().filter(|&k| !changed(k)).collect(),
                    keys,
                    whole: Default::default(),
                    #[cfg(test)]
                    encodes: Default::default(),
                });
                let delta = Mutex::new(Some(DeltaState::Pending { base: base.revision, patch, held: d.motion.clone() }));
                let shown = Shown { timeline: None, revision: 0, delta, steps, words: (words, built), drawn };
                meta.with_shown(boxes, shown)
            }
            // What is up so far plays, whatever of its shapes is still rough: the poses are the model's own.
            ink_open::PreviewFrame::Moving(moving) => {
                let ink_open::Moving { motion, bounds: [lo, hi], notes } = *moving;
                let Some((base, meta)) = &mut preview else { return Ok(()) };
                let span = (motion.times[0], motion.times[motion.times.len() - 1]);
                let Some((boxes, shown)) = base.playing(motion, (lo, hi))? else { return Ok(()) };
                let assembly = Arc::make_mut(&mut meta.assembly);
                (assembly.time_span, assembly.bounds) = (span, Some((lo, hi)));
                assembly.picture_notes.extend(sentences(notes));
                meta.with_shown(boxes, shown)
            }
        };
        let meta = PreviewMeta::from_loaded(&loaded);
        preview = Some((publish(loaded)?, meta));
        Ok(())
    };
    let open_told = |guess, told: &(dyn Fn(OpenProgress) + Sync), show: &mut (dyn FnMut(ink_open::PreviewFrame) -> Result<(), String> + Send)| {
        ink_open::open_progressive_tracked(path, &opts, cache, guess, seconds, cancel, told, show)
    };
    let open = |guess, show: &mut (dyn FnMut(ink_open::PreviewFrame) -> Result<(), String> + Send)| open_told(guess, on_progress, show);
    let wires_known = || {
        let root = ink_open::import_root(path);
        ink_open::ink::lang::Doc::knows_live_surroundings(ink_open::ink::registry(), path, root.as_slice(), &opts.params)
    };
    let mut opened = if showing_kept && !unsettled {
        open(None, &mut |_| Ok(()))?
    } else if seconds >= SETTLE_SECONDS || inputs.sweep.is_some() || (on_screen == OnScreen::SettledWires && wires_known()) {
        // No guess for a sweep, an open that waits, or an edit whose wires still see the
        // same surroundings. In the last case a guess takes longer than the drawing itself.
        open(None, &mut show)?
    } else {
        // Wires nobody has laid yet are first left out. The model itself is opened beside
        // that, from when the first of them is guessed.
        let (tell, told) = std::sync::mpsc::channel();
        #[cfg(test)]
        let after = MODEL_AFTER_GUESS.lock().unwrap().iter().any(|p| p == path);
        #[cfg(test)]
        if after {
            TRIED_GUESS.lock().unwrap().push(path.to_path_buf());
        }
        #[cfg(not(test))]
        let after = false;
        let guessing: ink_open::Guessing = Arc::new({
            let tell = tell.clone();
            move || _ = (!after).then(|| tell.send(true))
        });
        // Set once there is some of the model itself, or its open is over in any way: no guess is shown after that.
        let settled = AtomicBool::new(false);
        // Set once its wires are all at rest, or as above: no guess is made again after that.
        let at_rest = Arc::new(AtomicBool::new(false));
        std::thread::scope(|s| {
            // (`tell` goes with the guess, also where that panics: the model waits for no more word then.)
            let (open, settled, at_rest, tell) = (&open, &settled, &at_rest, tell);
            let model = s.spawn(move || {
                let _over = Over([settled, at_rest]);
                // (Its parts are compiled once its text is read, and the wires in it laid.)
                let read = |p: OpenProgress| {
                    if p.stage == OpenStage::Compiling {
                        at_rest.store(true, Ordering::Relaxed);
                    }
                    on_progress(p);
                };
                told.recv().is_ok_and(|guessed| guessed).then(|| {
                    open_told(None, &read, &mut |_| {
                        settled.store(true, Ordering::Relaxed);
                        Ok(())
                    })
                })
            });
            // (The parts first: till they are fitted the wires settle one job at a time.)
            let hold = ink_open::ink::lang::HoldAhead::new();
            let guess = open(Some(guessing), &mut |frame| {
                let guessed = matches!(&frame, ink_open::PreviewFrame::First(o) if o.guessed > 0);
                if guessed && !after {
                    _ = tell.send(true);
                }
                // (Of one kept with more than this, what is up stays till the guess is whole.)
                let shown = if settled.load(Ordering::Relaxed) {
                    Err("the model itself is there".to_string())
                } else if showing_kept {
                    Ok(())
                } else {
                    show(frame)
                };
                if guessed && after {
                    _ = tell.send(true);
                }
                shown
            });
            drop(hold);
            let guessed = guess.as_ref().is_ok_and(|o| o.guessed > 0);
            _ = tell.send(guessed);
            let guess = if guessed {
                if let Ok(opened) = guess
                    && !settled.load(Ordering::Relaxed)
                {
                    let wires = opened.laying;
                    let mut left = wires;
                    let progress = |left| on_progress(OpenProgress { stage: OpenStage::Settling, done: wires - left, total: wires });
                    _ = show(ink_open::PreviewFrame::First(Box::new(opened)));
                    progress(left);
                    // The model settles its wires one after another, and what has come to rest is kept: the guess is made
                    // again among that, till all of it has. (A third of the time at most, and no pictures of it half made: it
                    // takes from what they settle by.)
                    let opts = OpenOptions { unwired: false, ..opts.clone() };
                    let mut rest = if after { Duration::from_secs(60) } else { GUESS_AGAIN };
                    while left > 0 && pause(rest, at_rest) {
                        if !room_to_refresh(ink_open::ink::memory::system_available(false), resident_bytes()) {
                            // Only a fresh picture tells us the count. Show the moving bar until we have one.
                            on_progress(OpenProgress { stage: OpenStage::Settling, done: 0, total: 0 });
                            continue;
                        }
                        let (began, quiet) = (Instant::now(), |_: OpenProgress| {});
                        let again = ink_open::open_progressive_tracked(path, &opts, cache, Some(Arc::new(|| ())), SETTLE_SECONDS, at_rest, &quiet, |_| Ok(()));
                        rest = (2 * began.elapsed()).max(GUESS_AGAIN);
                        let Ok(opened) = again else { break };
                        if opened.laying >= left || at_rest.load(Ordering::Relaxed) {
                            continue;
                        }
                        left = opened.laying;
                        if left > 0 && show(ink_open::PreviewFrame::First(Box::new(opened))).is_err() {
                            break;
                        }
                        progress(left);
                    }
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
    let mut unhung = ink_open::Unhung::of(path, &opts, cache, &opened);
    // Wires that follow a timeline are first carried along it as they were loaded, for a slider someone already holds, and
    // shown at rest as that is found, outward from there.
    let strands = opened.strands.clone().filter(|s| s.play());
    let timeline = strands.as_ref().and_then(|s| s.timeline());
    let (base, watched) = base_of(&preview, prev, prev_watched);
    // Take just the completed timeline before finish_opened can take the scene. Place the new rods as
    // usual, but list the parts from their final bounds straight away, with no provisional picture.
    let settled = prev
        .filter(|p| on_screen == OnScreen::SettledWires && timeline.is_some() && p.timeline == timeline)
        .and_then(|p| Some(p.drawn.scene.read().unwrap().as_ref()?.hung.clone()));
    let strands = if let Some(hung) = settled {
        opened.hang_strands(true, &|| cancel.load(Ordering::Relaxed));
        opened.hung = hung;
        None
    } else {
        strands
    };
    let notes = sentences(opened.notes.clone());
    let mut loaded = finish_opened(path, opened, entry_target.as_deref(), t0, base, Some(watched), Some(&**cancel))?;
    let said = loaded.assembly.picture_notes[notes.len()..].to_vec();
    let Some(strands) = strands else {
        loaded.shown.timeline = timeline;
        loaded.placed = None;
        keep(&mut unhung, &loaded.shown, said, true);
        return Ok(loaded);
    };
    let pending = std::mem::replace(&mut loaded.pending_bodies, 1);
    let placed = loaded.placed.take();
    Arc::make_mut(&mut loaded.assembly).picture_notes.push(settling(strands.count()));
    let mut meta = PreviewMeta::from_loaded(&loaded);
    let failed = |message: String| OpenFailure { message, files: Vec::new() };
    let mut shown = publish(loaded).map_err(failed)?;
    if !over_whole && !showing_kept {
        // (Closed before they are at rest, it opens with them as they are now.)
        keep(&mut unhung, &shown, [said, vec![settling(strands.count())]].concat(), false);
    }
    let hung_on = |meta: &PreviewMeta, shown: &Shown, hung: Vec<ink_viewport::strands::Hanging>| {
        let mut scene = shown.drawn.scene.read().unwrap().clone()?;
        scene.hung = hung.into();
        let (boxes, words) = (scene.boxes, words_of(&scene));
        let patch = GeoPatch { at: words as u32, words: Vec::new(), ops: Vec::new() };
        Some(meta.with_shown(boxes, shown.again_with(scene, patch)))
    };
    let stop = || cancel.load(Ordering::Relaxed);
    let (hung, said) = strands.rest(&stop, &mut |hung| {
        // (One not taken is made up for by the next.)
        if !stop()
            && let Some(more) = hung_on(&meta, &shown, hung)
            && let Ok(more) = publish(more)
        {
            shown = more;
        }
    });
    if stop() {
        return Err(failed("cancelled".into()));
    }
    meta.pending_bodies = pending;
    Arc::make_mut(&mut meta.assembly).picture_notes = [notes, said.clone()].concat();
    let mut loaded = hung_on(&meta, &shown, hung).ok_or_else(|| failed("cancelled".into()))?;
    if let (Some(placed), Some(scene)) = (placed, &*loaded.shown.drawn.scene.read().unwrap()) {
        list_wires(scene, placed, Arc::make_mut(&mut loaded.assembly), Arc::make_mut(&mut loaded.part_bounds));
    }
    if said.is_empty() {
        loaded.shown.timeline = timeline;
    }
    keep(&mut unhung, &loaded.shown, said, true);
    Ok(loaded)
}

/// Lists each wire that hangs, once it is at rest, by where it hangs in `scene`: its box and its size, and the lines and names made of them.
fn list_wires(scene: &Scene, mut placed: Vec<PlacedPart>, assembly: &mut Assembly, bounds: &mut PartBounds) {
    let at: HashMap<usize, usize> = scene.listed().enumerate().map(|(k, i)| (i, k)).collect();
    for h in scene.hung.iter().filter(|h| !h.at.is_empty()) {
        if let Some(&k) = scene.piece_of[h.first].and_then(|of| at.get(&(of as usize))) {
            (placed[k].lo, placed[k].hi) = h.reach();
            bounds.insert(assembly.parts[k].id.clone(), h.reach());
        }
    }
    let listed = assembly::from_placed_parts(&assembly.file, placed, None);
    for (part, new) in assembly.parts.iter_mut().zip(listed.parts) {
        (part.name, part.sku, part.group, part.size_mm) = (new.name, new.sku, new.group, new.size_mm);
    }
}

/// Keeps a model with where its wires are in `shown`, what of that is a guess, and whether they are all found (`ink_open::Hangs`).
fn keep(unhung: &mut Option<ink_open::Unhung>, shown: &Shown, said: Vec<String>, found: bool) {
    if let (Some(unhung), Some(scene)) = (unhung, &*shown.drawn.scene.read().unwrap()) {
        unhung.keep(ink_open::Hangs { hung: scene.hung.to_vec(), said, found }, &scene.xf);
    }
}

const SETTLING: &str = "Settling: ";

fn settling(wires: usize) -> String {
    match wires {
        1 => format!("{SETTLING}1 wire."),
        n => format!("{SETTLING}{n} wires."),
    }
}

/// `notes` once nothing settles any more: whether any of them said so.
pub(crate) fn none_settles(notes: &mut Vec<String>) -> bool {
    let many = notes.len();
    notes.retain(|n| !n.starts_with(SETTLING));
    notes.len() < many
}

/// What a load's picture is patched onto.
#[derive(Clone, Copy)]
enum Base<'a> {
    /// What was shown before it.
    Before(&'a Arc<Shown>),
    /// Its own picture so far.
    Filling(&'a Arc<Shown>),
}

/// What a picture is drawn over: the last one up, else what was shown before this load.
fn base_of<'a>(preview: &'a Option<(Arc<Shown>, PreviewMeta)>, prev: Option<&'a Arc<Shown>>, prev_watched: &'a [watch::Entry]) -> (Option<Base<'a>>, &'a [watch::Entry]) {
    preview.as_ref().map_or((prev.map(Base::Before), prev_watched), |(shown, meta)| (Some(Base::Filling(shown)), meta.watched.as_slice()))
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

/// Notes as they are read one after another.
fn sentences(notes: Vec<String>) -> Vec<String> {
    notes.into_iter().map(|n| if n.ends_with('.') { n } else { n + "." }).collect()
}

fn finish_opened(
    path: &Path,
    mut opened: Opened,
    entry_target: Option<&Path>,
    t0: SystemTime,
    base: Option<Base>,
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
    let (sources, older) = (opened.sources, opened.older);
    let file_keys = std::mem::take(&mut opened.file_keys);
    let t_watch = Instant::now();
    let watched = build_watched(path, std::mem::take(&mut opened.files), &file_keys, entry_target, prev_watched);
    let failed = |message| OpenFailure { message, files: watched.clone() };
    let watch_ms = t_watch.elapsed().as_secs_f64() * 1e3;

    let names = std::mem::take(&mut opened.labels);
    let mut placed_on = std::mem::take(&mut opened.placed_on);
    let mut products = std::mem::take(&mut opened.products);
    let undrawn = std::mem::take(&mut opened.undrawn);
    let notes = std::mem::take(&mut opened.notes);
    let what = std::mem::take(&mut opened.what);
    let inst_body: Vec<u32> = opened.dump.instances.iter().map(|i| i.body).collect();
    let body_sizes: Vec<[f32; 3]> = opened.dump.bodies.iter().map(|b| [b.hi[0] - b.lo[0], b.hi[1] - b.lo[1], b.hi[2] - b.lo[2]]).collect();
    let body_looks = opened.looks.clone();
    let body_info = std::mem::take(&mut opened.body_info);
    // Wires that hang between moving parts, along the timeline: the window has no solver to follow them with.
    let live_params = std::mem::take(&mut opened.live_params);
    let soon = pending_bodies > 0 || opened.strands.as_ref().is_some_and(ink_viewport::strands::Opened::play);
    let mut picture_notes = sentences(notes);
    picture_notes.extend(opened.hang_strands(soon, &|| cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire))));

    // Only the time inputs of the body-local fields affect volume. Placement
    // tracks and animated paint have their own programs. (A belt's pieces are still shapes; it is not. A wire
    // that hangs as the model was loaded, on no timeline, is.)
    let still = ink_viewport::strands::PIECES * opened.hung.iter().filter(|h| h.times.is_empty()).count();
    let shape_reads_time =
        opened.piece_of.iter().flatten().count() > still || opened.shapes.parts.iter().any(|p| !p.formula.frontier.is_empty() || p.own.iter().any(|f| !f.frontier.is_empty()));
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
    let lacking = std::mem::take(&mut opened.fit.lacking);
    let t_prev = Instant::now();
    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire)) {
        return Err(OpenFailure { message: "cancelled".into(), files: Vec::new() });
    }
    let (prev, filling) = match base {
        Some(Base::Filling(p)) => (Some(p), true),
        Some(Base::Before(p)) => (Some(p), false),
        None => (None, false),
    };
    // Whether the bodies and the motion are those of its own picture so far: a slow fit's last part was shown before it was done.
    let alike = filling && prev.is_some_and(|p| p.drawn.keys.changed(&keys).is_some_and(|c| c.is_empty()) && p.drawn.motion == opened.motion);
    let prev = prev.filter(|p| alike || !p.mostly_patched() && p.drawn.keys.changed(&keys).is_some());
    let mut scene_stolen = false;
    let prev_scene = prev.and_then(|p| {
        let (scene, stolen) = if alike { (p.drawn.scene.read().unwrap().clone()?, false) } else { Shown::take_or_clone_scene(p)? };
        scene_stolen = stolen;
        Some((scene, &p.drawn.keys))
    });
    let prev_ms = t_prev.elapsed().as_secs_f64() * 1e3;

    let t_scene = Instant::now();
    let (scene, tables, motion, patch) = opened.scene_after(prev_scene).map_err(failed)?;
    let scene_ms = t_scene.elapsed().as_secs_f64() * 1e3;
    let words = words_of(&scene);
    let (delta_state, built) = match (patch, prev) {
        (Some(patch), Some(p)) => (Some(DeltaState::Pending { base: p.revision, patch, held: p.drawn.motion.clone() }), p.words.1),
        _ => (None, words),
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
    // (A belt's bounds are all its pieces'.)
    for (i, of) in scene.piece_of.iter().enumerate() {
        if let (Some(of), Some((lo, hi))) = (of, inst_bounds[i]) {
            let all = inst_bounds[*of as usize].get_or_insert((lo, hi));
            *all = (std::array::from_fn(|k| all.0[k].min(lo[k])), std::array::from_fn(|k| all.1[k].max(hi[k])));
        }
    }
    // (A wire's are where it hangs, as the bundle tells them.)
    for h in scene.hung.iter().filter(|h| !h.at.is_empty()) {
        if let Some(of) = scene.piece_of[h.first] {
            inst_bounds[of as usize] = Some(h.reach());
        }
    }

    // A part an instance, a belt's pieces one of them: as the bundle lists them, their indices alike.
    let placed: Vec<PlacedPart> = scene
        .listed()
        .map(|i| {
            let body = inst_body[i];
            let look = body_looks.get(body as usize).copied().unwrap_or([0.5, 0.5, 0.5, 0.0, 0.5, 0.0]);
            let at = origins.get(i).copied().unwrap_or_default();
            let (lo, hi) = inst_bounds.get(i).copied().flatten().unwrap_or((at, at));
            let info = body_info.get(body as usize);
            PlacedPart {
                path: names.get(i).cloned().unwrap_or_else(|| format!("part {i}")),
                body,
                body_name: info.map(|b| b.name.clone()),
                def_key: info.map(|b| b.def_key.clone()),
                // (A belt's is what it reaches.)
                local_size: body_sizes.get(body as usize).filter(|_| scene.piece_of[i].is_none()).copied().unwrap_or([0.0; 3]),
                material: info.and_then(|b| b.material.clone()),
                density_kg_m3: info.and_then(|b| b.density_kg_m3),
                lo,
                hi,
                color: [look[0], look[1], look[2]],
                catalog: info.and_then(|b| b.catalog.clone()),
                frames: info.map(|b| b.frames.clone()).unwrap_or_default(),
                placed_on: placed_on.get_mut(i).map(std::mem::take).unwrap_or_default(),
                guess: info.and_then(|b| b.guess.clone()),
                product: products.get_mut(i).and_then(Option::take),
            }
        })
        .collect();

    let raw_bounds: Vec<([f32; 3], [f32; 3])> = placed.iter().map(|p| (p.lo, p.hi)).collect();
    let kept = scene.hung.iter().any(|h| !h.times.is_empty()).then(|| placed.clone());
    let mut asm = assembly::from_placed_parts(path, placed, time_span);
    asm.bounds = (scene.hi[0] >= scene.lo[0]).then_some((scene.lo, scene.hi));
    asm.what = what;
    asm.sources = Some(sources);
    asm.set_undrawn(&undrawn);
    (asm.picture_notes, asm.live_params) = (picture_notes, live_params);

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
        lacking,
        whole: Default::default(),
        #[cfg(test)]
        encodes: Default::default(),
    });
    let shown = match prev {
        // (Nothing to send again: `EngineInner::show`.)
        Some(p) if alike && p.drawn.same_picture(&drawn) => Shown { revision: p.revision, ..p.again() },
        _ => Shown { timeline: None, revision: 0, delta: Mutex::new(delta_state), steps: Vec::new(), words: (words, built), drawn },
    };
    let load_ms = t0.elapsed().map(|d| d.as_millis() as u64).unwrap_or(0);
    Ok(LoadedGeometry {
        path: path.to_path_buf(),
        assembly: Arc::new(asm),
        studies: Arc::new(studies),
        part_bounds: Arc::new(part_bounds),
        watched: Arc::new(watched),
        reads: Arc::new(file_keys),
        boxes,
        pending_bodies,
        older,
        kept: false,
        load_ms,
        placed: kept,
        shown,
    })
}

/// Loads a model drawn from what was kept of it, for its first edit to start from what that leaves in memory. Quietly:
/// nothing waits for it, or hears of it, and it ends with the next load (`cancel`).
///
/// What its files hold (`Opened::sources`); none where it did not open.
pub(crate) fn read_behind(path: &Path, target: Option<&str>, cache: &BodyCache, cancel: &Arc<AtomicBool>) -> Option<u128> {
    ink_viewport::give_way();
    let opts = OpenInputs::default().options(target).ok()?;
    ink_open::open_progressive_tracked(path, &opts, cache, None, SETTLE_SECONDS, cancel, &|_| {}, |_| Ok(())).ok().map(|o| o.sources)
}

/// A wire that does not lie is drawn as a guess, and whoever asks what is shown is told so.
#[test]
fn a_wire_that_does_not_lie_is_said_to_be_a_guess() {
    let dir = std::env::temp_dir().join(format!("ink-engine-not-laid-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let post = |name: &str, x: &str, turn: &str| format!("(body {name} (shape (box-bounds {x} -8 8 -8 8)) (port p (at (rot-y {turn})) (pins a)))");
    let said = |long: u32| {
        let file = dir.join(format!("{long}.ink"));
        let wire = format!("(wiring loom (wire one l/p r/p (fep-wire 24) (length {long})))");
        std::fs::write(
            &file,
            format!(
                "(import \"std\") {} {} (assembly root (instance l left) (instance r right (at (move 100 0 0))) {wire})",
                post("left", "-8 0", "90"),
                post("right", "0 8", "-90")
            ),
        )
        .unwrap();
        let loaded = load_ink_exact(&file, None, &BodyCache::new()).unwrap();
        let guess = loaded.assembly.parts.iter().map(|p| (p.path.as_str(), p.guess.is_some())).filter(|p| p.1).map(|p| p.0.to_string()).collect::<Vec<_>>();
        (crate::answers::model_notes(&loaded.assembly, 0).iter().any(|n| n.starts_with("Only a guess: one does not fit")), guess)
    };
    assert_eq!([said(60), said(130)], [(true, vec!["root/loom/one".to_string()]), (false, vec![])]);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A belt drawn as its pieces is one part of the assembly, and the parts are the bundle's instances in their order: a
/// pick, a selection and the parts list go by it. Its bounds are all of it, and it is weighed anew as it moves.
#[test]
fn a_belt_is_one_part_and_the_parts_are_the_bundles_instances() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../viewport/tests/ink/belts.ink");
    let loaded = load_ink_exact(&file, None, &BodyCache::new()).unwrap();
    let parts: Vec<&str> = loaded.assembly.parts.iter().map(|p| p.path.as_str()).collect();
    let (_, _, m, _) = ink_viewport::bundle::decode(&loaded.shown.whole().unwrap()).unwrap();
    let listed: Vec<&str> = m["instances"].as_array().unwrap().iter().map(|i| i["path"].as_str().unwrap()).collect();
    assert_eq!(parts, listed);
    assert_eq!(parts.iter().filter(|p| p.ends_with("/belt")).count(), 3);
    assert_eq!((m["has_moving"].as_bool(), m["belts"]["belts"].as_array().unwrap().len()), (Some(false), 3));
    let belt = &loaded.assembly.parts[parts.iter().position(|p| *p == "root/held/belt").unwrap()];
    let (lo, hi) = loaded.part_bounds[&belt.id];
    assert!(lo[0] < -8.0 && hi[0] > 108.0, "round both its idlers: {lo:?} {hi:?}");
    assert!(loaded.shown.shape_reads_time());
}

/// A wire between parts that move is in the window too, though nothing there can settle it: from plug to plug where the
/// model was loaded, and all along the slider that moves one of them.
#[test]
fn a_wire_between_moving_parts_goes_from_plug_to_plug_along_the_timeline() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../kernel/examples/filament-tube.ink");
    for sweep in [None, Some(Sweep { name: "head-x".into(), lo: -125.0, hi: 125.0, t: 0.0 })] {
        let inputs = OpenInputs { sweep: sweep.clone(), ..Default::default() };
        let shown = Mutex::new(Vec::new());
        let loaded = load_progressive(&file, None, &inputs, &BodyCache::new(), &Arc::default(), None, OnScreen::Other, &[], &|_| {}, 0.0, |l| {
            let settling = l.assembly.picture_notes == ["Settling: 1 wire."];
            shown.lock().unwrap().push((l.pending_bodies, l.assembly.playback_span().is_some() && settling));
            Ok(Arc::new(l.shown))
        })
        .unwrap();
        // A slider already held plays before its wires are at rest, and they are said not to be yet.
        assert_eq!((shown.into_inner().unwrap().contains(&(1, true)), loaded.pending_bodies), (sweep.is_some(), 0));
        let (_, _, m, bin) = ink_viewport::bundle::decode(&loaded.shown.whole().unwrap()).unwrap();
        let listed = m["instances"].as_array().unwrap();
        let tube = listed.iter().position(|i| i["path"].as_str().unwrap().ends_with("/tube")).expect("the tube is listed");
        let belts = m["belts"]["belts"].as_array().unwrap();
        let drawn = belts.iter().find(|b| b["stands_for"] == tube).expect("and drawn");
        let (strand, places) = (&drawn["strand"], drawn["members"].as_array().unwrap().len() + 1);
        let times: Vec<f64> = strand["times"].as_array().unwrap().iter().map(|t| t.as_f64().unwrap()).collect();
        assert_eq!(times.len() > 50, sweep.is_some(), "{times:?}");
        let at = |k: usize| -> [f64; 3] {
            let o = strand["offset"].as_u64().unwrap() as usize + k * 12;
            std::array::from_fn(|c| f64::from(f32::from_le_bytes(bin[o + c * 4..o + c * 4 + 4].try_into().unwrap())))
        };
        let far = |a: [f64; 3], b: [f64; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>().sqrt();
        // (Four mm in the fittings' mouths, 5 up.)
        for k in 0..times.len().max(1) {
            let x = times.get(k).map_or(0.0, |u| -125.0 + 250.0 * u);
            let (from, to) = (at(k * places), at(k * places + places - 1));
            assert!(far(from, [0.0, -30.0, 5.0]) < 1e-3 && far(to, [x, 130.0, 5.0]) < 1e-3, "at {x}: {from:?} {to:?}");
            assert!(at(k * places + places / 2)[2] > 60.0, "it stands up between them");
            let (r, box_of) = (strand["radius"].as_f64().unwrap(), |s: &str, c: usize| m[s][c].as_f64().unwrap());
            for (i, c) in (0..places).flat_map(|i| (0..3).map(move |c| (i, c))) {
                let p = at(k * places + i)[c];
                assert!(box_of("lo", c) <= p - r + 1e-3 && p + r <= box_of("hi", c) + 1e-3, "the floor and the view are round it all along: {p}");
            }
        }
        let bounds = loaded.part_bounds[&loaded.assembly.parts[tube].id];
        // The parts list has the box the picture has, of where it came to rest and not of the first guess.
        let stand = &m["bodies"][m["instances"][tube]["body"].as_u64().unwrap() as usize];
        let told = |s: &str| -> [f32; 3] { std::array::from_fn(|k| stand[s][k].as_f64().unwrap() as f32) };
        assert_eq!(bounds, (told("bounds_lo"), told("bounds_hi")));
        assert_eq!(loaded.assembly.parts[tube].size_mm, Some(std::array::from_fn(|k| bounds.1[k] - bounds.0[k])));
        assert!(bounds.0[2] < bounds.1[2] && bounds.1[1] - bounds.0[1] > 150.0, "{bounds:?}");
        assert!(loaded.assembly.picture_notes.is_empty(), "{:?}", loaded.assembly.picture_notes);
        // The window may sweep either slider, whatever `ink check` says of them; a model with nothing to play has no timeline.
        assert_eq!(loaded.assembly.live_params, ["head-x", "head-y"]);
        assert_eq!(loaded.assembly.playback_span().is_some(), sweep.is_some());
    }
}

/// Two wires of one name are told apart by their size, which is that of the wire at rest, first opened or opened again.
#[test]
fn moving_wires_are_named_by_the_size_they_settle_at() {
    let dir = std::env::temp_dir().join(format!("ink-engine-wire-names-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("named.ink");
    let model = r#"(import "std") (t-span 0s 1s) (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move (+ 100 (* 40 (/ t 1s))) 0 0)))
          (instance c socket (at (rot-y 90) (move 0 80 0))) (instance d socket (at (rot-y -90) (move (+ 100 (* 40 (/ t 1s))) 80 0)))
          (wiring w-1 (wire lead a/p b/p (fep-wire 24) (length 170))) (wiring w-2 (wire lead c/p d/p (fep-wire 24) (length 500))))"#;
    std::fs::write(&file, model).unwrap();
    let open = || {
        let cache = BodyCache::with_disk(dir.join("cache/fit-v2"));
        load_progressive(&file, None, &OpenInputs::default(), &cache, &Arc::default(), None, OnScreen::Other, &[], &|_| {}, 0.0, |l| Ok(Arc::new(l.shown))).unwrap()
    };
    let (first, again) = (open(), open());
    let wires: Vec<_> = first.assembly.parts.iter().filter(|p| p.path.ends_with("/lead")).collect();
    assert!(wires.len() == 2 && wires.iter().all(|p| p.guess.is_none()), "{:?}", first.assembly.picture_notes);
    for p in wires {
        let (lo, hi) = first.part_bounds[&p.id];
        let long = (0..3).map(|k| hi[k] - lo[k]).fold(0f32, f32::max);
        assert!(p.name.ends_with(&format!(" · {long:.0} mm")), "{} of {lo:?} {hi:?}", p.name);
    }
    assert_eq!((&first.assembly.parts, &first.part_bounds), (&again.assembly.parts, &again.part_bounds));
    _ = std::fs::remove_dir_all(&dir);
}

/// Other tests open enough files to evict an entire process's warm drawings between
/// two edits. Give tests of a cache hit their own process with the normal cache size.
#[cfg(test)]
pub(crate) fn run_with_own_drawings() -> bool {
    if std::env::args_os().any(|arg| arg == "--test-threads=1") {
        return false;
    }
    let thread = std::thread::current();
    let test = thread.name().unwrap();
    let run = std::process::Command::new(std::env::current_exe().unwrap()).args(["--test-threads=1", "--exact", test]).output().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && out.contains("1 passed"), "{out}\n{}", String::from_utf8_lossy(&run.stderr));
    true
}

/// The plugs move the same way after both edits. Only the second brings a post across the wire's travel.
#[test]
fn a_wire_keeps_its_timeline_only_among_the_same_moving_parts() {
    if run_with_own_drawings() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("moving.ink");
    let model = r#"(import "std") (t-span 0s 1s)
        (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (body post (shape (box 5 5 160)))
        (assembly pair (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move (+ 100 (* 40 (/ t 1s))) 0 0)))
          (wiring w (wire lead a/p b/p (fep-wire 24) (length 170))))
        (assembly root (instance pair pair) (instance block post (at (move 60 (- 80 (* 10 (/ t 1s))) 0))))"#;
    let cache = BodyCache::new();
    let open = |src: &str, prev: Option<&Arc<Shown>>| {
        std::fs::write(&file, src).unwrap();
        let screen = if prev.is_some() { OnScreen::SettledWires } else { OnScreen::Other };
        let loaded = load_progressive(&file, None, &OpenInputs::default(), &cache, &Arc::default(), prev, screen, &[], &|_| {}, SETTLE_SECONDS, |l| Ok(Arc::new(l.shown))).unwrap();
        let hung = loaded.shown.drawn.scene.read().unwrap().as_ref().unwrap().hung.clone();
        assert_eq!(hung.len(), 1);
        (Arc::new(loaded.shown), hung, loaded.assembly.picture_notes.clone())
    };
    let (first, wire, notes) = open(model, None);
    assert!(notes.is_empty(), "{notes:?}");
    let (again, same, _) = open(&format!("{model}\n; still here"), Some(&first));
    assert!(Arc::ptr_eq(&wire, &same));
    let moved = model.replace("(* 10 ", "(* 80 ");
    let (_, changed, said) = open(&moved, Some(&again));
    assert!(!Arc::ptr_eq(&wire, &changed));
    let (_, clean, notes) = open(&moved, None);
    assert_eq!((changed, said), (clean, notes));
    let old = Arc::downgrade(&wire);
    drop((first, wire, again, same));
    assert!(old.upgrade().is_none(), "nothing besides the pictures holds a timeline");

    let short = model.replace("length 170", "length 120");
    let (first, _, said) = open(&short, None);
    assert!(said.iter().any(|s| s.contains("20.0 mm more than it has")), "{said:?}");
    assert!(first.timeline.is_none());
    let (again, _, notes) = open(&format!("{short}\n; still short"), Some(&first));
    assert!(again.timeline.is_none());
    assert_eq!(notes, said);
}

/// A model whose wires follow its timeline is drawn at once the next time, closed before they were at rest or after. They
/// are looked for again only where they were not all found, or came of files that are not these.
#[test]
fn a_model_with_moving_wires_opens_as_it_was_left() {
    let dir = std::env::temp_dir().join(format!("ink-engine-moving-kept-{}", std::process::id()));
    _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("moving.ink");
    let model = |long: u32| {
        let text = r#"(import "std") (t-span 0s 1s) (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root (instance c socket (at (rot-y 90))) (instance d socket (at (rot-y -90) (move (+ 100 (* 40 (/ t 1s))) 0 0)))
          (wiring w (wire good c/p d/p (fep-wire 24) (length LONG))))"#;
        std::fs::write(&file, text.replace("LONG", &long.to_string())).unwrap();
    };
    model(170);
    // Each picture shown: whether its wire is said to be settling, and where it hangs. `then`: with the first, and with one that settles.
    let open = |then: &(dyn Fn(bool, &AtomicBool) + Sync)| {
        let (cancel, shown) = (Arc::new(AtomicBool::new(false)), Mutex::new(Vec::new()));
        let seen = |l: &LoadedGeometry| (l.assembly.picture_notes == [settling(1)], l.shown.drawn.scene.read().unwrap().as_ref().unwrap().hung.to_vec());
        let loaded =
            load_progressive(&file, None, &OpenInputs::default(), &BodyCache::with_disk(dir.join("cache/fit-v2")), &cancel, None, OnScreen::Other, &[], &|_| {}, 0.0, |l| {
                assert!(l.shown.timeline.is_none(), "a picture still settling cannot supply a timeline");
                let seen = seen(&l);
                then(seen.0, &cancel);
                shown.lock().unwrap().push(seen);
                Ok(Arc::new(l.shown))
            });
        (shown.into_inner().unwrap(), loaded.ok().map(|l| (l.pending_bodies, seen(&l), l.assembly.live_params.clone())))
    };
    let (_, closed) = open(&|settling, cancel| cancel.store(settling, Ordering::Relaxed));
    assert!(closed.is_none(), "closed as its wire settles");

    let (shown, whole) = open(&|_, _| {});
    assert!(shown[0].0 && shown[0].1[0].times.len() > 50, "drawn at once, its wire said to settle still");
    let whole = whole.unwrap();
    assert!(whole.0 == 0 && !whole.1.0);

    let (shown, again) = open(&|_, _| {});
    assert!(shown.is_empty(), "the model at once, and nothing settled again");
    assert_eq!(again.as_ref(), Some(&whole));

    model(180);
    let (shown, edited) = open(&|_, _| {});
    let edited = edited.unwrap();
    assert!(shown.iter().any(|s| s.0) && shown.iter().all(|s| *s != whole.1) && edited.1.1 != whole.1.1);
    let (shown, again) = open(&|_, _| {});
    assert_eq!((shown.len(), again.as_ref()), (0, Some(&edited)));

    // Opened by another meanwhile, whose wire is at rest first: what is kept of the one that settles still is not put over that.
    std::fs::remove_dir_all(dir.join("cache/open")).unwrap();
    open(&|settles, cancel| {
        if settles {
            assert_eq!(open(&|_, _| {}).1.as_ref(), Some(&edited));
            cancel.store(true, Ordering::Relaxed);
        }
    });
    let (shown, again) = open(&|_, _| {});
    assert_eq!((shown.len(), again.as_ref()), (0, Some(&edited)));
    std::fs::remove_dir_all(dir).unwrap();
}

/// One that fits where the model was loaded, and not farther on, is said to want what it does at the worst of the timeline.
#[test]
fn a_wire_too_short_farther_on_is_told_the_most_it_needs() {
    let dir = std::env::temp_dir().join(format!("ink-engine-short-farther-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("moving.ink");
    let model = r#"(import "std") (param u 110 (limits 80 150)) (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move u 0 0)))
          (wiring w (wire lead a/p b/p (fep-wire 24) (length 130))))"#;
    std::fs::write(&file, model).unwrap();
    let inputs = OpenInputs { sweep: Some(Sweep { name: "u".into(), lo: 80.0, hi: 150.0, t: 0.0 }), ..Default::default() };
    let loaded = load_progressive(&file, None, &inputs, &BodyCache::new(), &Arc::default(), None, OnScreen::Other, &[], &|_| {}, 0.0, |l| Ok(Arc::new(l.shown))).unwrap();
    let notes = &loaded.assembly.picture_notes;
    let told = |n: &String| n.contains("No rest found, and it is shortest at u 150.0: ") && n.contains("By estimate it needs 150.0 mm, 20.0 mm more than it has");
    assert!(notes.iter().filter(|n| n.starts_with("Drawn by a guess at ")).count() == 1 && notes.iter().any(told), "{notes:?}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// One of them that was refused does not follow the slider: it stays the see-through guess it is, and is said to be one in
/// every picture that has it. The other follows.
#[test]
fn a_refused_wire_between_moving_parts_is_said_to_be_a_guess_along_the_timeline() {
    let dir = std::env::temp_dir().join(format!("ink-engine-moving-refused-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("moving.ink");
    let model = r#"(import "std") (param u 140 (limits 80 150)) (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move u 0 0)))
          (instance c socket (at (rot-y 90) (move 0 60 0))) (instance d socket (at (rot-y -90) (move u 60 0)))
          (wiring w (wire short a/p b/p (fep-wire 24) (length 130)) (wire good c/p d/p (fep-wire 24) (length 170))))"#;
    std::fs::write(&file, model).unwrap();
    for sweep in [None, Some(Sweep { name: "u".into(), lo: 80.0, hi: 150.0, t: 0.0 })] {
        let inputs = OpenInputs { sweep, ..Default::default() };
        let said = "Only a guess: short does not fit: it is too short: it has 130.0 mm and is pulled straight. By estimate it needs 140.0 mm, 10.0 mm more than it has. ";
        let named = |a: &Assembly| a.picture_notes.iter().filter(|n| n.starts_with(said)).count();
        let first = Mutex::new(Vec::new());
        let loaded = load_progressive(&file, None, &inputs, &BodyCache::new(), &Arc::default(), None, OnScreen::Other, &[], &|_| {}, 0.0, |l| {
            let has = l.assembly.parts.iter().any(|p| p.path == "root/w/short");
            first.lock().unwrap().push(named(&l.assembly) == has as usize);
            Ok(Arc::new(l.shown))
        })
        .unwrap();
        assert!(first.into_inner().unwrap().iter().all(|&said| said) && named(&loaded.assembly) == 1, "{:?}", loaded.assembly.picture_notes);
        let (_, _, m, _) = ink_viewport::bundle::decode(&loaded.shown.whole().unwrap()).unwrap();
        let at = |k: usize| m["instances"][k]["path"].as_str().unwrap();
        let follow: Vec<&str> = m["belts"]["belts"].as_array().unwrap().iter().map(|b| at(b["stands_for"].as_u64().unwrap() as usize)).collect();
        assert_eq!(follow, ["root/w/good"]);
        assert!(loaded.assembly.parts.iter().any(|p| p.path == "root/w/short"), "it is drawn, and picked, as itself");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// The first picture waits for no wire: it has all else, plugs too, and says how many wires are to come. None is drawn
/// before it is laid, nor called a guess.
#[test]
fn the_first_picture_has_all_but_the_wires_and_counts_them() {
    let dir = std::env::temp_dir().join(format!("ink-engine-unwired-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("wired.ink");
    // (A length no other run has laid: what is kept of wires is every model's.)
    let long = 130. + f64::from(std::process::id()) / 1e7;
    let model = format!(
        r#"(import "std") (body socket (shape (box-bounds -2 2 -2 2 -4 0)) (port p (at) (pins pin) (lead 4)))
        (assembly root (instance a socket (at (rot-y 90))) (instance b socket (at (rot-y -90) (move 100 0 0)))
          (instance c socket (at (rot-y 90) (move 0 60 0))) (instance d socket (at (rot-y -90) (move 140 60 0)))
          (wiring w (wire good a/p b/p (fep-wire 24) (length {long})) (wire short c/p d/p (fep-wire 24) (length {long}))))"#
    );
    std::fs::write(&file, model).unwrap();
    MODEL_AFTER_GUESS.lock().unwrap().push(file.clone());
    let (seen, told) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    let names = |a: &Assembly| a.parts.iter().map(|p| (p.path.trim_start_matches("root/").to_string(), p.guess.is_some())).collect::<Vec<_>>();
    let on_progress = |p: OpenProgress| _ = (p.stage == OpenStage::Settling).then(|| told.lock().unwrap().push((p.done, p.total)));
    let loaded = load_progressive(&file, None, &Default::default(), &BodyCache::new(), &Arc::default(), None, OnScreen::Other, &[], &on_progress, 60., |l| {
        seen.lock().unwrap().push((names(&l.assembly), l.assembly.picture_notes.clone()));
        Ok(Arc::new(l.shown))
    })
    .unwrap();
    let parts = ["a", "b", "c", "d"].map(|n| (n.to_string(), false));
    assert_eq!(seen.into_inner().unwrap()[0], (parts.to_vec(), vec![]));
    assert_eq!(told.into_inner().unwrap()[0], (0, 2));
    let wires: Vec<_> = names(&loaded.assembly).into_iter().filter(|p| p.0.starts_with("w/")).collect();
    assert_eq!(wires, [("w/good".to_string(), false), ("w/short".into(), true)]);
    std::fs::remove_dir_all(dir).unwrap();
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
