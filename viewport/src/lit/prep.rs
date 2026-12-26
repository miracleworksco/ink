use super::compile::{
    LazyPass, Marches, PROOF_OVER_BUDGET, Pass, formula_bins, formula_march, formula_normal, formula_stages, interp_only, prep_threads, ranged, sheets_pass, walk_passes,
};
use super::{Passes, Prepared};
use crate::frame;
use crate::shapes::{self, Cross};

#[derive(Debug, PartialEq)]
pub(super) enum Received<T> {
    Got(T),
    NotYet,
    Gone,
}

pub(super) trait Inbox<T> {
    fn look(&self) -> Result<T, std::sync::mpsc::TryRecvError>;
    fn wait(&self) -> Result<T, std::sync::mpsc::RecvError>;
}
impl<T> Inbox<T> for std::sync::mpsc::Receiver<T> {
    fn look(&self) -> Result<T, std::sync::mpsc::TryRecvError> {
        self.try_recv()
    }
    fn wait(&self) -> Result<T, std::sync::mpsc::RecvError> {
        self.recv()
    }
}

pub(super) fn receive<T>(rx: &impl Inbox<T>, wait: bool) -> Received<T> {
    use std::sync::mpsc::TryRecvError;
    if wait {
        return rx.wait().map_or(Received::Gone, Received::Got);
    }
    match rx.look() {
        Ok(g) => Received::Got(g),
        Err(TryRecvError::Empty) => Received::NotYet,
        Err(TryRecvError::Disconnected) => Received::Gone,
    }
}

type Prepped = (Vec<Marches>, Vec<(Cross, Pass)>);

pub(super) struct Prep {
    march: shapes::March,
    made: std::sync::Arc<std::sync::atomic::AtomicU32>,
    total: u32,
    rx: std::sync::mpsc::Receiver<Prepped>,
    began: std::time::Instant,
}

pub(super) struct Speed {
    rx: std::sync::mpsc::Receiver<(Marches, Vec<Pass>)>,
    began: std::time::Instant,
}

/// Joined on drop: a thread left inside the driver's `create_compute_pipeline` as the device went away crashed the program (RTX 3080).
#[derive(Default)]
pub(crate) struct Workers {
    pub(super) stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(super) handles: Vec<std::thread::JoinHandle<()>>,
}

impl Workers {
    pub(super) fn spawn(&mut self, name: &str, work: impl FnOnce(&std::sync::atomic::AtomicBool) + Send + 'static) {
        let stop = self.stop.clone();
        let h = std::thread::Builder::new().name(name.into()).spawn(move || work(&stop)).expect("a thread to make shaders on");
        self.handles.push(h);
    }

    pub(super) fn reap(&mut self) {
        let (done, live): (Vec<_>, Vec<_>) = std::mem::take(&mut self.handles).into_iter().partition(|h| h.is_finished());
        self.handles = live;
        for h in done {
            let _ = h.join();
        }
    }

    pub(super) fn halt(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

impl Drop for Workers {
    fn drop(&mut self) {
        self.halt();
    }
}

static COMPILING: (std::sync::Mutex<usize>, std::sync::Condvar) = (std::sync::Mutex::new(0), std::sync::Condvar::new());

pub(super) struct Compiling;

/// A background worker's turn at the device, held while it makes one shader where the device
/// `frame::compiles_in_turn`: whoever else waits for the driver's lock waits for one shader.
fn turn(in_turn: bool) -> Option<std::sync::MutexGuard<'static, ()>> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    in_turn.then(|| TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

pub(super) fn compiling(stop: &std::sync::atomic::AtomicBool) -> Option<Compiling> {
    let (n, freed) = &COMPILING;
    let mut n = n.lock().unwrap();
    loop {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return None;
        }
        if *n < prep_threads() {
            *n += 1;
            return Some(Compiling);
        }
        n = freed.wait_timeout(n, std::time::Duration::from_millis(20)).unwrap().0;
    }
}

impl Drop for Compiling {
    fn drop(&mut self) {
        *COMPILING.0.lock().unwrap() -= 1;
        COMPILING.1.notify_one();
    }
}

impl Passes {
    /// A moving picture's own passes, made by `workers`: made as the first moving picture was drawn, they
    /// held it, and whatever the model was turned by, for as long as the driver took (1.3 s of a
    /// printer's, and again as each of its scenes came while it was fitted). Till they are there it is
    /// drawn by a resting one's (`moving_ready`).
    pub(crate) fn make_moving(&self, workers: &mut Workers) {
        workers.reap();
        let in_turn = frame::compiles_in_turn(&self.device);
        // (Any part may be made a ghost.)
        let split = self.split.iter().flat_map(|s| match self.split_now() {
            Some(_) => s.all(self.marches_left()).collect::<Vec<_>>(),
            None => s.first().collect(),
        });
        for pass in split.chain(self.moving_passes()).chain(self.for_ghosts()).filter(|p| !p.there(&self.device, self.checked)) {
            let (make, keeping) = (pass.later(&self.device, self.checked), frame::keeping_here());
            workers.spawn("moving shaders", move |stop| {
                let _within = keeping.enter();
                let _turn = turn(in_turn);
                if let Some(_place) = compiling(stop) {
                    make();
                }
            });
        }
    }

    /// (Not the clear walls' in two: `SplitSheets::moving_ready`.)
    fn moving_passes(&self) -> impl Iterator<Item = &LazyPass> {
        let sheets = self.sheets_fast.as_ref().filter(|_| !self.sheet_formulas.get() && self.clear);
        [&self.walk[0].1.moving_eye, &self.lamp_fast].into_iter().chain(sheets)
    }

    /// What a moving picture's ghosts want besides. (Not waited for by the rest: `fill_ready`, and till one with nothing clear has its
    /// own, a resting picture's draws them.)
    fn for_ghosts(&self) -> impl Iterator<Item = &LazyPass> {
        let sheets = self.sheets_fast.as_ref().filter(|_| !self.sheet_formulas.get() && !self.clear);
        self.fill.iter().chain(sheets).filter(|_| self.ghosts.get())
    }

    /// The clear walls are drawn in two, and the first may leave some pixels to the second.
    pub(super) fn marches_left(&self) -> bool {
        self.split_now().is_some() && (self.sheet_formulas.get() || self.sheet_texts.as_ref().is_some_and(|t| t.paints()))
    }

    /// A picture begun now would have a film for what is drawn from formulas, as what marches it at rest is on its way.
    pub(crate) fn films(&self) -> bool {
        self.marches_left() && self.split_now().is_some_and(|s| s.left[0].awaited())
    }

    /// The picture drawn last had a film where one begun now would not.
    pub(crate) fn film_over(&self) -> bool {
        self.film.get() && !self.films()
    }

    /// Whether the pictures from here on have it (`films`). True: they have not, and the last had: none of its samples is of use.
    pub(crate) fn settle_film(&self) -> bool {
        let films = self.films();
        self.film.replace(films) && !films
    }

    /// Waits till they would not.
    pub(crate) fn make_march(&self) {
        if let Some(s) = self.split_now().filter(|_| self.marches_left()) {
            self.ensure_lazy(&s.left[0]);
        }
    }

    pub(super) fn moving_ready(&self) -> bool {
        !self.moving_passes().any(LazyPass::awaited)
    }

    pub fn set_march(&mut self, device: &wgpu::Device, march: shapes::March) -> bool {
        if !self.has_formulas || self.prep_failed == Some(march) {
            return false;
        }
        if self.formula.is_some() {
            if self.made(march) {
                (self.march_now, self.wanted) = (march, None);
                return true;
            }
            self.wanted = Some(march);
            self.prepare(device, march);
            return false;
        }
        let mut made = false;
        for c in [march.first(), march.later()] {
            if !self.walk.iter().any(|(k, _)| *k == c) {
                let passes = walk_passes(device, self.checked, self.build, self.changing.as_deref(), c, false, None, false);
                self.walk.push((c, passes));
                made = true;
            }
        }
        self.march_now = march;
        if made {
            self.bind(device);
        }
        true
    }

    pub fn made(&self, march: shapes::March) -> bool {
        match &self.formula {
            Some(f) => formula_stages(march).iter().all(|st| f.marches.iter().any(|m| m.stage == *st)) && self.sheets_to_make(march).is_empty(),
            None => true,
        }
    }

    fn sheets_to_make(&self, march: shapes::March) -> Vec<Cross> {
        let Some(t) = &self.sheet_texts else {
            return vec![];
        };
        let at_first = self.walk[0].0;
        let mut out: Vec<Cross> =
            [march.first(), march.later()].into_iter().filter(|&c| !t.same(c, at_first) && !self.sheets.iter().any(|(k, _)| *k == c && t.same(c, *k))).collect();
        out.dedup();
        // (Those sampled are drawn in two: `split_now`.)
        out.retain(|&c| c != Cross::Sampling || self.split.is_none());
        out
    }

    pub(crate) fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    pub(crate) fn needs_preparation(&self, march: shapes::March) -> bool {
        self.formula.is_some() && self.prep_failed != Some(march) && self.prep.is_none() && !self.made(march)
    }

    fn preparation_failed(&mut self, march: shapes::March, reason: &str) {
        self.notes.push(reason.into());
        self.prep_failed = Some(march);
        if self.wanted == Some(march) {
            self.wanted = None;
        }
    }

    pub fn prepare(&mut self, device: &wgpu::Device, march: shapes::March) {
        if !self.needs_preparation(march) {
            return;
        }
        let f = self.formula.as_ref().unwrap();
        if march == shapes::March::Proving && !f.texts.moving.can_speed_up(shapes::Held::Ranged) {
            self.preparation_failed(march, PROOF_OVER_BUDGET);
            return;
        }
        let todo: Vec<(Cross, u32)> = formula_stages(march).into_iter().filter(|st| !f.marches.iter().any(|m| m.stage == *st)).collect();
        let texts = f.texts.clone();
        let sheets_todo = self.sheets_to_make(march);
        let sheet_texts = self.sheet_texts.clone();
        let total = todo.iter().map(|(c, _)| texts.count(*c) as u32).sum::<u32>() + sheets_todo.len() as u32;
        let made = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (tx, rx) = std::sync::mpsc::channel();
        let (device, checked, build) = (device.clone(), self.checked, self.build);
        let made_t = made.clone();
        let interp = texts.interp.then(|| crate::interp::wgsl(texts.text));
        let (threads, in_turn) = (prep_threads(), frame::compiles_in_turn(&device));
        let keeping = frame::keeping_here();
        self.workers.reap();
        self.workers.spawn("proof shaders", move |stop_t| {
            let Ok(stage_texts) = todo.iter().map(|&(c, _)| texts.of(c, interp)).collect::<Result<Vec<_>, _>>() else {
                return;
            };
            let stage_bins: Vec<Option<String>> = todo.iter().map(|&st| texts.bins(st, interp)).collect();
            // (A job: stage s's shader g, its binning (g usize::MAX), or a clear walls' pass (s usize::MAX).)
            let jobs: Vec<(usize, Cross, u32, usize)> = todo
                .iter()
                .enumerate()
                .flat_map(|(s, &(c, k))| (0..stage_texts[s].len()).map(move |g| (s, c, k, g)))
                .chain(todo.iter().enumerate().filter(|&(s, _)| stage_bins[s].is_some()).map(|(s, &(c, k))| (s, c, k, usize::MAX)))
                .chain(sheets_todo.iter().enumerate().map(|(g, &c)| (usize::MAX, c, 0, g)))
                .collect();
            let bins: Vec<std::sync::Mutex<Option<[Pass; 2]>>> = todo.iter().map(|_| std::sync::Mutex::new(None)).collect();
            let threads = threads.min(jobs.len()).max(1);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let done: Vec<std::sync::Mutex<Option<Pass>>> = jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
            std::thread::scope(|sc| {
                for _ in 0..threads {
                    sc.spawn(|| {
                        let _within = keeping.enter();
                        loop {
                            let j = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if j >= jobs.len() || stop_t.load(std::sync::atomic::Ordering::Relaxed) {
                                return;
                            }
                            let (st, c, k, g) = jobs[j];
                            let _turn = turn(in_turn);
                            let Some(_place) = compiling(stop_t) else {
                                return;
                            };
                            if g == usize::MAX {
                                *bins[st].lock().unwrap() = stage_bins[st].as_ref().map(|b| formula_bins(&device, checked, build, b));
                                continue;
                            }
                            let p = if st == usize::MAX {
                                sheets_pass(&device, checked, build, sheet_texts.as_ref().map(|t| t.marching(c)))
                            } else {
                                let group = stage_bins[st].as_ref().map(|_| g as u32);
                                formula_march(&device, checked, build, &stage_texts[st][g], (c, k), group, interp.is_some() && !ranged(c))
                            };
                            *done[j].lock().unwrap() = Some(p);
                            made_t.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    });
                }
            });
            if stop_t.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            let mut out: Vec<Marches> = todo.iter().zip(bins).map(|(&stage, b)| Marches { stage, passes: Vec::new(), bin: b.into_inner().unwrap() }).collect();
            let mut sheets = Vec::new();
            for (&(s, c, _, g), p) in jobs.iter().zip(done) {
                if s != usize::MAX && g == usize::MAX {
                    continue;
                }
                let p = p.into_inner().unwrap().expect("made");
                if s == usize::MAX { sheets.push((c, p)) } else { out[s].passes.push(p) }
            }
            let _ = tx.send((out, sheets));
        });
        self.prep = Some(Prep { march, made, total, rx, began: std::time::Instant::now() });
    }

    pub fn speed_up(&mut self, device: &wgpu::Device) {
        let Some(f) = &self.formula else { return };
        if interp_only() || !self.interp || self.speed.is_some() || !f.marches.iter().any(|m| m.stage == (Cross::Sampling, 0)) || !f.texts.moving.can_speed_up(shapes::Held::Native)
        {
            return;
        }
        let texts = f.texts.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let (device, checked, build) = (device.clone(), self.checked, self.build);
        let (threads, in_turn) = (prep_threads(), frame::compiles_in_turn(&device));
        let keeping = frame::keeping_here();
        self.workers.reap();
        self.workers.spawn("formula shaders", move |stop_t| {
            // (Nothing native: the interpreter alone already runs it all.)
            let Some(quick) = texts.quick().ok().filter(|q| q.len() > usize::from(texts.hybrid.is_some())).cloned() else {
                return;
            };
            let bins = texts.bins((Cross::Sampling, 0), None);
            let binned: std::sync::Mutex<Option<[Pass; 2]>> = std::sync::Mutex::new(None);
            let next = std::sync::atomic::AtomicUsize::new(0);
            // (Each group's march and normals, then the binning, where there is one.)
            let jobs = 2 * quick.len() + usize::from(bins.is_some());
            let done: Vec<std::sync::Mutex<Option<Pass>>> = (0..jobs).map(|_| std::sync::Mutex::new(None)).collect();
            std::thread::scope(|sc| {
                for _ in 0..threads.min(jobs).max(1) {
                    sc.spawn(|| {
                        let _within = keeping.enter();
                        loop {
                            let j = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if j >= jobs || stop_t.load(std::sync::atomic::Ordering::Relaxed) {
                                return;
                            }
                            let _turn = turn(in_turn);
                            let Some(_place) = compiling(stop_t) else {
                                return;
                            };
                            if j == 2 * quick.len() {
                                *binned.lock().unwrap() = bins.as_ref().map(|b| formula_bins(&device, checked, build, b));
                                continue;
                            }
                            let t = &quick[j / 2];
                            // (The hybrid interpreter, last, samples as the interpreter does.)
                            let interpreted = texts.hybrid.is_some() && j / 2 + 1 == quick.len();
                            let p = if j.is_multiple_of(2) {
                                let group = bins.as_ref().map(|_| (j / 2) as u32);
                                formula_march(&device, checked, build, t, (Cross::Sampling, 0), group, interpreted)
                            } else {
                                formula_normal(&device, checked, build, t, interpreted)
                            };
                            *done[j].lock().unwrap() = Some(p);
                        }
                    });
                }
            });
            if stop_t.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            let (mut passes, mut normals) = (Vec::new(), Vec::new());
            for (j, p) in done.into_iter().enumerate().take(2 * quick.len()) {
                let p = p.into_inner().unwrap().expect("made");
                if j % 2 == 0 { passes.push(p) } else { normals.push(p) }
            }
            let _ = tx.send((Marches { stage: (Cross::Sampling, 0), passes, bin: binned.into_inner().unwrap() }, normals));
        });
        self.speed = Some(Speed { rx, began: std::time::Instant::now() });
    }

    pub fn speeding(&self) -> bool {
        self.speed.is_some()
    }

    pub fn preparing(&self) -> Option<(shapes::March, u32, u32)> {
        self.prep.as_ref().map(|p| (p.march, p.made.load(std::sync::atomic::Ordering::Relaxed), p.total))
    }

    pub fn wanted(&self) -> Option<shapes::March> {
        self.wanted
    }

    pub fn poll(&mut self, device: &wgpu::Device, wait: bool) -> Option<Prepared> {
        self.workers.reap();
        if let Some(sp) = &self.speed {
            match receive(&sp.rx, wait && self.prep.is_none()) {
                Received::Got((marches, normals)) => {
                    let seconds = sp.began.elapsed().as_secs_f64();
                    self.speed = None;
                    let f = self.formula.as_mut().expect("made for the formula pass");
                    if let Some(m) = f.marches.iter_mut().find(|m| m.stage == marches.stage) {
                        *m = marches;
                    }
                    f.normals = normals;
                    self.interp = false;
                    self.bind(device);
                    return Some(Prepared { march: shapes::March::Sampling, seconds, switched: true, faster: true });
                }
                Received::Gone => self.speed = None,
                Received::NotYet => {}
            }
        }
        let p = self.prep.as_ref()?;
        let got = match receive(&p.rx, wait) {
            Received::Got(g) => g,
            Received::Gone => {
                let march = p.march;
                self.prep = None;
                self.preparation_failed(march, &format!("the {} march's shaders failed to prepare", march.name()));
                if let Some(w) = self.wanted {
                    self.prepare(device, w);
                }
                return None;
            }
            Received::NotYet => return None,
        };
        let p = self.prep.take().unwrap();
        let f = self.formula.as_mut().expect("made for the formula pass");
        f.marches.extend(got.0);
        self.sheets.extend(got.1);
        self.bind(device);
        let mut switched = false;
        if let Some(w) = self.wanted.filter(|w| self.made(*w)) {
            (self.march_now, self.wanted, switched) = (w, None, true);
            if w == shapes::March::Sampling {
                self.speed_up(device);
            }
        } else if let Some(w) = self.wanted {
            self.prepare(device, w);
        }
        Some(Prepared { march: p.march, seconds: p.began.elapsed().as_secs_f64(), switched, faster: false })
    }

    #[cfg(test)]
    pub(crate) fn shaders_of(&self, cross: Cross) -> usize {
        self.formula.as_ref().map_or(0, |f| f.marches.iter().filter(|m| m.stage.0 == cross).map(|m| m.passes.len()).sum())
    }

    #[cfg(test)]
    pub(crate) fn passes_made(&self) -> usize {
        let f = self
            .formula
            .as_ref()
            .map_or(0, |f| f.again.len() + f.plan.len() + f.marches.iter().map(|m| m.passes.len() + m.bin.as_ref().map_or(0, |b| b.len())).sum::<usize>() + f.normals.len());
        let w: usize = self.walk.iter().map(|(_, w)| 3 + usize::from(w.sheets.get().is_some())).sum();
        f + w + self.sheets.len() + self.shade.len() + 1
    }

    pub fn interpreted(&self) -> bool {
        self.interp
    }

    #[cfg(test)]
    pub(crate) fn formula_groups(&self) -> usize {
        self.formula.as_ref().map_or(0, |f| f.normals.len())
    }

    pub fn march(&self) -> Option<shapes::March> {
        self.has_formulas.then_some(self.march_now)
    }
}
