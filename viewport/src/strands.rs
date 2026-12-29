//! Strands: bodies drawn along arcs given as numbers for each pose, a wire as it hangs now say. Whoever gives
//! the arcs (`Run::settle`) works on threads of the strands' own, never the frame's or the fitter's. What is
//! drawn is what it gave: an estimate, evidence for nothing.
//!
//! A strand is always `PIECES` short straight rods under one part's name, as a belt is its teeth (pieces.rs): one
//! still body fitted once, stretched and placed afresh for each picture. So its light, shadow, cut and pick are any
//! body's, and the trees over the placed bodies keep their shape while it moves. The rods are shorter where it bends
//! more, and each says how far it turns from end to end (`GpuInst::lo`), so its normals follow the bend (shader.wgsl
//! `bent`) and no joint shows.
use crate::ink_open::{Sweep, ink};
use ink::eval::Ctx;
use ink_core::V3;
use ink_core::v3::{add, cross, dot, norm, scale, sub};
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

pub const PIECES: usize = 64;
/// The longest a frame waits for the shapes of its own pose.
pub(crate) const SOON: Duration = Duration::from_millis(6);
/// The longest a settle takes over a pose just come to, before it is drawn as it is.
const DRAG: Duration = Duration::from_millis(4);
/// How long what is drawn takes to pass over to the rest that is found for it, or that it snaps to in a film.
pub(crate) const EASE: Duration = Duration::from_millis(150);
/// The still rod's length and radius, mm. (A body of a millimetre has a box twice its size: the kernel bounds it no closer.)
pub(crate) const ROD: f64 = 16.0;

/// One arc, or straight, of a strand's centre line, mm in the world. Each starts where the one before ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Piece {
    pub from: V3,
    pub to: V3,
    pub bend: Option<Bend>,
}

/// About `centre` and the unit `axis`, right-handed, by `angle` radians, over 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bend {
    pub centre: V3,
    pub axis: V3,
    pub radius: f64,
    pub angle: f64,
}

/// What of a strand never changes. `path` is its part's: a body placed at just that path is not drawn, and the strand
/// has its look, material and product, not `color` and `roughness`.
#[derive(Clone, Debug, PartialEq)]
pub struct Strand {
    pub path: String,
    /// The part each of its ends is on, by its path, where that is known.
    pub on: Option<[String; 2]>,
    pub radius: f64,
    /// sRGB.
    pub color: [f32; 3],
    pub roughness: f32,
}

pub type Settle = dyn FnMut(&Ctx, How, &(dyn Fn() -> bool + Sync)) -> Result<Vec<Vec<Piece>>, String> + Send;
pub type Ends = dyn Fn(&Ctx) -> Vec<[V3; 2]> + Send;

/// What of a settle is wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// The strands at rest.
    Whole,
    /// Something to draw soon, for a pose that may be left before they rest: told to stop, as near as it came. `Whole` is asked for where it is stayed at.
    Soon,
}

/// Strands settled together, one after another pose: it may start each from the last.
pub struct Run {
    pub strands: Vec<Strand>,
    /// Each strand's centre line at a pose (the model's params, and the moment of its motion). An error says that the pose
    /// has none, but where `Whole` is stopped.
    pub settle: Box<Settle>,
    /// Where each strand's two ends are held at a pose, asked in the frame: while a settle is late its last shape is
    /// carried between them.
    pub ends: Box<Ends>,
}

type Runs = dyn Fn(&ink::lang::Doc) -> Vec<Run> + Send + Sync;

/// Makes a model's runs, afresh each time it is opened (`Options::strands`).
#[derive(Clone)]
pub struct Make(pub Arc<Runs>);

impl std::fmt::Debug for Make {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Make")
    }
}

/// The wires a document says hang between parts that move, a run for each group that rests together: each from the
/// rest it had last, by the kernel's own estimate.
pub(crate) fn wires(groups: Vec<ink::lang::wiring::LiveWires>) -> Vec<Run> {
    let run = |g: ink::lang::wiring::LiveWires| {
        let ink::lang::wiring::LiveWires { paths, on, ends, mut live } = g;
        let radii: Vec<f64> = live.radii().collect();
        let agree = paths.len() == ends.len() && paths.len() == radii.len();
        // (Drawn in its body's look; the colour is for one with paint that varies over it.)
        let strand = |(k, path): (usize, String)| Strand { path, on: on.get(k).cloned(), radius: radii.get(k).copied().unwrap_or(1.0), color: [0.2; 3], roughness: 0.5 };
        let strands = paths.iter().cloned().enumerate().map(strand).collect();
        let settle = move |pose: &Ctx, how: How, stop: &(dyn Fn() -> bool + Sync)| {
            if !agree {
                return Err("its wires, ends and radii are not as many".into());
            }
            let lines = match how {
                How::Whole => live.estimate(pose, stop),
                How::Soon => live.drag(pose, stop).map(|(lines, _)| lines),
            };
            let lines = lines.map_err(|e| ink::lang::wiring::wire_trouble(&paths, e))?;
            let bend = |(centre, axis, radius, angle)| Bend { centre, axis, radius, angle };
            Ok(lines.into_iter().map(|p| p.into_iter().map(|p| Piece { from: p.a, to: p.b, bend: p.arc.map(bend) }).collect()).collect())
        };
        Run { strands, settle: Box::new(settle), ends: Box::new(move |pose| ends.iter().map(|e| e.each_ref().map(|e| e.port(pose).point)).collect()) }
    };
    groups.into_iter().map(run).collect()
}

/// A model's strands as it was opened. Its copies share the runs: who takes them settles them.
#[derive(Clone)]
pub struct Opened {
    pub(crate) runs: Arc<Mutex<Vec<Run>>>,
    /// The same again, for the way back along the timeline from where the model was loaded (`hang`).
    pub(crate) back: Arc<Mutex<Vec<Run>>>,
    /// Each strand's first placed instance; the rest of its `PIECES` are after it.
    pub(crate) slots: Vec<usize>,
    pub(crate) timeline: Option<u128>,
    pub(crate) params: Vec<String>,
    pub(crate) base: Ctx,
    /// The param that is the timeline.
    pub(crate) swept: Option<(usize, Sweep)>,
    /// The motion the document declares, or the sweep's: theirs too where nothing else moves.
    pub(crate) span: Option<(f64, f64)>,
}

/// Its centre line at `PIECES + 1` places, with the way it goes there.
#[derive(Clone, Debug, PartialEq)]
struct Shape {
    at: Vec<V3>,
    way: Vec<V3>,
}

/// Moments of a timeline a strand is settled at: these first, then between two of them where its ends stray from the line
/// between by more than `STRAY` mm, up to `MOST_MOMENTS`.
const MOMENTS: usize = 60;
const MOST_MOMENTS: usize = 480;
const STRAY: f64 = 0.1;

/// A strand where it hangs along the timeline, for who draws whole parts and has no solver, a browser.
#[derive(Clone, Debug, PartialEq)]
pub struct Hanging {
    /// Its first placed instance; the rest of its `PIECES` are after it.
    pub first: usize,
    pub on: Option<[String; 2]>,
    pub radius: f32,
    /// The timeline's moments `at` is of. None: it is of the pose the model was loaded with alone.
    pub times: Vec<f64>,
    /// `PIECES + 1` places of its centre line for each, or for that pose.
    pub at: Vec<[f32; 3]>,
}

impl Hanging {
    /// The box about it where it first hangs. Its rods are placed by a guess that a clock cuts short, no two opens' the same.
    pub fn reach(&self) -> ([f32; 3], [f32; 3]) {
        let mut reach = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        // (`PIECES + 1` points for each pose, the first of them first.)
        for p in self.at.iter().take(PIECES + 1) {
            for (k, &coord) in p.iter().enumerate() {
                reach.0[k] = reach.0[k].min(coord - self.radius);
                reach.1[k] = reach.1[k].max(coord + self.radius);
            }
        }
        reach
    }
}

impl Opened {
    /// The pose at moment `t` of the timeline.
    fn pose(&self, t: f64) -> Ctx {
        let mut pose = self.base.point();
        match &self.swept {
            Some((k, s)) => (pose.params[*k], pose.t) = (s.value(t.clamp(0.0, 1.0)), s.t),
            None => pose.t = t,
        }
        pose
    }

    /// Each strand where it hangs along the timeline, and its rods where they are as the model was loaded, `put` by
    /// instance. Where nothing is found to rest, it is carried from the last that did, or straight: what is so is told in
    /// words. `soon`: near its rest as loaded, and carried from there, for a picture drawn at once that others follow
    /// (`rest`).
    pub(crate) fn hang(&self, soon: bool, stop: &(dyn Fn() -> bool + Sync), mut put: impl FnMut(usize, [f32; 12])) -> (Vec<Hanging>, Vec<String>) {
        let along = self.start(soon, stop);
        if !soon {
            self.fill(&along, stop, &mut || ());
        }
        let mut slots = self.slots.iter();
        for a in &along {
            let a = a.lock().unwrap_or_else(|e| e.into_inner());
            for (s, shape) in a.strands.iter().zip(&a.first) {
                let Some(&slot) = slots.next() else { break };
                shape.rods(s.radius).enumerate().for_each(|(i, (xf, _))| put(slot + i, xf));
            }
        }
        self.told(&along)
    }

    /// Where the rods go is part of the answer, as well as the wires' own motion.
    pub fn timeline(&self) -> Option<u128> {
        let mut fp = ink_core::graph::Fingerprint::default();
        fp.key(self.timeline?);
        for &slot in &self.slots {
            fp.word(slot as u64);
        }
        Some(fp.value())
    }

    pub fn count(&self) -> usize {
        self.slots.len()
    }

    /// Whether they move along a timeline.
    pub fn play(&self) -> bool {
        self.span.is_some_and(|(a, b)| b > a)
    }

    /// Each strand at rest along the timeline, after a picture of them near it, with what of that is a guess, in words. They
    /// are found outward from where the model was loaded, and `show`n as they come meanwhile: ever more seldom, so that
    /// what the pictures cost stays small beside what they are of.
    pub fn rest(&self, stop: &(dyn Fn() -> bool + Sync), show: &mut dyn FnMut(Vec<Hanging>)) -> (Vec<Hanging>, Vec<String>) {
        let along = self.start(true, stop);
        self.fill(&along, stop, &mut || show(self.told(&along).0));
        self.told(&along)
    }

    /// The strands as the model was loaded, and the moments of its timeline, nothing of which is found yet.
    fn start(&self, soon: bool, stop: &(dyn Fn() -> bool + Sync)) -> Vec<Mutex<Along>> {
        let mut runs = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let along: Vec<_> = runs.iter().map(|r| Mutex::new(Along { strands: r.strands.clone(), ..Along::default() })).collect();
        let loaded = self.loaded();
        beside(runs.iter_mut().zip(&along).collect(), |(r, along)| {
            let (mut said, began) = (None, Instant::now());
            let rest = if soon { Err(String::new()) } else { r.shapes(&loaded, How::Whole, stop) };
            let first = rest.unwrap_or_else(|why| {
                said = (!soon).then_some(why);
                r.shapes(&loaded, How::Soon, &|| began.elapsed() > EASE).unwrap_or_else(|_| straight(&(r.ends)(&loaded)))
            });
            let moments = self.span.filter(|(a, b)| b > a).map_or_else(Vec::new, |(t0, t1)| moments(t0, t1, &|t| (r.ends)(&self.pose(t))));
            let (times, ends): (Vec<_>, Vec<_>) = moments.into_iter().unzip();
            let from = self.swept.as_ref().map_or(f64::NEG_INFINITY, |(k, s)| (loaded.params[*k] - s.lo) / (s.hi - s.lo));
            let here = times.partition_point(|&t| t < from).min(times.len().saturating_sub(1));
            let mut a = along.lock().unwrap_or_else(|e| e.into_inner());
            (a.first, a.said, a.found, a.here) = (first, said, vec![None; times.len()], here);
            (a.times, a.ends) = (times, ends);
        });
        along
    }

    /// The pose the model was loaded with.
    fn loaded(&self) -> Ctx {
        let mut loaded = self.base.point();
        if let Some((_, s)) = &self.swept {
            loaded.t = s.t;
        }
        loaded
    }

    /// Finds the rests along the timeline, from where the model was loaded on to its end and, beside that, back to its
    /// start, a moment after another: after a jump a wire can be stuck where it finds no rest.
    fn fill(&self, along: &[Mutex<Along>], stop: &(dyn Fn() -> bool + Sync), show: &mut dyn FnMut()) {
        if !self.play() {
            return;
        }
        let (mut on, mut back) = (self.runs.lock().unwrap_or_else(|e| e.into_inner()), self.back.lock().unwrap_or_else(|e| e.into_inner()));
        let walks: Vec<_> = on.iter_mut().zip(along).map(|(r, a)| (r, a, true)).chain(back.iter_mut().zip(along).map(|(r, a)| (r, a, false))).collect();
        let loaded = self.loaded();
        let walk = |(r, along, on): (&mut Run, &Mutex<Along>, bool)| {
            let along = || along.lock().unwrap_or_else(|e| e.into_inner());
            let (here, times) = {
                let a = along();
                (a.here, a.times.clone())
            };
            let ways: Vec<usize> = if on { (here..times.len()).collect() } else { (0..here).rev().collect() };
            if ways.is_empty() {
                return;
            }
            match r.shapes(&loaded, How::Whole, stop) {
                Ok(first) if on => {
                    let mut a = along();
                    (a.first, a.said) = (first, None);
                }
                Err(why) if on && !stop() => along().said = Some(why),
                _ => {}
            }
            for k in ways {
                let found = r.shapes(&self.pose(times[k]), How::Whole, stop);
                if stop() {
                    return;
                }
                match found {
                    Ok(shapes) => along().found[k] = Some(shapes),
                    Err(why) => along().lost.push((k, why)),
                }
            }
        };
        let (tell, told) = mpsc::channel::<()>();
        std::thread::scope(|s| {
            s.spawn(|| {
                beside(walks, walk);
                drop(tell);
            });
            let mut wait = SHOWN;
            while told.recv_timeout(wait) == Err(mpsc::RecvTimeoutError::Timeout) {
                show();
                wait *= 2;
            }
        });
    }

    /// What is found so far, the rest carried from the nearest that is, and what of it was looked for in vain.
    fn told(&self, along: &[Mutex<Along>]) -> (Vec<Hanging>, Vec<String>) {
        let (mut slots, mut all, mut said) = (self.slots.iter(), Vec::new(), Vec::new());
        for a in along {
            let a = a.lock().unwrap_or_else(|e| e.into_inner());
            let shapes = a.shapes();
            for (k, s) in a.strands.iter().enumerate() {
                let Some(&slot) = slots.next() else { break };
                let at = shapes.iter().flat_map(|m| &m[k].at).map(|p| p.map(|v| v as f32)).collect();
                all.push(Hanging { first: slot, on: s.on.clone(), radius: s.radius as f32, times: a.times.clone(), at });
            }
            let name = |s: &Strand| s.path.rsplit('/').next().unwrap_or(&s.path).to_string();
            let names = || format!("{} {}", if a.strands.len() == 1 { "wire" } else { "wires" }, a.strands.iter().map(name).collect::<Vec<_>>().join(", "));
            said.extend(a.said.as_ref().map(|why| format!("Drawn by a guess: {}. No rest found: {why}", names())));
            // Of all of them the one it is shortest at, so that a wire given what is said here fits everywhere.
            let short = |why: &str| why.split_once(" mm more than it has").and_then(|(before, _)| before.rsplit(' ').next()?.parse::<f64>().ok());
            if let Some((worst, why)) = a.lost.iter().rev().max_by(|a, b| short(&a.1).unwrap_or(0.0).total_cmp(&short(&b.1).unwrap_or(0.0))) {
                let value = |k: usize| self.swept.as_ref().map_or(a.times[k], |(_, s)| s.value(a.times[k]));
                let (lo, hi) = a.lost.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), l| (lo.min(value(l.0)), hi.max(value(l.0))));
                let of = self.swept.as_ref().map_or("t", |(_, s)| s.name.as_str());
                let at = short(why).map_or(String::new(), |_| format!(", and it is shortest at {of} {:.1}", value(*worst)));
                said.push(format!("Drawn by a guess at {} of {} places from {of} {lo:.1} to {hi:.1}: {}. No rest found{at}: {why}", a.lost.len(), a.times.len(), names()));
            }
        }
        (all, said)
    }
}

/// How long the first rests found along a timeline are waited for before they are shown.
const SHOWN: Duration = Duration::from_millis(250);

/// One run along the timeline, as far as it is found.
#[derive(Default)]
struct Along {
    strands: Vec<Strand>,
    /// As the model was loaded, and why that is no rest.
    first: Vec<Shape>,
    said: Option<String>,
    /// The moments, with where its ends are held at each, the first not before where the model was loaded, and those it was
    /// looked for at in vain.
    times: Vec<f64>,
    ends: Vec<Vec<[V3; 2]>>,
    found: Vec<Option<Vec<Shape>>>,
    here: usize,
    lost: Vec<(usize, String)>,
}

impl Along {
    /// At each moment, or as loaded where there are none.
    fn shapes(&self) -> Vec<Vec<Shape>> {
        if self.times.is_empty() {
            return vec![self.first.clone()];
        }
        let mut all = vec![Vec::new(); self.times.len()];
        let mut go = |ks: &mut dyn Iterator<Item = usize>| {
            let mut last = &self.first;
            for k in ks {
                all[k] = match &self.found[k] {
                    Some(found) => {
                        last = found;
                        found.clone()
                    }
                    None => last.iter().zip(&self.ends[k]).map(|(l, e)| l.carried(*e)).collect(),
                };
            }
        };
        go(&mut (self.here..self.times.len()));
        go(&mut (0..self.here).rev());
        all
    }
}

impl Run {
    fn shapes(&mut self, pose: &Ctx, how: How, stop: &(dyn Fn() -> bool + Sync)) -> Result<Vec<Shape>, String> {
        let (paths, n) = ((self.settle)(pose, how, stop)?, self.strands.len());
        if paths.len() == n { paths.iter().map(|p| Shape::of(p)).collect() } else { Err(format!("{} centre lines for {n} strands", paths.len())) }
    }
}

fn straight(ends: &[[V3; 2]]) -> Vec<Shape> {
    let line = |[from, to]: [V3; 2]| Shape::of(&[Piece { from, to, bend: None }]);
    // (Of two ends in one place, a stub: it has a shape, and is all but nothing.)
    ends.iter().map(|&e| line(e).unwrap_or_else(|_| line([e[0], add(e[0], [1e-3, 0.0, 0.0])]).expect("a line"))).collect()
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// How many runs settle beside each other: on half the cores.
fn settlers() -> usize {
    cores().div_ceil(2)
}

/// `f` of each job, `settlers` of them at once, the cores shared out between those. (Two walks of a robot arm's six leads on
/// 16 cores: 10.5 s on one thread each, 7.1 on two, 6.1 on eight, 6.4 on all.)
fn beside<T: Send>(jobs: Vec<T>, f: impl Fn(T) + Sync) {
    let at_once = settlers().min(jobs.len()).max(1);
    let jobs = Mutex::new(jobs.into_iter());
    let next = || jobs.lock().unwrap_or_else(|e| e.into_inner()).next();
    let work = || std::iter::from_fn(next).for_each(&f);
    std::thread::scope(|s| {
        for _ in 0..at_once {
            s.spawn(|| match rayon::ThreadPoolBuilder::new().num_threads((cores() / at_once).max(1)).build() {
                Ok(own) => own.install(work),
                Err(_) => work(),
            });
        }
    });
}

/// Moments between which `ends` go all but straight and evenly, with where they are at each.
fn moments(t0: f64, t1: f64, ends: &dyn Fn(f64) -> Vec<[V3; 2]>) -> Vec<(f64, Vec<[V3; 2]>)> {
    let at = |k: usize| t0 + (t1 - t0) * k as f64 / MOMENTS as f64;
    let mut times: Vec<(f64, Vec<[V3; 2]>)> = (0..=MOMENTS).map(at).map(|t| (t, ends(t))).collect();
    let strays = |a: &[[V3; 2]], m: &[[V3; 2]], b: &[[V3; 2]]| {
        let off = |((a, m), b): ((&V3, &V3), &V3)| norm(sub(*m, scale(add(*a, *b), 0.5)));
        a.iter().flatten().zip(m.iter().flatten()).zip(b.iter().flatten()).map(off).fold(0.0, f64::max) > STRAY
    };
    loop {
        let between: Vec<_> = times
            .windows(2)
            .map(|w| {
                let t = 0.5 * (w[0].0 + w[1].0);
                let m = ends(t);
                strays(&w[0].1, &m, &w[1].1).then_some((t, m))
            })
            .collect();
        let new = between.iter().flatten().count();
        if new == 0 || times.len() + new > MOST_MOMENTS {
            return times;
        }
        let mut more = Vec::with_capacity(times.len() + new);
        for (t, m) in times.into_iter().zip(between.into_iter().chain([None])) {
            more.push(t);
            more.extend(m);
        }
        times = more;
    }
}

fn unit(v: V3) -> Option<V3> {
    let l = norm(v);
    (l > 1e-9 && l.is_finite()).then(|| scale(v, 1.0 / l))
}

impl Piece {
    fn length(&self) -> f64 {
        self.bend.map_or_else(|| norm(sub(self.to, self.from)), |b| b.radius * b.angle)
    }

    fn at(&self, f: f64) -> (V3, V3) {
        let Some(b) = self.bend else {
            let d = sub(self.to, self.from);
            return (add(self.from, scale(d, f)), unit(d).unwrap_or([1.0, 0.0, 0.0]));
        };
        let (s, c) = (b.angle * f).sin_cos();
        let u = sub(self.from, b.centre);
        let out = add(scale(u, c), scale(cross(b.axis, u), s));
        (add(b.centre, out), unit(cross(b.axis, out)).unwrap_or([1.0, 0.0, 0.0]))
    }
}

impl Shape {
    /// Places spread so that a chord between any two is as far from the line it cuts off; straights share what is over.
    fn of(path: &[Piece]) -> Result<Shape, String> {
        let long: f64 = path.iter().map(Piece::length).sum();
        if !(long.is_finite() && long > 1e-6) {
            return Err(format!("a centre line {long} mm long"));
        }
        // (A chord of an arc of radius R turning by a is off it by R a^2 / 8.)
        let bent = |p: &Piece| p.bend.map_or(0.0, |b| b.angle * b.radius.sqrt());
        let all: f64 = path.iter().map(bent).sum();
        let even = (0.1 * all).max(1e-3) / long;
        let mut ends = Vec::with_capacity(path.len());
        let mut sum = 0.0;
        for p in path {
            sum += bent(p) + even * p.length();
            ends.push(sum);
        }
        let mut shape = Shape { at: Vec::with_capacity(PIECES + 1), way: Vec::with_capacity(PIECES + 1) };
        let mut k = 0;
        for i in 0..=PIECES {
            let m = sum * i as f64 / PIECES as f64;
            while k + 1 < path.len() && ends[k] <= m {
                k += 1;
            }
            let from = if k > 0 { ends[k - 1] } else { 0.0 };
            let (at, way) = path[k].at(((m - from) / (ends[k] - from).max(1e-300)).clamp(0.0, 1.0));
            if !at.iter().chain(&way).all(|v| v.is_finite()) {
                return Err("a centre line that is not finite".into());
            }
            shape.at.push(at);
            shape.way.push(way);
        }
        Ok(shape)
    }

    /// Its ends put at `to`, what is between following each by how near it is.
    fn carried(&self, to: [V3; 2]) -> Shape {
        let (a, b) = (sub(to[0], self.at[0]), sub(to[1], self.at[PIECES]));
        let mut far = vec![0.0];
        for w in self.at.windows(2) {
            far.push(far[far.len() - 1] + norm(sub(w[1], w[0])));
        }
        let at = self.at.iter().zip(&far).map(|(p, f)| {
            let f = f / far[PIECES].max(1e-300);
            add(*p, add(scale(a, 1.0 - f), scale(b, f)))
        });
        Shape { at: at.collect(), way: self.way.clone() }
    }

    /// How far it is from the line `to` goes, at most.
    fn off(&self, to: &Shape) -> f64 {
        let near = |p: V3, w: &[V3]| {
            let d = sub(w[1], w[0]);
            let u = (dot(sub(p, w[0]), d) / dot(d, d).max(1e-300)).clamp(0.0, 1.0);
            norm(sub(p, add(w[0], scale(d, u))))
        };
        self.at.iter().map(|&p| to.at.windows(2).map(|w| near(p, w)).fold(f64::INFINITY, f64::min)).fold(0.0, f64::max)
    }

    /// Passed over to `to` by `u` of the way.
    fn toward(&self, to: &Shape, u: f64) -> Shape {
        let mix = |a: &[V3], b: &[V3]| a.iter().zip(b).map(|(a, b)| add(scale(*a, 1.0 - u), scale(*b, u))).collect::<Vec<_>>();
        let way = mix(&self.way, &to.way).into_iter().zip(&to.way).map(|(w, to)| unit(w).unwrap_or(*to)).collect();
        Shape { at: mix(&self.at, &to.at), way }
    }

    /// Where each rod is (`ROD` long along x, and `ROD` in radius), and the angle it turns by towards -y.
    fn rods(&self, radius: f64) -> impl Iterator<Item = Rod> + '_ {
        let chord = |i: usize| unit(sub(self.at[i + 1], self.at[i])).unwrap_or(self.way[i]);
        // How far two that meet at an angle run on, for their outer sides to meet.
        let past = move |a: V3, b: V3| radius * ((1.0 - dot(a, b).clamp(-0.5, 1.0)) / (1.0 + dot(a, b).clamp(-0.5, 1.0))).sqrt();
        (0..PIECES).map(move |i| {
            let x = chord(i);
            let long = norm(sub(self.at[i + 1], self.at[i])).max(1e-6);
            let before = if i > 0 { past(chord(i - 1), x) } else { 0.0 };
            let after = if i + 1 < PIECES { past(x, chord(i + 1)) } else { 0.0 };
            let whole = long + before + after;
            let middle = add(scale(add(self.at[i], self.at[i + 1]), 0.5), scale(x, 0.5 * (after - before)));
            let turn = sub(self.way[i], self.way[i + 1]);
            let out = sub(turn, scale(x, dot(turn, x)));
            let least = (0..3).min_by(|&a, &b| x[a].abs().total_cmp(&x[b].abs())).unwrap();
            let y = unit(out).unwrap_or_else(|| unit(cross(x, std::array::from_fn(|k| f64::from(k == least)))).unwrap_or([0.0, 1.0, 0.0]));
            let z = cross(x, y);
            let xf = std::array::from_fn(|k| match k % 4 {
                0 => x[k / 4] * whole / ROD,
                1 => y[k / 4] * radius / ROD,
                2 => z[k / 4] * radius / ROD,
                _ => middle[k / 4],
            } as f32);
            (xf, (norm(out) * whole / long).min(1.0) as f32)
        })
    }
}

/// A settle done.
struct Settled {
    job: usize,
    settle: Box<Settle>,
    at: Ctx,
    how: How,
    shapes: Result<Vec<Shape>, String>,
    /// How many poses had been left when it was asked (`Strands::left`).
    here: usize,
}

struct Job {
    strands: Range<usize>,
    /// None: at work.
    settle: Option<Box<Settle>>,
    ends: Box<Ends>,
    /// The pose of `shapes`, or that it failed at.
    at: Option<Ctx>,
    /// It is of that pose, but was asked for `Soon`: not known to rest there.
    rough: bool,
    shapes: Result<Vec<Shape>, String>,
    /// As last drawn, and what passes over to `shapes`, since when.
    drawn: Vec<Shape>,
    from: Option<(Vec<Shape>, Instant)>,
    /// Of a film (`Strands::next_picture`): each as it last was at rest, and what of the picture before it swings over from,
    /// how many pictures since.
    rested: Vec<Shape>,
    swings: Vec<Option<(Shape, usize)>>,
    /// It is known to have failed, till it next comes right.
    said: bool,
}

impl Job {
    /// Its shapes are of `pose`, at rest or not.
    fn is_of(&self, pose: &Ctx) -> bool {
        self.at.as_ref().is_some_and(|at| at.same_values(pose))
    }

    fn is_at(&self, pose: &Ctx) -> bool {
        !self.rough && self.is_of(pose)
    }

    /// One of `shapes` that is off where its last rest was carried to by more than its radius has let go of that: it is
    /// drawn on its way over.
    fn swing(&mut self, shapes: &mut [Shape], radii: &[f64], pictures: usize) {
        let rested = std::mem::replace(&mut self.rested, shapes.to_vec());
        self.swings.resize_with(shapes.len(), || None);
        for (i, shape) in shapes.iter_mut().enumerate() {
            let ends = [shape.at[0], shape.at[PIECES]];
            if let (Some(rested), Some(drawn)) = (rested.get(i), self.drawn.get(i))
                && shape.off(&rested.carried(ends)) > radii[i]
            {
                self.swings[i] = Some((drawn.clone(), 1));
            }
            if let Some((from, k)) = &self.swings[i] {
                *shape = from.carried(ends).toward(shape, ease(*k as f64 / pictures as f64));
            }
        }
    }
}

fn ease(u: f64) -> f64 {
    u * u * (3.0 - 2.0 * u)
}

/// The strands of the model shown, following its pose.
pub(crate) struct Strands {
    names: Vec<String>,
    radii: Vec<f64>,
    jobs: Vec<Job>,
    of: Opened,
    given: Vec<(usize, f64)>,
    /// Pools of one.
    threads: Vec<rayon::ThreadPool>,
    tx: mpsc::Sender<Settled>,
    rx: mpsc::Receiver<Settled>,
    /// Gone, those at work are told to stop.
    alive: Arc<()>,
    /// How many are done and not taken in, and who is told of each.
    done: Arc<AtomicUsize>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The pose the rods were last placed for.
    placed: Option<Ctx>,
    /// How many poses have been left: a settle for one of them is told to stop.
    left: Arc<AtomicUsize>,
    wanted: Option<Ctx>,
    /// How many new poses are not waited for, after one that was in vain, and how many are after the next.
    unwaited: u32,
    apart: u32,
    /// The pictures of a film a swing takes; 0 where this is no film's.
    swing: usize,
}

/// Where a rod is, and how it turns.
pub(crate) type Rod = ([f32; 12], f32);
/// `PIECES` a strand, none where it is not drawn.
pub(crate) type Rods = Vec<Option<Vec<Rod>>>;

impl Strands {
    /// None where the model has none, or its runs are taken.
    pub fn new(of: Opened, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Option<Strands>, String> {
        let runs = std::mem::take(&mut *of.runs.lock().unwrap_or_else(|e| e.into_inner()));
        if runs.is_empty() {
            return Ok(None);
        }
        // (Each on one thread alone: what a solver would share out of a settle for a frame costs more than it saves. Twenty
        // wires: 18.6 ms on 1, 23 on 4, 41.6 on 16.)
        let thread = |k| rayon::ThreadPoolBuilder::new().num_threads(1).thread_name(move |_| format!("ink-strands-{k}")).build();
        let threads: Result<Vec<_>, _> = (0..runs.len().min(settlers())).map(thread).collect();
        let threads = threads.map_err(|e| format!("no threads to settle strands on: {e}"))?;
        let (mut names, mut radii, mut jobs) = (Vec::new(), Vec::new(), Vec::new());
        for r in runs {
            let from = names.len();
            names.extend(r.strands.iter().map(|s| s.path.clone()));
            radii.extend(r.strands.iter().map(|s| s.radius));
            jobs.push(Job {
                strands: from..names.len(),
                settle: Some(r.settle),
                ends: r.ends,
                at: None,
                rough: false,
                shapes: Ok(Vec::new()),
                drawn: Vec::new(),
                from: None,
                rested: Vec::new(),
                swings: Vec::new(),
                said: false,
            });
        }
        let (tx, rx) = mpsc::channel();
        Ok(Some(Strands {
            names,
            radii,
            jobs,
            of,
            given: Vec::new(),
            threads,
            tx,
            rx,
            alive: Arc::new(()),
            done: Default::default(),
            wake,
            placed: None,
            left: Default::default(),
            wanted: None,
            unwaited: 0,
            apart: 0,
            swing: 0,
        }))
    }

    /// The same revision opened again: its instances may be others.
    pub fn moved_to(&mut self, of: &Opened) {
        self.of.slots.clone_from(&of.slots);
        self.placed = None;
    }

    pub fn slots(&self) -> &[usize] {
        &self.of.slots
    }

    pub fn give(&mut self, values: &[(&str, f64)]) -> Result<(), String> {
        let mut given = Vec::with_capacity(values.len());
        for &(name, v) in values {
            let k = self.of.params.iter().position(|p| p == name).ok_or_else(|| format!("'{name}' is no number param of this file"))?;
            given.push((k, v));
        }
        self.given = given;
        Ok(())
    }

    fn pose(&self, t: f64) -> Ctx {
        let mut pose = self.of.base.point();
        for &(k, v) in &self.given {
            pose.params[k] = v;
        }
        match &self.of.swept {
            Some((k, s)) => (pose.params[*k], pose.t) = (s.value(t.clamp(0.0, 1.0)), s.t),
            None => pose.t = t,
        }
        pose
    }

    fn settled(&self, pose: &Ctx) -> bool {
        self.jobs.iter().all(|j| j.is_at(pose))
    }

    pub fn behind(&self, t: f64) -> bool {
        !self.settled(&self.pose(t)) || self.jobs.iter().any(|j| j.from.is_some())
    }

    /// Whether `follow` has something to do at moment `t` that it is not already doing.
    pub fn due(&self, t: f64) -> bool {
        let pose = self.pose(t);
        self.done.load(Ordering::SeqCst) > 0 || self.jobs.iter().any(|j| j.from.is_some() || (j.settle.is_some() && !j.is_at(&pose)))
    }

    /// What has failed at the pose shown since it was last right, each once.
    pub fn newly_failed(&mut self) -> Vec<String> {
        let failed = self.failed();
        let new = self.jobs.iter().filter(|j| j.shapes.is_err()).zip(failed).filter(|(j, _)| !j.said).map(|(_, why)| why).collect();
        self.jobs.iter_mut().for_each(|j| j.said = j.shapes.is_err());
        new
    }

    /// What failed at the pose last settled, and why.
    pub fn failed(&self) -> Vec<String> {
        let said = |j: &Job| {
            let (why, names) = (j.shapes.as_ref().err()?, &self.names[j.strands.clone()]);
            // (Who gives the arcs may name the one at fault.)
            Some(if names.iter().any(|n| why.contains(n.as_str())) { format!("not drawn: {why}") } else { format!("{} not drawn: {why}", names.join(", ")) })
        };
        self.jobs.iter().filter_map(said).collect()
    }

    /// The next picture of a film is to be drawn, or the `first` of a shot. A wire that lets go of one rest for another, as a
    /// bent one snaps, is there at once as rests go; it is seen to swing over within `swing` pictures.
    pub fn next_picture(&mut self, first: bool, swing: usize) {
        (self.swing, self.placed) = (swing, None);
        for j in &mut self.jobs {
            if first {
                (j.rested, j.swings) = (Vec::new(), Vec::new());
            }
            for s in &mut j.swings {
                *s = s.take().map(|(from, k)| (from, k + 1)).filter(|(_, k)| *k < swing);
            }
        }
    }

    /// Brings the shapes to moment `t`, waiting `wait` at most (none: as long as it takes); the rods, where any moved.
    pub fn follow(&mut self, t: f64, wait: Option<Duration>) -> Option<Rods> {
        let pose = self.pose(t);
        let stays = self.wanted.as_ref().is_some_and(|w| w.same_values(&pose));
        if !stays {
            self.left.fetch_add(1, Ordering::SeqCst);
            self.wanted = Some(pose.clone());
        }
        let began = Instant::now();
        // Settles too slow for a frame, or a machine too busy for them, are waited for ever more seldom: else each frame is late by the wait.
        let worth = wait.is_none() || self.unwaited == 0;
        self.unwaited = self.unwaited.saturating_sub(1);
        let mut new = false;
        loop {
            while let Ok(done) = self.rx.try_recv() {
                new |= self.take(done, &pose);
            }
            self.send(&pose, wait.is_none(), stays);
            // (A frame has what it waits for in the shapes of its pose, at rest or not.)
            if self.settled(&pose) || !worth || (wait.is_some() && self.jobs.iter().all(|j| j.is_of(&pose))) {
                break;
            }
            let got = match wait {
                None => self.rx.recv().ok(),
                Some(w) => self.rx.recv_timeout(w.saturating_sub(began.elapsed())).ok(),
            };
            let Some(done) = got else {
                self.apart = (2 * self.apart).clamp(1, 32);
                self.unwaited = self.apart;
                break;
            };
            new |= self.take(done, &pose);
        }
        if worth && self.jobs.iter().all(|j| j.is_of(&pose)) {
            self.apart = 0;
        }
        // (What is drawn of a pose passes over to what is found for it since. A pose just come to, and a still, are drawn as they are.)
        let here = self.placed.as_ref().is_some_and(|p| p.same_values(&pose));
        for j in &mut self.jobs {
            new |= j.from.is_some();
            if wait.is_none() || !here {
                j.from = None;
            }
        }
        if !new && here {
            return None;
        }
        let mut rods: Rods = vec![None; self.names.len()];
        for j in &mut self.jobs {
            let Ok(shapes) = &j.shapes else { continue };
            let late = !j.is_of(&pose);
            let ends = if late && !shapes.is_empty() { (j.ends)(&pose) } else { Vec::new() };
            let mut drawn = Vec::with_capacity(shapes.len());
            for (i, shape) in shapes.iter().enumerate() {
                let held = ends.get(i).filter(|e| e.iter().flatten().all(|v| v.is_finite()));
                let carried = held.map(|e| shape.carried(*e));
                drawn.push(carried.unwrap_or_else(|| shape.clone()));
            }
            if self.swing > 1 && wait.is_none() {
                let radii = &self.radii[j.strands.clone()];
                j.swing(&mut drawn, radii, self.swing);
            }
            if let Some((from, since)) = &j.from {
                let u = since.elapsed().as_secs_f64() / EASE.as_secs_f64();
                if u < 1.0 && from.len() == drawn.len() && *from != drawn {
                    drawn = from.iter().zip(&drawn).map(|(from, to)| from.toward(to, ease(u))).collect();
                } else {
                    j.from = None;
                }
            }
            for (k, shape) in j.strands.clone().zip(&drawn) {
                rods[k] = Some(shape.rods(self.radii[k]).collect());
            }
            j.drawn = drawn;
        }
        self.placed = Some(pose);
        Some(rods)
    }

    /// Takes in a settle done; whether what is drawn changes for it, `pose` being what is wanted now. One for a pose since
    /// left is the newer shape to carry from where there is none of `pose` yet: its failure says nothing of `pose`.
    fn take(&mut self, Settled { job, settle, at, how, shapes, here }: Settled, pose: &Ctx) -> bool {
        self.done.fetch_sub(1, Ordering::SeqCst);
        // (One left, and told to stop for it, may be come back to: then it has not been answered.)
        let stopped = shapes.is_err() && here != self.left.load(Ordering::SeqCst);
        let j = &mut self.jobs[job];
        j.settle = Some(settle);
        let counts = if stopped {
            false
        } else if at.same_values(pose) {
            !(j.is_at(pose) && shapes.is_ok())
        } else {
            !j.is_of(pose) && shapes.is_ok()
        };
        if counts {
            if shapes.is_err() {
                j.drawn.clear();
            }
            j.from = (!j.drawn.is_empty()).then(|| (j.drawn.clone(), Instant::now()));
            j.at = Some(at);
            j.rough = how == How::Soon;
            j.shapes = shapes;
        }
        counts
    }

    /// Each run that is idle and elsewhere is sent to `pose`; one at work goes on, and to the newest pose after. Live, a pose
    /// come to is first drawn soon, then settled there if the next frame finds that it `stays`.
    fn send(&mut self, pose: &Ctx, whole: bool, stays: bool) {
        for (k, j) in self.jobs.iter_mut().enumerate() {
            let there = j.is_of(pose);
            if j.is_at(pose) || (there && !whole && !stays) {
                continue;
            }
            let Some(mut settle) = j.settle.take() else { continue };
            let (pose, tx, alive, n) = (pose.clone(), self.tx.clone(), Arc::downgrade(&self.alive), j.strands.len());
            let (count, wake) = (self.done.clone(), self.wake.clone());
            let how = if whole || j.at.is_none() || there { How::Whole } else { How::Soon };
            let first = j.at.is_none();
            let (left, here) = (self.left.clone(), self.left.load(Ordering::SeqCst));
            self.threads[k % self.threads.len()].spawn_fifo(move || {
                let began = Instant::now();
                // (The first shape there is is not given up for a pose.)
                let stop = || alive.strong_count() == 0 || (!first && left.load(Ordering::SeqCst) != here) || (how == How::Soon && began.elapsed() >= DRAG);
                let arcs = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| settle(&pose, how, &stop)));
                let arcs = arcs.unwrap_or_else(|_| Err("its solver panicked (see stderr)".into()));
                let shapes = arcs.and_then(|a| {
                    if a.len() != n {
                        return Err(format!("{} centre lines for {n} strands", a.len()));
                    }
                    a.iter().map(|p| Shape::of(p)).collect()
                });
                count.fetch_add(1, Ordering::SeqCst);
                _ = tx.send(Settled { job: k, settle, at: pose, how, shapes, here });
                // (Not of a model that is gone.)
                if alive.strong_count() > 0 {
                    wake();
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quarter turn between two straights.
    fn elbow() -> Vec<Piece> {
        let straight = |from, to| Piece { from, to, bend: None };
        let bend = Bend { centre: [50.0, 10.0, 0.0], axis: [0.0, 0.0, 1.0], radius: 10.0, angle: std::f64::consts::FRAC_PI_2 };
        vec![straight([0.0; 3], [50.0, 0.0, 0.0]), Piece { from: [50.0, 0.0, 0.0], to: [60.0, 10.0, 0.0], bend: Some(bend) }, straight([60.0, 10.0, 0.0], [60.0, 40.0, 0.0])]
    }

    #[test]
    fn rods_lie_on_the_arcs_end_to_end_and_turn_with_them() {
        let shape = Shape::of(&elbow()).unwrap();
        assert_eq!((shape.at[0], shape.at[PIECES]), ([0.0; 3], [60.0, 40.0, 0.0]));
        let off = |p: V3| {
            if p[0] < 50.0 {
                p[1].abs()
            } else if p[1] > 10.0 {
                (p[0] - 60.0).abs()
            } else {
                ((p[0] - 50.0).hypot(p[1] - 10.0) - 10.0).abs()
            }
        };
        let mut turned = 0.0;
        for (i, (xf, turn)) in shape.rods(0.1).enumerate() {
            let end = |s: f64| std::array::from_fn::<f64, 3, _>(|k| f64::from(xf[k * 4 + 3]) + s * ROD * f64::from(xf[k * 4]));
            assert!(off(end(0.0)) < 0.01 && off(shape.at[i]) < 1e-9, "rod {i}: {:?}", end(0.0));
            let gap = norm(sub(end(-0.5), shape.at[i]));
            assert!(gap < 0.05, "rod {i} starts where the last one ends: {gap}");
            // Bent the way of its own y: away from the centre, which is above and left of the turn.
            assert!(turn < 1e-3 || xf[1] > 0.0 && xf[5] < 0.0, "rod {i}: {xf:?}");
            turned += turn;
        }
        assert!((turned - std::f32::consts::FRAC_PI_2).abs() < 0.05, "{turned}");
        let carried = shape.carried([[0.0, 0.0, 5.0], [60.0, 40.0, 0.0]]);
        assert_eq!((carried.at[0], carried.at[PIECES]), ([0.0, 0.0, 5.0], [60.0, 40.0, 0.0]));
        assert!(Shape::of(&[]).is_err() && Shape::of(&[Piece { from: [0.0; 3], to: [f64::NAN; 3], bend: None }]).is_err());
    }

    /// Along a slider each way from where it stood: what is near is at rest in the first picture shown, what is far is
    /// carried till it is found, and a stretch with no rest stays so and is told.
    #[test]
    fn a_timeline_fills_in_outward_from_where_it_was_loaded() {
        let ends = |x: f64| [[0.0; 3], [100.0 + x, 0.0, 0.0]];
        let run = move || Run {
            strands: vec![Strand { path: "root/wire".into(), on: None, radius: 1.0, color: [0.2; 3], roughness: 0.5 }],
            // At rest it hangs the lower the farther on: 7 where it was loaded.
            settle: Box::new(move |pose, how, _| {
                std::thread::sleep(Duration::from_millis(if how == How::Whole { 20 } else { 0 }));
                let ([from, to], low) = (ends(pose.params[0]), if how == How::Whole { -0.1 * (60.0 + pose.params[0]) } else { 0.0 });
                let middle = [0.5 * to[0], 0.0, low];
                if pose.params[0] > 45.0 {
                    Err(format!("it needs {:.1} mm more than it has", pose.params[0] - 45.0))
                } else {
                    Ok(vec![vec![Piece { from, to: middle, bend: None }, Piece { from: middle, to, bend: None }]])
                }
            }),
            ends: Box::new(move |pose| vec![ends(pose.params[0])]),
        };
        let opened = Opened {
            runs: Arc::new(Mutex::new(vec![run()])),
            back: Arc::new(Mutex::new(vec![run()])),
            slots: vec![0],
            timeline: None,
            params: vec!["x".into()],
            base: Ctx::new(0.0, vec![10.0]),
            swept: Some((0, Sweep { name: "x".into(), lo: -50.0, hi: 50.0, t: 0.0 })),
            span: Some((0.0, 1.0)),
        };
        let low = |h: &Hanging| -> Vec<f32> { h.at.chunks(PIECES + 1).map(|at| at.iter().map(|p| p[2]).fold(0.0, f32::min)).collect() };
        let mut shown = Vec::new();
        let (hung, said) = opened.rest(&|| false, &mut |h| shown.push(low(&h[0])));
        let rests = |low: &[f32]| -> Vec<usize> {
            let rest = |k: usize| -0.1 * (10.0 + 100.0 * hung[0].times[k]);
            (0..low.len()).filter(|&k| (f64::from(low[k]) - rest(k)).abs() < 0.05).collect()
        };
        let here = hung[0].times.iter().position(|t| *t >= 0.6 - 1e-9).unwrap();
        let (first, last) = (rests(&shown[0]), rests(&low(&hung[0])));
        assert!((here - 3..here + 3).all(|k| first.contains(&k)) && !first.contains(&0), "near ones first, both ways: {first:?} about {here}");
        assert_eq!(last, (0..58).collect::<Vec<_>>(), "all that have a rest, in the end");
        for (at, t) in hung[0].at.chunks(PIECES + 1).zip(&hung[0].times) {
            assert!((f64::from(at[PIECES][0]) - (50.0 + 100.0 * t)).abs() < 1e-3, "it ends in its plug at {t}");
        }
        assert_eq!(said, ["Drawn by a guess at 3 of 61 places from x 46.7 to 50.0: wire wire. No rest found, and it is shortest at x 50.0: it needs 5.0 mm more than it has"]);
    }

    /// A bar's end goes down a little a picture, and the wire on it snaps from over it to under: in the film it goes over in
    /// a few pictures, its ends on their plugs all the while; and a shot begins with it where it rests.
    #[test]
    fn a_wire_that_snaps_is_seen_to_swing_over_in_a_film() {
        let ends = |x: f64| [[0.0; 3], [100.0, 0.0, -x]];
        let middle = |x: f64| [50.0, 0.0, if x < 5.0 { 10.0 } else { -10.0 } - 0.5 * x];
        let run = Run {
            strands: vec![Strand { path: "root/wire".into(), on: None, radius: 1.0, color: [0.2; 3], roughness: 0.5 }],
            settle: Box::new(move |pose, _, _| {
                let ([from, to], m) = (ends(pose.params[0]), middle(pose.params[0]));
                Ok(vec![vec![Piece { from, to: m, bend: None }, Piece { from: m, to, bend: None }]])
            }),
            ends: Box::new(move |pose| vec![ends(pose.params[0])]),
        };
        let opened = Opened {
            runs: Arc::new(Mutex::new(vec![run])),
            back: Default::default(),
            slots: vec![0],
            timeline: None,
            params: vec!["x".into()],
            base: Ctx::new(0.0, vec![0.0]),
            swept: Some((0, Sweep { name: "x".into(), lo: 0.0, hi: 20.0, t: 0.0 })),
            span: Some((0.0, 1.0)),
        };
        let mut strands = Strands::new(opened, Arc::new(|| ())).unwrap().unwrap();
        let mut highest = |x: usize, first: bool| {
            strands.next_picture(first, 4);
            strands.follow(x as f64 / 20.0, None).unwrap();
            assert!(strands.follow(x as f64 / 20.0, None).is_none(), "one picture's samples are of one shape");
            let at = &strands.jobs[0].drawn[0].at;
            assert!(norm(sub(at[PIECES], ends(x as f64)[1])) < 1e-9, "its end is on its plug");
            at[PIECES / 2][2] - (-0.5 * x as f64)
        };
        let over: Vec<f64> = (0..12).map(|x| highest(x, x == 0)).collect();
        assert!(over[..5].iter().all(|z| (z - 10.0).abs() < 0.5) && over[8..].iter().all(|z| (z + 10.0).abs() < 0.5), "{over:?}");
        assert!(over[4..9].windows(2).all(|w| w[1] < w[0]), "{over:?}");
        assert!((highest(0, true) - 10.0).abs() < 0.1, "a shot begins at rest");
    }
}
