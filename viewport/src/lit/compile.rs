use super::looks::Tables;
use super::pre;
use crate::frame;
use crate::scene::Scene;
use crate::shapes::{self, Cross};

pub(super) const PROOF_OVER_BUDGET: &str = "using the sampling march because proving exceeds the native shader budget";
pub(super) const SCENE_B: [u32; 8] = [0, 1, 2, 4, 5, 7, 20, 21];
/// What `ground_cast` reads: the scene's walk (no pixels; `left` unused, as it is unbounded, but
/// named by the pool's code), the map it writes, where it lies, and what it keeps of the bodies that
/// never move.
pub(super) const GROUND_CAST_B: [u32; 12] = [0, 1, 2, 4, 5, 7, 20, 31, 33, 34, 40, 42];

pub(super) struct LazyPass {
    cell: std::cell::OnceCell<Box<Pass>>,
    entry: &'static str,
    text: String,
    bindings: Vec<u32>,
    kept: bool,
    /// Its pipeline, where another thread makes it (`later`): none asked to, or not there yet.
    later: std::cell::OnceCell<std::sync::Arc<std::sync::OnceLock<wgpu::ComputePipeline>>>,
}

impl LazyPass {
    pub(super) fn new(entry: &'static str, text: String, bindings: Vec<u32>, kept: bool) -> LazyPass {
        LazyPass { cell: std::cell::OnceCell::new(), entry, text, bindings, kept, later: std::cell::OnceCell::new() }
    }

    pub(super) fn get(&self) -> Option<&Pass> {
        self.cell.get().map(Box::as_ref)
    }

    pub(super) fn get_or_init(&self, device: &wgpu::Device, checked: bool, bind: impl FnOnce(&Pass)) -> &Pass {
        self.cell.get_or_init(|| {
            let made = self.later.get().and_then(|l| l.get()).cloned();
            let pipeline = made.unwrap_or_else(|| frame::pipeline(device, self.entry, &self.text, checked, None, self.kept));
            let p = Pass { pipeline, bindings: self.bindings.clone(), group: Default::default(), listed: None };
            bind(&p);
            Box::new(p)
        })
    }

    /// What makes its pipeline, for another thread to run. Till it has, the pass is `awaited`.
    pub(super) fn later(&self, device: &wgpu::Device, checked: bool) -> impl FnOnce() + Send + 'static {
        let made = self.later.get_or_init(Default::default).clone();
        let (device, entry, text, kept) = (device.clone(), self.entry, self.text.clone(), self.kept);
        move || {
            // (One the driver refuses is never there: what stands in for it goes on doing so.)
            let pipeline = crate::readback::gpu_errors(&device, || Ok(frame::pipeline(&device, entry, &text, checked, None, kept)));
            if let Ok(p) = pipeline {
                let _ = made.set(p);
            }
        }
    }

    /// Taken from the pipelines kept, where it was made before (for the model as it was, say): true where it need not be asked for.
    pub(super) fn there(&self, device: &wgpu::Device, checked: bool) -> bool {
        self.asked() || (self.kept && frame::kept_pipeline(device, self.entry, &self.text, checked).is_some_and(|p| self.later.get_or_init(Default::default).set(p).is_ok()))
    }

    /// Made, or asked of another thread.
    fn asked(&self) -> bool {
        self.cell.get().is_some() || self.later.get().is_some()
    }

    pub(super) fn made(&self) -> bool {
        self.asked() && !self.awaited()
    }

    /// Asked of another thread, and on its way (not where that was stopped first).
    pub(super) fn awaited(&self) -> bool {
        self.cell.get().is_none() && self.later.get().is_some_and(|l| l.get().is_none() && std::sync::Arc::strong_count(l) > 1)
    }
}

pub(super) struct Pass {
    pub(super) pipeline: wgpu::ComputePipeline,
    pub(super) bindings: Vec<u32>,
    /// (In a cell: the eye's are bound again where a picture's size makes its boxes' room again, `Passes::set`.)
    pub(super) group: std::cell::RefCell<Option<wgpu::BindGroup>>,
    /// A resting clear-walls pass compiles `sheets_tiled` eagerly and defers the listed-pixel
    /// retry entry (`sheets`) until a retry round actually dispatches `Set::Listed`.
    pub(super) listed: Option<LazyPass>,
}

pub(crate) struct Slot<T>(std::sync::Mutex<Option<T>>);

impl<T> Slot<T> {
    pub(crate) fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    pub(crate) fn set(&self, v: T) {
        *self.0.lock().unwrap() = Some(v);
    }

    pub(crate) fn take(self) -> T {
        self.0.into_inner().unwrap().expect("parallel compile job ran")
    }
}

type Job<'a> = Box<dyn FnOnce() + Send + 'a>;

/// Runs independent shader compilations concurrently across up to 8 threads while forwarding
/// the caller's thread-local `frame::Keeper` + `PipelineCache` to every worker. Where the device
/// `frame::compiles_in_turn`, the caller's thread compiles them all.
pub(crate) struct Parallel<'a> {
    jobs: Vec<Job<'a>>,
}

impl<'a> Parallel<'a> {
    pub(crate) fn new() -> Self {
        Self { jobs: Vec::new() }
    }

    pub(crate) fn push(&mut self, job: impl FnOnce() + Send + 'a) {
        self.jobs.push(Box::new(job));
    }

    pub(crate) fn run(self, device: &wgpu::Device) -> Result<(), String> {
        let n = self.jobs.len();
        let threads = if frame::compiles_in_turn(device) { 1 } else { std::thread::available_parallelism().map_or(1, |k| k.get()).min(n).min(8) };
        if threads <= 1 {
            return crate::readback::gpu_errors(device, || {
                self.jobs.into_iter().for_each(|f| f());
                Ok(())
            });
        }
        let keeping = frame::keeping_here();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let jobs: Vec<std::sync::Mutex<Option<Job<'a>>>> = self.jobs.into_iter().map(|f| std::sync::Mutex::new(Some(f))).collect();
        // `wgpu::Device::push_error_scope` is thread-local, so each worker captures GPU validation,
        // internal, and OOM errors in its own scopes (preventing uncaptured-error panics on lost
        // shared devices) and reports the first error back to the caller.
        let first_err = std::sync::Mutex::new(None::<String>);
        std::thread::scope(|s| {
            for _ in 0..threads {
                let keeping = keeping.clone();
                let next = &next;
                let jobs = &jobs;
                let first_err = &first_err;
                s.spawn(move || {
                    let _within = keeping.enter();
                    let res = crate::readback::gpu_errors(device, || {
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if i >= jobs.len() {
                                break;
                            }
                            if let Some(f) = jobs[i].lock().unwrap().take() {
                                f();
                            }
                        }
                        Ok(())
                    });
                    if let Err(err) = res {
                        let mut slot = first_err.lock().unwrap_or_else(|e| e.into_inner());
                        if slot.is_none() {
                            *slot = Some(err);
                        }
                    }
                });
            }
        });
        match first_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

pub(super) struct Formula {
    pub(super) again: [Pass; 2],
    pub(super) plan: [Pass; 8],
    pub(super) marches: Vec<Marches>,
    pub(super) normals: Vec<Pass>,
    pub(super) rounds: u32,
    pub(super) texts: std::sync::Arc<Texts>,
}

pub(super) struct Texts {
    pub(super) moving: std::sync::Arc<shapes::Moving>,
    pub(super) interp: bool,
    pub(super) text: crate::interp::Text,
    /// The formulas the interpreter runs beside the native groups
    /// (`Moving::interpreted`), and its text for them.
    pub(super) hybrid: Option<(Vec<u32>, crate::interp::Text)>,
    pub(super) ranged: std::sync::OnceLock<Result<Vec<String>, String>>,
    pub(super) quick: std::sync::OnceLock<Result<Vec<String>, String>>,
}

impl Texts {
    pub(super) fn new(s: &Scene, interp: bool) -> Option<Texts> {
        let moving = s.moving.clone()?;
        let hybrid = interp.then(|| moving.interpreted()).filter(|ids| !ids.is_empty()).map(|ids| {
            let text = crate::interp::Text::of_ids(&s.meta, &ids).with_spill_buf();
            (ids, text)
        });
        Some(Texts { moving, interp, text: s.interp_text.with_spill_buf(), hybrid, ranged: Default::default(), quick: Default::default() })
    }

    fn made(&self, budget: usize, most: usize, held: shapes::Held) -> Result<Vec<String>, String> {
        let m = &self.moving;
        let emit = match held {
            shapes::Held::Ranged => shapes::Moving::wgsl_group,
            shapes::Held::Native | shapes::Held::Sampled => shapes::Moving::wgsl_sampled,
        };
        Ok(m.groups(budget, most, held)?.iter().map(|g| emit(m, g)).collect())
    }

    fn ranged(&self) -> Result<&Vec<String>, String> {
        self.ranged.get_or_init(|| self.made(shapes::GROUP_STEPS, shapes::SHADER_STEPS, shapes::Held::Ranged)).as_ref().map_err(|e| e.clone())
    }

    /// The sampling march's shaders: with an interpreter, the native groups
    /// and the interpreter for the formulas they leave (`hybrid`); without,
    /// every formula a box names in groups.
    pub(super) fn quick(&self) -> Result<&Vec<String>, String> {
        let budget = shapes::QUICK_GROUP_STEPS.max(shapes::GROUP_STEPS);
        self.quick
            .get_or_init(|| {
                if !self.interp {
                    return self.made(budget, shapes::SHADER_STEPS, shapes::Held::Sampled);
                }
                let mut texts = self.made(budget, shapes::SHADER_STEPS, shapes::Held::Native)?;
                if let Some((ids, t)) = &self.hybrid {
                    // SPIR-V OpSwitch has a 16-bit word count (3 + 2 per id). A partial refit
                    // of a 1,155-body robot left 45,469 interpreted ids. Only boxed ids reach the march
                    // and normals, so excluding the bounded native groups gives the same set.
                    texts.push(if ids.len() <= shapes::SPEED_UP_FORMULAS {
                        crate::interp::wgsl_mine(*t, ids)
                    } else {
                        let native = self.moving.groups(budget, shapes::SHADER_STEPS, shapes::Held::Native)?.into_iter().flat_map(|g| g.mine).collect::<Vec<_>>();
                        crate::interp::wgsl_membership(*t, &native, false)
                    });
                }
                Ok(texts)
            })
            .as_ref()
            .map_err(|e| e.clone())
    }

    pub(super) fn of(&self, c: Cross, interp: Option<&String>) -> Result<Vec<String>, String> {
        match interp {
            Some(t) if !ranged(c) => Ok(vec![t.clone()]),
            _ if ranged(c) => self.ranged().cloned(),
            _ => self.quick().cloned(),
        }
    }

    /// Each shader's formulas, the shaders as `of` gives them (`Group::mine`; the hybrid
    /// interpreter's, its own): none where one shader (the interpreter) marches every one.
    fn mines(&self, c: Cross, interp: Option<&String>) -> Result<Vec<Vec<u32>>, String> {
        let mine = |gs: Vec<shapes::Group>| gs.into_iter().map(|g| g.mine).collect::<Vec<_>>();
        let m = &self.moving;
        if ranged(c) {
            return Ok(mine(m.groups(shapes::GROUP_STEPS, shapes::SHADER_STEPS, shapes::Held::Ranged)?));
        }
        if interp.is_some() {
            return Ok(Vec::new());
        }
        let budget = shapes::QUICK_GROUP_STEPS.max(shapes::GROUP_STEPS);
        if !self.interp {
            return Ok(mine(m.groups(budget, shapes::SHADER_STEPS, shapes::Held::Sampled)?));
        }
        let mut out = mine(m.groups(budget, shapes::SHADER_STEPS, shapes::Held::Native)?);
        out.extend(self.hybrid.as_ref().map(|(ids, _)| ids.clone()));
        Ok(out)
    }

    /// The group map binning stage `k`'s boxes by its shaders' groups (`Marches::bin`), where it is.
    pub(super) fn bins(&self, (c, k): (Cross, u32), interp: Option<&String>) -> Option<String> {
        (k == 0 && formula_bin()).then(|| self.mines(c, interp).ok().and_then(|m| shapes::formula_group_wgsl(&m))).flatten()
    }

    pub(super) fn count(&self, c: Cross) -> usize {
        if self.interp && !ranged(c) {
            return 1;
        }
        let (budget, held) = if ranged(c) { (shapes::GROUP_STEPS, shapes::Held::Ranged) } else { (shapes::QUICK_GROUP_STEPS.max(shapes::GROUP_STEPS), shapes::Held::Sampled) };
        self.moving.groups(budget, shapes::SHADER_STEPS, held).map_or(0, |g| g.len())
    }
}

/// A stage of the formula march: its shaders, and where it marches each group's boxes alone
/// (a stage-0 march of 2..=32 groups' shaders), the passes binning them by group (`fbin_count`,
/// `fbin_scatter`; each shader its group's, lit/formula_march.wgsl `F_GROUP`).
pub(super) struct Marches {
    pub(super) stage: (Cross, u32),
    pub(super) passes: Vec<Pass>,
    pub(super) bin: Option<[Pass; 2]>,
}

/// The clear walls' formulas: their text, its march, and whether it marches a clear body's boxes
/// (else it is a clear part's paint alone: `frame::lit_sheets`).
pub(super) type SheetText<'a> = (&'a str, Cross, bool);

pub(super) struct Sheets {
    pub(super) boxes: bool,
    interp: Option<&'static String>,
    texts: std::sync::Arc<Texts>,
    painted: Vec<usize>,
    pub(super) compiled: std::sync::OnceLock<String>,
    lean: std::sync::OnceLock<String>,
}

impl Sheets {
    pub(super) fn of_model(s: &Scene, tables: &Tables, formula_boxes: bool, interp: Option<&'static String>, texts: std::sync::Arc<Texts>) -> Option<Sheets> {
        let m = &texts.moving;
        let clear = |k: usize| s.inst_body.iter().enumerate().any(|(i, &b)| b == m.parts[k].body && tables.irec[i][0] & 1 == 1);
        let painted: Vec<usize> = (0..m.parts.len()).filter(|&k| m.parts[k].paint.is_some() && clear(k)).collect();
        if !formula_boxes && painted.is_empty() {
            return None;
        }
        Some(Sheets { boxes: formula_boxes, interp, texts, painted, compiled: Default::default(), lean: Default::default() })
    }

    /// The interpreter runs its formulas: no text is written for this model alone.
    pub(super) fn interpreted(&self) -> bool {
        self.interp.is_some()
    }

    /// Some clear part is painted.
    pub(super) fn paints(&self) -> bool {
        !self.painted.is_empty()
    }

    pub(super) fn compiled(&self) -> &str {
        self.compiled.get_or_init(|| {
            let m = &self.texts.moving;
            let ids = if self.boxes { m.ids() } else { vec![] };
            m.wgsl_clear(&shapes::Group { code: ids.clone(), mine: ids }, &self.painted)
        })
    }

    pub(super) fn of(&self, c: Cross) -> (&str, Cross) {
        match self.interp {
            Some(_) if !self.boxes => self.lean().expect("a clear part painted"),
            Some(t) if c == Cross::Sampling => (t.as_str(), Cross::Sampling),
            _ => (self.compiled(), if self.boxes { c } else { Cross::Sampling }),
        }
    }

    /// `of`, for a pass: it marches the model's boxes, where it has any.
    pub(super) fn marching(&self, c: Cross) -> SheetText<'_> {
        let (text, c) = self.of(c);
        (text, c, self.boxes)
    }

    /// `lean`, for a pass: it marches nothing.
    pub(super) fn painting(&self) -> Option<SheetText<'_>> {
        self.lean().map(|(text, c)| (text, c, false))
    }

    /// The clear parts' paint alone (none painted: None): the interpreter's text for paint
    /// (`Text::paint`, wide only where a paint is), or the painted parts' code.
    fn lean(&self) -> Option<(&str, Cross)> {
        if self.painted.is_empty() {
            return None;
        }
        Some(match self.interp {
            Some(_) => (crate::interp::wgsl(self.texts.text.paint()).as_str(), Cross::Sampling),
            None if !self.boxes => (self.compiled(), Cross::Sampling),
            None => {
                let m = &self.texts.moving;
                (self.lean.get_or_init(|| m.wgsl_clear(&shapes::Group::default(), &self.painted)).as_str(), Cross::Sampling)
            }
        })
    }

    pub(super) fn same(&self, a: Cross, b: Cross) -> bool {
        !self.boxes || a == b
    }
}

pub(super) struct Walk {
    pub(super) eye: Pass,
    pub(super) sheets: std::cell::OnceCell<Pass>,
    pub(super) lamp: Pass,
    pub(super) moving_eye: LazyPass,
}

impl Walk {
    pub(super) fn eager_passes(&self) -> impl Iterator<Item = &Pass> {
        [&self.eye, &self.lamp].into_iter().chain(self.sheets.get()).chain(self.moving_eye.get())
    }
}

pub fn interp_only() -> bool {
    std::env::var("WFH_INTERP_ONLY").is_ok_and(|v| v == "1")
}

pub fn formula_pass() -> bool {
    std::env::var("WFH_FORMULA_PASS").map_or(true, |v| v != "0")
}

pub(super) fn formula_pool() -> u64 {
    std::env::var("WFH_FORMULA_POOL").ok().and_then(|v| v.parse().ok()).unwrap_or(1 << 21).min((1 << 22) - 1)
}

pub(super) fn formula_rounds() -> u32 {
    std::env::var("WFH_FORMULA_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(8).max(1)
}

pub(super) fn prep_threads() -> usize {
    let half = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1));
    std::env::var("WFH_PREP_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(super::PREP_THREADS.min(half)).max(1)
}

pub(super) fn geo_bindings(bindings: Vec<u32>, geo_hi: bool) -> Vec<u32> {
    if geo_hi { bindings } else { bindings.into_iter().filter(|&b| b != 5).collect() }
}

/// Whether a stage-0 march of several groups' shaders marches each group's boxes alone
/// (`Marches::bin`; WFH_FORMULA_BIN=0: every shader offered every box, to weigh the two).
pub(super) fn formula_bin() -> bool {
    std::env::var("WFH_FORMULA_BIN").map_or(true, |v| v != "0")
}

pub(super) fn with_spill_binding(mut bindings: Vec<u32>, text: &str) -> Vec<u32> {
    if text.lines().any(|l| l.trim_start().starts_with("@group(0) @binding(51)")) {
        bindings.push(51);
    }
    bindings
}

pub(super) fn formula_march(device: &wgpu::Device, checked: bool, build: frame::Build, changing: &str, (march, stage): (Cross, u32), group: Option<u32>, kept: bool) -> Pass {
    let text = frame::lit_formula_march_group(build, changing, march, stage, group);
    let b = with_spill_binding(geo_bindings(vec![0, 2, 4, 5, 7, 20, 40, 41, 42, 49, 50, 52], build.geo_hi), &text);
    pipeline_pass_as(device, checked, "fmarch", text, b, kept)
}

/// The passes binning a stage-0 march's boxes by group (`groups`: `Texts::bins`).
pub(super) fn formula_bins(device: &wgpu::Device, checked: bool, build: frame::Build, groups: &str) -> [Pass; 2] {
    let text = frame::lit_formula_bin_with(build, groups);
    let bindings = geo_bindings(vec![4, 5, 7, 49, 50, 52], build.geo_hi);
    let mut made = frame::pipelines(device, &["fbin_count", "fbin_scatter"], &text, checked, None, true).into_iter().map(|pipeline| Pass {
        pipeline,
        bindings: bindings.clone(),
        group: Default::default(),
        listed: None,
    });
    [made.next().expect("fbin_count"), made.next().expect("fbin_scatter")]
}

/// Stage `st`'s march: its shaders (`texts`), each its group's where its boxes are binned by group.
pub(super) fn formula_marches(device: &wgpu::Device, checked: bool, build: frame::Build, texts: &[String], st: (Cross, u32), bins: Option<&String>, kept: bool) -> Marches {
    let passes = texts.iter().enumerate().map(|(g, t)| formula_march(device, checked, build, t, st, bins.map(|_| g as u32), kept)).collect();
    Marches { stage: st, passes, bin: bins.map(|b| formula_bins(device, checked, build, b)) }
}

pub(super) fn formula_normal(device: &wgpu::Device, checked: bool, build: frame::Build, changing: &str, kept: bool) -> Pass {
    // Normals only read slopes. A native sampling group has no interval functions.
    let text = frame::lit_formula_march_with(build, changing, Cross::Sampling, 0);
    let b = with_spill_binding(geo_bindings(vec![0u32, 2, 4, 5, 7, 20, 21, 40, 41, 49, 50, 52], build.geo_hi), &text);
    pipeline_pass_as(device, checked, "fnormal", text, b, kept)
}

pub fn formula_texts(s: &crate::scene::Scene) -> Result<(Vec<String>, Vec<String>, String), String> {
    let Some(m) = &s.moving else {
        return Ok((vec![], vec![], String::new()));
    };
    let t = Texts::new(s, false).unwrap();
    Ok((t.ranged()?.clone(), t.quick()?.clone(), m.wgsl_group(&shapes::Group::default())))
}

pub(super) fn formula_settle(device: &wgpu::Device, checked: bool, build: frame::Build, changing: &str, kept: bool) -> Pass {
    let text = frame::lit_formula_march_with(build, changing, if kept { Cross::Sampling } else { Cross::Quick }, 0);
    let b = geo_bindings(vec![0u32, 1, 4, 5, 7, 20, 21, 40, 41, 42, 49, 50, 52], build.geo_hi);
    pipeline_pass_as(device, checked, "fsettle", text, b, kept)
}

pub fn interpreted() -> bool {
    std::env::var("WFH_INTERP").map_or(true, |v| v != "0")
}

pub(super) fn pipeline_pass(device: &wgpu::Device, checked: bool, entry: &str, text: String, bindings: Vec<u32>) -> Pass {
    pipeline_pass_as(device, checked, entry, text, bindings, true)
}

pub(super) fn pipeline_pass_as(device: &wgpu::Device, checked: bool, entry: &str, text: String, bindings: Vec<u32>, kept: bool) -> Pass {
    Pass { pipeline: frame::pipeline(device, entry, &text, checked, None, kept), bindings, group: Default::default(), listed: None }
}

pub(super) fn ranged(c: Cross) -> bool {
    c != Cross::Sampling
}

pub(super) fn formula_stages(m: shapes::March) -> Vec<(Cross, u32)> {
    match m {
        shapes::March::Proving => vec![(Cross::Quick, 0), (Cross::Proof, 1)],
        shapes::March::Sampling => vec![(Cross::Sampling, 0)],
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn make_pass(device: &wgpu::Device, checked: bool, build: frame::Build, entry: &str, own: &str, bindings: Vec<u32>, changing: Option<&str>, march: Cross) -> Pass {
    let kept = changing.is_none_or(crate::interp::is_wgsl);
    let text = match entry {
        "shade" => frame::lit_pixels(build, own, changing, march),
        _ => frame::lit_changing_with(build, own, changing, march),
    };
    pipeline_pass_as(device, checked, entry, text, geo_bindings(bindings, build.geo_hi), kept)
}

/// The clear walls' text (`moving`: in singles) and whether its pipelines are kept.
fn sheets_text(build: frame::Build, moving: bool, text: Option<SheetText>) -> (String, bool) {
    let changing = text.map(|t| t.0);
    let kept = changing.is_none_or(crate::interp::is_wgsl);
    (frame::lit_sheets(build, moving, changing, text.map_or(Cross::Proof, |t| t.1), text.is_some_and(|t| t.2), frame::SheetsOf::Every), kept)
}

/// The bindings of a clear walls' entry of `text` that reads `more` past the scene's.
fn sheets_bindings(build: frame::Build, text: &str, more: &[u32]) -> Vec<u32> {
    with_spill_binding(geo_bindings([&SCENE_B[..], more].concat(), build.geo_hi), text)
}

/// The resting clear walls' pass: compiles `sheets_tiled` eagerly (used on every `Set::Rows` frame)
/// and defers the listed-pixel retry entry (`sheets`) until a retry round needs it.
pub(super) fn sheets_pass(device: &wgpu::Device, checked: bool, build: frame::Build, text: Option<SheetText>) -> Pass {
    let (text, kept) = sheets_text(build, false, text);
    let (bindings, listed_b) = (sheets_bindings(build, &text, &[25, 40, 42]), sheets_bindings(build, &text, &[25, 40, 41, 42]));
    let listed = Some(LazyPass::new("sheets", text.clone(), listed_b, kept));
    Pass { pipeline: frame::pipeline(device, "sheets_tiled", &text, checked, None, kept), bindings, group: Default::default(), listed }
}

/// The passes of lit/veil_fill.wgsl.
pub(super) fn fill_lazy() -> [LazyPass; 4] {
    [("plan_coarse", vec![40, 42, 54]), ("plan_fill", vec![42, 54]), ("gather", vec![0, 21, 25, 40, 42]), ("fill", vec![0, 21, 25, 40, 42])]
        .map(|(entry, bindings)| LazyPass::new(entry, frame::VEIL_FILL.into(), bindings, true))
}

/// Lazy descriptor for a moving clear-walls pass (`sheets_tiled` in `FAST_F32`).
pub(super) fn sheets_fast_lazy(build: frame::Build, text: Option<SheetText>) -> LazyPass {
    let (text, kept) = sheets_text(build, true, text);
    let bindings = sheets_bindings(build, &text, &[25, 40, 42]);
    LazyPass::new("sheets_tiled", text, bindings, kept)
}

/// The clear walls where one is drawn from formulas, in two: every tile as fitted, then the pixels those left, marched. One
/// pass that marched all of them ran each pixel of each ghost face by face with the interpreter's registers.
pub(super) struct SplitSheets {
    /// At rest, and moving.
    pub(super) tiles: [LazyPass; 2],
    pub(super) left: [LazyPass; 2],
    /// `tiles` at rest, of a later round's listed pixels.
    pub(super) listed: LazyPass,
    /// Before `tiles`, and before `left`.
    pub(super) plan: [LazyPass; 2],
}

impl SplitSheets {
    pub(super) fn new(build: frame::Build, (text, march, _): SheetText) -> SplitSheets {
        let kept = crate::interp::is_wgsl(text);
        let fitted = |entry, moving, more: &[u32]| {
            let text = frame::lit_sheets(build, moving, None, march, false, frame::SheetsOf::Fitted);
            let bindings = sheets_bindings(build, &text, more);
            LazyPass::new(entry, text, bindings, true)
        };
        let left = |moving| {
            let text = frame::lit_sheets(build, moving, Some(text), march, true, frame::SheetsOf::Left);
            let bindings = sheets_bindings(build, &text, &[25, 40, 42]);
            LazyPass::new("sheets_left", text, bindings, kept)
        };
        SplitSheets {
            tiles: [false, true].map(|moving| fitted("sheets_tiled", moving, &[25, 40, 42])),
            left: [left(false), left(true)],
            listed: fitted("sheets", false, &[25, 40, 41, 42]),
            plan: ["plan_tiles", "plan_paint"].map(|entry| LazyPass::new(entry, frame::PLAN_SHEETS.into(), vec![42, 54], true)),
        }
    }

    /// What draws a ghost's film: made for a model with nothing clear drawn from formulas yet.
    pub(super) fn first(&self) -> impl Iterator<Item = &LazyPass> {
        [&self.tiles[0], &self.listed].into_iter().chain(&self.plan)
    }

    /// What pictures at rest and moving want, a resting one's first. The march's take a driver new to them seconds, and are
    /// made once there is something to march.
    pub(super) fn all(&self, marches: bool) -> impl Iterator<Item = &LazyPass> {
        let left = |k: usize| marches.then_some(&self.left[k]);
        self.first().chain(left(0)).chain([&self.tiles[1]]).chain(left(1))
    }

    /// A moving picture's own were asked for, and are not on their way: one nobody asked for would hold it.
    pub(super) fn moving_ready(&self, marches: bool) -> bool {
        let left = marches.then_some(&self.left[1]);
        [&self.tiles[1]].into_iter().chain(left).all(LazyPass::made)
    }
}

/// Lazy descriptor for a moving-eye pass (`MOVING_EYE`, `FAST_F32`).
pub(super) fn moving_eye_lazy(build: frame::Build, changing: Option<&str>, march: Cross, parked: bool) -> LazyPass {
    let eye_b = [&SCENE_B[..], &pre::EYE_BINDINGS[..], &[40, 41, 42]].concat();
    let b = build.moving();
    if parked {
        let bindings = geo_bindings([eye_b, vec![49, 50, 52]].concat(), b.geo_hi);
        LazyPass::new("eye", frame::lit_parked_with(b, &frame::eye_text()), bindings, true)
    } else {
        let kept = changing.is_none_or(crate::interp::is_wgsl);
        let text = frame::lit_changing_with(b, &frame::eye_text(), changing, march);
        LazyPass::new("eye", text, geo_bindings(eye_b, b.geo_hi), kept)
    }
}

/// Whether the clear walls drawn (clear bodies and ghosts, `irec`) want the walk's own pass,
/// which marches formulas: some body among them is drawn from them.
pub(super) fn sheet_formulas(from_formulas: &[bool], irec: &[[u32; 4]]) -> bool {
    irec.iter().zip(from_formulas).any(|(r, &f)| f && r[0] & (1 | crate::viewer::draw::GHOSTED) != 0)
}

pub(super) fn lamp_text() -> String {
    match std::env::var("WFH_LAMP_SEAM").as_deref() {
        Ok("1") => include_str!("lamp.wgsl").replace("seam = false;", "seam = true;"),
        Ok("0") => include_str!("lamp.wgsl").replace("seam = true;", "seam = false;"),
        _ => include_str!("lamp.wgsl").to_string(),
    }
}

/// The eye's, the clear walls', the lamp's, and a lazy moving-eye pass (`MOVING_EYE`, `FAST_F32`).
#[allow(clippy::too_many_arguments)]
pub(super) fn walk_passes(
    device: &wgpu::Device,
    checked: bool,
    build: frame::Build,
    changing: Option<&str>,
    march: Cross,
    parked: bool,
    sheets: Option<SheetText>,
    defer_sheets: bool,
) -> Walk {
    let sheets_cell = std::cell::OnceCell::new();
    if !defer_sheets {
        let _ = sheets_cell.set(sheets_pass(device, checked, build, sheets.or(changing.filter(|_| !parked).map(|c| (c, march, true)))));
    }
    Walk {
        eye: walk_pass(device, checked, build, "eye", &frame::eye_text(), changing, march, parked),
        sheets: sheets_cell,
        lamp: walk_pass(device, checked, build, "lamp", &lamp_text(), changing, march, parked),
        moving_eye: moving_eye_lazy(build, changing, march, parked),
    }
}

/// The eye's or the lamp's pass of a walk (`entry`: "eye" also reads the guesses, `pre::EYE_BINDINGS`).
#[allow(clippy::too_many_arguments)]
pub(super) fn walk_pass(device: &wgpu::Device, checked: bool, build: frame::Build, entry: &str, own: &str, changing: Option<&str>, march: Cross, parked: bool) -> Pass {
    let seeds: &[u32] = if entry == "eye" { &pre::EYE_BINDINGS } else { &[] };
    let bindings = [&SCENE_B[..], seeds, &[40, 41, 42]].concat();
    if parked {
        let b = geo_bindings([bindings, vec![49, 50, 52]].concat(), build.geo_hi);
        return pipeline_pass(device, checked, entry, frame::lit_parked_with(build, own), b);
    }
    make_pass(device, checked, build, entry, own, bindings, changing, march)
}
