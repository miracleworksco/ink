use super::PreviewFrame;
use super::bodies::{Source, dummy_tape};
use super::cache::{self, Fitted, Keyed};
use super::cells::refused_formulas;
use super::{FIT_VERSION, FitNow, OpenCtx, OpenProgress, OpenStage, V, assembly_fit_mm};
use crate::scene::{Anchor, Atom, Body, Cell, Dump, GeoPatch, Instance, Program, Scene};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

/// Measured on a robot arm, a linear axis, a CoreXY gantry and a 1,155-body robot against the assembly-sized cell that came
/// before: 0.96x the fitted bytes in all, and no more refused boxes on any of them.
pub(super) const CELL_MM: f64 = 0.5;
const BODY_CELLS: f64 = 24.0;

#[cfg(test)]
pub(super) static CANCEL_AT_CUT: AtomicUsize = AtomicUsize::new(usize::MAX);

/// An open stopped with the first `CANCEL_AT_CUT` bodies it takes on kept and the next one lost, however
/// its threads are scheduled: that one is never cut, and the open is cancelled once those are kept.
#[cfg(test)]
#[derive(Default)]
struct StoppedAt {
    taken: AtomicUsize,
    lost: Mutex<Option<usize>>,
}

#[cfg(test)]
impl StoppedAt {
    /// Body `i` is the next taken on (called in that order).
    fn take(&self, i: usize) {
        if self.taken.fetch_add(1, Ordering::SeqCst) == CANCEL_AT_CUT.load(Ordering::Relaxed) {
            *self.lost.lock().unwrap() = Some(i);
        }
    }

    fn check(&self, kept: usize, cancel: Option<&std::sync::atomic::AtomicBool>) {
        if self.lost.lock().unwrap().is_some()
            && kept >= CANCEL_AT_CUT.load(Ordering::Relaxed)
            && let Some(c) = cancel
        {
            c.store(true, Ordering::SeqCst);
        }
    }
}

/// The coarsest cell a body is fitted in: `CELL_MM` at a fit grid of 800, held within 4x of the
/// assembly's own cell (`scene`, its size over the fit grid) only for models far from the size of
/// hardware. For an assembly of 0.1 m to 3 m it is the same whatever the assembly, so a catalog
/// part fitted once is fitted for every assembly it is put in.
fn fit_top(scene: f64, fit_grid: f64) -> f64 {
    assembly_fit_mm(fit_grid).min(4.0 * scene).max(scene / 4.0)
}

/// The cell a body is fitted in, from its own size alone: its longest side over `BODY_CELLS`,
/// a power of two within half of `top` and `top`, so a small part stays sharp in a large assembly.
fn body_cell(lo: V, hi: V, top: f64) -> f64 {
    let long = (0..3).map(|k| hi[k] - lo[k]).fold(0., f64::max);
    (long / BODY_CELLS).log2().floor().exp2().clamp(top / 2.0, top)
}

pub(super) fn proxy_key(b: &Source) -> cache::Key {
    Keyed::new("proxy").f64s(&b.lo).f64s(&b.hi).done()
}

/// What a picture draws of a body not worked out yet: nothing, for the box of its bounds would pass for its shape.
pub(super) fn proxy_fitted(b: &Source) -> (Arc<Fitted>, cache::Key) {
    let (lo, hi) = (b.lo.map(|v| v as f32), b.hi.map(|v| v as f32));
    let store = Dump { lo, hi, bodies: vec![Body { start: 0, count: 0, full: 0, lo, hi }], ..Dump::default() };
    (Arc::new(Fitted { store: Box::new(store), boxes: 0, refused: 0, formulas: None }), proxy_key(b))
}

/// A still body's fit: the steps it is fitted from (`whole`, its tape lowered), what the kernel
/// reads of its tape that they drop (`Keyed::promises`), its box and the fitter's options.
pub(super) fn fit_key(b: &Source, whole: &[crate::fit::Step], ctx0: &ink::eval::Ctx, fit_mm: f64, f: &crate::fit::Options, own: usize) -> cache::Key {
    Keyed::new(FIT_VERSION)
        .steps(whole)
        .promises(&b.tape, ctx0)
        .f64s(&b.lo)
        .f64s(&b.hi)
        .f64(body_cell(b.lo, b.hi, fit_mm))
        .f64(f.tol)
        .f64(f.least)
        .u64(f.cuts as u64)
        .u64(f.levels as u64)
        .u64(f.surfaces as u64)
        .u64(own as u64)
        .done()
}

/// Each distinct key's kept value, looked up in parallel (a cache on disk decodes each).
pub(super) fn kept_all<T: Send + Sync>(keys: &[Option<cache::Key>], get: impl Fn(&cache::Key) -> Option<Arc<T>> + Sync) -> HashMap<cache::Key, Option<Arc<T>>> {
    let mut distinct: Vec<cache::Key> = keys.iter().flatten().copied().collect();
    distinct.sort_unstable();
    distinct.dedup();
    distinct.into_par_iter().map(|k| (k, get(&k))).collect()
}

pub(super) struct FitPassResult {
    pub(super) fitted: Vec<Option<Arc<Fitted>>>,
    pub(super) fit_keys: Vec<Option<cache::Key>>,
    /// Pre-lowered shape steps for painted still bodies (`!timed && grids.is_empty()`), reused
    /// by `parts::lower_parts` to avoid lowering the same tape a second time.
    pub(super) lowered_still: Vec<Option<Arc<Vec<crate::fit::Step>>>>,
    pub(super) unfit: Vec<String>,
    pub(super) fit_mm: f64,
    pub(super) fit_s: f64,
    pub(super) fit_later: usize,
    /// Bodies drawn by a stand-in (`Fitting::stand_ins`), not counted as fitted.
    pub(super) rough: Vec<bool>,
    pub(super) counts: cache::Counts,
    pub(super) compiled_done: AtomicUsize,
}

impl FitPassResult {
    /// The same again, for a model made of it before the last.
    pub(super) fn again(&self) -> FitPassResult {
        FitPassResult {
            fitted: self.fitted.clone(),
            fit_keys: self.fit_keys.clone(),
            lowered_still: self.lowered_still.clone(),
            unfit: self.unfit.clone(),
            fit_mm: self.fit_mm,
            fit_s: self.fit_s,
            fit_later: self.fit_later,
            rough: self.rough.clone(),
            counts: self.counts,
            compiled_done: AtomicUsize::new(self.compiled_done.load(Ordering::Relaxed)),
        }
    }
}

/// The most words a picture is filled in to, 128 MiB: what every browser's GPU binds at once, so that each takes the patches.
const MOST_FILLED: usize = 1 << 25;

/// A group of just-fitted bodies, as boxes alone. Refused boxes' formulas need new
/// tables and are installed with the final scene.
pub struct Batch<'a> {
    layout: &'a Dump,
    ready: Vec<(usize, cache::Key, Arc<Fitted>)>,
}

impl Batch<'_> {
    /// Append what the scene has room for, however small it was: until the last of them it is a picture filling in, and
    /// all they leave unread is what stood in for them. A failed patch leaves the scene intact. Any bodies left out
    /// still arrive with the final scene. (Its bounds stay: `layout` is of it at rest, and it may play by now.)
    pub fn append(self, scene: &mut Scene, keys: &mut cache::BodyKeys) -> Option<GeoPatch> {
        let mut stores = vec![None; self.layout.bodies.len()];
        let mut changed = Vec::new();
        // (Not again what it is drawn by, as a stand-in kept from the open before; and the least first, to leave out the largest.)
        let mut ready: Vec<_> = self.ready.into_iter().filter(|(i, key, _)| keys.bodies[*i] != Some((*key, true))).collect();
        ready.sort_by_key(|(.., f)| f.store.cells.len());
        for (i, _, f) in &ready {
            stores[*i] = Some(&*f.store);
            changed.push(*i);
        }
        let bounds = (scene.lo, scene.hi);
        let (patch, count) = scene.patch_prefix(self.layout, &stores, &changed, Anchor::Block(3), MOST_FILLED)?;
        (scene.lo, scene.hi) = bounds;
        for (i, key, _) in &ready[..count] {
            keys.bodies[*i] = Some((*key, true));
        }
        Some(patch)
    }
}

type ShowPass<'a> = dyn FnMut(&[Source], FitPassResult) -> Result<(), String> + 'a;

/// Where a fit that goes on after the first picture hands over what it has so far.
pub(super) enum Updates<'a> {
    /// The scene shown, the bodies it still lacks, and who receives its patches.
    Patches(&'a Dump, &'a [usize], &'a mut super::ShowFrame<'a>),
    /// The viewer's: the model as it stands, what is left drawn by its stand-ins.
    Models(&'a mut ShowPass<'a>),
}

/// How long after the first picture, or the last handed over, what is fitted since is: half as long
/// again each time, and never less than this many times what handing over the last one took, up to
/// `LAST_UPDATE` (one that waited on a driver new to its shaders took none of the fits' threads).
const FIRST_UPDATE: std::time::Duration = std::time::Duration::from_millis(500);

/// No fit is done by the first update (in tests alone, where all would be).
#[cfg(test)]
pub(super) static UPDATE_AT_ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn first_update() -> std::time::Duration {
    #[cfg(test)]
    if UPDATE_AT_ONCE.load(Ordering::Relaxed) {
        return std::time::Duration::ZERO;
    }
    FIRST_UPDATE
}

const LAST_UPDATE: std::time::Duration = std::time::Duration::from_secs(2);
const UPDATE_SHARE: u32 = 4;

/// Where the eye is, for the bodies largest on screen to be fitted first: a viewer moves it as it
/// is moved, while the fits run.
#[derive(Debug, Default)]
pub struct Eye(std::sync::Mutex<Option<Sight>>);

#[derive(Clone, Copy, Debug)]
struct Sight {
    at: V,
    towards: V,
    /// The cosine of the widest angle off `towards` that is on screen.
    edge: f64,
}

impl Eye {
    /// The eye at `at` (mm), looking along the unit vector `towards`, the picture's corners
    /// `half_angle` (radians) off it.
    pub fn set(&self, at: V, towards: V, half_angle: f64) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Sight { at, towards, edge: half_angle.cos() });
    }

    fn sight(&self) -> Option<Sight> {
        *self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Each placed copy of a body as the eye sees it: its middle, its radius and its box's faces' area.
type Copies = Vec<(V, f64, f64)>;

fn copies(ks: &[usize], bodies: &[Source], instances: &[Instance]) -> Copies {
    let on = |i: &&Instance| ks.contains(&(i.body as usize));
    instances
        .iter()
        .filter(on)
        .map(|i| {
            let b = &bodies[i.body as usize];
            let e: V = std::array::from_fn(|a| b.hi[a] - b.lo[a]);
            let m: V = std::array::from_fn(|a| 0.5 * (b.lo[a] + b.hi[a]));
            let at = std::array::from_fn(|r| (0..3).map(|c| f64::from(i.xf[r * 4 + c]) * m[c]).sum::<f64>() + f64::from(i.xf[r * 4 + 3]));
            (at, 0.5 * e.iter().map(|v| v * v).sum::<f64>().sqrt(), 2.0 * (e[0] * e[1] + e[1] * e[2] + e[2] * e[0]))
        })
        .collect()
}

/// About how much of the picture they take, all together, hidden or not; off its edges, a fiftieth
/// of what they would.
fn on_screen(copies: &Copies, s: &Sight) -> f64 {
    let one = |&(m, r, area): &(V, f64, f64)| {
        let to: V = std::array::from_fn(|a| m[a] - s.at[a]);
        let far = to.iter().map(|v| v * v).sum::<f64>().sqrt();
        let near = far.max(r).max(1e-9);
        // The angle off the line of sight, less the body's own half width.
        let off = (0..3).map(|a| to[a] * s.towards[a]).sum::<f64>() / far.max(1e-9);
        let seen = far <= r || off.clamp(-1.0, 1.0).acos() - (r / near).min(1.0).asin() < s.edge.acos();
        area / (near * near) * if seen { 1.0 } else { 0.02 }
    };
    copies.iter().map(one).sum()
}

/// Priority key for bounded/cancellable full refits (`FitNow::All`): fit clear bodies first
/// (leaving even one clear body unfitted disables `lean_sheets` and forces inline interpreted
/// `sheets_tiled`), then rank by GPU unfitted cost (`steps * sqrt(cells)`) so spilling and
/// heavy-formula bodies finish ahead of tiny cheap parts if `fit_seconds` runs out.
pub(super) fn refit_priority(clear: bool, steps: usize, cells: f64) -> (bool, f64, f64) {
    (clear, steps as f64 * cells.max(1.0).sqrt(), cells)
}

fn is_clear(i: usize, misses: &[(cache::Key, Vec<usize>)], bodies: &[Source]) -> bool {
    misses[i].1.iter().any(|&k| bodies[k].look[5] > 0.0)
}

/// The still bodies no fit is kept of, each once with every body that is the same, and what fits them.
struct Fitting<'a> {
    bodies: &'a [Source],
    misses: Vec<(cache::Key, Vec<usize>)>,
    lowered: &'a [Option<Arc<Vec<crate::fit::Step>>>],
    mm: f64,
    cx: &'a OpenCtx<'a>,
}

impl Fitting<'_> {
    fn body(&self, i: usize) -> (usize, &Source) {
        let k = self.misses[i].1[0];
        (k, &self.bodies[k])
    }

    fn guess(&self, i: usize) -> f64 {
        let b = self.body(i).1;
        crate::fit::guess_cells(b.lo, b.hi, body_cell(b.lo, b.hi, self.mm))
    }

    fn fit(&self, i: usize, cell: f64, o: &crate::fit::Options, late: &crate::fit::Late, memo: &crate::fit::Memo) -> Option<crate::fit::Stored> {
        let (k, b) = self.body(i);
        let steps = self.lowered[k].clone().unwrap_or_else(|| Arc::new(crate::fit::lowered(&b.tape, &self.cx.ctx0)));
        crate::fit::fit_body(&crate::fit::Source { steps, lo: b.lo, hi: b.hi }, cell, o, late, memo)
    }

    fn stand_in_key(&self, i: usize) -> cache::Key {
        Keyed::new("stand-in").bytes(&self.misses[i].0).done()
    }

    fn kept_stand_in(&self, i: usize) -> Option<Arc<Fitted>> {
        self.cx.cache.and_then(|c| c.stand_in(&self.stand_in_key(i), self.cx.generation.unwrap()))
    }

    /// What stands in for each of `which` until it is fitted: a fit of it in cells `ROUGH` times as
    /// wide or more, each box tried once and flat where that found nothing (`fit::Options::rough`).
    /// It is made in a hundredth of the fit's time and drawn as a fit is, so a formula of any length
    /// is never marched for a picture that is replaced in seconds. Kept in memory: a save, or the
    /// fit after the first picture, draws the same.
    fn stand_ins(&self, which: &[usize]) -> Result<Vec<(usize, cache::Key, Arc<Fitted>)>, String> {
        if which.is_empty() {
            return Ok(Vec::new());
        }
        const ROUGH: f64 = 2.0;
        // A body's boxes at most, about: fewer of each where there are many bodies, each less of the picture.
        const EACH: [f64; 2] = [2048.0, 8192.0];
        const ALL: f64 = 262_144.0;
        let most = (ALL / which.len().max(1) as f64).clamp(EACH[0], EACH[1]);
        let key = |i: usize| self.stand_in_key(i);
        let kept = |i: usize| self.kept_stand_in(i);
        let (mut out, mut make) = (Vec::with_capacity(which.len()), Vec::new());
        for &i in which {
            match kept(i) {
                Some(f) => out.push((i, key(i), f)),
                None => make.push(i),
            }
        }
        make.sort_by(|&x, &y| self.guess(x).total_cmp(&self.guess(y)));
        let (left, made) = (Mutex::new(make.clone()), Mutex::new(Vec::with_capacity(make.len())));
        let o = crate::fit::Options { rough: true, cuts: 0, tol: 0.02, least: 0.02 * self.mm, ..Default::default() };
        let (late, memo) = (crate::fit::Late::new(None).or_cancelled(self.cx.cancel).or_abandoned(&self.cx.abandoned), crate::fit::Memo::default());
        let cut = |i: usize| {
            let b = self.body(i).1;
            let mut cell = ROUGH * body_cell(b.lo, b.hi, self.mm);
            while crate::fit::guess_cells(b.lo, b.hi, cell) > most {
                cell *= 2.0;
            }
            self.fit(i, cell, &o, &late, &memo)
        };
        let done = |i: usize, s: crate::fit::Stored| {
            let f = Arc::new(Fitted { store: Box::new(s.store), boxes: s.boxes, refused: 0, formulas: None });
            if let Some(c) = self.cx.cache {
                c.keep_stand_in(key(i), self.cx.generation.unwrap(), f.clone());
            }
            made.lock().unwrap().push((i, key(i), f));
        };
        crate::fit::fit_each(make.len(), &|| left.lock().unwrap().pop(), &cut, &o, &late, &done);
        self.cx.check()?;
        out.append(&mut made.into_inner().unwrap());
        self.cx.phase.mark("stand-ins");
        self.cx.phase.note(|| format!("stand-ins: {} made, {} kept", make.len(), which.len() - make.len()));
        Ok(out)
    }
}

/// `exact` with each box it refused drawn as `rough`, the same body's stand-in, has it there: boxes alone.
pub(super) fn filled(exact: &Fitted, rough: &Fitted) -> Fitted {
    let (e, r) = (&*exact.store, &*rough.store);
    let refused = |d: &Dump, c: &Cell| d.programs[c.program as usize].closed != 3;
    let mut d = Dump { lo: e.lo, hi: e.hi, cell: e.cell, compiled: HashMap::new(), ..Dump::default() };
    (d.programs, d.quads, d.atoms, d.atom_idx, d.ops) = (e.programs.clone(), e.quads.clone(), e.atoms.clone(), e.atom_idx.clone(), e.ops.clone());
    let (quads, atoms, idx, ops) = (d.quads.len() as i32, d.atoms.len() as u32, d.atom_idx.len() as i32, d.ops.len() as i32);
    let programs = d.programs.len() as u32;
    d.quads.extend_from_slice(&r.quads);
    d.atoms.extend(r.atoms.iter().map(|a| Atom { p: if a.p < 0 { a.p } else { a.p + quads }, q: if a.q < 0 { a.q } else { a.q + quads }, k: a.k }));
    d.atom_idx.extend(r.atom_idx.iter().map(|a| a + atoms));
    d.ops.extend_from_slice(&r.ops);
    d.programs.extend(r.programs.iter().map(|p| Program { offset: p.offset + ops, qoffset: p.qoffset + idx, ..*p }));
    // (Its boxes by where they start: those a gap can meet start no further before it than the widest is wide.)
    let mut near: Vec<&Cell> = r.cells.iter().filter(|q| !refused(r, q)).collect();
    near.sort_by(|a, b| a.lo[0].total_cmp(&b.lo[0]));
    let widest = near.iter().map(|q| q.hi[0] - q.lo[0]).fold(0.0, f32::max);
    for c in &e.cells {
        if !refused(e, c) {
            d.cells.push(*c);
            continue;
        }
        let from = near.partition_point(|q| q.lo[0] < c.lo[0] - 1.001 * widest);
        for q in near[from..].iter().take_while(|q| q.lo[0] < c.hi[0]) {
            let (lo, hi): ([f32; 3], [f32; 3]) = (std::array::from_fn(|a| c.lo[a].max(q.lo[a])), std::array::from_fn(|a| c.hi[a].min(q.hi[a])));
            if (0..3).all(|a| lo[a] < hi[a]) {
                d.cells.push(Cell { lo, hi, program: q.program + programs, lipschitz: q.lipschitz });
            }
        }
    }
    d.bodies = vec![Body { count: d.cells.len() as u32, ..e.bodies[0] }];
    Fitted { boxes: d.cells.len(), store: Box::new(d), refused: 0, formulas: None }
}

/// Leave two threads for the picture and other programs where we can. On a small machine
/// leave one so a pair of slow fits need not hold up every other part. All fit threads give way.
fn background() -> &'static rayon::ThreadPool {
    static POOL: std::sync::LazyLock<rayon::ThreadPool> = std::sync::LazyLock::new(|| {
        let n = std::thread::available_parallelism().map_or(1, |n| n.get());
        let spare = if n <= 4 { 1 } else { 2 };
        rayon::ThreadPoolBuilder::new()
            .num_threads(n.saturating_sub(spare).max(1))
            .thread_name(|k| format!("ink-fit-{k}"))
            .start_handler(|_| crate::load::give_way())
            .build()
            .expect("threads to fit on")
    });
    &POOL
}

/// Fits every still body it can: those kept are taken as they are, the rest fitted for as long as
/// `now` allows, or, with `updates`, for as long as they take, each kept as it is done. What is left
/// is drawn by its stand-in.
///
/// `last`: no pass after this one fits these bodies again, so a fitted body's tape may go.
pub(super) fn fit_bodies(
    bodies: &mut [Source],
    instances: &[Instance],
    size: f64,
    now: FitNow,
    last: bool,
    cx: &OpenCtx,
    mut updates: Option<Updates<'_>>,
) -> Result<FitPassResult, String> {
    let (o, cache, generation, cancel, on_progress) = (cx.o, cx.cache, cx.generation, cx.cancel, cx.on_progress);
    let mut counts = cache::Counts::default();
    let fit_mm = o.fit_mm.unwrap_or_else(|| fit_top((size / o.fit_grid).log2().floor().exp2(), o.fit_grid));
    let mut fit_o = crate::fit::Options::default();
    // Only trade fit detail for bytes when the page can use cells at least
    // four times the usual size. At 128 cells across a 1200px view the 1%
    // fit tolerance is about 0.09px. Keep smaller assemblies at full detail.
    let page_cell = (size / 128.0).log2().floor().exp2().min(4.0);
    let compact = o.web_share && page_cell >= 4.0 * fit_mm;
    let fit_mm = if compact {
        // Halve a difficult cell once, then draw its original formula instead
        // of fitting up to 64 more sets of coefficients.
        fit_o.cuts = 1;
        page_cell
    } else {
        fit_mm
    };
    if fit_mm.is_finite() && fit_mm > 0.0 {
        // Keep sub-box tolerance anchored to 1% of the coarsest fit cell so micro-ripples
        // (e.g. 20 um stator laminations) don't blow up octrees 10x below grid scale.
        fit_o.least = (fit_o.tol * fit_mm).max(fit_o.least);
    }
    let began_fit = Instant::now();
    let mut fitted: Vec<Option<Arc<Fitted>>> = vec![None; bodies.len()];
    // Each fitted body's key (a preview's box its own): what it was made from, for `Opened::keys`.
    let mut fit_keys: Vec<Option<cache::Key>> = vec![None; bodies.len()];
    let mut lowered_still: Vec<Option<Arc<Vec<crate::fit::Step>>>> = vec![None; bodies.len()];
    let mut fit_later = 0;
    let mut rough = vec![false; bodies.len()];
    let mut unfit: Vec<String> = Vec::new();
    let is_preview = matches!(now, FitNow::PreviewFor(_));
    let total_bodies = bodies.len();
    let compiled_done = AtomicUsize::new(0);
    // Static fallback cells share the body's formula. Moving bodies still get
    // their specialized programs in the separate motion pass.
    let own = if compact { 0 } else { o.own };
    if o.fit && fit_mm.is_finite() && fit_mm > 0.0 {
        let fit_cap = (o.fit_seconds.is_finite() && o.fit_seconds > 0.0).then_some(o.fit_seconds);
        let (now, seconds) = match now {
            FitNow::All => (FitNow::All, fit_cap),
            FitNow::For(s) if !s.is_finite() || s <= 0.0 => (FitNow::For(0.0), None),
            FitNow::For(s) => match fit_cap {
                Some(cap) if s >= cap => (FitNow::All, Some(cap)),
                _ => (FitNow::For(s), Some(s)),
            },
            FitNow::PreviewFor(s) if !s.is_finite() || s <= 0.0 => (FitNow::PreviewFor(0.0), None),
            FitNow::PreviewFor(s) => match fit_cap {
                Some(cap) if s >= cap => (FitNow::PreviewFor(cap), Some(cap)),
                _ => (FitNow::PreviewFor(s), Some(s)),
            },
        };
        // (One that goes on after the first picture takes as long as it takes.)
        let seconds = seconds.filter(|_| updates.is_none());
        let deadline = seconds.and_then(|s| std::time::Duration::try_from_secs_f64(s).ok()).and_then(|d| began_fit.checked_add(d));
        let late = crate::fit::Late::new(deadline).or_cancelled(cancel).or_abandoned(&cx.abandoned);
        type KeyedBody = (Option<cache::Key>, usize, Option<Arc<Vec<crate::fit::Step>>>);
        let keyed: Vec<KeyedBody> = bodies
            .par_iter()
            .map(|b| {
                cx.check()?;
                if b.timed || !b.tape.grids.is_empty() {
                    return Ok((None, 0, None));
                }
                let whole = Arc::new(crate::fit::lowered(&b.tape, &cx.ctx0));
                let steps = whole.len();
                let key = crate::fit::fittable(&whole).then(|| fit_key(b, &whole, &cx.ctx0, fit_mm, &fit_o, own));
                Ok((key, steps, Some(whole)))
            })
            .collect::<Result<_, String>>()?;
        let mut keys = Vec::with_capacity(keyed.len());
        let mut body_steps = Vec::with_capacity(keyed.len());
        for (i, (key, steps, whole)) in keyed.into_iter().enumerate() {
            keys.push(key);
            body_steps.push(steps);
            lowered_still[i] = whole;
        }
        cx.phase.mark("fit keys");
        let mut misses: Vec<(cache::Key, Vec<usize>)> = Vec::new();
        let mut at: HashMap<cache::Key, usize> = HashMap::new();
        fit_keys.clone_from(&keys);
        // (Each key's kept body read at once: a restart's are on disk, a decode each.)
        let kept = kept_all(&keys, |key| cache.and_then(|c| c.fitted(key, generation.unwrap())));
        for (k, key) in keys.into_iter().enumerate() {
            let Some(key) = key else { continue };
            if let Some(f) = kept.get(&key).cloned().flatten() {
                fitted[k] = Some(f);
                counts.reused += 1;
                continue;
            }
            counts.made += 1;
            match at.get(&key) {
                Some(&i) => misses[i].1.push(k),
                None => {
                    at.insert(key, misses.len());
                    misses.push((key, vec![k]));
                }
            }
        }
        let fitting = Fitting { bodies: &*bodies, misses, lowered: &lowered_still, mm: fit_mm, cx };
        let guess = |i: usize| fitting.guess(i);
        let misses = &fitting.misses;
        let mut order: Vec<usize> = (0..misses.len()).collect();
        if matches!(now, FitNow::For(s) | FitNow::PreviewFor(s) if s <= 0.0) {
            order.clear();
        } else if matches!(now, FitNow::For(_) | FitNow::PreviewFor(_)) {
            // Short inline save/preview budgets stay smallest-first so quick bodies finish before
            // the inline budget expires while a full background refit handles the rest.
            order.sort_by(|&x, &y| guess(y).total_cmp(&guess(x)));
        } else if deadline.is_none() && cancel.is_none() {
            // Unlimited, non-cancellable cold fit: schedule largest bodies first (LPT) so peak
            // fits are held while little is stored yet, cutting both peak RSS and tail wait.
            order.sort_by(|&x, &y| guess(x).total_cmp(&guess(y)));
        } else {
            // Bounded/cancellable full refit: fit clear bodies first, then heaviest GPU-cost
            // bodies first so a budget cutoff never strands clear sheets or spilling formulas.
            let priority = |i: usize| refit_priority(is_clear(i, misses, bodies), body_steps[misses[i].1[0]], guess(i));
            order.sort_by(|&x, &y| {
                let ((cx, sx, gx), (cy, sy, gy)) = (priority(x), priority(y));
                cx.cmp(&cy).then_with(|| sx.total_cmp(&sy)).then_with(|| gx.total_cmp(&gy))
            });
        }
        // The next is the last of what is left. Where a picture is up, it is the one that makes most
        // of it right for its work: a big plain panel, then a screw, then a lofted duct. As the eye
        // sees them where it is known, else (an app's) by how large they are.
        let work: Vec<f64> = (0..misses.len()).map(|i| guess(i) * body_steps[misses[i].1[0]].max(1) as f64).collect();
        let seen: Vec<(f64, Copies)> = match &o.eye {
            Some(_) if updates.is_some() => (0..misses.len()).map(|i| (work[i], copies(&misses[i].1, bodies, instances))).collect(),
            _ => Vec::new(),
        };
        let patches = matches!(updates, Some(Updates::Patches(..)));
        if patches {
            let worth: Vec<f64> = (0..misses.len()).map(|i| copies(&misses[i].1, bodies, instances).iter().map(|c| c.2).sum::<f64>() / work[i]).collect();
            order.sort_by(|&x, &y| worth[x].total_cmp(&worth[y]));
        }
        // An app's picture lacks these: what is not fitted by its first update is then given its shape roughly, what
        // shows most of it first. (One of no boxes, a shape the kernel cannot bound, waits for its fit.)
        let mut missing = Vec::new();
        let mut lacking = Vec::new();
        if let Some(Updates::Patches(_, first, _)) = &updates {
            missing.resize(bodies.len(), false);
            for &k in *first {
                missing[k] = true;
            }
            lacking.extend(order.iter().copied().filter(|&i| misses[i].1.iter().any(|&k| missing[k])));
        }
        let left = Mutex::new(order);
        // The heaviest left, one at a time beside those: last and alone, it would hold up the whole.
        let heavy = Mutex::new(None);
        #[cfg(test)]
        let (stop, kept) = (StoppedAt::default(), || compiled_done.load(Ordering::SeqCst) - counts.reused);
        let next = || {
            let mut left = left.lock().unwrap();
            let sight = o.eye.as_ref().filter(|_| !seen.is_empty()).and_then(|e| e.sight());
            let best = sight.and_then(|s| {
                let worth = |&i: &usize| on_screen(&seen[i].1, &s) / seen[i].0;
                left.iter().map(worth).enumerate().max_by(|(_, x), (_, y)| x.total_cmp(y))
            });
            let mut heavy = heavy.lock().unwrap();
            let next = match best {
                Some((at, _)) => Some(left.swap_remove(at)),
                None if patches && heavy.is_none() => {
                    let at = (0..left.len()).max_by(|&x, &y| work[left[x]].total_cmp(&work[left[y]]));
                    *heavy = at.map(|at| left.remove(at));
                    *heavy
                }
                None => left.pop(),
            };
            #[cfg(test)]
            if let Some(i) = next.filter(|_| cancel.is_some()) {
                stop.take(i);
                stop.check(kept(), cancel);
            }
            next
        };
        let memo = crate::fit::Memo::default();
        let cut = |i: usize| {
            #[cfg(test)]
            if *stop.lost.lock().unwrap() == Some(i) {
                return None;
            }
            let b = fitting.body(i).1;
            fitting.fit(i, body_cell(b.lo, b.hi, fit_mm), &fit_o, &late, &memo)
        };
        compiled_done.store(counts.reused, Ordering::Relaxed);
        if let Some(cb) = on_progress
            && !misses.is_empty()
            && !cx.stopped()
        {
            cb(OpenProgress { stage: OpenStage::Compiling, done: counts.reused.min(total_bodies), total: total_bodies });
        }
        let stop_refused = || late.is_late() || cache.is_some_and(|c| c.is_cleared(generation.unwrap()));
        let (tx, rx) = mpsc::channel();
        // A body done: its refused boxes' formulas made, and kept, at once: an open stopped a moment
        // later, or a process that ends, loses the bodies on their way alone.
        let done = |tx: &mpsc::Sender<(usize, Arc<Fitted>)>, i: usize, mut s: crate::fit::Stored| {
            heavy.lock().unwrap().take_if(|h| *h == i);
            let (key, ks) = &misses[i];
            let formulas = match s.refused {
                0 => None,
                _ => match refused_formulas(&mut s.store, &bodies[ks[0]].tape, &cx.all, own, &stop_refused) {
                    Some(f) => Some(f),
                    None => return,
                },
            };
            let f = Arc::new(Fitted { store: Box::new(s.store), boxes: s.boxes, refused: s.refused, formulas });
            if let Some(c) = cache {
                c.keep_fitted_if(*key, generation.unwrap(), f.clone(), || cx.stopped());
            }
            let n = compiled_done.fetch_add(ks.len(), Ordering::SeqCst) + ks.len();
            #[cfg(test)]
            stop.check(kept(), cancel);
            if let Some(cb) = on_progress
                && !cx.stopped()
            {
                cb(OpenProgress { stage: OpenStage::Compiling, done: n.min(total_bodies), total: total_bodies });
            }
            let _ = tx.send((i, f));
        };
        let mut waiting: std::collections::BTreeSet<usize> = (0..misses.len()).collect();
        let stand_in = |which: &[usize], fitted: &mut Vec<Option<Arc<Fitted>>>, fit_keys: &mut Vec<Option<cache::Key>>, rough: &mut Vec<bool>| -> Result<(), String> {
            for (i, key, f) in fitting.stand_ins(which)? {
                for &k in &misses[i].1 {
                    (fitted[k], fit_keys[k], rough[k]) = (Some(f.clone()), Some(key), true);
                }
            }
            Ok(())
        };
        if matches!(updates, Some(Updates::Models(_))) {
            stand_in(&waiting.iter().copied().collect::<Vec<_>>(), &mut fitted, &mut fit_keys, &mut rough)?;
        }
        std::thread::scope(|s| -> Result<(), String> {
            let run = |tx| crate::fit::fit_each(misses.len(), &next, &cut, &fit_o, &late, &|i, s| done(&tx, i, s));
            let on_pool = updates.is_some();
            std::thread::Builder::new()
                .name("ink-fit".into())
                .spawn_scoped(s, move || if on_pool { background().install(|| run(tx)) } else { run(tx) })
                .map_err(|e| format!("a thread to fit on: {e}"))?;
            let mut fresh: Vec<(usize, Arc<Fitted>)> = Vec::new();
            let (mut wait, mut since) = (first_update(), Instant::now());
            // (Patches are cheap: an app is given one for every so many bodies too.)
            let many = if matches!(updates, Some(Updates::Patches(..))) { misses.len().div_ceil(8).max(32) } else { usize::MAX };
            loop {
                let got = match &updates {
                    Some(_) => rx.recv_timeout((since + wait).saturating_duration_since(Instant::now())),
                    None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                };
                let disconnected = matches!(got, Err(mpsc::RecvTimeoutError::Disconnected));
                if let Ok((i, f)) = got {
                    waiting.remove(&i);
                    for &k in &misses[i].1 {
                        (fitted[k], fit_keys[k], rough[k]) = (Some(f.clone()), Some(misses[i].0), false);
                    }
                    fresh.push((i, f));
                    if fresh.len() < many && !waiting.is_empty() {
                        continue;
                    }
                }
                let ended = disconnected || waiting.is_empty();
                // The last is the caller's to show, and an app's too: its paints may take far longer than the shapes did.
                if ended && (!patches || fresh.is_empty()) {
                    return Ok(());
                }
                let began = Instant::now();
                if !fresh.is_empty() && !cx.stopped() {
                    let sent = match updates.as_mut().unwrap() {
                        Updates::Patches(layout, _, publish) => {
                            // (A refused box wants its formula, which a patch has no room for: till the last it is drawn as the
                            // body's stand-in is there. One with no stand-in to speak of waits for the last.)
                            let gaps: Vec<usize> = fresh.iter().filter(|(_, f)| f.refused > 0).map(|(i, _)| *i).collect();
                            let fill: HashMap<usize, Arc<Fitted>> = fitting.stand_ins(&gaps)?.into_iter().filter(|(.., f)| f.boxes > 0).map(|(i, _, f)| (i, f)).collect();
                            let whole = |(i, f): (usize, Arc<Fitted>)| match f.refused {
                                0 => Some((i, misses[i].0, f)),
                                _ => fill.get(&i).map(|rough| (i, Keyed::new("filled").bytes(&misses[i].0).done(), Arc::new(filled(&f, rough)))),
                            };
                            let ready: Vec<(usize, cache::Key, Arc<Fitted>)> = fresh.par_drain(..).filter_map(whole).collect();
                            let ready: Vec<_> = ready.into_iter().flat_map(|(i, key, f)| misses[i].1.iter().map(move |&k| (k, key, f.clone()))).collect();
                            ready.iter().for_each(|r| missing[r.0] = false);
                            if ready.is_empty() { Ok(()) } else { publish(PreviewFrame::Fitted(Batch { layout, ready })) }
                        }
                        Updates::Models(publish) => publish(
                            bodies,
                            FitPassResult {
                                fitted: fitted.clone(),
                                fit_keys: fit_keys.clone(),
                                lowered_still: lowered_still.clone(),
                                unfit: Vec::new(),
                                fit_mm,
                                fit_s: began_fit.elapsed().as_secs_f64(),
                                fit_later: waiting.iter().map(|&i| misses[i].1.len()).sum(),
                                rough: rough.clone(),
                                counts,
                                compiled_done: AtomicUsize::new(compiled_done.load(Ordering::Relaxed)),
                            },
                        ),
                    };
                    fresh.clear();
                    if let Err(e) = sent {
                        late.stop();
                        return Err(e);
                    }
                    wait = (wait + wait / 2).max(UPDATE_SHARE * began.elapsed()).min(LAST_UPDATE);
                }
                if ended {
                    return Ok(());
                }
                while let (Some(Updates::Patches(layout, _, publish)), false, false) = (&mut updates, lacking.is_empty(), cx.stopped()) {
                    let some = lacking.split_off(lacking.len().saturating_sub(misses.len().div_ceil(4).max(64)));
                    let some: Vec<usize> = some.into_iter().filter(|&i| misses[i].1.iter().any(|&k| missing[k])).collect();
                    let sent = fitting.stand_ins(&some).and_then(|m| {
                        let ready: Vec<_> = m
                            .into_iter()
                            .filter(|(.., f)| f.boxes > 0)
                            .flat_map(|(i, key, f)| misses[i].1.iter().filter(|&&k| missing[k]).map(|&k| (k, key, f.clone())).collect::<Vec<_>>())
                            .collect();
                        // Every body in this group may already have arrived in the exact batch.
                        if ready.is_empty() { Ok(()) } else { publish(PreviewFrame::Fitted(Batch { layout, ready })) }
                    });
                    if let Err(e) = sent {
                        late.stop();
                        return Err(e);
                    }
                }
                since = Instant::now();
            }
        })?;
        cx.phase.mark("fit stream");
        // Those left: what the budget did not reach.
        let waiting: Vec<usize> = waiting.into_iter().collect();
        let n: usize = waiting.iter().map(|&i| misses[i].1.len()).sum();
        cx.check()?;
        if is_preview {
            if o.over_whole {
                fitting.stand_ins(&waiting)?;
            }
            // (By the shape an open before made it, where there is one: an edit does not take away the parts beside it.)
            for &i in &waiting {
                let kept = fitting.kept_stand_in(i).filter(|f| f.boxes > 0);
                for &k in &misses[i].1 {
                    let (f, key) = kept.clone().map_or_else(|| proxy_fitted(&bodies[k]), |f| (f, fitting.stand_in_key(i)));
                    (fitted[k], fit_keys[k]) = (Some(f), Some(key));
                }
            }
            (fit_later, counts.made) = (n, counts.made - n);
        } else if !waiting.is_empty() {
            if o.stand_ins {
                stand_in(&waiting, &mut fitted, &mut fit_keys, &mut rough)?;
            }
            match now {
                FitNow::All => {
                    unfit = waiting.iter().flat_map(|&i| &misses[i].1).map(|&k| format!("{}: not fitted within the budget of {} s", bodies[k].name, o.fit_seconds)).collect()
                }
                _ => fit_later = n,
            }
        }
        drop(memo);
    }
    let fit_s = began_fit.elapsed().as_secs_f64();
    cx.phase.mark("fit");
    cx.phase.note(|| format!("fit cache: {} reused, {} made, fit_mm {fit_mm}", counts.reused, counts.made));

    // Release tapes and pre-lowered steps of paintless bodies now: neither formula boxes nor paint will read them.
    let dummy = dummy_tape();
    let mut freed_any = false;
    for (k, b) in bodies.iter_mut().enumerate() {
        if b.paint.is_empty() {
            lowered_still[k] = None;
        }
        if last && (!is_preview || fit_later == 0) && b.paint.is_empty() && fitted[k].is_some() {
            b.tape = dummy.clone();
            freed_any = true;
        }
    }
    if freed_any {
        crate::load::release_freed();
    }
    Ok(FitPassResult { fitted, fit_keys, lowered_still, unfit, fit_mm, fit_s, fit_later, rough, counts, compiled_done })
}
