//! One moment of the run as a tool: effort, speed, tension and loads at that moment.

use crate::num::{ceil3, floor3, round3, rounding_note};
use crate::{AtMoment, Effort, KIN_STEPS, between_note, jump_note, open_fact, speed_band, unsettled_masses, wires_note, within};
use ink_claims::{About, Claims, Covers, Fact, Strength, Tool, Unavailable, Unsettled, Verdict};
use ink_dynamics::{BEARING_OPEN, OFF_LINE, add_up};

impl<'a> Effort<'a> {
    /// Actuator `k`'s speed at `Kin` moment `moment`, where no run has started.
    fn kin_speed(&self, about: &About, k: usize, moment: usize, unit: &str) -> Option<Fact> {
        if matches!(self.run.get(), Some(Ok(_))) {
            return None;
        }
        let kin = self.kin()?;
        if self.rates[k].is_some_and(|rate| self.reads_ranged(rate)) {
            return None;
        }
        let (rate, t) = (*kin.rate[k].get(moment)?, kin.t[moment]);
        let mut fact = Fact { about: about.clone(), unit: unit.into(), from: format!("the written motion of {}", self.target), ..Fact::default() };
        (fact.value, fact.strength, fact.covers) = (Some(rate), Some(Strength::Estimated), vec![("t".into(), Covers::One)]);
        fact.notes.push(format!("at t = {t}"));
        fact.notes.push(match kin.span {
            Some(_) => format!("the rate of its drive as written, read at the span's ends and the middles of {KIN_STEPS} even steps: an estimate between them"),
            None => "the rate of its drive as written, at that moment".into(),
        });
        let near = [moment.checked_sub(1), Some(moment + 1)].into_iter().flatten().filter_map(|i| kin.rate[k].get(i).copied());
        let j = self.joints.iter().position(|(p, ..)| *p == self.actuators[k].0)?;
        match self.between(j, &kin.t, moment, kin.span) {
            Ok(between) => speed_band(&mut fact, rate, near, between),
            Err(step) => return Some(open_fact(fact, Verdict::NotSettled(Unsettled::Undecided), jump_note(step))),
        }
        Some(fact)
    }

    /// `tension` (N) on a coupling's part at moment `moment`: the tightest of its couplings' lines.
    fn tension(&self, about: &About, moment: usize, early: bool) -> Option<Fact> {
        if about.what != "tension" || !self.ends.iter().any(|end| within(&about.on, end)) {
            return None;
        }
        let fact = Fact { about: about.clone(), unit: "N".into(), from: format!("ink effort on {}", self.target), ..Fact::default() };
        let (run, fact) = match self.run_weighted(fact) {
            Ok(ok) => ok,
            Err(open) => return Some(open),
        };
        let (m, mut fact) = match self.moment_of(run, fact, moment, early)? {
            Ok(ok) => ok,
            Err(open) => return Some(open),
        };
        if m.invalid_motion.is_none()
            && let Some(why) = run.model.missing_pull_pretension(&about.on)
        {
            return Some(open_fact(fact, Verdict::NotSettled(Unsettled::Lacks), why.why));
        }
        if let Some(why) = self.beside_gap(run, moment) {
            return Some(open_fact(fact, Verdict::NotSettled(Unsettled::Undecided), why));
        }
        match run.model.pull(&about.on, m)? {
            Err(why) if why.contains("have no mass") => Some(open_fact(fact, Verdict::NotSettled(Unsettled::Lacks), why)),
            Err(why) => Some(open_fact(fact, Verdict::NotSettled(Unsettled::Undecided), format!("refused at t {}: {why}", m.t))),
            Ok((tension, coupling)) => {
                (fact.value, fact.strength, fact.covers) = (Some(tension), Some(Strength::Estimated), vec![("t".into(), Covers::One)]);
                fact.notes.push(format!("at t = {}", m.t));
                fact.notes.push(match run.model.closes_loop(coupling) {
                    true => format!("the force {coupling} passes, its lines' together, as the model's balances give them: (tension ...)"),
                    false => format!("the tightest line of {coupling}, as the model's balances give it: (tension ...)"),
                });
                // A line read slack may be the tightest within its band.
                let (least, most) = run.model.pull_band(&about.on, m, run.span);
                if least < tension || most > tension {
                    fact.band = Some((least.min(tension), most.max(tension)));
                    fact.notes.push(format!(
                        "between {} and {} N: the largest any of its lines' may be, each within what the masses it rests on can move it, each within its \
                         proven bounds, within its rounding (the solve's, and what each balance's rounding moves it by), and within what a spinning part read \
                         round may move it at any angle of its spin",
                        floor3(least.min(tension)),
                        ceil3(most.max(tension))
                    ));
                }
                fact.left_out.extend(unsettled_masses(run).chain(run.model.any_wires()));
                if !run.model.unseparated.is_empty() {
                    fact.left_out.push(format!("what these exert, moving with its joints through nothing declared: {}", run.model.unseparated.join(", ")));
                }
                if run.span.is_some() {
                    fact.left_out.push("a tension's peak between the moments read: they are chosen for the efforts".into());
                }
                Some(fact)
            }
        }
    }

    /// The turning joint part `place` sits on the axis of, and the other rated parts there, found once.
    pub(crate) fn sits_on(&self, place: &str) -> Option<(String, Vec<String>)> {
        if let Some(found) = self.sits.borrow().get(place) {
            return found.clone();
        }
        let found = ink_dynamics::sits_on(&mut self.view.borrow_mut(), &self.target, place);
        self.sits.borrow_mut().insert(place.into(), found.clone());
        found
    }

    /// A speed typed on a part no `(supports ...)` names, asked beside what is typed: where the part sits on a
    /// turning joint's axis, a note kept on what is typed naming that joint, its speed here and the line to
    /// write. No number of its own: several joints may share the axis (a gearhead's input and output), and
    /// which one the part turns with only a `(supports ...)` says.
    pub(crate) fn speed_beside(&self, about: &About, moment: usize, early: bool) -> Option<Fact> {
        let place = about.on.split(' ').next().unwrap_or(&about.on);
        let (joint, others) = self.sits_on(place)?;
        let j = self.joints.iter().position(|(p, ..)| *p == joint)?;
        let shaft = self.joint_speed(about, j, moment, early, None, false);
        // `sits_on` finds turning joints alone: the speed is in deg/s.
        let turns = match shaft.as_ref().and_then(|f| Some((f.value?, f.notes.iter().find(|n| n.starts_with("at t = "))?))) {
            Some((speed, at)) => format!("which turns at {} deg/s ({} rpm) {at}", crate::num::round3(speed.abs()), crate::num::round3(speed.abs() / 6.0)),
            None => "which turns".into(),
        };
        let note = format!(
            "{}{place} sits on the axis of {joint}, {turns}, and nothing says it turns with it, so its speed is typed, not read off the motion: if it holds what \
             turns there, write {} and leave its speed and loads to the model",
            ink_claims::STATED_BUT,
            crate::load::supports_line(&joint, place, &others)
        );
        Some(Fact { about: about.clone(), held: Some(Verdict::NotAvailable(Unavailable::NoSource)), notes: vec![note], ..Fact::default() })
    }

    /// `speed` of non-actuator joint `j` at moment `moment`, from its drive as written. `said`: whose speed,
    /// where asked of a support.
    pub(crate) fn joint_speed(&self, about: &About, j: usize, moment: usize, early: bool, said: Option<String>, start_run: bool) -> Option<Fact> {
        let (rate, turn) = self.moved[j];
        let path = &self.joints[j].0;
        let mut fact = Fact { about: about.clone(), unit: if turn { "deg/s" } else { "mm/s" }.into(), from: format!("the written motion of {}", self.target), ..Fact::default() };
        let undecided = Verdict::NotSettled(Unsettled::Undecided);
        let Some(rate) = rate else {
            return Some(open_fact(fact, undecided, format!("the speed of {path} is not a formula of t alone: its drive reads a value solved or simulated at a run")));
        };
        if self.reads_ranged(rate) {
            return None;
        }
        let (times, span): (&[f64], _) = match self.run.get() {
            Some(Ok(run)) => {
                if let Some(why) = self.other_moment(run, moment).filter(|_| early) {
                    return Some(open_fact(fact, undecided, why));
                }
                (self.times(run), run.span)
            }
            _ => match self.kin() {
                Some(kin) => (&kin.t, kin.span),
                None if start_run => {
                    let run = self.run().as_ref().ok()?;
                    (self.times(run), run.span)
                }
                None => return None,
            },
        };
        let speed = {
            let view = &*self.view.borrow();
            let at = |i: usize| times.get(i).map(|&t| view.doc.scalar(rate, &ink_dynamics::Ctx { t, ..view.ctx.clone() }));
            let speed = at(moment).filter(|x| x.is_finite())?;
            (fact.value, fact.strength, fact.covers) = (Some(speed), Some(Strength::Estimated), vec![("t".into(), Covers::One)]);
            fact.notes.push(format!("at t = {}", times[moment]));
            fact.notes.push(said.unwrap_or_else(|| format!("the rate of {path}'s drive as written")));
            let near: Vec<f64> = [moment.checked_sub(1), Some(moment + 1)].into_iter().flatten().filter_map(at).collect();
            (speed, near)
        };
        match self.between(j, times, moment, span) {
            Ok(between) => speed_band(&mut fact, speed.0, speed.1.into_iter(), between),
            Err(step) => return Some(open_fact(fact, undecided, jump_note(step))),
        }
        Some(fact)
    }
}

impl Tool for AtMoment<'_> {
    fn measures(&self) -> Option<ink_claims::Worse> {
        Some(ink_claims::Worse::More)
    }

    fn ask(&self, about: &About, claims: &mut Claims) -> Option<Fact> {
        if let Some(load) = self.effort.load(about, self.moment, self.early, claims) {
            return Some(load);
        }
        if let Some(tension) = self.effort.tension(about, self.moment, self.early) {
            return Some(tension);
        }
        let (path, effort, unit, rate_unit) = self.effort.asked(&about.on, true)?;
        let speed = about.what == "speed";
        if !speed && about.what != effort {
            return None;
        }
        if speed
            && let Some(k) = self.effort.actuators.iter().position(|(p, ..)| p == path)
            && let Some(fact) = self.effort.kin_speed(about, k, self.moment, rate_unit)
        {
            return Some(fact);
        }
        // On a frame off the joint's axis the effort is the reaction's component about (along) that frame's z.
        let across = (!speed).then(|| about.on.strip_prefix(path).and_then(|rest| rest.strip_prefix(' '))).flatten().and_then(|name| {
            let axis = self.effort.joints.iter().find(|(p, ..)| p == path)?.2;
            let local = self.effort.placed.get(&(path.to_string(), name.to_string()));
            let along = local.is_some_and(|l| l[3 * axis + 2] >= 1.0 - 1e-12 && (0..3).all(|k| k == axis || l[9 + k].abs() <= 1e-12 * (1.0 + l[9 + axis].abs())));
            (!along).then(|| (name.to_string(), local.copied()))
        });
        let (run, k, mut fact) = match self.effort.begun(about, path, if speed { rate_unit } else { unit }, !speed) {
            Ok(begun) => begun,
            Err(open) => return Some(open),
        };
        let undecided = Verdict::NotSettled(Unsettled::Undecided);
        if let Some((name, None)) = &across {
            return Some(open_fact(
                fact,
                Verdict::NotAvailable(Unavailable::Outside),
                format!("its frame {name} is not placed on its part by numbers alone, so the moment about it is not read"),
            ));
        }
        if let Some(why) = self.effort.other_moment(run, self.moment).filter(|_| self.early) {
            return Some(open_fact(fact, undecided, why));
        }
        let m = &run.at.get(self.moment)?.1;
        // A speed whose drive is a formula of t is bounded between the moments by intervals (`Effort::between`),
        // whatever the run follows; an effort or reaction beside a step the run does not follow is not.
        let j = self.effort.joints.iter().position(|(p, ..)| p == path);
        let bounded = speed && j.is_some_and(|j| self.effort.moved[j].0.is_some());
        if let Some(why) = self.effort.beside_gap(run, self.moment).filter(|_| !bounded) {
            return Some(open_fact(fact, undecided, why));
        }
        if let Some((name, Some(local))) = across {
            if run.model.effort_wires_off(k).is_some() {
                return Some(open_fact(fact, undecided, format!("The wire load at frame {name} is unknown. The actuator allowance applies only at the joint.")));
            }
            let turn = effort == "torque";
            match ink_dynamics::reaction_in(run, path, m.t, &local)? {
                Err(why) => return Some(open_fact(fact, undecided, format!("refused at t {}: {why}", m.t))),
                Ok((force, moment)) => {
                    let x = if turn { moment[2] } else { force[2] };
                    let masses: f64 = ink_dynamics::reaction_moves(run, path, m.t, Some(&local)).iter().map(|(df, dm)| if turn { dm[2] } else { df[2] }.abs()).sum();
                    let (bf, bm) = ink_dynamics::reaction_band(run, path, m.t, Some(&local));
                    let off = add_up(masses, if turn { bm } else { bf });
                    fact.value = Some(x);
                    fact.band = Some((-add_up(-x, off), add_up(x, off)));
                    fact.covers = vec![("t".into(), Covers::One)];
                    fact.notes.insert(0, format!("at t = {}", m.t));
                    fact.notes.push(format!(
                        "the {} about its frame {name}'s z of the model's reaction at {path}, there: (reaction {path} (frame-of {path} {name})), within {} {} either way, what the masses it rests on can move it, each within its proven bounds",
                        if turn { "moment" } else { "force along" },
                        ceil3(masses),
                        if turn { "N*mm" } else { "N" }
                    ));
                    let (rf, rm) = ink_dynamics::reaction_rounding(run, path, m.t, Some(&local));
                    fact.notes.extend(rounding_note(if turn { rm } else { rf }, if turn { "N*mm" } else { "N" }, || {
                        let r = run.model.reactions.iter().position(|r| r.path == path)?;
                        run.model.reaction_screw_note(r, turn)
                    }));
                    let spun = if turn { bm - rm } else { bf - rf };
                    if round3(spun) > 0.0 {
                        fact.notes.push(format!(
                            "and within {} {} more either way: over the motion what spins is read round, at rest, and that is the most its departure from round moves this at any angle of its spin",
                            ceil3(spun),
                            if turn { "N*mm" } else { "N" }
                        ));
                    }
                    if run.span.is_some() {
                        fact.left_out.push("a reaction's peak between the moments read: they are chosen for the efforts".into());
                    }
                }
            }
            return Some(fact);
        }
        fact.notes.insert(0, format!("at t = {}", m.t));
        if let Some(why) = if speed { m.unsolved.clone() } else { run.model.refusal_lossless(k, m) } {
            return Some(open_fact(fact, undecided, format!("refused at t {}: {why}", m.t)));
        }
        fact.covers = vec![("t".into(), Covers::One)];
        if speed {
            fact.value = Some(m.rate[k]);
            let near = [self.moment.checked_sub(1), Some(self.moment + 1)]
                .into_iter()
                .flatten()
                .filter_map(|i| run.at.get(i))
                .filter(|(_, m)| m.unsolved.is_none())
                .map(|(_, m)| m.rate[k]);
            match j.map_or(Ok(None), |j| self.effort.between(j, self.effort.times(run), self.moment, run.span)) {
                Ok(between) => speed_band(&mut fact, m.rate[k], near, between),
                Err(step) => return Some(open_fact(fact, undecided, jump_note(step))),
            }
            return Some(fact);
        }
        if let Some(why) = crate::backdriven(run, k, m, &fact.unit) {
            return Some(open_fact(fact, Verdict::NotSettled(Unsettled::Lacks), why));
        }
        let x = m.effort[k];
        fact.value = Some(x);
        let (off, [least, most]) = (run.model.effort_band(k, m), run.model.effort_ends(k, m));
        let peak = self.effort.peak(run, k);
        let between = if run.span.is_some() { OFF_LINE * peak } else { 0.0 };
        let [less, more] = run.model.wire_effect(k, m).unwrap_or_default();
        let wires = less.max(more);
        if off > 0.0 || between + wires > 0.0 || least < most {
            fact.band = Some((least - off - less - if x < 0.0 { between } else { 0.0 }, most + off + more + if x >= 0.0 { between } else { 0.0 }));
            fact.notes.extend((between > 0.0).then(between_note).into_iter().chain((wires > 0.0).then(|| wires_note(wires))));
            fact.notes.extend(run.model.screw_note(k).or_else(|| (most - least > off).then(|| BEARING_OPEN.into())));
        }
        Some(fact)
    }
}
