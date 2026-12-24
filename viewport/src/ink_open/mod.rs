mod bodies;
pub mod cache;
pub mod catalog;
mod cells;
mod fit_pass;
mod kept;
mod motion;
mod parts;
mod pieces;
pub mod placed;
pub(crate) mod program;
mod refine;
#[cfg(test)]
mod sweep_tests;
#[cfg(test)]
mod tests;

/// The kernel, with the simulation packages, that loads what this opens: a caller that loads
/// a `Doc` itself (for `items_for` and `catalog::products`) uses this one.
pub use ::ink;
use cache::Fitted;
pub use cache::{BodyCache, Layers};
pub use catalog::{CatalogPart, Product};
pub use ink::lang::{clean_path, count_ink_files_bounded, import_dirs_for};
pub use kept::Keeping;

use crate::lit::looks::{self, Tables};
use crate::motion::Table;
use crate::scene::{Anchor, Body, Dump, GeoPatch, Scene};
use crate::shapes::{NATIVE_VARIANTS, Shapes};
use crate::viewer::watch;
#[cfg(test)]
pub(crate) use bodies::items;
pub use bodies::items_for;
use catalog::on_of;
use cells::{Leaf, Made};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

type V = [f64; 3];

const IDENTITY: [f64; 12] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.];

fn corner(lo: V, hi: V, k: usize) -> V {
    std::array::from_fn(|j| if k >> j & 1 == 0 { lo[j] } else { hi[j] })
}

#[derive(Clone, Debug)]
pub struct Options {
    pub grid: f64,
    pub windows_per_s: f64,
    pub most_windows: usize,
    pub own: usize,
    pub within: f64,
    pub boxes: usize,
    pub motion_seconds: f64,
    pub seconds: f64,
    pub fit: bool,
    pub fit_grid: f64,
    /// Fit for a published page and bound paint duplication in the downloaded scene.
    pub web_share: bool,
    /// The coarsest cell a body is fitted in (`body_cell`'s top), else one for the model's size
    /// (`fit_top`): `prebake_fits` fits a lone part as most assemblies would.
    pub fit_mm: Option<f64>,
    /// The most an open that waits for its fits fits for (0: as long as they take); what is left is
    /// drawn by stand-ins (`FitInfo::unfit`). Fits after the first picture (`fit_in_background`, or a
    /// progressive open's) have no limit: each is kept as it is done, and closing the model stops them.
    pub fit_seconds: f64,
    /// What `fit_seconds` leaves is drawn by stand-ins. Off, it is drawn exactly, from its formulas:
    /// for what is kept or sent on, not shown for a moment.
    pub stand_ins: bool,
    pub fit_in_background: bool,
    pub save_fit_seconds: f64,
    /// Belts and chains that move drawn as what they are made of (pieces.rs), each piece fitted once and placed, not
    /// marched: for the native viewer. A bundle has no way to say it, so what makes one leaves it off.
    pub pieces: bool,
    /// Optional named assembly, body, or target path to open instead of the file's default (`root`).
    pub target: Option<String>,
    /// Values given the file's params (as `--param`, canonical unless a unit says otherwise):
    /// what reads them at load reads these.
    pub params: Vec<(String, Given)>,
    /// One param swept as the timeline (`Sweep`), in place of the file's motion.
    pub sweep: Option<Sweep>,
    /// The bodies largest from here are fitted first, in the background.
    pub eye: Option<Arc<Eye>>,
}

pub use fit_pass::Eye;
pub use ink::lang::{Given, Guessing};

/// A value for a param, canonical (as `ink check` reports it), with its quantity's canonical unit
/// where one is named: a param written in another unit, or of a quantity besides length and angle,
/// takes one (as `--param` does).
pub fn given(value: f64, unit: Option<&str>) -> Result<Given, String> {
    let Some(name) = unit else { return Ok(Given::from(value)) };
    let u = ink::lang::units::unit(name).ok_or_else(|| format!("'{name}' is no unit"))?;
    if u.name != u.quantity.unit() {
        return Err(format!("'{name}' is not the canonical unit of {}, {}: a value is given in it", u.quantity.name(), u.quantity.unit()));
    }
    Ok(Given { unit: Some(u), ..Given::from(value) })
}

/// One param swept as the timeline: at moment `u` of `[0, 1]` it is `value(u)`, every other param
/// as `Options::params` gives it and real time held at `t`. Each moment is drawn exactly as an open
/// with the param given that value draws it, so a slider over the param is the timeline's playhead.
/// But a routed cable the param moves is one cable followed from the value `Options::params` gives:
/// it keeps its length and the side it bows to, where an open at another value lays its own out
/// afresh (a bundle within 0.5 mm of it and a lone wire or ribbon 2 mm, where both rest the same
/// way, and centimetres from it where not), and with no length given it
/// is cut once for the whole range.
/// Refused (`sweep: ...`) unless the param is live (`ink::lang::Live::Sweep`), the kernel can prove
/// its conditions throughout the requested interval at the held time, and every routed cable it
/// moves is proven to follow it there, clear, in its length and within its bend.
#[derive(Clone, Debug, PartialEq)]
pub struct Sweep {
    pub name: String,
    pub lo: f64,
    pub hi: f64,
    pub t: f64,
}

impl Sweep {
    /// The param's value at moment `u`: `lo` at 0 and `hi` at 1, exactly.
    pub fn value(&self, u: f64) -> f64 {
        self.lo * (1.0 - u) + self.hi * u
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FitNow {
    All,
    For(f64),
    /// Fit as many still bodies as complete within `f64` seconds, and represent still-pending
    /// fittable bodies with 1-box AABB proxies (not cached) instead of emitting unfitted formula
    /// WGSL — fast, tiny preview bundles for progressive WebGPU streaming.
    PreviewFor(f64),
}

impl Default for Options {
    fn default() -> Options {
        Options {
            grid: 800.0,
            windows_per_s: 30.0,
            most_windows: 256,
            own: usize::MAX,
            within: 0.01,
            boxes: 1_000_000,
            seconds: 2.5,
            motion_seconds: 2.0,
            fit: true,
            fit_grid: 800.0,
            web_share: false,
            fit_mm: None,
            fit_seconds: 600.0,
            stand_ins: true,
            fit_in_background: true,
            save_fit_seconds: 0.35,
            pieces: false,
            target: None,
            params: Vec::new(),
            sweep: None,
            eye: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FitInfo {
    pub bodies: usize,
    pub boxes: usize,
    pub refused: usize,
    pub mm: f64,
    pub seconds: f64,
    /// Bodies `Options::fit_seconds` ran out on, and that it did.
    pub unfit: Vec<String>,
    pub pending: usize,
    /// Every body drawn by its stand-in for now.
    pub rough: Vec<String>,
    pub rough_boxes: usize,
    pub cache: cache::Counts,
}

pub struct Opened {
    pub dump: Dump,
    fitted: Vec<Option<Arc<Fitted>>>,
    fit_keys: Vec<Option<cache::Key>>,
    gpu_cache: Option<(std::path::PathBuf, Vec<Option<cache::Key>>)>,
    pub shapes: Shapes,
    /// The bodies whose variants this open cut to `NATIVE_VARIANTS` (`limit_variants`).
    cut_variants: Vec<u32>,
    pub looks: Vec<[f32; 6]>,
    /// Each body's grain and glow (`looks::Finish`), from its `grain` and `glow` attributes.
    pub finishes: Vec<looks::Finish>,
    pub labels: Vec<String>,
    /// The instance first placed of the belt or chain each is a piece of, if it is not that one (`Options::pieces`).
    pub piece_of: Vec<Option<u32>>,
    pub placed_on: Vec<Vec<String>>,
    pub products: Vec<Option<Product>>,
    pub undrawn: Vec<String>,
    pub body_info: Vec<BodyInfo>,
    pub motion: Option<Table>,
    pub what: String,
    pub left_out: Vec<String>,
    pub windowed: Vec<String>,
    pub motion_off: (f64, usize),
    pub notes: Vec<String>,
    pub box_mm: f64,
    pub load_s: f64,
    pub boxes_s: f64,
    pub motion_s: f64,
    pub fit: FitInfo,
    pub motion_kept: bool,
    pub files: Vec<(std::path::PathBuf, Option<std::fs::Metadata>)>,
    pub file_keys: Vec<(std::path::PathBuf, Option<u128>)>,
    pub sources: u128,
    pub studies: Vec<String>,
    pub document_studies: Vec<DocumentStudy>,
    /// What each body was made from (`BodyKeys::changed`: what a reload changed).
    pub keys: cache::BodyKeys,
    /// Drawn from what was kept of the model's last open (`kept`), or with a guess in it (`guessed`): the model itself is to be opened behind it.
    pub checking: bool,
    /// How many runs of loose wire are drawn where they may come to rest (`ink::lang::Doc::load_guess`).
    pub guessed: usize,
    /// Whether what was kept of the model is what it came to again.
    pub kept: Keeping,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentStudy {
    pub name: String,
    /// `"thermal"`, `"stress"`, `"flow"`, or `"sim"`.
    pub kind: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BodyInfo {
    pub name: String,
    pub def_key: String,
    pub material: Option<String>,
    pub density_kg_m3: Option<f64>,
    pub catalog: Option<CatalogPart>,
    pub frames: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenStage {
    Parsing,
    Compiling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OpenProgress {
    pub stage: OpenStage,
    pub done: usize,
    pub total: usize,
}

pub fn open(path: &Path, o: &Options) -> Result<Opened, String> {
    open_cached(path, o, None)
}

pub fn open_cached(path: &Path, o: &Options, cache: Option<&BodyCache>) -> Result<Opened, String> {
    open_unless(path, o, cache, FitNow::All, None)
}

/// Fit once from one source snapshot. When the inline budget expires, publish the
/// still frame before finishing the pending bodies and motion on the same loader.
pub fn open_progressive(
    path: &Path,
    o: &Options,
    cache: &BodyCache,
    preview_seconds: f64,
    cancel: &Arc<AtomicBool>,
    on_progress: &(dyn Fn(OpenProgress) + Sync),
    on_preview: impl FnMut(PreviewFrame) -> Result<(), String> + Send,
) -> Result<Opened, String> {
    open_progressive_tracked(path, o, cache, None, preview_seconds, cancel, on_progress, on_preview).map_err(|e| e.message)
}

/// Inputs of the failed open, including files that were missing.
#[derive(Debug)]
pub struct OpenFailure {
    pub message: String,
    pub files: Vec<watch::Entry>,
}

/// As `open_progressive`, keeping the inputs to watch even before the first frame. `guess`: loose wires that have not
/// settled may be drawn where they may come to rest (`Opened::guessed`), and the model is then to be opened behind it: who
/// is told so as soon as it is known.
#[allow(clippy::too_many_arguments)]
pub fn open_progressive_tracked(
    path: &Path,
    o: &Options,
    cache: &BodyCache,
    guess: Option<Guessing>,
    preview_seconds: f64,
    cancel: &Arc<AtomicBool>,
    on_progress: &(dyn Fn(OpenProgress) + Sync),
    on_preview: impl FnMut(PreviewFrame) -> Result<(), String> + Send,
) -> Result<Opened, OpenFailure> {
    open_following(path, o, Some(cache), FitNow::PreviewFor(preview_seconds), guess.is_some(), Some(cancel), Some(on_progress), Follow::App(Box::new(on_preview), guess))
}

type ShowFrame<'a> = dyn FnMut(PreviewFrame) -> Result<(), String> + Send + 'a;
type ShowModel<'a> = dyn FnMut(Opened) -> Result<(), String> + Send + 'a;

/// Who is given what an open has before it is done.
enum Follow<'a> {
    Nobody,
    /// An app: a still picture within its budget, then patches to it. And who is told of a guess.
    App(Box<ShowFrame<'a>>, Option<Guessing>),
    /// The viewer, while its first picture is up: the whole model, again and again.
    Viewer(Box<ShowModel<'a>>),
}

/// Fits what the first picture left, for as long as it takes, giving `on_model` the model with what
/// is fitted so far every so often. What it returns has every body fitted. `guess`: of the picture alone.
pub(crate) fn open_refining(
    path: &Path,
    o: &Options,
    cache: &BodyCache,
    guess: bool,
    cancel: &Arc<AtomicBool>,
    mut on_model: impl FnMut(Opened) -> Result<(), String> + Send,
) -> Result<Opened, OpenFailure> {
    loop {
        let opened = open_following(path, o, Some(cache), FitNow::All, guess, Some(cancel), None, Follow::Viewer(Box::new(&mut on_model)))?;
        if opened.fit.pending == 0 {
            return Ok(opened);
        }
    }
}

/// Incremental frames belong to the same open. Only its return value is complete.
pub enum PreviewFrame<'a> {
    First(Box<Opened>),
    Fitted(fit_pass::Batch<'a>),
}

pub(crate) fn open_unless(path: &Path, o: &Options, cache: Option<&BodyCache>, now: FitNow, cancel: Option<&Arc<AtomicBool>>) -> Result<Opened, String> {
    open_unless_tracking(path, o, cache, now, cancel).map_err(|e| e.message)
}

pub(crate) fn open_unless_tracking(path: &Path, o: &Options, cache: Option<&BodyCache>, now: FitNow, cancel: Option<&Arc<AtomicBool>>) -> Result<Opened, OpenFailure> {
    // (What is not whole at once is followed by the rest: until then a guess will do.)
    open_following(path, o, cache, now, matches!(now, FitNow::For(_)), cancel, None, Follow::Nobody)
}

#[allow(clippy::too_many_arguments)]
fn open_following(
    path: &Path,
    o: &Options,
    cache: Option<&BodyCache>,
    now: FitNow,
    guess: bool,
    cancel: Option<&Arc<AtomicBool>>,
    on_progress: Option<&(dyn Fn(OpenProgress) + Sync)>,
    follow: Follow<'_>,
) -> Result<Opened, OpenFailure> {
    let mut reads = Vec::new();
    let entry_stamp = watch::stamp(path);
    let opened = std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn_scoped(s, || open_here(path, o, cache, now, guess, cancel, &mut reads, on_progress, follow))
            .map_err(|e| format!("a thread to open {}: {e}", path.display()))?
            .join()
            .map_err(|_| format!("opening {} panicked", path.display()))?
    })
    .map_err(|message| {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return OpenFailure { message, files: Vec::new() };
        }
        // Many catalog members share one index. Verify each distinct read
        // just once, retaining both keys if an edit interrupted the load.
        reads.sort_unstable();
        reads.dedup();
        let mut files: Vec<_> = reads.into_iter().map(|f| watch::as_read(f, true)).collect();
        // A bad index can fail before we read the model. Also notice a
        // symlink retargeted during the load, even to identical bytes.
        if !files.iter().any(|(p, ..)| p == path) || watch::stamp(path) != entry_stamp {
            files.push((path.to_owned(), watch::Loaded::Verified(entry_stamp), watch::Content::Any));
        }
        OpenFailure { message, files }
    });
    opened.map(|x| Opened { kept: cache.map_or(Keeping::New, |c| kept::keep(path, o, c, &x)), ..x })
}

/// The model as `cache`'s disk keeps it from its last open, if nothing it came from has changed: a
/// picture to show at once, which an open of the model is then to check (`Opened::checking`).
pub fn open_kept(path: &Path, o: &Options, cache: &BodyCache) -> Option<Opened> {
    kept::open(path, o, cache)
}

pub fn open_doc(mut doc: ink::lang::Doc, path: &Path, o: &Options) -> Result<Opened, String> {
    // As `open_here` loads it: with the values asked, then knowing the sweep. What it was loaded with is stale.
    let from = doc.reloader();
    if o.sweep.is_some() || from.as_ref().is_some_and(|f| f.sweep().is_some()) {
        let from = from.ok_or("sweep: only a model loaded from a source can be swept: it is loaded again with the values asked")?;
        if from.sweep().is_some() || from.overrides != o.params {
            doc = from.given(&o.params, None).map_err(said)?;
        }
        if let Some(known) = cable_sweep(&doc, o)? {
            doc = from.given(&o.params, Some(&known)).map_err(|e| format!("sweep: {}", said(e)))?;
        }
    }
    open_loaded(doc, path, o, None, FitNow::All, None, Instant::now(), &mut Vec::new(), None, Follow::Nobody)
}

/// The sweep a load has to know of. A routed cable the param moves is laid out at one value of it, unless the load
/// knows the range it is swept over: then one cable follows it, or is refused naming where it cannot.
fn cable_sweep(doc: &ink::lang::Doc, o: &Options) -> Result<Option<ink::lang::Sweeping>, String> {
    let Some(s) = o.sweep.as_ref().filter(|s| doc.param_index(&s.name).is_some_and(|k| doc.moves_cable(k))) else { return Ok(None) };
    motion::Swept::within(doc, s)?;
    Ok(Some(ink::lang::Sweeping { name: s.name.clone(), lo: s.lo, hi: s.hi, t: s.t }))
}

/// A load's error in one line.
fn said(e: ink::lang::InkError) -> String {
    let said = if e.line > 0 { format!("{}:{}:{}: {}", e.file, e.line, e.col, e.message) } else { e.message };
    match e.hint {
        Some(h) => format!("{said} ({h})"),
        None => said,
    }
}

#[allow(clippy::too_many_arguments)]
fn open_here(
    path: &Path,
    o: &Options,
    cache: Option<&BodyCache>,
    now: FitNow,
    guess: bool,
    cancel: Option<&Arc<AtomicBool>>,
    reads: &mut Vec<(std::path::PathBuf, Option<u128>)>,
    on_progress: Option<&(dyn Fn(OpenProgress) + Sync)>,
    follow: Follow<'_>,
) -> Result<Opened, String> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err("cancelled".to_string());
    }
    if let Some(cb) = on_progress {
        cb(OpenProgress { stage: OpenStage::Parsing, done: 0, total: 0 });
    }
    let began = Instant::now();
    let entry_canonical = path.canonicalize().ok();
    let dirs: Vec<std::path::PathBuf> = entry_canonical.as_deref().and_then(import_root_of).into_iter().collect();
    let guessing = if let Follow::App(_, guessing) = &follow { guessing.as_ref() } else { None };
    let mut load = |sweep: Option<&ink::lang::Sweeping>| {
        if guess
            && o.target.is_none()
            && let Some(doc) = ink::lang::Doc::load_guess(ink::registry(), path, &dirs, &o.params, sweep, cancel, guessing)
        {
            return Ok(doc);
        }
        ink::lang::Doc::load_drawing_swept(ink::registry(), path, &dirs, o.target.is_none(), &o.params, sweep, cancel).map_err(|(e, files)| {
            *reads = files;
            said(e)
        })
    };
    let mut doc = load(None)?;
    if let Some(known) = cable_sweep(&doc, o)? {
        doc = load(Some(&known)).map_err(|e| format!("sweep: {e}"))?;
    }
    if std::env::var_os("INK_OPEN_TIMING").is_some() {
        eprintln!("ink_open language: {:.3} s ({} nodes, {} requirements)", began.elapsed().as_secs_f64(), doc.g.nodes.len(), doc.requires.len());
    }
    open_loaded(doc, path, o, cache, now, cancel.map(|c| &**c), began, reads, on_progress, follow)
}

struct OpenCtx<'a> {
    o: &'a Options,
    /// What a swept param's and t's reads become (`Options::sweep`).
    sweep: Option<motion::Swept>,
    ctx0: ink::eval::Ctx,
    all: ink::eval::Ctx,
    t0: f64,
    t1: f64,
    windows: usize,
    cache: Option<&'a BodyCache>,
    generation: Option<u64>,
    cancel: Option<&'a AtomicBool>,
    on_progress: Option<&'a (dyn Fn(OpenProgress) + Sync)>,
    phase: Phases,
}

impl OpenCtx<'_> {
    fn check(&self) -> Result<(), String> {
        if self.stopped() { Err("cancelled".to_string()) } else { Ok(()) }
    }

    fn stopped(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }
}

#[allow(clippy::too_many_arguments)]
fn open_loaded(
    mut doc: ink::lang::Doc,
    path: &Path,
    o: &Options,
    cache: Option<&BodyCache>,
    now: FitNow,
    cancel: Option<&AtomicBool>,
    began: Instant,
    file_keys: &mut Vec<(std::path::PathBuf, Option<u128>)>,
    on_progress: Option<&(dyn Fn(OpenProgress) + Sync)>,
    mut follow: Follow<'_>,
) -> Result<Opened, String> {
    let check_cancelled = || {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { Err("cancelled".to_string()) } else { Ok(()) }
    };
    let generation = cache.map(|c| c.begin_in(Layers::of(path)));
    check_cancelled()?;
    file_keys.extend(doc.files_to_watch().cloned());
    let files: Vec<_> = file_keys.iter().map(|(f, _)| (f.clone(), std::fs::metadata(f).ok())).collect();
    let (sources, guessed) = (doc.sources(), doc.guessed());
    let studies = studies(&doc);
    let document_studies = document_studies(&doc);
    check_cancelled()?;
    let (mut items, what) = items_for(&mut doc, o.target.as_deref())?;
    let target = if what == "root" { Some("root") } else { what.strip_prefix("assembly ") };
    let mut item_products = catalog::products(&doc, &items, target);
    let (sweep, ctx0, (t0, t1)) = if let Some(s) = &o.sweep {
        let drawn = target.or_else(|| what.strip_prefix("body "));
        let (swept, mut ctx) = motion::Swept::prepare(&mut doc, s, drawn, &items, &o.params)?;
        swept.items(&mut doc, &mut items);
        ctx.t = 0.0;
        (Some(swept), ctx, (0.0, 1.0))
    } else {
        let span = doc.t_span.unwrap_or((0.0, 1.0));
        (None, doc.ctx(&o.params, span.0)?, span)
    };
    let all = motion::with_span(&ctx0, t0, t1);
    let mut made_of = pieces::Pieces::default();
    let windows = ((o.windows_per_s * (t1 - t0)).ceil().min(o.most_windows as f64) as usize).max(1);
    let window_ends = bodies::window_ends(t0, t1, windows);
    let windows = window_ends.len() - 1;
    if o.pieces {
        made_of = pieces::expand(&mut doc, &mut items, &mut item_products, sweep.as_ref(), &ctx0, &window_ends);
    }
    let load_s = began.elapsed().as_secs_f64();
    let cx = OpenCtx { o, sweep, ctx0, all, t0, t1, windows, cache, generation, cancel, on_progress, phase: Phases::new(began) };
    cx.phase.mark("load");

    let began = Instant::now();
    // A progressive open draws its first picture still: a body whose shape reads t is bounded
    // there where the span starts, and over the whole span alongside (`Settling`).
    let bodies::ExtractedBodies { mut bodies, placed, labels, placed_on, products, undrawn, left_out, mut whole, finish_notes, unsolved, settling, unproven, at_item } =
        bodies::extract_bodies(
            &mut doc,
            path,
            items,
            item_products,
            &window_ends,
            matches!(follow, Follow::App(..)),
            // (The model is opened behind a guess, and proves them.)
            matches!(now, FitNow::For(_)) || matches!(follow, Follow::Viewer(_)) || guessed > 0,
            &cx,
        )?;
    // The placed bodies, then the frames the pieces of a belt are placed along.
    let pieces::Pieces { of, frames, mut trains } = made_of;
    trains.trains.iter_mut().for_each(|t| t.members.retain_mut(|m| at_item[m.0].map(|i| m.0 = i).is_some()));
    let trains = Arc::new(trains);
    let piece_of: Vec<Option<u32>> =
        if of.is_empty() { vec![None; placed.len()] } else { of.iter().zip(&at_item).filter(|(_, at)| at.is_some()).map(|(of, _)| at_item[(*of)?].map(|i| i as u32)).collect() };
    let n_placed = placed.len();
    let tracked: Vec<_> = placed.iter().copied().chain(frames.iter().map(|f| (u32::MAX, Some(f.at)))).collect();
    let (tracks, placing) = motion::place(&doc, &tracked, &cx);
    let mut starts: Vec<[f32; 12]> = tracks.iter().map(|i| i.xf).collect();
    trains.place(&mut starts, n_placed);
    let instances: Vec<_> = placed.iter().zip(&starts).map(|(&(body, _), &xf)| crate::scene::Instance { body, xf }).collect();
    let reach = |bodies: &[bodies::Source], i: usize| if i < n_placed { (bodies[placed[i].0 as usize].lo, bodies[placed[i].0 as usize].hi) } else { frames[i - n_placed].reach };
    // The motion reads each body's bounds. Once it has them, `doc` (the full kernel graph, ~650 MiB
    // on large assemblies such as a 1,155-body robot) is dropped and trimmed before the exact `fit_stream` runs.
    let motion_of = |doc: ink::lang::Doc, placing, bodies: &[bodies::Source]| {
        let inputs = motion::motion_inputs(&doc, placing, &tracked, &|i| reach(bodies, i), sources, &cx);
        let doc = if inputs.has_on_t_solve && inputs.prep.is_some() {
            Some(doc)
        } else {
            drop(doc);
            crate::load::release_freed();
            None
        };
        (inputs, doc)
    };
    let lower = |bodies: &mut [bodies::Source],
                 pass: fit_pass::FitPassResult,
                 at: &Layout,
                 is_preview,
                 unsettled: usize,
                 left: usize,
                 windowed: Vec<String>,
                 motion: motion::BuiltMotion,
                 motion_notes: &[String]|
     -> Result<Opened, String> {
        let Layout { lo: scene_lo, hi: scene_hi, size, cell } = *at;
        let fit_pass::FitPassResult { mut fitted, mut fit_keys, lowered_still, unfit, fit_mm, fit_s, mut fit_later, rough, mut counts, compiled_done } = pass;
        let proxies = is_preview && (fit_later > 0 || unsettled > 0);
        let refine::FormulaBoxes { made_of, body_keys, box_mm } =
            refine::build_formula_boxes(bodies, &mut fitted, &mut fit_keys, &mut fit_later, &mut counts, &compiled_done, proxies, size, cell, fit_mm, &cx)?;
        if proxies {
            // A box proxy needs no surface paint: painting one at its own detail took a second.
            for (b, key) in bodies.iter_mut().zip(&fit_keys) {
                if *key == Some(fit_pass::proxy_key(b)) {
                    b.paint.clear();
                }
            }
        }
        let parts::LoweredParts { parts, grids: grid_list, cut_variants, keys } = parts::lower_parts(bodies, &fitted, &fit_keys, &made_of, body_keys, lowered_still, &cx)?;
        let boxes_s = began.elapsed().as_secs_f64();

        let mut notes: Vec<String> = unsolved.note("the shapes and paints that read a solve on t").into_iter().collect();
        notes.extend(finish_notes.iter().cloned());
        notes.extend_from_slice(motion_notes);
        let motion::BuiltMotion { motion, motion_off, motion_kept, motion_s } = motion;
        let (mut scene_lo, mut scene_hi) = (scene_lo, scene_hi);
        if let Some(m) = motion.as_ref() {
            motion::expand_motion_bounds(m, &|i| reach(bodies, i), &mut scene_lo, &mut scene_hi);
        }

        let dump = Dump {
            lo: scene_lo.map(|v| v as f32),
            hi: scene_hi.map(|v| v as f32),
            cell: cell as f32,
            bodies: bodies.iter().map(|b| Body { start: 0, count: 0, full: 0, lo: b.lo.map(|v| v as f32), hi: b.hi.map(|v| v as f32) }).collect(),
            instances: instances.clone(),
            ..Dump::default()
        };
        let (mut fitted_bodies, mut fitted_boxes, mut refused_boxes) = (0usize, 0usize, 0usize);
        for (k, f) in fitted.iter().enumerate() {
            if let Some(Fitted { boxes, refused, .. }) = f.as_deref().filter(|_| !rough[k]) {
                (fitted_bodies, fitted_boxes, refused_boxes) = (fitted_bodies + 1, fitted_boxes + boxes, refused_boxes + refused);
            }
        }
        if is_preview {
            fitted_bodies = fitted_bodies.saturating_sub(fit_later);
        }
        let shapes = Shapes { t0, t1, parts, grids: grid_list };
        cx.check()?;

        let rough_boxes = fitted.iter().zip(&rough).filter(|(_, r)| **r).filter_map(|(f, _)| f.as_deref()).map(|f| f.boxes).sum();
        let names = bodies.iter().zip(&rough).filter(|(_, r)| **r).map(|(b, _)| b.name.clone()).collect();
        let fit = FitInfo {
            bodies: fitted_bodies,
            boxes: fitted_boxes,
            refused: refused_boxes,
            mm: fit_mm,
            seconds: fit_s,
            unfit,
            pending: fit_later.max(unsettled).max(left),
            rough: names,
            rough_boxes,
            cache: counts,
        };
        Ok(Opened {
            gpu_cache: cache.and_then(|c| c.gpu_cache(&fitted, &fit_keys)),
            dump,
            fitted,
            fit_keys,
            shapes,
            cut_variants,
            looks: bodies.iter().map(|b| b.look).collect(),
            finishes: bodies.iter().map(|b| b.finish).collect(),
            labels: labels.clone(),
            piece_of: piece_of.clone(),
            placed_on: placed_on.clone(),
            products: products.clone(),
            undrawn: undrawn.clone(),
            body_info: bodies.iter().map(|b| b.info.clone()).collect(),
            motion,
            motion_off,
            notes,
            what: what.clone(),
            left_out: left_out.clone(),
            windowed,
            box_mm,
            load_s,
            boxes_s,
            motion_s,
            fit,
            motion_kept,
            files: files.clone(),
            file_keys: file_keys.clone(),
            sources,
            studies: studies.clone(),
            document_studies: document_studies.clone(),
            keys,
            checking: guessed > 0,
            guessed,
            kept: Keeping::New,
        })
    };
    std::thread::scope(|s| {
        let found = std::sync::mpsc::channel();
        if !settling.is_empty() {
            let (settling, cx, tx) = (&settling, &cx, found.0);
            std::thread::Builder::new()
                .name("ink-open-bounds".into())
                .spawn_scoped(s, move || _ = tx.send(settling.bound(cx)))
                .map_err(|e| format!("a thread to bound {}: {e}", path.display()))?;
        }
        // Bounds found within the preview's own budget are drawn at once, as if never deferred.
        let budget = match now {
            FitNow::PreviewFor(s) if s.is_finite() && s > 0.0 => std::time::Duration::from_secs_f64(s),
            _ => std::time::Duration::ZERO,
        };
        let mut held = Some((doc, placing));
        // Every body's bounds, then the motion that reads them: None while some are still unsettled.
        let settle = |bodies: &mut Vec<bodies::Source>, whole: &mut Vec<bool>, held: &mut Option<_>, wait: bool| -> Result<_, String> {
            if !settling.is_empty() {
                let got = if wait {
                    found.1.recv().ok()
                } else if settle_late() {
                    None
                } else {
                    found.1.recv_timeout(budget).ok()
                };
                let Some(got) = got else { return Ok(None) };
                settling.settle(got?, bodies, whole, &cx);
            }
            Ok(held.take().map(|(doc, placing)| motion_of(doc, placing, bodies)))
        };
        let mut motion = settle(&mut bodies, &mut whole, &mut held, false)?;
        let settled = motion.is_some();
        let mut at = Layout::of(&instances, &bodies, o.grid);
        // Unsettled bounds key every body again once they settle: keep each tape until then.
        // A copy of the bodies for a model made before the last, which consumes its paint and formula
        // tapes: the next needs them still, another open having perhaps evicted a cache hit.
        let copy_of = |bodies: &[bodies::Source], painted: &dyn Fn(usize) -> bool| -> Vec<bodies::Source> {
            bodies
                .iter()
                .enumerate()
                .map(|(k, b)| bodies::Source {
                    name: b.name.clone(),
                    tape: b.tape.clone(),
                    timed: b.timed,
                    lo: b.lo,
                    hi: b.hi,
                    look: b.look,
                    finish: b.finish,
                    paint: if painted(k) { b.paint.clone() } else { Vec::new() },
                    info: b.info.clone(),
                })
                .collect()
        };
        let motion_for = |(inputs, doc): (motion::MotionInputs, Option<ink::lang::Doc>), preview: bool| {
            let mut notes = Vec::new();
            let mut built = motion::build_motion(inputs, doc.as_ref(), &tracks, preview, &mut notes, &cx);
            built.motion = built.motion.map(|t| t.with_trains(trains.clone()));
            (built, notes)
        };
        if let Follow::Viewer(on_model) = &mut follow {
            // (Its bounds were never deferred, so its motion can be read; made once, for every model.)
            let (moves, notes) = motion_for(motion.take().ok_or("the bodies' bounds were never settled")?, false);
            let mut show = |bodies: &[bodies::Source], pass: fit_pass::FitPassResult| {
                let mut copy = copy_of(bodies, &|_| true);
                let windowed = bodies::windowed(&copy, &whole);
                on_model(lower(&mut copy, pass, &at, false, 0, unproven.len(), windowed, moves.clone(), &notes)?)
            };
            let pass = fit_pass::fit_bodies(&mut bodies, &instances, at.size, now, true, &cx, Some(fit_pass::Updates::Models(&mut show)))?;
            if !unproven.is_empty() {
                // (Shown now, its shaders made while the proofs end.)
                show(&bodies, pass.again())?;
            }
            // A body that reaches past where it was taken to end is opened again, as far as it goes
            // (`open_refining`): its proof is kept now.
            let mut wrong = 0;
            for u in &unproven {
                match u.settle(&bodies[u.k], &cx)? {
                    Some(w) => whole[u.k] = w,
                    None => wrong += 1,
                }
            }
            let windowed = bodies::windowed(&bodies, &whole);
            let opened = lower(&mut bodies, pass, &at, false, 0, wrong, windowed, moves, &notes)?;
            if let (Some(c), Some(g)) = (cache, generation) {
                c.end(g);
            }
            return Ok(opened);
        }
        let mut pass = fit_pass::fit_bodies(&mut bodies, &instances, at.size, now, settled, &cx, None)?;
        if let Follow::App(publish, _) = &mut follow
            && (pass.fit_later > 0 || !settled)
        {
            // A box proxy needs no surface paint. Keep cached bodies painted.
            let mut snapshot = copy_of(&bodies, &|k| pass.fit_keys[k] != Some(fit_pass::proxy_key(&bodies[k])));
            // Bodies still unsettled are drawn as boxes, as unfitted ones are.
            let unsettled = if settled { 0 } else { settling.len() };
            let windowed = bodies::windowed(&snapshot, &whole);
            let still = motion::BuiltMotion { motion: None, motion_off: (0., 0), motion_kept: false, motion_s: 0. };
            let preview = lower(&mut snapshot, pass, &at, true, unsettled, 0, windowed, still, &[])?;
            drop(snapshot);
            let d = &preview.dump;
            let layout = Dump { lo: d.lo, hi: d.hi, cell: d.cell, bodies: d.bodies.clone(), instances: d.instances.clone(), ..Dump::default() };
            publish(PreviewFrame::First(Box::new(preview)))?;
            cx.check()?;
            if !settled {
                motion = settle(&mut bodies, &mut whole, &mut held, true)?;
                at = Layout::of(&instances, &bodies, o.grid);
            }
            pass = fit_pass::fit_bodies(&mut bodies, &instances, at.size, FitNow::All, true, &cx, Some(fit_pass::Updates::Patches(&layout, publish)))?;
        }
        let is_preview = matches!(now, FitNow::PreviewFor(_));
        let (moves, notes) = motion_for(motion.take().ok_or("the bodies' bounds were never settled")?, is_preview && pass.fit_later > 0);
        let windowed = bodies::windowed(&bodies, &whole);
        let opened = lower(&mut bodies, pass, &at, is_preview, 0, unproven.len(), windowed, moves, &notes)?;
        if let (Some(c), Some(g)) = (cache, generation) {
            c.end(g);
        }
        Ok(opened)
    })
}

/// Bounds over the span never settle within a preview's budget (the only progressive opens tests make).
#[cfg(test)]
static SETTLE_LATE: AtomicBool = AtomicBool::new(false);

fn settle_late() -> bool {
    #[cfg(test)]
    return SETTLE_LATE.load(Ordering::Relaxed);
    #[cfg(not(test))]
    false
}

/// Where the scene is and the cell its formulas are drawn in, from its bodies' bounds.
#[derive(Clone, Copy)]
struct Layout {
    lo: V,
    hi: V,
    size: f64,
    cell: f64,
}

impl Layout {
    fn of(instances: &[crate::scene::Instance], bodies: &[bodies::Source], grid: f64) -> Layout {
        let (lo, hi) = bodies::scene_bounds(instances, bodies);
        let size = (0..3).map(|k| hi[k] - lo[k]).fold(0., f64::max);
        Layout { lo, hi, size, cell: size / grid }
    }
}

/// What a fit is made by, in its key (cache.rs `Layers`): bumped whenever the fitter's output for a
/// given formula, box and options changes (`fit_version_pins_its_output`), so a fit on disk, in a
/// project or a prebaked pack, is never one an older fitter made.
const FIT_VERSION: &str = "fitted-v9";

/// The coarsest cell an assembly is fitted in at `fit_grid` (`fit_top`), unless it is under a
/// quarter or over four times `fit_grid` x this across: at 800, any from 100 mm to 3.2 m.
pub fn assembly_fit_mm(fit_grid: f64) -> f64 {
    (fit_pass::CELL_MM * 800.0 / fit_grid).log2().floor().exp2()
}

/// Phase timings on stderr when `INK_OPEN_TIMING` is set.
struct Phases(Option<std::sync::Mutex<Instant>>);

impl Phases {
    fn new(began: Instant) -> Phases {
        Phases(std::env::var_os("INK_OPEN_TIMING").map(|_| std::sync::Mutex::new(began)))
    }

    fn rss_mib() -> (f64, f64) {
        let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let get = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.split_whitespace().next()).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) / 1024.0;
        (get("VmRSS:"), get("VmHWM:"))
    }

    fn note(&self, what: impl FnOnce() -> String) {
        if self.0.is_some() {
            let (rss, hwm) = Self::rss_mib();
            eprintln!("ink_open {} [rss={rss:.0}M hwm={hwm:.0}M]", what());
        }
    }

    fn mark(&self, what: &str) {
        if let Some(c) = &self.0 {
            let cpu = std::fs::read_to_string("/proc/self/stat").ok().and_then(|s| {
                let f: Vec<f64> = s.rsplit_once(')')?.1.split_whitespace().skip(11).take(2).filter_map(|v| v.parse().ok()).collect();
                Some(f.iter().sum::<f64>() / 100.0)
            });
            let (rss, hwm) = Self::rss_mib();
            let mut prev = c.lock().unwrap();
            eprintln!("ink_open {what}: {:.3} s (process cpu {:.1} s, rss={rss:.0}M hwm={hwm:.0}M)", prev.elapsed().as_secs_f64(), cpu.unwrap_or(f64::NAN));
            *prev = Instant::now();
        }
    }
}

/// The studies forces can be drawn from, by the names `ink solve --study` takes (an imported one's
/// under its import's name; ink refuses two of one name): the file's own first.
pub fn studies(doc: &ink::lang::Doc) -> Vec<String> {
    let all = doc.ext.iter().filter(|e| (e.package, e.head) == ("sim", "study"));
    // The file opened is read in scope 1, after std's 0.
    let (own, imported): (Vec<&ink::lang::ExtForm>, Vec<_>) = all.partition(|e| e.scope.file == 1);
    own.into_iter().chain(imported).map(|e| e.name.clone()).collect()
}

/// The kinds of `DocumentStudy`.
const STUDY_KINDS: [&str; 4] = ["thermal", "stress", "sim", "flow"];

/// Studies and flows declared in `doc` (the entry file first, then imports), with resolved kind.
pub fn document_studies(doc: &ink::lang::Doc) -> Vec<DocumentStudy> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    // The file opened is read in scope 1, after std's 0.
    for own in [true, false] {
        for e in doc.ext.iter().filter(|e| (e.scope.file == 1) == own) {
            let kind = match (e.package, e.head) {
                ("sim", "study") => match (e.form.as_ref() as &dyn std::any::Any).downcast_ref::<ink::sim::Study>().map(|s| s.physics) {
                    Some(ink::sim::StudyPhysics::Heat { .. }) => "thermal",
                    Some(ink::sim::StudyPhysics::Elastic { .. }) => "stress",
                    None => "sim",
                },
                ("flow", "flow") => "flow",
                _ => continue,
            };
            if seen.insert((kind == "flow", &e.name)) {
                out.push(DocumentStudy { name: e.name.clone(), kind });
            }
        }
    }
    out
}

fn import_root_of(canonical: &Path) -> Option<std::path::PathBuf> {
    canonical.ancestors().skip(1).find(|d| d.join("parts").is_dir()).map(Path::to_path_buf)
}

pub fn import_root(file: &Path) -> Option<std::path::PathBuf> {
    import_root_of(&file.canonicalize().ok()?)
}

/// Directories to prepend to the CLI's INK_PATH. Setting it for a local
/// catalog switches off automatic discovery, so retain the scene's fallbacks.
pub fn cli_import_dirs(file: &Path) -> Vec<std::path::PathBuf> {
    let Some(root) = import_root(file) else { return Vec::new() };
    let mut dirs = vec![root];
    if std::env::split_paths(&std::env::var_os("INK_PATH").unwrap_or_default()).all(|d| d.as_os_str().is_empty()) {
        dirs.extend(ink::lang::default_catalog_dirs());
    }
    dirs
}

impl Opened {
    pub fn scene(self) -> Result<(Scene, Tables, Option<Table>), String> {
        self.scene_after(None).map(|(s, t, m, _)| (s, t, m))
    }

    /// The scene: `prev` (made from an open whose keys were `prev_keys`) patched, where this open
    /// changed nothing but bodies of boxes alone (`BodyKeys::changed`) and their words fit
    /// (`Scene::patch`), with the patch; else built whole.
    pub fn scene_after(self, prev: Option<(Scene, &cache::BodyKeys)>) -> Result<(Scene, Tables, Option<Table>, Option<GeoPatch>), String> {
        if let Some(m) = &self.motion {
            m.check_count(self.dump.instances.len())?;
        }
        let stores: Vec<Option<&Dump>> = (0..self.dump.bodies.len()).map(|k| self.store(k)).collect();
        if let Some((mut s, prev_keys)) = prev
            && let Some(changed) = prev_keys.changed(&self.keys)
            && let Ok(patch) = s.patch(&self.dump, &stores, &changed, Anchor::Block(3))
        {
            // Distinct proxy boxes can share a packed tree root. Retiring a
            // root then undercounts the boxes removed. Match Scene::build's
            // sharing by fitted store and bounds, counting each formula window.
            let mut counted = std::collections::HashSet::new();
            s.boxes = s
                .placing
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    if let Some(Some(store)) = stores.get(i) {
                        let b = &self.dump.bodies[i];
                        if !counted.insert((*store as *const Dump, b.lo.map(f32::to_bits), b.hi.map(f32::to_bits))) {
                            return None;
                        }
                    }
                    Some(p.boxes)
                })
                .sum();
            let mut t = looks::of_bodies_finished(&self.dump, &s, &self.looks, &self.finishes);
            crate::shapes::paint_looks(&s, &mut t);
            return Ok((s, t, self.motion, Some(patch)));
        }
        let mut s = Scene::build_cached(&self.dump, &stores, Anchor::Block(3), self.gpu_cache.as_ref().map(|(dir, keys)| (dir.as_path(), keys.as_slice())))?;
        if !self.cut_variants.is_empty() {
            for &(r, body) in &s.fitted_refused {
                if self.cut_variants.contains(&body) && (s.meta[r + 1] & !crate::scene::COMPILED) as usize > NATIVE_VARIANTS {
                    s.meta[r + 1] = crate::scene::COMPILED;
                }
            }
        }
        let mut t = looks::of_bodies_finished(&self.dump, &s, &self.looks, &self.finishes);
        if !self.shapes.parts.is_empty() {
            crate::shapes::attach_shapes(&mut s, &mut t, self.shapes)?;
        }
        s.tree.shrink_to_fit();
        s.meta.shrink_to_fit();
        s.surf.shrink_to_fit();
        Ok((s, t, self.motion, None))
    }

    /// A still body's boxes: its fit's, or its stand-in's until it is fitted.
    pub fn store(&self, k: usize) -> Option<&Dump> {
        self.fitted.get(k)?.as_deref().map(|f| &*f.store)
    }

    /// The boxes it is drawn from: fitted, a stand-in's, or a formula's.
    pub fn boxes(&self) -> usize {
        self.fit.boxes + self.fit.rough_boxes + self.shapes.parts.iter().flat_map(|p| &p.windows).map(|w| w.len()).sum::<usize>()
    }
}
