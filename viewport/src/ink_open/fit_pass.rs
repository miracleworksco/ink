use super::PreviewFrame;
use super::bodies::{Source, dummy_tape};
use super::cache::{self, Fitted, Keyed};
use super::cells::refused_formulas;
use super::{FIT_VERSION, FitNow, OpenCtx, OpenProgress, OpenStage, V, assembly_fit_mm};
use crate::scene::{Anchor, Body, Dump, GeoPatch, Instance, Scene};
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

/// Lightweight 1-box AABB fitted `Dump` used as a temporary preview proxy for still bodies
/// awaiting background fitting (0 formulas, 6 axis-aligned planes, 1 cell).
fn proxy_box_dump(lo: V, hi: V) -> Dump {
    let b_lo = lo.map(|v| v as f32);
    let b_hi = hi.map(|v| v as f32);
    if (0..3).any(|a| !b_lo[a].is_finite() || !b_hi[a].is_finite() || b_hi[a] <= b_lo[a]) {
        return Dump { lo: b_lo, hi: b_hi, bodies: vec![Body { start: 0, count: 0, full: 0, lo: b_lo, hi: b_hi }], ..Dump::default() };
    }
    let span: V = std::array::from_fn(|a| hi[a] - lo[a]);
    let max_span = span[0].max(span[1]).max(span[2]);
    let pad = |a: usize| (1e-3 * max_span).min(0.25 * span[a]);
    let plo: V = std::array::from_fn(|a| lo[a] + pad(a));
    let phi: V = std::array::from_fn(|a| hi[a] - pad(a));
    let quads = vec![
        crate::scene::Quad { c: [-phi[0], 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [plo[0], -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [-phi[1], 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [plo[1], 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [-phi[2], 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
        crate::scene::Quad { c: [plo[2], 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0] },
    ];
    let atoms = (0..6).map(|p| crate::scene::Atom { p, q: -1, k: 0.0 }).collect();
    let atom_idx = vec![0, 1, 2, 3, 4, 5];
    // 6-atom truth table: inside iff all 6 half-space planes are negative (bits == 63 -> byte 8 bit 7).
    let ops = vec![255, 0, 0, 0, 0, 0, 0, 0, 0x80];
    let programs = vec![crate::scene::Program { offset: 0, count: 9, slots: 0, root: 0, qoffset: 0, qcount: 6, closed: 3 }];
    let cells = vec![crate::scene::Cell { lo: b_lo, hi: b_hi, program: 0, lipschitz: 1.0 }];
    let body = Body { start: 0, count: 1, full: 0, lo: b_lo, hi: b_hi };
    Dump { lo: b_lo, hi: b_hi, cell: 0.0, compiled: HashMap::new(), bodies: vec![body], instances: Vec::new(), cells, programs, quads, atoms, atom_idx, ops }
}

pub(super) fn proxy_key(b: &Source) -> cache::Key {
    Keyed::new("proxy").f64s(&b.lo).f64s(&b.hi).done()
}

pub(super) fn proxy_fitted(b: &Source) -> (Arc<Fitted>, cache::Key) {
    let store = proxy_box_dump(b.lo, b.hi);
    let boxes = store.cells.len();
    (Arc::new(Fitted { store: Box::new(store), boxes, refused: 0, formulas: None }), proxy_key(b))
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

/// A group of just-fitted, paintless bodies. Formulas and paint need new
/// tables and are installed with the final scene.
pub struct Batch<'a> {
    layout: &'a Dump,
    ready: Vec<(usize, cache::Key, Arc<Fitted>)>,
}

impl Batch<'_> {
    /// Append what fits the scene's growth limit. A failed patch leaves the
    /// scene intact. Any bodies left out still arrive with the final scene.
    pub fn append(self, scene: &mut Scene, keys: &mut cache::BodyKeys) -> Option<GeoPatch> {
        let mut stores = vec![None; self.layout.bodies.len()];
        let mut changed = Vec::new();
        for (i, _, f) in &self.ready {
            stores[*i] = Some(&*f.store);
            changed.push(*i);
        }
        while !changed.is_empty() {
            if let Ok(patch) = scene.patch(self.layout, &stores, &changed, Anchor::Block(3)) {
                for (i, key, _) in &self.ready[..changed.len()] {
                    keys.bodies[*i] = Some((*key, true));
                }
                return Some(patch);
            }
            changed.truncate(changed.len() / 2);
        }
        None
    }
}

type ShowPass<'a> = dyn FnMut(&[Source], FitPassResult) -> Result<(), String> + 'a;

/// Where a fit that goes on after the first picture hands over what it has so far.
pub(super) enum Updates<'a> {
    /// An app's scene, patched: the bodies just fitted (`Batch`), in the scene laid out so.
    Patches(&'a Dump, &'a mut super::ShowFrame<'a>),
    /// The viewer's: the model as it stands, what is left drawn by its stand-ins.
    Models(&'a mut ShowPass<'a>),
}

/// How long after the first picture, or the last handed over, what is fitted since is: half as long
/// again each time, and never less than this many times what handing over the last one took.
const FIRST_UPDATE: std::time::Duration = std::time::Duration::from_millis(500);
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

    fn cut(&self, i: usize, cell: f64, o: &crate::fit::Options, late: &crate::fit::Late, memo: &crate::fit::Memo) -> Option<crate::fit::BodyIn> {
        let (k, b) = self.body(i);
        crate::fit::body_until_lowered(&b.name, &b.tape, self.lowered[k].clone(), &self.cx.ctx0, b.lo, b.hi, cell, o, Some(late), memo)
    }

    /// What stands in for each of `which` until it is fitted: a fit of it in cells `ROUGH` times as
    /// wide or more, each box tried once and flat where that found nothing (`fit::Options::rough`).
    /// It is made in a hundredth of the fit's time and drawn as a fit is, so a formula of any length
    /// is never marched for a picture that is replaced in seconds. Kept in memory: a save, or the
    /// fit after the first picture, draws the same.
    fn stand_ins(&self, which: &[usize]) -> Result<Vec<(usize, cache::Key, Arc<Fitted>)>, String> {
        const ROUGH: f64 = 2.0;
        const CELLS: f64 = 8192.0;
        let key = |i: usize| Keyed::new("stand-in").bytes(&self.misses[i].0).done();
        let kept = |i: usize| self.cx.cache.and_then(|c| c.stand_in(&key(i), self.cx.generation.unwrap()));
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
        let (late, memo) = (crate::fit::Late::new(None).or_cancelled(self.cx.cancel), crate::fit::Memo::default());
        let cut = |i: usize| {
            let b = self.body(i).1;
            let mut cell = ROUGH * body_cell(b.lo, b.hi, self.mm);
            while crate::fit::guess_cells(b.lo, b.hi, cell) > CELLS {
                cell *= 2.0;
            }
            self.cut(i, cell, &o, &late, &memo)
        };
        let done = |i: usize, s: crate::fit::Stored| {
            let f = Arc::new(Fitted { store: Box::new(s.store), boxes: s.boxes, refused: 0, formulas: None });
            if let Some(c) = self.cx.cache {
                c.keep_stand_in(key(i), self.cx.generation.unwrap(), f.clone());
            }
            made.lock().unwrap().push((i, key(i), f));
        };
        crate::fit::fit_each(make.len(), &|| left.lock().unwrap().pop(), &cut, &o, &late, &memo, &done);
        self.cx.check()?;
        out.append(&mut made.into_inner().unwrap());
        self.cx.phase.mark("stand-ins");
        self.cx.phase.note(|| format!("stand-ins: {} made, {} kept", make.len(), which.len() - make.len()));
        Ok(out)
    }
}

/// The threads a fit after the first picture runs on: all but two of the machine's, each giving way
/// to whatever else wants to run (the picture, and every other program).
fn background() -> &'static rayon::ThreadPool {
    static POOL: std::sync::LazyLock<rayon::ThreadPool> = std::sync::LazyLock::new(|| {
        let n = std::thread::available_parallelism().map_or(1, |n| n.get());
        rayon::ThreadPoolBuilder::new()
            .num_threads(n.saturating_sub(2).max(1))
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
        let late = crate::fit::Late::new(deadline).or_cancelled(cancel);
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
            // `BodyIn` buffers run while accumulated `Dump` output is still small, cutting both
            // peak RSS and tail wait.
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
        // The next is the last of what is left. While an eye is known, it is the one that makes most
        // of the picture right for its work: a big plain panel, then a screw, then a lofted duct.
        let seen: Vec<(f64, Copies)> = match &o.eye {
            Some(_) if updates.is_some() => misses.iter().enumerate().map(|(i, m)| (guess(i) * body_steps[m.1[0]].max(1) as f64, copies(&m.1, bodies, instances))).collect(),
            _ => Vec::new(),
        };
        let left = Mutex::new(order);
        #[cfg(test)]
        let (stop, kept) = (StoppedAt::default(), || compiled_done.load(Ordering::SeqCst) - counts.reused);
        let next = || {
            let mut left = left.lock().unwrap();
            let sight = o.eye.as_ref().filter(|_| !seen.is_empty()).and_then(|e| e.sight());
            let best = sight.and_then(|s| {
                let worth = |&i: &usize| on_screen(&seen[i].1, &s) / seen[i].0;
                left.iter().map(worth).enumerate().max_by(|(_, x), (_, y)| x.total_cmp(y))
            });
            let next = match best {
                Some((at, _)) => Some(left.swap_remove(at)),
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
            fitting.cut(i, body_cell(b.lo, b.hi, fit_mm), &fit_o, &late, &memo)
        };
        compiled_done.store(counts.reused, Ordering::Relaxed);
        if let Some(cb) = on_progress
            && !misses.is_empty()
        {
            cb(OpenProgress { stage: OpenStage::Compiling, done: counts.reused.min(total_bodies), total: total_bodies });
        }
        let stop_refused = || late.is_late() || cache.is_some_and(|c| c.is_cleared(generation.unwrap()));
        let (tx, rx) = mpsc::channel();
        // A body done: its refused boxes' formulas made, and kept, at once: an open stopped a moment
        // later, or a process that ends, loses the bodies on their way alone.
        let done = |tx: &mpsc::Sender<(usize, Arc<Fitted>)>, i: usize, mut s: crate::fit::Stored| {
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
            if let Some(cb) = on_progress {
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
        let mut held: Vec<(usize, Arc<Fitted>)> = Vec::new();
        std::thread::scope(|s| -> Result<(), String> {
            let run = |tx| crate::fit::fit_each(misses.len(), &next, &cut, &fit_o, &late, &memo, &|i, s| done(&tx, i, s));
            let on_pool = updates.is_some();
            std::thread::Builder::new()
                .name("ink-fit".into())
                .spawn_scoped(s, move || if on_pool { background().install(|| run(tx)) } else { run(tx) })
                .map_err(|e| format!("a thread to fit on: {e}"))?;
            let mut fresh: Vec<(usize, Arc<Fitted>)> = Vec::new();
            let (mut wait, mut since) = (FIRST_UPDATE, Instant::now());
            // (Patches are cheap: an app is given one for every so many bodies too.)
            let many = if matches!(updates, Some(Updates::Patches(..))) { misses.len().div_ceil(8).max(32) } else { usize::MAX };
            loop {
                let got = match &updates {
                    Some(_) => rx.recv_timeout((since + wait).saturating_duration_since(Instant::now())),
                    None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
                };
                let ended = matches!(got, Err(mpsc::RecvTimeoutError::Disconnected));
                if let Ok((i, f)) = got {
                    waiting.remove(&i);
                    // (A body with refused boxes brings formulas a scene on its way has no shaders for:
                    // 19 of them took 19 s to make, with the fits running. It is shown with the last.)
                    if f.refused > 0 && updates.is_some() {
                        held.push((i, f));
                        continue;
                    }
                    for &k in &misses[i].1 {
                        (fitted[k], fit_keys[k], rough[k]) = (Some(f.clone()), Some(misses[i].0), false);
                    }
                    fresh.push((i, f));
                    if fresh.len() < many || waiting.is_empty() {
                        continue;
                    }
                }
                // The last is the caller's to show, but not where it waits on shaders.
                if ended && (held.is_empty() || !matches!(updates, Some(Updates::Models(_)))) {
                    return Ok(());
                }
                let began = Instant::now();
                if !fresh.is_empty() && !cx.stopped() {
                    let sent = match updates.as_mut().unwrap() {
                        Updates::Patches(layout, publish) => {
                            let ready = fresh.drain(..).flat_map(|(i, f)| misses[i].1.iter().map(move |&k| (k, misses[i].0, f.clone())));
                            let ready: Vec<_> = ready.filter(|r| bodies[r.0].paint.is_empty()).collect();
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
                                fit_later: waiting.iter().chain(held.iter().map(|(i, _)| i)).map(|&i| misses[i].1.len()).sum(),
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
                    wait = (wait + wait / 2).max(UPDATE_SHARE * began.elapsed());
                }
                if ended {
                    return Ok(());
                }
                since = Instant::now();
            }
        })?;
        for (i, f) in held {
            for &k in &misses[i].1 {
                (fitted[k], fit_keys[k], rough[k]) = (Some(f.clone()), Some(misses[i].0), false);
            }
        }
        cx.phase.mark("fit stream");
        // Those left: what the budget did not reach.
        let waiting: Vec<usize> = waiting.into_iter().collect();
        let n: usize = waiting.iter().map(|&i| misses[i].1.len()).sum();
        cx.check()?;
        if is_preview {
            for &k in waiting.iter().flat_map(|&i| &misses[i].1) {
                let (f, key) = proxy_fitted(&bodies[k]);
                (fitted[k], fit_keys[k]) = (Some(f), Some(key));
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
