//! The answer's books, re-added apart from the split and the solve they check.

use crate::Effort;
use crate::num::{norm3, round3};
use ink_dynamics::v3::{add, cross, sub};

pub(super) struct Books {
    ctx: ink_dynamics::Ctx,
    gravity: Option<[u64; 3]>,
    notes: Vec<String>,
    forces: usize,
    moments: usize,
}

/// Count the balance only after both the residual and its comparison band can be evaluated.
fn imbalance(left: [f64; 3], tolerance: f64, checked: &std::cell::Cell<usize>) -> Option<f64> {
    let residual = norm3(left);
    if !residual.is_finite() || !tolerance.is_finite() {
        return None;
    }
    checked.set(checked.get() + 1);
    (residual > tolerance).then_some(residual)
}

impl<'a> Effort<'a> {
    /// The answer's books, re-added independently of the split and the solve they check, each imbalance
    /// said (where, how much, which direction): divided reactions against their shares, each support's
    /// offered load against every share it was given, actuator power against the motion's rate of work,
    /// and (by finite differences of the carried bodies) each joint's reaction against weight, loads,
    /// coupling pulls and m a, forces and moments (about its frame's origin). Tolerance: 1e-3 of the sums
    /// plus the masses' bounds.
    /// Empty before the run.
    pub fn books(&self) -> Vec<String> {
        let Some(Ok(run)) = self.run.get() else { return vec![] };
        if run.weightless {
            return vec![];
        }
        // Each coverage row counts the same independent checks on this run.
        // Do not remember an empty answer asked before the run started.
        let view = self.view.borrow();
        let gravity = ink_dynamics::gravity(&view.doc);
        let bits = gravity.map(|g| g.map(f64::to_bits));
        if let Some(b) = self.books.get()
            && b.gravity == bits
            && b.ctx.same_values(&view.ctx)
        {
            self.balanced.set(self.balanced.get() + b.forces);
            self.balanced_moments.set(self.balanced_moments.get() + b.moments);
            return b.notes.clone();
        }
        let ctx = view.ctx.clone();
        drop(view);
        let params = &ctx.params;
        let dir = |v: [f64; 3]| {
            let n = norm3(v).max(1e-300);
            format!("({}, {}, {})", round3(v[0] / n), round3(v[1] / n), round3(v[2] / n))
        };
        let mut worst: Vec<(String, f64, String)> = vec![];
        let mut note = |key: String, much: f64, said: String| match worst.iter_mut().find(|w| w.0 == key) {
            Some(w) if w.1 >= much => {}
            Some(w) => (w.1, w.2) = (much, said),
            None => worst.push((key, much, said)),
        };
        let design = ink_claims::Design::default();
        for (moment, (_, m)) in run.at.iter().enumerate() {
            if m.unsolved.is_some() {
                continue;
            }
            for division in &self.divided {
                let Some(Ok(([given, needed, given_m, needed_m], axis))) = division.books(run, m.t, params) else { continue };
                // The joint's own drive carries its axis component.
                let across = |v: [f64; 3], turns: bool| match axis {
                    Some((turn, u)) if turn == turns => {
                        let along = (0..3).map(|i| v[i] * u[i]).sum::<f64>();
                        std::array::from_fn(|i| v[i] - along * u[i])
                    }
                    _ => v,
                };
                let thrust = division.shares(run, m.t, params).and_then(Result::ok).and_then(|(_, thrust)| thrust).unwrap_or(0.0);
                let moved: f64 = division.share_moves(run, m.t, params).iter().map(|(_, t)| t.abs()).sum();
                let (left, scale) = (across(sub(needed, given), false), norm3(needed).max(norm3(given)));
                if (norm3(left) - thrust).abs() > 1e-3 * scale + moved + 1e-6 {
                    note(
                        format!("f {}", division.path),
                        norm3(left),
                        format!(
                            "what {} needs held and what its supports ({}) were given differ by {} N along {} at t = {} (needed {} N, given {} N)",
                            division.path,
                            division.supports.join(", "),
                            round3(norm3(left)),
                            dir(left),
                            round3(m.t),
                            round3(norm3(needed)),
                            round3(norm3(given))
                        ),
                    );
                }
                // With thrust left to the locating bearings, its line (and so the moment) is not the split's to say.
                let (left, scale) = (across(sub(needed_m, given_m), true), norm3(needed_m).max(norm3(given_m)));
                if thrust == 0.0 && norm3(left) > 1e-3 * scale + 1e-3 * norm3(needed) + 1e-6 {
                    note(
                        format!("m {}", division.path),
                        norm3(left),
                        format!(
                            "the moment {} needs held and the moment its supports ({}) were given differ by {} N*mm about {} at t = {}",
                            division.path,
                            division.supports.join(", "),
                            round3(norm3(left)),
                            dir(left),
                            round3(m.t)
                        ),
                    );
                }
            }
            let mut seen: Vec<&String> = vec![];
            for (division, k) in self.divided.iter().flat_map(|d| (0..d.supports.len()).map(move |k| (d, k))) {
                let support = &division.supports[k];
                if seen.contains(&support) {
                    continue;
                }
                seen.push(support);
                let mut given = [0.0; 6];
                let mut whole = true;
                for (d2, k2) in self.divided.iter().filter_map(|d2| Some((d2, d2.supports.iter().position(|s| s == support)?))) {
                    match d2.given(run, m.t, params, k2) {
                        Some(share) => (0..6).for_each(|i| given[i] += share[i]),
                        None => whole = false,
                    }
                }
                if !whole {
                    continue;
                }
                let assigned = if division.guides[k] { given[1].hypot(given[2]) } else { given[0].hypot(given[1]) };
                let claims = ink_claims::Claims::new(&design, &[]);
                let Some(offered) = self.load(&ink_claims::about("radial-load", support), moment, false, &claims).and_then(|f| f.value) else { continue };
                if (offered - assigned).abs() > 1e-3 * assigned.max(offered) + 1e-6 {
                    note(
                        format!("s {support}"),
                        (offered - assigned).abs(),
                        format!(
                            "{support} is offered {} N across it and was given {} N in all by the joints it is named as holding: {} N {} at t = {}",
                            round3(offered),
                            round3(assigned),
                            round3((offered - assigned).abs()),
                            if offered < assigned { "is not counted" } else { "is counted twice" },
                            round3(m.t)
                        ),
                    );
                }
            }
            let supplied: f64 = (0..run.model.actuators.len())
                .map(|a| {
                    m.effort[a] * m.rate[a] * if self.actuators.iter().any(|(p, turn, _)| *p == run.model.actuators[a].path && *turn) { std::f64::consts::PI / 180.0 } else { 1.0 }
                })
                .sum();
            let taken: f64 = (0..m.f.len()).map(|k| m.f[k] * m.q[k][1]).sum();
            let scale: f64 = (0..m.f.len()).map(|k| (m.f[k] * m.q[k][1]).abs()).sum::<f64>().max(supplied.abs());
            let slack = 1e-3 * scale + (0..run.model.actuators.len()).map(|a| ink_dynamics::times(m.bound[a] + m.loss_bound[a], m.rate[a]).abs()).sum::<f64>() + 1e-6;
            let powered = m.unpowered.iter().all(Option::is_none)
                && supplied.is_finite()
                && taken.is_finite()
                // A massless actuator is refused at every moment: said once elsewhere.
                && (0..run.model.actuators.len()).all(|a| self.lacks(run, a).is_none() && run.model.refusal_lossless(a, m).is_none());
            let off = if run.model.lossy() { (taken - supplied).max(0.0) } else { (taken - supplied).abs() };
            if powered && off > slack {
                note(
                    "p".into(),
                    off,
                    format!(
                        "the actuators supply {} N*mm/s and the motion takes {} N*mm/s along its coordinates at t = {}: {} N*mm/s {}",
                        round3(supplied),
                        round3(taken),
                        round3(m.t),
                        round3(off),
                        if supplied < taken { "comes from nowhere" } else { "goes nowhere, with no coupling stating a loss" }
                    ),
                );
            }
        }
        // Each joint's reaction against weight + loads + coupling pulls - m a, at most 33 moments. Skipped: a
        // carried belt, a moving shape, an acceleration jump.
        let gravity = gravity.unwrap_or([0.0; 3]);
        let every = (run.at.len() / 33).max(1);
        let some = || run.at.iter().step_by(every).map(|(_, m)| m).filter(|m| m.unsolved.is_none());
        // Read at every spin's own angle, not as the run read them: each is worked out anew, so all at once.
        run.model.make_ready(&some().map(|m| m.t).collect::<Vec<_>>());
        for m in some() {
            for (r, reaction) in run.model.reactions.iter().enumerate() {
                if self.massless_under(run, r).is_some() || run.model.reaction_refused_lossless(r, m).is_some() || reaction.path == self.target {
                    continue;
                }
                let Some((bodies, other)) = run.model.carried_masses(r, m.t) else { continue };
                if !other.is_empty() || bodies.is_empty() {
                    continue;
                }
                let Some(pull) = run.model.coupling_pull(r, m) else { continue };
                let f = m.reactions[r].frame;
                let origin = [f[9], f[10], f[11]];
                let [ma, dl] = run.model.carried_momentum_rates(r, m.t, origin, run.span);
                let held = m.reactions[r].force;
                let (shaken, shaken_m) = ink_dynamics::reaction_bound(run, &reaction.path, m.t);
                if let (Some(ma), Some(applied)) = (ma, run.model.carried_force(r, m)) {
                    let weight: [f64; 3] = std::array::from_fn(|i| bodies.iter().map(|(mass, _)| mass * 1e-3 * gravity[i]).sum());
                    let scale = norm3(held) + norm3(weight) + norm3(applied) + norm3(pull) + norm3(ma);
                    let left = sub(add(add(add(held, weight), applied), pull), ma);
                    if let Some(residual) = imbalance(left, 1e-3 * scale + shaken + 1e-6, &self.balanced) {
                        note(
                            format!("b {}", reaction.path),
                            residual,
                            format!(
                                "what {} carries weighs {} N, is loaded with {} N, is pulled by couplings with {} N and takes {} N to speed up, and its joint's reaction is {} N: {} N \
                             along {} is unaccounted at t = {}",
                                reaction.path,
                                round3(norm3(weight)),
                                round3(norm3(applied)),
                                round3(norm3(pull)),
                                round3(norm3(ma)),
                                round3(norm3(held)),
                                round3(residual),
                                dir(left),
                                round3(m.t)
                            ),
                        );
                    }
                }
                // The reaction is recorded about the world origin. Shift it to the same fixed
                // point used for every angular momentum sample, even when the joint travels.
                let (Some(dl), Some(acting)) = (dl, run.model.carried_moment(r, m, gravity, origin)) else { continue };
                let held_m = sub(m.reactions[r].moment, cross(origin, held));
                let scale_m = norm3(held_m) + norm3(acting) + norm3(dl);
                let left = sub(add(held_m, acting), dl);
                if let Some(residual) = imbalance(left, 2e-3 * scale_m + shaken_m + 1e-6, &self.balanced_moments) {
                    note(
                        format!("bm {}", reaction.path),
                        residual,
                        format!(
                            "about its frame's origin, what acts on what {} carries (weights, loads, couplings) turns it with {} N*mm, its motion takes {} N*mm, and its \
                             joint's reaction gives {} N*mm: {} N*mm about {} is unaccounted at t = {}",
                            reaction.path,
                            round3(norm3(acting)),
                            round3(norm3(dl)),
                            round3(norm3(held_m)),
                            round3(residual),
                            dir(left),
                            round3(m.t)
                        ),
                    );
                }
            }
        }
        let notes: Vec<_> = worst.into_iter().map(|(_, _, said)| said).collect();
        if self.books.get().is_none() {
            let _ = self.books.set(Books { ctx, gravity: bits, notes: notes.clone(), forces: self.balanced.get(), moments: self.balanced_moments.get() });
        }
        notes
    }

    /// Joint-moments `books` balanced: (forces, moments).
    pub fn balanced(&self) -> (usize, usize) {
        (self.balanced.get(), self.balanced_moments.get())
    }
}
