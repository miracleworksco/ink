//! Several motors reading one coordinate. Nothing in that says they are joined: what each carries is its own joint's load,
//! read as a reaction is. Where the lines of declared couplings may pass a load from one to another and statics leaves
//! open how much, those share it by their limits (`split_efforts`). A part that moves with them and that nothing declared
//! carries could load any of them, and neither reading says which: theirs are refused.
//!
//! And a motor whose drive moves with no coordinate at a moment, an arm waiting while others move: what the coordinates need
//! says nothing of what it holds, which is its own joint's load.

use super::couplings::times_up;
use super::drives::{dot_n, effort_split};
use super::{Actuator, Model, Moment, Num, Sets, V3, Wrench};
use ink_core::eval::Ctx;
use ink_core::interval::add_up;
use std::collections::HashSet;
use std::sync::OnceLock;

/// The motors of one set of coordinates, more of them, with its drives of a fixed effort, than the coordinates they move.
pub(super) struct Drives {
    pub(super) axes: Vec<usize>,
    pub(super) motors: Vec<usize>,
    pub(super) held: Vec<usize>,
    /// Some a simulation commands and some not.
    mixed: bool,
    /// What moves with them that no joint, balance or belt carries.
    pub(super) loose: Vec<String>,
    reading: OnceLock<Reading>,
    /// Taken as joined by a test (`joined`).
    #[cfg(test)]
    taken: bool,
}

/// The joint of an actuator that may be read there: one of `Drives`, or one that may stand still while its coordinates move.
pub(super) struct Joint {
    reaction: usize,
    axis: usize,
    /// What is placed or moved with its coordinates, or on it by a formula of t, and may be carried by it or not.
    loose: Vec<String>,
}

enum Reading {
    /// Joined, their couplings leaving open how they share all of it: by their limits.
    Linked,
    /// Each its own joint's, but those joined, which take what is left by their limits.
    Own {
        joined: Vec<usize>,
    },
    /// One motor, and drives of a fixed effort that nothing declared joins to it: what they give is taken to reach it, being all
    /// there is to take it.
    Helped,
    Unknown(String),
}

/// While it lives, models this thread builds take the motors on a coordinate as joined, whatever joins them: tests of the
/// split by limits itself need no couplings.
#[cfg(test)]
pub(crate) fn joined() -> impl Drop {
    struct Joined;
    impl Drop for Joined {
        fn drop(&mut self) {
            JOINED.set(false);
        }
    }
    JOINED.set(true);
    Joined
}

#[cfg(test)]
thread_local!(static JOINED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });

/// How many of the motors' directions are independent, their coordinates' units divided out.
fn rank(rows: &[Vec<f64>], axes: &[usize]) -> usize {
    let scale: Vec<f64> = axes.iter().map(|&k| rows.iter().map(|r| r[k].abs()).fold(0.0, f64::max)).collect();
    let mut left: Vec<Vec<f64>> = rows
        .iter()
        .map(|r| axes.iter().zip(&scale).map(|(&k, s)| if *s > 0.0 { r[k] / s } else { 0.0 }).collect::<Vec<f64>>())
        .map(|r| {
            let size = r.iter().copied().fold(0.0, f64::hypot);
            r.iter().map(|x| if size > 0.0 { x / size } else { 0.0 }).collect()
        })
        .collect();
    let mut n = 0;
    while let Some((i, size)) = left.iter().map(|r| r.iter().copied().fold(0.0, f64::hypot)).enumerate().max_by(|x, y| x.1.total_cmp(&y.1)).filter(|x| x.1 > 1e-9) {
        let q: Vec<f64> = left.swap_remove(i).iter().map(|x| x / size).collect();
        for r in &mut left {
            let d = dot_n(r, &q);
            r.iter_mut().zip(&q).for_each(|(x, y)| *x -= d * y);
        }
        n += 1;
    }
    n
}

/// Whether more drives move `axes` here than they have directions they move them in, those that move none aside.
fn redundant(rows: &[Vec<f64>], axes: &[usize]) -> bool {
    let moving: Vec<Vec<f64>> = rows.iter().filter(|r| axes.iter().any(|&k| r[k] != 0.0)).cloned().collect();
    moving.len() > 1 && moving.len() > rank(&moving, axes)
}

/// Each set of coordinates with more motors than it has directions they move it in, at any of the moments `at`.
pub(super) fn sharing(actuators: &[Actuator], simulated: &[usize], nq: usize, at: &[Ctx]) -> Vec<Drives> {
    let mut sets = Sets((0..nq).collect());
    for a in actuators {
        sets.join(&a.coupled);
    }
    let root: Vec<usize> = (0..nq).map(|k| sets.find(k)).collect();
    let of = |a: &Actuator| a.coupled.first().map(|&k| root[k]);
    (0..nq)
        .filter(|&k| root[k] == k)
        .filter_map(|k| {
            let axes: Vec<usize> = (0..nq).filter(|&l| root[l] == k).collect();
            let (held, motors): (Vec<usize>, Vec<usize>) = (0..actuators.len()).filter(|&a| of(&actuators[a]) == Some(k)).partition(|&a| actuators[a].held());
            let rows = |c: &Ctx| motors.iter().chain(&held).map(|&a| actuators[a].along.iter().map(|n| n.at(c)).collect()).collect::<Vec<Vec<f64>>>();
            let more = at.iter().map(rows).filter(|r| r.iter().flatten().all(|x| x.is_finite())).any(|r| redundant(&r, &axes));
            let commanded = |a: &usize| (0..nq).filter(|&k| !matches!(actuators[*a].along[k], Num::C(0.0))).all(|k| simulated.contains(&k));
            let of_commands = motors.iter().filter(|a| commanded(a)).count();
            (more && !motors.is_empty() && of_commands < motors.len()).then(|| Drives {
                mixed: of_commands > 0,
                axes,
                motors,
                held,
                loose: Vec::new(),
                reading: OnceLock::new(),
                #[cfg(test)]
                taken: JOINED.get(),
            })
        })
        .collect()
}

/// Whether an actuator reads coordinates, and may move with none of them at some moment.
pub(super) fn may_stand(a: &Actuator) -> bool {
    !a.coupled.is_empty() && a.along.iter().all(|n| !matches!(n, Num::C(x) if *x != 0.0))
}

impl Joint {
    /// Once the reactions are known, each carrying `carried`.
    pub(super) fn of(model: &Model, a: usize, axis: usize, carried: &[HashSet<String>], adrift: &[(String, Vec<usize>)]) -> Option<Joint> {
        let path = &model.actuators[a].path;
        let reaction = model.reactions.iter().position(|r| r.path == *path)?;
        let mut loose: Vec<String> = adrift.iter().filter(|(_, on)| model.own_coords(a).any(|k| on.contains(&k))).map(|(l, _)| l.clone()).collect();
        let on = &carried[reaction];
        loose.extend(model.unlinked.iter().filter(|(p, by)| by.contains(path) && !on.contains(p)).map(|(p, _)| p.clone()));
        // One a formula of t places on it may be elsewhere at some moment: a part a gripper picks up.
        loose.extend(model.driven_by_nothing.iter().filter(|l| on.contains(*l)).cloned());
        loose.sort_unstable();
        loose.dedup();
        Some(Joint { reaction, axis, loose })
    }
}

impl Drives {
    /// Once the reactions are known.
    pub(super) fn finish(&mut self, model: &Model, adrift: &[(String, Vec<usize>)]) {
        #[cfg(test)]
        if self.taken {
            let _ = self.reading.set(Reading::Linked);
        }
        let mut add = |l: &String| {
            if !self.loose.contains(l) {
                self.loose.push(l.clone());
            }
        };
        let mut own = adrift.iter().filter(|(_, on)| on.iter().any(|k| self.axes.contains(k))).peekable();
        match own.peek() {
            Some(_) => own.for_each(|(l, _)| add(l)),
            None => self.motors.iter().chain(&self.held).flat_map(|&a| &model.reactions[model.joint(a).0].moves_with).for_each(&mut add),
        }
        let mine = |by: &[String]| self.motors.iter().any(|&a| by.contains(&model.actuators[a].path));
        model.unlinked.iter().filter(|(_, by)| mine(by)).for_each(|(p, _)| add(p));
    }
}

/// What a motor's effort is read from: its and others' joints' loads, each by a weight.
pub(super) type Joints = Vec<(usize, f64)>;

pub(super) struct Read {
    pub(super) a: usize,
    pub(super) effort: f64,
    pub(super) joints: Joints,
    pub(super) pm: Vec<f64>,
}

impl Model {
    /// The reaction and axis of the joint actuator `a` is read at.
    pub(super) fn joint(&self, a: usize) -> (usize, usize) {
        let j = self.joints[a].as_ref().expect("a motor read at its joint");
        (j.reaction, j.axis)
    }

    /// Whether actuator `a`, moving by `along` with each coordinate, moves with none of them here: nothing they need is its.
    fn stands(&self, a: usize, along: &[f64]) -> bool {
        self.joints[a].is_some() && !self.commanded(a) && along.iter().all(|x| *x == 0.0)
    }

    pub(super) fn drives_of(&self, a: usize) -> Option<&Drives> {
        self.drives.iter().find(|d| d.motors.contains(&a))
    }

    fn reading<'a>(&self, d: &'a Drives, t: f64) -> &'a Reading {
        ink_kernel::once::get_or_compute(&d.reading, || {
            let at = self.span.map_or(vec![t], |(a, b)| [0.137, 0.5, 0.811].map(|x| a + x * (b - a)).to_vec());
            let still = vec![false; self.groups.len()];
            let moments: Vec<Moment> = at.iter().map(|&t| self.compute_raw(t, self.ctx(t), &still, None, &[], &[]).0).collect();
            let apart = "give each group of motors that moves on its own a coordinate of its own (an argument of its own, passed the same motion)";
            let all = self.named(&d.motors);
            if d.mixed {
                return Reading::Unknown(format!("the simulation commands some of {all}, which move one coordinate, and not others, so what these carry is not known"));
            }
            let one = d.motors.len() == 1;
            if !d.loose.is_empty() && !one {
                let (rest, moves, it) = match &d.loose[..] {
                    [one] => (one.clone(), "moves", "it"),
                    all => (all.join(", "), "move", "each"),
                };
                return Reading::Unknown(format!(
                    "{rest} {moves} with the coordinate {all} read ({}), and nothing declared carries {it}, so which of them does is not known, nor what any gives: \
                     place {it} on the frame of the part that carries it, or give {it} a joint of its own (a slide or a turn with no effort-limits) and declare \
                     what drives that (relate A B KIND: a screw, a rack, a belt from each motor that does; where more than one motor drives it, \
                     (share 1) on each such coupling, or its weight, says how they split it)",
                    self.on(d)
                ));
            }
            let rows = |m: &Moment, of: &[usize]| rank(&of.iter().map(|&a| m.bm[a].clone()).collect::<Vec<_>>(), &d.axes);
            // By moment: which of them an open tension reaches, whether that is all statics leaves open of what they share, and
            // whether they move all their coordinates' motions.
            let of_open: Vec<(Vec<usize>, bool, bool)> = moments
                .iter()
                .map(|m| {
                    let all: Vec<usize> = d.motors.iter().chain(&d.held).copied().collect();
                    let by = self.open_shares(m, &all.iter().map(|&a| self.joint_of(a)).collect::<Vec<_>>());
                    let reached: Vec<usize> = all.iter().zip(&by).filter(|(_, r)| r.iter().any(|x| *x != 0.0)).map(|x| *x.0).collect();
                    let open = rank(&by, &(0..by.first().map_or(0, Vec::len)).collect::<Vec<_>>());
                    let joined: Vec<usize> = reached.iter().copied().filter(|a| d.motors.contains(a)).collect();
                    let moves = rows(m, &joined) == rows(m, &d.motors);
                    (joined, open + rows(m, &reached) == reached.len(), moves)
                })
                .collect();
            let (joined, whole, moves) = of_open[0].clone();
            if one {
                let joined = of_open.iter().all(|(joined, whole, _)| !joined.is_empty() && *whole);
                return if joined { Reading::Linked } else { Reading::Helped };
            }
            if of_open.iter().any(|x| *x != of_open[0]) {
                return Reading::Unknown(format!("which of {all} the couplings declared join changes with the motion: {apart}"));
            }
            if joined.is_empty() {
                return Reading::Own { joined };
            }
            if whole && joined.len() == d.motors.len() {
                return Reading::Linked;
            }
            if !(whole && moves) {
                return Reading::Unknown(format!(
                    "the couplings declared join {} and leave open how they share a load, and they share their coordinates with others, so how much of it is theirs is not known: {apart}",
                    self.named(&joined)
                ));
            }
            Reading::Own { joined }
        })
    }

    /// The motors read at their own joints at `t`, from the loads there and what each coordinate asks for.
    pub(super) fn read_own(&self, t: f64, reactions: &[Wrench], f: &[f64], bm: &[Vec<f64>], (lo, hi): (&[f64], &[f64])) -> Vec<Read> {
        let nq = self.coords.len();
        let own = |a: usize| {
            let (r, axis) = self.joint(a);
            let (force, moment) = reactions[r].local();
            if self.actuators[a].turn { moment[axis] } else { force[axis] }
        };
        let standing = (0..bm.len()).filter(|&a| self.stands(a, &bm[a]));
        let mut out: Vec<Read> = standing.map(|a| Read { a, effort: own(a), joints: vec![(a, 1.0)], pm: vec![0.0; nq] }).collect();
        for d in &self.drives {
            let Reading::Own { joined: sharing } = self.reading(d, t) else { continue };
            let read: Vec<usize> = d.motors.iter().copied().filter(|a| !sharing.contains(a)).collect();
            let loads: Vec<f64> = read.iter().map(|&a| own(a)).collect();
            let rest: Vec<f64> = (0..nq)
                .map(|k| match d.axes.contains(&k) {
                    true => read.iter().zip(&loads).fold(f[k], |x, (&a, w)| x - bm[a][k] * w) - d.held.iter().map(|&h| bm[h][k] * lo[h]).sum::<f64>(),
                    false => 0.0,
                })
                .collect();
            let mut pm = vec![vec![0.0; nq]; self.actuators.len()];
            if !sharing.is_empty() {
                let rows: Vec<Vec<f64>> = sharing.iter().map(|&a| bm[a].clone()).collect();
                let span: Vec<f64> = sharing.iter().map(|&a| 0.5 * hi[a] - 0.5 * lo[a]).collect();
                let split = effort_split(&rows, &span, &vec![0.0; rows.len()], nq).0;
                sharing.iter().zip(split).for_each(|(&a, row)| pm[a] = row);
            }
            for &a in d.motors.iter().filter(|&&a| !self.stands(a, &bm[a])) {
                let share = if sharing.contains(&a) { dot_n(&pm[a], &rest) } else { 0.0 };
                let here = read.iter().position(|&b| b == a);
                let joints = read.iter().map(|&b| (b, f64::from(u8::from(a == b)) - dot_n(&pm[a], &bm[b]))).filter(|x| x.1 != 0.0).collect();
                out.push(Read { a, effort: here.map_or(share, |i| loads[i] + share), joints, pm: std::mem::take(&mut pm[a]) });
            }
        }
        out
    }

    /// `m`, its motors that nothing joins, and those standing still, read at their own joints. `rounded` and `mass_f` are how
    /// far a coordinate's need is rounded by its couplings, and how far its bodies' measures may move it.
    pub(super) fn own_joints(&self, m: &mut Moment, (rounded, mass_f): (&[f64], &[f64])) {
        if m.unsolved.is_some() {
            return;
        }
        for r in self.read_own(m.t, &m.reactions, &m.f, &m.bm, (&m.lo, &m.hi)) {
            let along = |band: &dyn Fn(usize) -> f64| (0..r.pm.len()).fold(0.0, |s, k| add_up(s, times_up(r.pm[k].abs(), band(k))));
            let noise = self.at_joints(&r.joints, |on, _, turn| {
                let o = std::array::from_fn(|k| m.reactions[on].frame[9 + k]);
                let (f, mo) = self.reaction_rounding(on, m, o);
                if turn { mo } else { f }
            });
            let mass = self.at_joints(&r.joints, |on, axis, turn| m.mass_reach(on, &m.reactions[on].frame)[if turn { 3 + axis } else { axis }]);
            let noise = add_up(noise, along(&|k| add_up(m.noise_f[k], rounded[k])));
            let mass = add_up(mass, along(&|k| mass_f[k]));
            m.noise[r.a] = noise;
            m.mass[r.a] = if m.mass[r.a].is_finite() { mass } else { f64::INFINITY };
            (m.effort[r.a], m.reflected[r.a], m.loss_bound[r.a]) = (r.effort, f64::NAN, 0.0);
            (m.pm[r.a], m.joints[r.a]) = (r.pm, r.joints);
        }
    }

    pub(super) fn at_joints(&self, joints: &Joints, band: impl Fn(usize, usize, bool) -> f64) -> f64 {
        joints.iter().fold(0.0, |s, &(b, w)| {
            let (r, axis) = self.joint(b);
            add_up(s, times_up(w.abs(), band(r, axis, self.actuators[b].turn)))
        })
    }

    /// How far what shakes the joints (`Model::spin_shakes`) and what reaches them through the couplings, a force and a
    /// moment each, move effort `a` past what they move its coordinates'.
    pub(super) fn shaken_joints(&self, m: &Moment, a: usize, shakes: impl Fn(usize) -> Vec<(f64, f64, V3)>, through: &[(f64, f64)]) -> f64 {
        self.at_joints(&m.joints[a], |r, _, turn| {
            let (f, mo) = crate::reactions::shaken_band(&shakes(r), std::array::from_fn(|k| m.reactions[r].frame[9 + k]));
            let by = through.get(r).copied().unwrap_or((0.0, 0.0));
            if turn { add_up(mo, by.1) } else { add_up(f, by.0) }
        })
    }

    pub(super) fn shake_joints(&self, m: &mut Moment, shakes: impl Fn(usize) -> Vec<(f64, f64, V3)>, through: &[(f64, f64)]) {
        for a in 0..m.joints.len() {
            m.bound[a] = add_up(m.bound[a], self.shaken_joints(m, a, &shakes, through));
        }
    }

    /// Why effort `a`, one of several motors on a coordinate, is not known, where it is its own joint's that is not, or where
    /// what it rests on is a belt's whose loss is not split. None: that reads all of it that its coordinates' balance does not.
    pub(crate) fn own_refusal(&self, a: usize, m: &Moment, lossless: bool) -> Option<String> {
        if let Some(why) = self.unsplit(a, m) {
            return Some(why);
        }
        let stands = self.stands(a, &m.bm[a]);
        let Some(d) = self.drives_of(a) else { return if stands { self.standing_refusal(a, m, lossless) } else { self.unshared(a, m) } };
        if self.commanded(a) {
            return None;
        }
        if let Reading::Unknown(why) = self.reading(d, m.t) {
            return Some(why.clone());
        }
        if stands {
            return self.standing_refusal(a, m, lossless);
        }
        if d.motors.len() == 1 {
            return self.helped_out(d, a, m);
        }
        let unfound = m.joints[a].iter().find_map(|&(b, _)| {
            let r = self.joint(b).0;
            self.static_refusal(r).map(String::from).or_else(|| self.moved_by_t(r)).or_else(|| self.reaction_unfound(r, m, lossless))
        });
        unfound.or_else(|| self.unborne(d, m))
    }

    /// Why what motor `a` holds, standing still, is not known: that is its joint's load alone, whatever the coordinates need.
    fn standing_refusal(&self, a: usize, m: &Moment, lossless: bool) -> Option<String> {
        let loose = &self.joints[a].as_ref()?.loose;
        if !loose.is_empty() {
            return Some(format!(
                "at t = {} its drive stands still whatever the coordinates it reads do, so it gives what its joint holds, and nothing declared says whether that joint \
                 carries {} then, placed or moved by a formula: place each on the frame of the part that carries it, or give it a joint of its own and declare what \
                 drives that (relate A B KIND)",
                m.t,
                loose.join(", ")
            ));
        }
        // How much of what a wheel loses reaches a part that carries it and stands still is not settled: a moving one's share has
        // a jump at rest.
        let ctx = Ctx::new(m.t, self.params.clone());
        let runs = |c: &super::Coupled| c.ends.iter().flat_map(super::End::chain).any(|i| i.rate.at(&ctx) != 0.0);
        let (r, path) = (self.joint(a).0, &self.actuators[a].path);
        let carries = |c: &super::Coupled| c.side[r] != 0 && c.ends.iter().flat_map(|e| &e.carriers).any(|i| i.joint == *path);
        if let Some(c) = self.losing(&self.actuators[a].coupled, m.t).find(|c| carries(c) && runs(c)) {
            return Some(format!(
                "at t = {} its drive stands still and carries an end of {}, which runs and loses some of what it passes: how much of that loss it holds is not known. \
                 For an answer, {}",
                m.t,
                c.name,
                super::refusal::LOSS_AS_LOAD
            ));
        }
        // What rides a motion nothing supplies is not held as written, whatever this motor gives.
        let unsupplied = || self.reactions[r].coords.iter().find_map(|&k| m.unpowered[k].map(|u| self.unsupplied(m, k, u)));
        self.static_refusal(r).map(String::from).or_else(|| self.moved_by_t(r)).or_else(|| self.couplings_unfound(r, m, lossless)).or_else(unsupplied)
    }

    /// Whether motor `a` is past its limits by its share of a load that is past what all the motors on it can give together, though
    /// how they share it is not known: however they do, one of them is asked too much. What couplings lose is only ever added to
    /// what motors give that drive them, so where they lose, a load that drives the motors is not judged.
    pub(super) fn past_them_all(&self, a: usize, m: &Moment, tol: f64) -> bool {
        let Some(d) = self.drives_of(a).filter(|d| d.motors.len() > 1 && d.loose.is_empty()) else { return false };
        let found = m.unsolved.is_none()
            && m.invalid_motion.is_none()
            && m.joint_errors.is_empty()
            && m.coupling_refusals.iter().zip(m.shared.iter().chain(std::iter::repeat(&false))).all(|(why, shared)| why.is_none() || *shared)
            && (m.coupling.is_none() || !m.shared.is_empty() && m.shared.iter().all(|s| *s));
        let known = d.motors.iter().all(|&b| m.lo[b] <= m.hi[b] && self.missing_effort_data(b, m).is_none() && self.left_out(b).is_none());
        if !found
            || !known
            || self.springs.is_some()
            || self.stands(a, &m.bm[a])
            || matches!(self.reading(d, m.t), Reading::Unknown(_))
            || self.effort_within(a, m, tol) != Some(false)
        {
            return false;
        }
        let lossy = self.losing(&d.axes, m.t).next().is_some();
        d.axes.iter().any(|&k| {
            let need = m.f_ideal[k];
            if lossy && !(d.axes.len() == 1 && need * m.q[k][1] > 0.0) {
                return false;
            }
            let band = d.motors.iter().fold(add_up(m.noise_f[k], m.bound_u[k]), |s, &b| add_up(s, times_up(m.bm[b][k].abs(), add_up(self.effort_band(b, m), tol))));
            let ends = |b: usize| (m.bm[b][k] * m.lo[b], m.bm[b][k] * m.hi[b]);
            // One of a fixed effort may or may not reach what the others carry.
            let held = d.held.iter().map(|&h| (0.0, m.bm[h][k] * m.lo[h]));
            let (least, most) = d.motors.iter().map(|&b| ends(b)).chain(held).fold((0.0, 0.0), |(l, h), (x, y)| (l + x.min(y), h + x.max(y)));
            need - band > most || need + band < least
        })
    }

    /// Why motor `a` is not known to hold its limits, or to pass them, where the drives of a fixed effort beside it are taken to
    /// reach it: without them it would do the other.
    fn helped_out(&self, d: &Drives, a: usize, m: &Moment) -> Option<String> {
        if !matches!(self.reading(d, m.t), Reading::Helped) {
            return None;
        }
        let alone = d.held.iter().fold(m.effort[a], |x, &h| x + m.lo[h] * dot_n(&m.pm[a], &m.bm[h]));
        let holds = |x: f64| self.within_limits(a, m, x, 0.0);
        (holds(alone) != holds(m.effort[a])).then(|| {
            let of = if self.actuators[a].turn { "N mm" } else { "N" };
            let (it, held) = (self.named(&[a]), self.named(&d.held));
            format!(
                "nothing declared joins {held}, of a fixed effort, to {it}, which reads the same coordinate ({}): {it} gives {:.6} {of} with its help and {alone:.6} without, and its limits hold \
                 one and not the other. Declare what joins them (relate A B KIND), or write what it gives as a load on what it pushes (load NAME PATH (force ...) or (torque ...))",
                self.on(d),
                m.effort[a]
            )
        })
    }

    /// Drive `a`'s joint: its reaction, axis and whether it turns.
    fn joint_of(&self, a: usize) -> (usize, usize, bool) {
        let (r, axis) = self.joint(a);
        (r, axis, self.actuators[a].turn)
    }

    /// Why the efforts read do not carry all that moves: a joint of theirs whose load no pull of the couplings declared leaves
    /// it giving, or what a coordinate asks for that none of their joints carries, whatever the model's structure says.
    fn unborne(&self, d: &Drives, m: &Moment) -> Option<String> {
        #[cfg(test)]
        if d.taken {
            return None;
        }
        let gives = |a: usize| if d.held.contains(&a) { m.lo[a] } else { m.effort[a] };
        let all: Vec<usize> = d.held.iter().chain(&d.motors).copied().collect();
        let alone = d.motors.iter().all(|&a| self.reads_joint_alone(a, m));
        if !(alone && d.held.is_empty()) {
            let joints: Vec<_> = all.iter().map(|&a| (self.joint_of(a), gives(a))).collect();
            if let Some((i, off)) = self.unmet_joint(m, &joints) {
                let of = |a: usize| if self.actuators[a].turn { "N mm" } else { "N" };
                let motors = self.named(&d.motors);
                return Some(match all.get(i) {
                    Some(&a) if d.held.contains(&a) => format!(
                        "{} gives a fixed {:.6} {} and its joint's load is not that: nothing declared passes the other {:.6} on, so what {motors} give is not known: \
                         declare what joins them (relate A B KIND), or write what it gives as a load on what it pushes (load NAME PATH (force ...) or (torque ...))",
                        self.named(&[a]),
                        m.lo[a],
                        of(a),
                        off.abs()
                    ),
                    Some(&a) => format!(
                        "sharing the load of {} by the limits of {motors} leaves {} off its joint's own by {:.6} {}, which no pull of the couplings declared makes up: one would \
                         have to push, or something moves with them that nothing declared carries. So what each gives is not known",
                        self.on(d),
                        self.named(&[a]),
                        off.abs(),
                        of(a)
                    ),
                    None => format!(
                        "sharing the load of {} by the limits of {motors} asks a coupling declared between them to push, or something moves with them that nothing declared \
                         carries, so what each gives is not known",
                        self.on(d)
                    ),
                });
            }
        }
        if !alone {
            return None;
        }
        d.axes.iter().find_map(|&k| {
            let of = |(x, n): (f64, f64), a: usize| (x - m.bm[a][k] * gives(a), add_up(n, times_up(m.bm[a][k].abs(), m.noise[a])));
            let (left, band) = all.iter().copied().fold((m.f[k], m.noise_f[k]), of);
            (!(left.abs() <= band)).then(|| {
                format!(
                    "the joints of {} carry {left:.6} per unit of {} less than all that moves with it needs, so something is moved or held there that none of them carries, and which of them gives that is not known",
                    self.named(&d.motors),
                    self.coords[k].name
                )
            })
        })
    }

    /// Why effort `a` is not known where, at this moment alone, more motors move its coordinates than those have directions.
    fn unshared(&self, a: usize, m: &Moment) -> Option<String> {
        if self.springs.is_some() || self.commanded(a) || self.actuators[a].held() {
            return None;
        }
        let nq = self.coords.len();
        let mut sets = Sets((0..nq).collect());
        let reads = |b: usize| (0..nq).filter(move |&k| !matches!(self.actuators[b].along[k], Num::C(0.0))).collect::<Vec<_>>();
        (0..self.actuators.len()).for_each(|b| sets.join(&reads(b)));
        let set = sets.find(*reads(a).first()?);
        let axes: Vec<usize> = (0..nq).filter(|&k| sets.find(k) == set).collect();
        let of: Vec<usize> = (0..self.actuators.len()).filter(|&b| reads(b).iter().any(|k| axes.contains(k))).collect();
        redundant(&of.iter().map(|&b| m.bm[b].clone()).collect::<Vec<_>>(), &axes).then(|| {
            format!(
                "at t = {} fewer coordinates move than {} motors read ({}), so how they share its load is not known: give each motor a coordinate of its own (an argument of its own, passed the same motion)",
                m.t,
                of.len(),
                self.named(&of)
            )
        })
    }

    fn on(&self, d: &Drives) -> String {
        d.axes.iter().map(|&k| self.coords[k].name.as_str()).collect::<Vec<_>>().join(", ")
    }

    fn named(&self, of: &[usize]) -> String {
        of.iter().map(|&a| self.actuators[a].path.as_str()).collect::<Vec<_>>().join(", ")
    }

    /// Whether the joint effort `a` is read at, no reflected inertia being found for it, carries any mass.
    pub(crate) fn carries_mass(&self, a: usize) -> bool {
        self.joints[a].as_ref().is_some_and(|j| self.bodies.iter().any(|b| b.mass > 0.0 && b.of.contains(&j.reaction)))
    }

    /// Whether effort `a` is read at its joint alone, its coordinates' balance no part of it.
    pub(super) fn reads_joint_alone(&self, a: usize, m: &Moment) -> bool {
        !m.joints[a].is_empty() && m.pm[a].iter().all(|x| *x == 0.0)
    }

    /// Every actuator that may be read at its own joint: its reaction, axis and whether it turns.
    pub(super) fn own_rows(&self) -> impl Iterator<Item = (usize, usize, bool)> + '_ {
        (0..self.actuators.len()).filter(|&a| self.joints[a].is_some()).map(|a| self.joint_of(a))
    }

    /// Which of `own_rows` bounds effort `a` over a step; None where its coordinates' need shared out does.
    pub(super) fn own_row(&self, a: usize) -> Result<Option<usize>, String> {
        let Some(d) = self.drives_of(a) else { return Ok(None) };
        match self.reading(d, self.span.map_or(0.0, |s| s.0)) {
            Reading::Linked | Reading::Helped => return Ok(None),
            Reading::Unknown(why) => return Err(why.clone()),
            Reading::Own { joined } if !joined.contains(&a) && !(0..self.couplings.len()).any(|c| self.reaches(c, self.joint(a).0)) => {}
            Reading::Own { .. } => {
                let others = "other motors read its coordinate, and it is read at its own joint, which couplings load";
                return Err(format!("{others}: give each motor a coordinate of its own, passed the same motion, to have it bounded between its moments"));
            }
        }
        Ok(Some(self.own_place(a)))
    }

    /// Where actuator `a` is among `own_rows`.
    pub(super) fn own_place(&self, a: usize) -> usize {
        self.joints[..a].iter().flatten().count()
    }

    /// Whether a coupling given a (share WEIGHT) loads the joint motor `a` turns.
    fn shares(&self, d: &Drives, a: usize) -> bool {
        d.motors.contains(&a) && (0..self.couplings.len()).any(|c| self.couplings[c].share.is_some() && self.reaches(c, self.joint(a).0))
    }

    /// The holding balance used for this motor and the source of its torque range.
    pub fn screw_note(&self, a: usize) -> Option<String> {
        let super::StaticScrew::Direct(super::Thread { coupling, eb, .. }) = self.actuators[a].holding_screw.as_ref()? else {
            return Some(super::UNRESOLVED_SCREW.into());
        };
        let name = &self.couplings[*coupling].name;
        Some(if self.actuators[a].locked_screw().is_some() {
            format!(
                "{name} is self-locking under the stated reverse efficiency ({eb:.6}). In this balance static friction holds the nut's load. \
                 The motor supplies any separate shaft torque. Other static balances can change motor and guide torque. Verify locking with the screw supplier."
            )
        } else if *eb <= 0.0 {
            format!(
                "{name}'s reverse efficiency ({eb:.6}) is a first-order estimate. Motor and guide torque are shown without static friction. \
                 The range includes possible locking. To rely on it, check with the screw supplier and give EB in (lead-screw LEAD E EB)."
            )
        } else {
            format!("{name} is stationary. Static friction can change motor and guide torque from the frictionless values shown.")
        })
    }

    /// Why a reaction's range includes more than numerical uncertainty.
    pub fn reaction_screw_note(&self, r: usize, includes_moment: bool) -> Option<String> {
        if !includes_moment && !self.thread_changes_force(r) {
            return None;
        }
        if let Some(thread) = self.reactions[r].guide_thread {
            let name = &self.couplings[thread.coupling].name;
            let source = if thread.explicit_reverse { "stated" } else { "estimated from forward efficiency" };
            return Some(format!(
                "{name} is stationary. The guide load includes the range of static thread torque at the nut (reverse efficiency {:.6}, {source}). The shaft and motor torques remain open.",
                thread.eb
            ));
        }
        let mut notes = Vec::new();
        for note in self.screws_on(r).filter_map(|a| self.screw_note(a)) {
            if !notes.contains(&note) {
                notes.push(note);
            }
        }
        (!notes.is_empty()).then(|| notes.join(" "))
    }

    /// What effort `a`'s reading takes for granted.
    pub fn assumes(&self, a: usize) -> Option<String> {
        match (self.screw_note(a), self.sharing_note(a)) {
            (Some(screw), Some(sharing)) => Some(format!("{screw} {sharing}")),
            (screw, sharing) => screw.or(sharing),
        }
    }

    fn sharing_note(&self, a: usize) -> Option<String> {
        let d = self.drives_of(a)?;
        let names = |of: &[usize]| self.named(of);
        let on = self.on(d);
        let all = names(&d.motors);
        let others: Vec<usize> = d.motors.iter().chain(&d.held).copied().filter(|&b| b != a).collect();
        let link = "if a shaft, belt or gears join them, declare it (relate A B KIND)";
        Some(match self.reading(d, self.span.map_or(0.0, |s| s.0)) {
            Reading::Unknown(_) => return None,
            Reading::Helped => format!(
                "nothing declared joins {} to this motor, which reads the same coordinate ({on}): its fixed effort is taken to reach the motor; {link}, or write it as a load on what it pushes",
                self.named(&d.held)
            ),
            Reading::Linked if others.iter().all(|b| d.held.contains(b)) => return None,
            Reading::Linked => {
                format!(
                    "{all} read one coordinate ({on}) and are joined by the couplings declared, which leave open how they share its load: each is given its part by its limits, less any loss that is not known, and is past them only where all of them together are"
                )
            }
            Reading::Own { joined } if joined.contains(&a) => {
                format!(
                    "{} are joined by the couplings declared, which leave open how they share a load: shared by their limits, less what the other motors on the coordinate ({on}) carry at their own joints",
                    names(joined)
                )
            }
            Reading::Own { .. } if self.shares(d, a) && others.iter().any(|&b| self.shares(d, b)) => format!(
                "the couplings declared split one load among {all}, which read one coordinate ({on}), by the (share WEIGHT) given each: real screws, belts or gears split it so only as well as they are made and set"
            ),
            Reading::Own { .. } => format!(
                "nothing declared joins this motor to {}, which read{} the same coordinate ({on}): each carries its own joint's load; {link}",
                names(&others),
                if others.len() == 1 { "s" } else { "" }
            ),
        })
    }
}

impl super::step_key::InputKey for Joint {
    fn put(&self, fp: &mut ink_core::graph::Fingerprint) {
        let Self { reaction, axis, loose } = self;
        reaction.put(fp);
        axis.put(fp);
        loose.put(fp);
    }
}

impl super::step_key::InputKey for Drives {
    fn put(&self, fp: &mut ink_core::graph::Fingerprint) {
        let Self {
            axes,
            motors,
            held,
            mixed,
            loose,
            reading: _,
            #[cfg(test)]
            taken,
        } = self;
        axes.put(fp);
        motors.put(fp);
        held.put(fp);
        mixed.put(fp);
        loose.put(fp);
        #[cfg(test)]
        taken.put(fp);
    }
}
