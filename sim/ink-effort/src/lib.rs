//! The effort plug: what an actuator (a joint with `effort-limits`) needs
//! through the written motion, as facts for the claims core, read off one
//! ink-dynamics run (`ink_dynamics::read_kinematic`) started the first time
//! an effort or load is asked and kept.
//!
//! On an actuator at path P: `peak-torque on P` (N*mm) and
//! `speed-at-peak-torque on P` (deg/s) where it turns, `peak-force on P` (N)
//! and `speed-at-peak-force on P` (mm/s) where it slides; each a size, in
//! the solver's units, which are the language's. Each moment read is a tool
//! of its own (`Effort::at`): signed `torque`/`force` and `speed` on P and on
//! a frame of its part (`P shaft`), and on loaded parts `radial-load`,
//! `axial-load`, a guide's `four-way-load`, `moment-x|y|z` (about the
//! instance's own axes, a guide's at its load frame), a
//! support's share, and `tension` on a coupling's part.
//!
//! A peak's band is the solver's own (`Model::effort_band`) plus, upward
//! over a motion, `ink_dynamics::OFF_LINE` (4%) of the peak: the solver
//! picks moments so an effort lies within that of the line through its
//! neighbours, so a rating within 4% above the peak read is not settled
//! where `ink require`, reading moments alone, says it holds. A moment's
//! speed band reaches its neighbours' speeds, and what its drive's rate can
//! be between them (`between`). Beside a step the run does not follow
//! (unchecked, loose) an effort or load is open, and a peak's band has no
//! top.
//!
//! A speed needs no mass and no gravity: before any effort is asked it is
//! read off the drives at moments of the motion's own (`Kin`). An effort or
//! load needs a gravity and the masses it rests on; a massless moving body
//! opens only the facts it would change, naming the body. A ranged param the
//! model reads opens every fact: one value says nothing of the range.

mod between;
mod books;
mod load;
mod moment;
mod num;
mod reports;
mod span;

use ink_claims::{About, Claims, Covers, Fact, Strength, Tool, Unavailable, Unsettled, Verdict};
use ink_dynamics::{BEARING_OPEN, Moment, OFF_LINE, Read};
use ink_lang::view::ModelView;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

pub struct Effort<'a> {
    view: &'a RefCell<ModelView>,
    target: String,
    /// Path, whether it turns, and the frames of the part it moves.
    actuators: Vec<(String, bool, Vec<String>)>,
    /// Path, frames of the part it moves, axis.
    joints: Vec<(String, Vec<String>, usize)>,
    /// An actuator part's frame in its joint's frame (R row major, then T), by (actuator, frame); constant placements only.
    placed: HashMap<(String, String), [f64; 12]>,
    /// A guide's load frame in its slide's frame. None for a guide whose frame cannot be used.
    guides: HashMap<String, Option<[f64; 12]>>,
    /// Named guides with a fixed load frame. The statics split checks alignment with the slide.
    guide_supports: HashSet<(usize, usize)>,
    /// Coupling ends: where a `tension` is offered.
    ends: Vec<String>,
    /// Per joint: its drive's rate as a field of t, and whether it turns.
    moved: Vec<(Option<ink_dynamics::Rate>, bool)>,
    /// Per joint: its drive (the node its rate is of), and its speed's interval bound, compiled when first asked.
    drives: Vec<ink_dynamics::Rate>,
    bounds: Vec<OnceCell<ink_dynamics::SpeedBound>>,
    /// What a joint's speed can be over a step, by (joint, the step's ends' bits): `Effort::between`.
    speeds: RefCell<HashMap<(usize, u64, u64), Option<(f64, f64)>>>,
    /// Reactions divided among supports, less `(by PATH)` self-divisions, which are the joint's own.
    divided: Vec<ink_dynamics::Divided>,
    reactions: RefCell<HashMap<(String, usize), Result<([f64; 3], [f64; 3]), String>>>,
    shares: RefCell<HashMap<(usize, usize), Result<(Vec<[f64; 6]>, Option<f64>), String>>>,
    run: OnceCell<Result<Read, String>>,
    unfollowed: OnceCell<Unfollowed>,
    /// When each moment of the run is.
    times: OnceCell<Vec<f64>>,
    runs: Cell<usize>,
    books: OnceCell<books::Books>,
    /// Joint-moments `books` balanced apart from the solve, forces then moments.
    balanced: Cell<usize>,
    balanced_moments: Cell<usize>,
    left: RefCell<HashMap<usize, Vec<String>>>,
    rates: Vec<Option<ink_dynamics::Rate>>,
    kin: OnceCell<Option<Kin>>,
    lacking: RefCell<HashMap<usize, Option<String>>>,
    massless: RefCell<HashMap<usize, Option<String>>>,
    peaks: OnceCell<Vec<f64>>,
    /// By part: the turning joint on whose axis it sits, and the other rated parts there (`ink_dynamics::sits_on`).
    sits: RefCell<HashMap<String, Option<(String, Vec<String>)>>>,
}

/// The written motion at moments of its own, read off the drives alone: no mass or gravity needed.
struct Kin {
    t: Vec<f64>,
    rate: Vec<Vec<f64>>,
    span: Option<(f64, f64)>,
}

const KIN_STEPS: usize = 64;

/// One moment of an effort's run, as a tool (`Effort::at`).
pub struct AtMoment<'a> {
    effort: &'a Effort<'a>,
    moment: usize,
    /// Made before the run: its moment is `Kin`'s, not the run's.
    early: bool,
}

impl<'a> Effort<'a> {
    /// The plug for assembly or instance path `target`. Solves nothing.
    pub fn new(view: &'a RefCell<ModelView>, target: &str) -> Result<Effort<'a>, String> {
        let mut actuators: Vec<(String, bool, Vec<String>)> = vec![];
        let mut rates = vec![];
        let mut joints: Vec<(String, Vec<String>, usize)> = vec![];
        let mut placed = HashMap::new();
        let mut guides = HashMap::new();
        let mut moved = vec![];
        let mut drives = vec![];
        let ctx = view.borrow().ctx.clone();
        let doc = &mut view.borrow_mut().doc;
        let items = doc.items(target)?;
        for link in items.iter().flat_map(|item| &item.links) {
            let Some(joint) = link.joint.as_ref().filter(|_| !joints.iter().any(|(path, ..)| *path == link.path)) else { continue };
            let body = items.iter().find(|item| item.label == link.path).and_then(|item| item.instance.as_ref()).and_then(|(name, _)| doc.body(name));
            let frames: Vec<String> = body.map_or(vec![], |b| b.frames.iter().map(|f| f.0.clone()).collect());
            let is_actuator = ink_dynamics::joint::effort(joint).is_some();
            if is_actuator {
                let num = |x: &ink_lang::Xf| -> Option<[f64; 12]> { Some(ink_dynamics::placement_at(doc, x, &ctx)).filter(|v| v.iter().all(|e| e.is_finite())) };
                if let (Some(b), Some(below)) = (body, num(&joint.below)) {
                    for (name, x) in &b.frames {
                        if let Some(f) = num(x) {
                            let at = |e: &[f64; 12], i: usize, j: usize| e[3 * i + j];
                            let mut out = [0.0; 12];
                            for i in 0..3 {
                                for j in 0..3 {
                                    out[3 * i + j] = (0..3).map(|k| at(&below, i, k) * at(&f, k, j)).sum();
                                }
                                out[9 + i] = (0..3).map(|k| at(&below, i, k) * f[9 + k]).sum::<f64>() + below[9 + i];
                            }
                            placed.insert((link.path.clone(), name.clone()), out);
                        }
                    }
                }
            }
            if !joint.turn
                && let Some(b) = body.filter(|b| load::is_guide(doc, b))
            {
                let load = b.frames.iter().find(|(name, _)| name == "load").map(|(_, x)| *x);
                let frame = load.and_then(|x| {
                    let local = doc.compose(&x, &joint.below);
                    load::fixed_frame(doc, &ctx, &local)
                });
                guides.insert(link.path.clone(), frame.filter(|f| (0..3).all(|i| (f[3 * i].abs() - if i == joint.axis { 1.0 } else { 0.0 }).abs() <= ink_lang::view::RIGID)));
            }
            let rate = ink_dynamics::drive_rate(doc, joint);
            if is_actuator {
                actuators.push((link.path.clone(), joint.turn, frames.clone()));
                rates.push(rate);
            }
            joints.push((link.path.clone(), frames, joint.axis));
            moved.push((rate, joint.turn));
            drives.push(joint.drive);
        }
        let divided: Vec<_> = ink_dynamics::divided(doc).into_iter().filter(|d| d.supports != [d.path.clone()]).collect();
        let mut guide_supports = HashSet::new();
        for (d, division) in divided.iter().enumerate() {
            if !joints.iter().zip(&moved).any(|((path, ..), (_, turn))| path == &division.path && !turn) {
                continue;
            }
            for (k, path) in division.supports.iter().enumerate() {
                if division.guides[k] && load::fixed_support(doc, &ctx, path) {
                    guide_supports.insert((d, k));
                }
            }
        }
        let ends = ink_dynamics::coupling::related(doc, target).iter().filter(|r| r.couple.is_some()).flat_map(|r| [r.a.clone(), r.b.clone()]).collect();
        Ok(Effort {
            view,
            target: target.into(),
            actuators,
            joints,
            placed,
            guides,
            guide_supports,
            bounds: drives.iter().map(|_| OnceCell::new()).collect(),
            moved,
            drives,
            speeds: RefCell::default(),
            ends,
            divided,
            reactions: RefCell::default(),
            shares: RefCell::default(),
            run: OnceCell::new(),
            unfollowed: OnceCell::new(),
            times: OnceCell::new(),
            runs: Cell::new(0),
            books: OnceCell::new(),
            balanced: Cell::new(0),
            balanced_moments: Cell::new(0),
            left: RefCell::default(),
            rates,
            kin: OnceCell::new(),
            lacking: RefCell::default(),
            massless: RefCell::default(),
            peaks: OnceCell::new(),
            sits: RefCell::default(),
        })
    }

    /// Each run moment's weight in a midpoint-rule mean over the motion (0 at the span's ends); empty with
    /// no span or no run. Starts the run. A step the run reads no moment of (unchecked) is weighed on the
    /// moments either side, half each, whose facts reach over it (or are open beside it, `beside_gap`): the
    /// weights fill the span.
    pub fn steps(&self) -> Vec<f64> {
        let Ok(run) = self.run() else { return vec![] };
        let Some(steps) = run.steps.as_ref().filter(|_| run.span.is_some()) else { return vec![] };
        let mut weights: Vec<f64> = run.at.iter().map(|(step, _)| *step).collect();
        for &(a, b) in &steps.unchecked {
            let before = run.at.iter().rposition(|(_, m)| m.t <= a);
            let after = run.at.iter().position(|(_, m)| m.t >= b);
            match (before, after) {
                (Some(i), Some(k)) => {
                    weights[i] += 0.5 * (b - a);
                    weights[k] += 0.5 * (b - a);
                }
                (Some(i), None) | (None, Some(i)) => weights[i] += b - a,
                (None, None) => {}
            }
        }
        weights
    }

    /// The parts the model puts a rateable demand on, each with why: actuators, coupling ends, and named
    /// supports. Solves nothing.
    pub fn loaded(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self.actuators.iter().map(|(path, ..)| (path.clone(), "it drives the motion".to_string())).collect();
        let doc = &mut self.view.borrow_mut().doc;
        for related in ink_dynamics::coupling::related(doc, &self.target).iter().filter(|r| r.couple.is_some()) {
            for (part, other) in [(&related.a, &related.b), (&related.b, &related.a)] {
                out.push((part.clone(), format!("a coupling passes force between it and {other}")));
            }
        }
        for division in &self.divided {
            out.extend(division.supports.iter().map(|s| (s.clone(), format!("it holds what {} carries", division.path))));
        }
        let mut seen: Vec<(String, String)> = vec![];
        for (path, why) in out {
            if !seen.iter().any(|(p, _)| *p == path) {
                seen.push((path, why));
            }
        }
        seen
    }

    pub fn weighs(&self) -> bool {
        ink_dynamics::gravity(&self.view.borrow().doc).is_some()
    }

    pub fn runs(&self) -> usize {
        self.runs.get()
    }

    /// The tool for moment `moment`, None past the last. Starts nothing: before the run the moments are
    /// `Kin`'s; an effort asked at one starts the run, whose moments then count (both start at the span's start).
    pub fn at(&'a self, moment: usize) -> Option<AtMoment<'a>> {
        let (known, early) = match self.run.get() {
            Some(Ok(run)) => (run.at.len(), false),
            _ => (self.kin().map_or(1, |kin| kin.t.len()), true),
        };
        (moment < known).then_some(AtMoment { effort: self, moment, early })
    }

    /// None where a rate reads a solve or simulation, or is not finite. Where one reads a ranged param it is at one value of that: `reads_ranged` says so.
    fn kin(&self) -> Option<&Kin> {
        self.kin
            .get_or_init(|| {
                let view = &*self.view.borrow();
                let rates: Vec<ink_dynamics::Rate> = self.rates.iter().copied().collect::<Option<_>>()?;
                let span = view.motion.or(view.doc.t_span);
                let t: Vec<f64> = match span {
                    Some((a, b)) => {
                        let h = (b - a) / KIN_STEPS as f64;
                        std::iter::once(a).chain((0..KIN_STEPS).map(|i| a + h * (i as f64 + 0.5))).chain([b]).collect()
                    }
                    None => vec![view.ctx.t],
                };
                let at = |t: f64| -> Vec<f64> {
                    let ctx = ink_dynamics::Ctx { t, ..view.ctx.clone() };
                    rates.iter().map(|&rate| view.doc.scalar(rate, &ctx)).collect()
                };
                let by_moment: Vec<Vec<f64>> = t.iter().map(|&t| at(t)).collect();
                let rate: Vec<Vec<f64>> = (0..rates.len()).map(|k| by_moment.iter().map(|m| m[k]).collect()).collect();
                rate.iter().flatten().all(|x| x.is_finite()).then_some(Kin { t, rate, span })
            })
            .as_ref()
    }

    /// Whether a rate reads a param that is ranged: one value of it says nothing of the rest. (A range that only something else reads is none of its.)
    pub(crate) fn reads_ranged(&self, rate: ink_dynamics::Rate) -> bool {
        let view = self.view.borrow();
        !view.ctx.p_spans.is_empty() && view.doc.params_read(&[rate]).iter().any(|&k| view.ctx.p_spans.get(k as u32).is_some())
    }

    /// Why an early tool's `Kin` moment has no run fact of the same index (they coincide only at the
    /// span's start), so no speed of one moment is read beside an effort of another.
    fn other_moment(&self, run: &Read, moment: usize) -> Option<String> {
        let kin = self.kin.get()?.as_ref()?;
        let same = moment == 0 && run.at.first().is_some_and(|(_, m)| m.t == kin.t[0]);
        (!same).then(|| {
            format!(
                "this moment (t = {}) was read from the written motion alone, before any effort was asked; the efforts' run reads moments of its own. \
                 Ask the motion's moments in order from the first",
                kin.t.get(moment).copied().unwrap_or(f64::NAN)
            )
        })
    }

    fn run(&self) -> &Result<Read, String> {
        self.run.get_or_init(|| {
            self.runs.set(self.runs.get() + 1);
            let view = &mut *self.view.borrow_mut();
            let span = view.motion.or(view.doc.t_span);
            ink_dynamics::read_kinematic(view, &self.target, span).map_err(|e| e.message)
        })
    }

    /// The actuator at `on` (its path, or with `frames` a frame of its part): (path, effort name, effort unit, rate unit).
    fn asked(&self, on: &str, frames: bool) -> Option<(&str, &'static str, &'static str, &'static str)> {
        let (path, turn, _) = self.actuators.iter().find(|(path, _, has)| path == on || (frames && on_frame(on, path, has)))?;
        Some(if *turn { (path, "torque", "N*mm", "deg/s") } else { (path, "force", "N", "mm/s") })
    }

    /// Why the run has no effort of actuator `k`: no gravity, mass or installed tension.
    fn lacks(&self, run: &Read, k: usize) -> Option<String> {
        if run.weightless {
            return Some(ink_dynamics::no_gravity().message);
        }
        let mut lacking = self.lacking.borrow_mut();
        lacking
            .entry(k)
            .or_insert_with(|| {
                let without = run.model.blocked(k);
                (!without.is_empty())
                    .then(|| format!("these moving bodies its effort rests on have no mass: {}: {}", run.model.massless_said(&without), ink_dynamics::NO_MASS))
                    .or_else(|| run.model.missing_effort_pretension(k).filter(|_| !run.at.iter().any(|(_, m)| m.invalid_motion.is_some())).map(|r| r.why))
            })
            .clone()
    }

    /// The massless moving bodies reaction `r` rests on, said.
    fn massless_under(&self, run: &Read, r: usize) -> Option<String> {
        let mut massless = self.massless.borrow_mut();
        massless
            .entry(r)
            .or_insert_with(|| {
                let without = run.model.blocks_reaction(r);
                (!without.is_empty()).then(|| run.model.massless_said(&without))
            })
            .clone()
    }

    fn peak(&self, run: &Read, k: usize) -> f64 {
        self.peaks.get_or_init(|| (0..run.model.actuators.len()).map(|a| run.at.iter().map(|(_, m)| m.effort[a].abs()).fold(0.0, f64::max)).collect())[k]
    }

    /// The run, actuator `path`'s index in it and the fact's common notes; or the fact opened with why.
    /// `effort`: an effort is asked, not a speed.
    fn begun(&self, about: &About, path: &str, unit: &str, effort: bool) -> Result<(&Read, usize, Fact), Fact> {
        let mut fact = Fact { about: about.clone(), unit: unit.into(), from: format!("ink effort on {}", self.target), ..Fact::default() };
        let (outside, undecided) = (Verdict::NotAvailable(Unavailable::Outside), Verdict::NotSettled(Unsettled::Undecided));
        if effort && ink_dynamics::gravity(&self.view.borrow().doc).is_none() {
            return Err(open_fact(fact, Verdict::NotSettled(Unsettled::Lacks), ink_dynamics::no_gravity().message));
        }
        let run = match self.run() {
            Ok(run) => run,
            Err(why) if ink_dynamics::gravity(&self.view.borrow().doc).is_none() => return Err(open_fact(fact, Verdict::NotSettled(Unsettled::Lacks), why.clone())),
            Err(why) => return Err(open_fact(fact, undecided, why.clone())),
        };
        let Some(k) = run.model.actuators.iter().position(|a| a.path == path) else {
            return Err(open_fact(fact, outside, "the run names no such actuator".into()));
        };
        if let Some(why) = self.ranged(run) {
            return Err(open_fact(fact, outside, why));
        }
        if let Some(why) = self.lacks(run, k).filter(|_| effort) {
            return Err(open_fact(fact, Verdict::NotSettled(Unsettled::Lacks), why));
        }
        match &run.sprung[k] {
            Err(why) => return Err(open_fact(fact, undecided, format!("refused: {why}"))),
            Ok(true) => return Err(open_fact(fact, outside, "its effort is its spring's in a simulation, whose moments this plug does not read".into())),
            Ok(false) => {}
        }
        fact.strength = Some(Strength::Estimated);
        let mut left = self.left.borrow_mut();
        let left = left.entry(k).or_insert_with(|| {
            let mut left = vec![];
            if let Some(steps) = &run.steps {
                let mut gaps: Vec<(f64, f64)> = steps.unchecked.iter().chain(&steps.loose).chain(&run.gaps[k]).copied().collect();
                gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
                left.extend(ink_lang::motion::not_followed(&strays(run), &gaps));
            }
            left.extend(unsettled_masses(run));
            left
        });
        fact.left_out
            .extend(left.iter().cloned().chain([run.model.effort_wires(k), run.model.effort_wires_off(k), run.model.effort_friction(k)].into_iter().flatten().filter(|_| effort)));
        fact.notes.push(run.method.into());
        Ok((run, k, fact))
    }

    /// Why run moment `moment` says nothing of what lies beside it: a step the run does not follow
    /// (`unfollowed`) lies between it and a neighbour (the span's end, past the first or last), where its
    /// band, of the moments the run reads, bounds nothing.
    fn beside_gap(&self, run: &Read, moment: usize) -> Option<String> {
        let (span, gaps) = (run.span?, self.unfollowed(run));
        let t = |i: usize| run.at.get(i).map(|(_, m)| m.t);
        let before = moment.checked_sub(1).and_then(t).unwrap_or(span.0);
        let after = t(moment + 1).unwrap_or(span.1);
        let begun = gaps.reach.partition_point(|g| g.0 <= after);
        (begun > 0 && gaps.reach[begun - 1].1 >= before).then(|| gaps.why.clone()).flatten()
    }

    fn times(&self, run: &Read) -> &[f64] {
        self.times.get_or_init(|| run.at.iter().map(|(_, m)| m.t).collect())
    }

    fn unfollowed(&self, run: &Read) -> &Unfollowed {
        self.unfollowed.get_or_init(|| {
            let mut gaps: Vec<(f64, f64)> = run.steps.iter().flat_map(|s| s.unchecked.iter().chain(&s.loose)).copied().collect();
            gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
            let why = ink_lang::motion::not_followed(&strays(run), &gaps);
            let mut most = f64::NEG_INFINITY;
            gaps.iter_mut().for_each(|g| {
                most = most.max(g.1);
                g.1 = most;
            });
            Unfollowed { reach: gaps, why }
        })
    }

    /// The run for a load or tension, or `fact` opened: no gravity, run failed, or a ranged param read.
    fn run_weighted(&self, fact: Fact) -> Result<(&Read, Fact), Fact> {
        let lacks = Verdict::NotSettled(Unsettled::Lacks);
        let no_gravity = || format!("nothing states it, and the model does not work it out: {}", ink_dynamics::no_gravity().message);
        if ink_dynamics::gravity(&self.view.borrow().doc).is_none() {
            return Err(open_fact(fact, lacks, no_gravity()));
        }
        let run = match self.run() {
            Ok(run) => run,
            Err(why) => return Err(open_fact(fact, Verdict::NotSettled(Unsettled::Undecided), why.clone())),
        };
        if let Some(why) = self.ranged(run) {
            return Err(open_fact(fact, Verdict::NotAvailable(Unavailable::Outside), why));
        }
        if run.weightless {
            return Err(open_fact(fact, lacks, no_gravity()));
        }
        Ok((run, fact))
    }

    /// Moment `moment` of `run`, or `fact` opened (early mismatch, unsolved); None past the last.
    fn moment_of<'r>(&self, run: &'r Read, fact: Fact, moment: usize, early: bool) -> Option<Result<(&'r Moment, Fact), Fact>> {
        if let Some(why) = self.other_moment(run, moment).filter(|_| early) {
            return Some(Err(open_fact(fact, Verdict::NotSettled(Unsettled::Undecided), why)));
        }
        let m = &run.at.get(moment)?.1;
        if let Some(why) = &m.unsolved {
            return Some(Err(open_fact(fact, Verdict::NotSettled(Unsettled::Undecided), format!("refused at t {}: {why}", m.t))));
        }
        Some(Ok((m, fact)))
    }

    /// Why the run, at one value of each param, says nothing of a ranged param its model reads.
    fn ranged(&self, run: &Read) -> Option<String> {
        let view = self.view.borrow();
        if view.ctx.p_spans.is_empty() {
            return None;
        }
        let ranged: Vec<String> = (run.model.reads.iter().chain(&run.model.reads_carried))
            .filter_map(|name| Some((name, view.ctx.p_spans.get(view.doc.param_index(name)? as u32)?)))
            .map(|(name, (low, high))| format!("'{name}' ({low} to {high})"))
            .collect();
        (!ranged.is_empty()).then(|| {
            format!(
                "it is found at one value of each param, and its model reads ranged {}: that value says nothing of the rest of the range. Ask at one value (--param NAME=V)",
                ranged.join(", ")
            )
        })
    }
}

// A negative power at the drive means the load is doing work on it.
// A lossless solution is then no lower bound on the effort. A screw
// can even lock and require the motor to drive in the other direction.
fn backdriven(run: &Read, k: usize, m: &Moment, unit: &str) -> Option<String> {
    let effort = m.effort[k];
    if !run.model.backdriven(k, m) {
        return None;
    }
    let losses = run.model.unknown_losses(k, m);
    if losses.is_empty() {
        return None;
    }
    let why = if losses.iter().any(|n| n.ends_with(" (lead-screw)")) {
        "Without the screw’s efficiency Ink cannot tell whether the motor brakes or must push the load along."
    } else {
        "With no losses the load drives the motor. Give the transmission’s efficiency to find the motor effort."
    };
    Some(format!("{why} With no loss in {}, the effort would be {effort:.3} {unit} at t = {}.", losses.join(", "), m.t))
}

impl Tool for Effort<'_> {
    fn measures(&self) -> Option<ink_claims::Worse> {
        Some(ink_claims::Worse::More)
    }

    fn ask(&self, about: &About, _: &mut Claims) -> Option<Fact> {
        let (path, effort, unit, rate_unit) = self.asked(&about.on, false)?;
        let speed = about.what == format!("speed-at-peak-{effort}");
        if !speed && about.what != format!("peak-{effort}") {
            return None;
        }
        let (run, k, mut fact) = match self.begun(about, path, if speed { rate_unit } else { unit }, true) {
            Ok(begun) => begun,
            Err(open) => return Some(open),
        };
        if let Some((t, why)) = run.at.iter().find_map(|(_, m)| Some((m.t, run.model.refusal_lossless(k, m)?))) {
            return Some(open_fact(fact, Verdict::NotSettled(Unsettled::Undecided), format!("refused at t {t}: {why}")));
        }
        if let Some(why) = run.at.iter().find_map(|(_, m)| backdriven(run, k, m, unit)) {
            return Some(open_fact(fact, Verdict::NotSettled(Unsettled::Lacks), why));
        }
        let m = &run.at.iter().max_by(|x, y| x.1.effort[k].abs().total_cmp(&y.1.effort[k].abs())).expect("a run reads a moment").1;
        let (peak, rate) = (m.effort[k], m.rate[k]);
        // Where the run does not follow a step, the peak may lie there, at any size and speed: no less than
        // the moments' peak, with no top.
        let unfollowed = &self.unfollowed(run).why;
        if let Some(why) = unfollowed.clone().filter(|_| speed) {
            return Some(open_fact(fact, Verdict::NotSettled(Unsettled::Undecided), format!("the peak may lie where the run does not read it: {why}")));
        }
        fact.covers = vec![("t".into(), if run.span.is_some() { Covers::These(run.at.len()) } else { Covers::One })];
        fact.notes.push(format!("the peak is {peak} at t {}, moving at {rate}, in the solver's units", m.t));
        if speed {
            fact.value = Some(rate.abs());
        } else {
            fact.value = Some(peak.abs());
            let off = run.at.iter().map(|(_, m)| run.model.effort_band(k, m)).fold(0.0, f64::max);
            let between = if run.span.is_some() { OFF_LINE * peak.abs() } else { 0.0 };
            // Only an opposing moment can reduce the observed peak.
            // A vertical lift already over its rating stays overloaded.
            let mut lower = 0.0f64;
            let (mut wires, mut open) = (0.0f64, peak.abs());
            for (_, m) in &run.at {
                let [less, more] = run.model.wire_effect(k, m).unwrap_or_default();
                let [least, most] = run.model.effort_ends(k, m);
                lower = lower.max((least - less).max(-most - more) - off);
                open = open.max(-least).max(most);
                wires = wires.max(less).max(more);
            }
            fact.band = (off > 0.0 || between + wires > 0.0 || lower < peak.abs() || open > peak.abs()).then_some((lower, open + off + between + wires));
            fact.notes.extend((between > 0.0).then(between_note).into_iter().chain((wires > 0.0).then(|| wires_note(wires))));
            fact.notes.extend(run.model.screw_note(k).or_else(|| (open - peak.abs() > off).then(|| BEARING_OPEN.into())));
            if let Some(why) = unfollowed {
                fact.band = Some((lower, f64::INFINITY));
                fact.notes.push(format!("its band has no top: the peak may lie where the run does not read it, at any size: {why}"));
            }
        }
        Some(fact)
    }
}

fn between_note() -> String {
    format!("between the moments read nothing is bounded: they are chosen so that a peak is read at most {}% low, which its band's upper end allows", 100.0 * OFF_LINE)
}

/// Describe the largest change in either direction, including the case of unknown support.
fn wires_note(wires: f64) -> String {
    if wires.is_infinite() {
        return "No finite allowance for omitted wire weight is available.".into();
    }
    format!("The largest estimated change from the omitted wire load is {} in the effort units.", ink_lang::claims::sig(wires))
}

fn within(on: &str, path: &str) -> bool {
    on == path || on.strip_prefix(path).is_some_and(|rest| rest.starts_with(['/', ' ']))
}

fn on_frame(on: &str, path: &str, frames: &[String]) -> bool {
    on.strip_prefix(path).and_then(|rest| rest.strip_prefix(' ')).is_some_and(|frame| frames.iter().any(|f| f == frame))
}

fn open_fact(mut fact: Fact, why: Verdict, note: String) -> Fact {
    (fact.held, fact.strength, fact.notes) = (Some(why), None, vec![note]);
    fact
}

/// A moment's speed band: to its speed at the moments before and after, and past them where what it can be
/// between them (`Effort::between`, interval bounds over each step) reaches further than their rounding.
fn speed_band(fact: &mut Fact, speed: f64, near: impl Iterator<Item = f64>, between: Option<(f64, f64)>) {
    fact.notes.push("Kinematic rate only. A speed within limits does not verify loaded motion.".into());
    let (low, high) = near.fold((speed, speed), |(low, high), r| (low.min(r), high.max(r)));
    if low < high {
        fact.band = Some((low, high));
        fact.notes.push("its band reaches to its speed at the moments before and after".into());
    }
    // Rounding is of the largest speed either reads: a bound's outward rounding at the flick's peak is not past
    // its neighbours' 0 at rest.
    let (least, most) = between.map_or((low, high), |(a, b)| {
        let off = between::eps((low.min(a), high.max(b)));
        (if a < low - off { a } else { low }, if b > high + off { b } else { high })
    });
    if (least, most) != (low, high) {
        fact.band = Some((least, most));
        fact.notes.push(format!(
            "and past them, from {} to {}: what the rate of its drive can be at any moment between them, bounded by intervals over each step",
            num::floor3(least),
            num::ceil3(most)
        ));
    }
}

/// Why a speed has no band between the moments read: its drive may jump in `step`.
fn jump_note((a, b): (f64, f64)) -> String {
    format!(
        "its drive may jump between t {} and {}: a step in position is a speed without bound, which no rate read at moments shows. Write the move over a time of its own",
        num::round3(a),
        num::round3(b)
    )
}

/// The steps the run does not follow, by time: unchecked (no moment read in them) and loose (still bent at
/// their finest). A limit's own steps (`Read::gaps`) are its effort-limits claim's, not a rating's. Found once
/// a run: every moment of every rating asks.
struct Unfollowed {
    /// Where each begins, and the furthest any up to it reaches.
    reach: Vec<(f64, f64)>,
    why: Option<String>,
}

/// Why a run's steps do not follow it, naming what they do not.
fn strays(run: &Read) -> String {
    ink_lang::motion::model_gap(run.steps.as_ref().map_or(&[], |s| &s.strays))
}

fn unsettled_masses(run: &Read) -> impl Iterator<Item = String> + '_ {
    run.model.unsettled.iter().chain(&run.model.unsettled_carried).map(|m| format!("a mass that did not settle: {m}"))
}
