use crate::providers::{Shared, Sprung, spring_effort, spring_steps, unmeasured};
use crate::{model, simulate};
use ink_lang::{Doc, Form, ParamProvider, Refused, Steps};
use std::sync::Arc;

pub(super) const RMS_USAGE: &str = "(effort-rms PATH): the RMS over the file's (t-span A B) of the effort the actuator PATH supplies (a joint with effort-limits, by \
    its instance path, root/arm/s/output), a torque a turn or a force a slide, as ink effort's rms: compare it with a record's continuous rating, \
    its unit said, e.g. (value (effort-rms root/arm/s/output) < (* 1N*m (get (get m.spec \"gearing\") \"rated-torque-Nm\")))";

impl Shared {
    fn omits(&self, actuator: usize) -> Option<String> {
        let (model, index) = self.model.get()?.as_ref().ok()?;
        let a = index[actuator];
        let omitted: Vec<_> = model.effort_friction(a).into_iter().chain(model.effort_wires_off(a)).collect();
        (!omitted.is_empty()).then(|| omitted.join("; "))
    }

    // The rigid model alone does not read the stiffness used by the spring simulation.
    fn effort_reads(&self, sim: Option<Arc<simulate::Simulation>>) -> Option<Vec<usize>> {
        let (model, _) = self.model().ok()?;
        let names = model.reads.iter().chain(sim.iter().flat_map(|s| &s.model().reads));
        let mut out: Vec<usize> = names.filter_map(|n| self.names.iter().position(|m| m == n)).collect();
        out.sort_unstable();
        out.dedup();
        Some(out)
    }
}

#[derive(Clone)]
pub(super) struct Effort {
    pub(super) shared: Arc<Shared>,
    pub(super) actuator: usize,
    pub(super) owns: [usize; 1],
    pub(super) tol: f64,
}

impl Form for Effort {
    fn name(&self) -> &str {
        "effort"
    }

    fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
        Some(Arc::new(self.clone()))
    }
}

impl ParamProvider for Effort {
    fn name(&self) -> &str {
        "the actuator's effort along the motion (ink effort; its effort-limits claim)"
    }

    fn owns(&self) -> &[usize] {
        &self.owns
    }

    fn uses_t(&self) -> bool {
        true
    }

    fn on_demand(&self) -> bool {
        true
    }

    fn warm_starts(&self) -> bool {
        false
    }

    fn feasibility(&self, params: &[f64], t: f64, _: Option<&[ink_lang::ProvidedParam]>) -> Result<Option<String>, Refused> {
        if let Some(checks) = &self.shared.checks
            && self.shared.model.get().is_none()
        {
            return self.shared.check(checks, self.actuator).map_or(Ok(None), Err);
        }
        self.refusal(params, t).map_or(Ok(None), Err)
    }

    fn missing_mass(&self, error: &ink_lang::InkError) -> Option<ink_lang::MissingMass> {
        // Only annotate the refusal actually returned, including when a spring or load
        // required the full model. Never build a model just to format a warning.
        let full;
        let check = if let Some(Ok((model, index))) = self.shared.model.get() {
            full = model.effort_check(index[self.actuator]);
            &full
        } else {
            &self.shared.checks.as_ref()?.get()?.as_ref().ok()?[self.actuator]
        };
        if check.refusal.as_ref()?.why == error.message { check.missing.clone() } else { None }
    }

    fn refusal(&self, params: &[f64], t: f64) -> Option<Refused> {
        match self.shared.sprung(self.actuator) {
            Err(why) => Some(why),
            Ok(Sprung::Spring { .. }) => self.provide(&mut params.to_vec(), t).err(),
            Ok(Sprung::No) => match self.shared.model() {
                Err(why) => Some(why),
                Ok((model, index)) => model.missing_effort_at(index[self.actuator], t).or_else(|| model.left_out(index[self.actuator])),
            },
        }
    }

    fn provide(&self, params: &mut [f64], t: f64) -> Result<Option<String>, Refused> {
        if let Sprung::Spring { sim, i, k } = self.shared.sprung(self.actuator)? {
            let (model, index) = self.shared.model()?;
            let a = index[self.actuator];
            let (e, error) = spring_effort(&sim, i, k, t)?;
            if let Some(why) = model.wire_omission(a) {
                let m = model.read(t);
                // Direct contact would change the spring history. A rigid
                // weight allowance cannot settle that simulation.
                if e + error >= m.lo[a] - self.tol && e - error <= m.hi[a] + self.tol {
                    return Err(format!("Wire contact is absent from the spring simulation. {why}").into());
                }
            }
            params[self.owns[0]] = e;
            return Ok(model.effort_wires(a));
        }
        let (model, index) = self.shared.model()?;
        params[self.owns[0]] = model.point_effort(index[self.actuator], t, self.tol)?.effort;
        Ok(unmeasured(&model.unsettled, model.wire_omission(index[self.actuator])))
    }

    fn error(&self, _params: &[f64], t: f64) -> Option<Vec<f64>> {
        let Ok(Sprung::Spring { sim, i, k }) = self.shared.sprung(self.actuator) else {
            let (model, index) = self.shared.model().ok()?;
            let read = model.point_effort(index[self.actuator], t, self.tol).ok()?;
            return read.measured.then(|| vec![read.band]);
        };
        Some(vec![k * sim.point_band(i, t) + spring_effort(&sim, i, k, t).ok()?.1])
    }

    fn reads(&self) -> Option<Vec<usize>> {
        self.shared.effort_reads(self.shared.springs().and_then(Result::ok))
    }

    fn left_out(&self) -> Option<String> {
        self.shared.omits(self.actuator)
    }

    fn note(&self) -> Option<String> {
        if let Ok(Sprung::Spring { .. }) = self.shared.sprung(self.actuator) {
            return Some(
                "its joint is released for the springs of the file's simulation: what it supplies is its spring's force, its stiffness times its \
                 following error (a stepper's holding torque against its load angle), an estimate known either way to within its stiffness times \
                 the following error's band at the span's end (measured, no bound: the simulation's note says how) and what the masses move it \
                 by, its limits read at the commanded speed"
                    .into(),
            );
        }
        let (model, index) = self.shared.model.get()?.as_ref().ok()?;
        let loss = model.loss_leaves_out(index[self.actuator]).then(|| {
            format!(
                "the loss its couplings charge to this effort rests on tensions that leave out what {} exert (moving with the joints whose balances \
                 give them, carried by no actuated or balancing joint): it can be off by up to its worst efficiency's share of what they need along \
                 its coordinates, and the claim is unknown where its margin is within that",
                model.unseparated.join(", ")
            )
        });
        let hub = model.effort_bearing_open(index[self.actuator]).then(|| crate::reactions::BEARING_OPEN.to_string());
        let notes: Vec<String> = loss.into_iter().chain(hub).chain(model.assumes(index[self.actuator])).chain(model.moved_by_t_note()).collect();
        (!notes.is_empty()).then(|| notes.join("; "))
    }

    fn steps(&self, _params: &[f64], span: (f64, f64)) -> Option<Result<Steps, Refused>> {
        if let Ok(Sprung::Spring { sim, i, k }) = self.shared.sprung(self.actuator) {
            return Some(self.shared.model().map(|(m, index)| spring_steps(m, index[self.actuator], &sim, i, k, span, self.tol)));
        }
        Some(self.shared.model().and_then(|(m, index)| {
            let a = index[self.actuator];
            if let Some(why) = m.missing_effort_at(a, span.0) {
                return Err(why);
            }
            let mut s = match m.bounded(a) {
                Ok(plan) => bounded(m, a, self.tol, span, &plan, &m.steps_eased(span, a, self.tol)),
                Err(why) => {
                    let mut s = m.steps_eased(span, a, self.tol);
                    s.basis = format!("{}; this effort is not bounded between its moments ({why}): an estimate there", s.basis);
                    estimated(m, a, self.tol, span, &mut s, None);
                    s
                }
            };
            if m.effort_wires_off(a).is_some() {
                s.basis.push_str(". Any interval bounds apply to the declared loads alone. The wire weight allowance is estimated at the sampled poses.");
            }
            let middles = s.ends.windows(2).map(|w| ink_core::eval::span_mid((w[0], w[1])));
            let most = [span.0, span.1].into_iter().chain(middles).map(|t| m.read(t).bound[a]).fold(0.0, f64::max);
            if most > 0.0 {
                s.basis = format!(
                    "{}; this effort is read with them round, within {most:.6} of the real one at any angle of their spins (at most, over the steps), \
                     a part of its band with the rounding of its load, what its bodies' measures are known to and its couplings' loss where that \
                     rests on bodies they leave out: its claim holds at a moment where the effort, its band either way, lies within its limits \
                     (eased by its accuracy), fails where it lies past one, and is undecided between",
                    s.basis
                );
            }
            Ok(s)
        }))
    }
}

fn bounded(m: &model::Model, a: usize, tol: f64, span: (f64, f64), plan: &model::Plan, steps: &Steps) -> Steps {
    let b = m.bound_steps(a, tol, plan, steps);
    let mut s = b.steps;
    let how = "this effort is bounded over each step, not only read at its moments: interval arithmetic rounded outward over every moment of the \
               step at once (each moving body's acceleration and partial velocities, its mass, centre and inertia anywhere in their proven bounds, \
               a body spinning with a link read with its spin at rest too, what of it is not round about the spin taken at every angle, the loads, \
               the couplings' losses each way power may pass them, the drives' split over the step, its limits over the step's speeds), a step whose bound crosses a limit halved while that may settle it";
    let refused = !b.failed && b.unsettled.is_empty() && {
        let middles = s.ends.windows(2).map(|w| (w[0], w[1])).filter(|w| !s.unchecked.contains(w)).map(ink_core::eval::span_mid);
        [span.0, span.1].into_iter().chain(middles).any(|t| m.point_effort(a, t, tol).is_err())
    };
    let tail = match (b.failed, b.unsettled.len(), s.unchecked.is_empty(), refused) {
        (true, 0, _, _) => format!(" ({} halvings): it crosses a limit at a moment read, past its band there", b.halved),
        (true, n, _, _) => {
            format!(" ({} halvings): a moment read crossed a limit past its band there; {n} unsettled steps read at their moments alone: an estimate there", b.halved)
        }
        (false, 0, true, false) => format!(" ({} halvings, {} steps): within its limits at every moment of the span, not only at those read", b.halved, b.proven),
        (false, 0, false, false) => {
            format!(" ({} halvings): within its limits at every moment of its {} steps, not only at those read, the unchecked ones aside", b.halved, b.proven)
        }
        (false, 0, _, true) => format!(" ({} halvings, {} steps): a moment read was refused or left undecided, so not proven over the span", b.halved, b.proven),
        (false, n, _, _) => format!(
            " ({} halvings): within its limits throughout {} steps; {n} it did not settle (its bound still crossing a limit at the budget, as a \
             turn too fast for a step's bound leaves a body that is not round about it or not shown to spin with a link, or at the step's middle \
             within what the masses or the rounding are known to of one), read at their moments alone: an estimate there",
            b.halved, b.proven
        ),
    };
    s.basis = format!("{}; {how}{tail}", s.basis);
    if !b.unsettled.is_empty() {
        estimated(m, a, tol, span, &mut s, Some(&b.unsettled));
    }
    s
}

fn estimated(m: &model::Model, a: usize, tol: f64, span: (f64, f64), s: &mut Steps, only: Option<&[(f64, f64)]>) {
    let mine = |step: &(f64, f64)| only.is_none_or(|o| o.contains(step));
    let gaps: Vec<(f64, f64)> = m.rating_gaps(a, span, s, tol).into_iter().filter(mine).collect();
    s.loose.extend(gaps);
    let reads: Vec<((f64, f64), Vec<f64>)> = s
        .ends
        .windows(2)
        .enumerate()
        .map(|(i, w)| {
            let at = [ink_core::eval::span_mid((w[0], w[1]))].into_iter().chain((i == 0).then_some(span.0)).chain((i + 2 == s.ends.len()).then_some(span.1));
            let read = |t| {
                let r = m.read(t);
                let ([least, most], margin) = (m.chosen_ends(a, &r), m.eased_margin(a, &r, tol));
                let spare = match m.wire_margin(a, &r, tol) {
                    Some((left, extra)) if margin >= 0.0 => (left - extra).max(0.0),
                    _ => margin,
                };
                [least.abs().max(most.abs()), spare]
            };
            ((w[0], w[1]), at.flat_map(read).collect())
        })
        .collect();
    let between = model::OFF_LINE * reads.iter().flat_map(|r| r.1.iter().step_by(2)).fold(0.0f64, |p, &x| p.max(x));
    let tight: Vec<(f64, f64)> = reads
        .iter()
        .filter(|(step, r)| mine(step) && r.iter().skip(1).step_by(2).any(|&x| x >= 0.0 && x < between) && !s.unchecked.contains(step) && !s.loose.contains(step))
        .map(|r| r.0)
        .collect();
    if !tight.is_empty() {
        s.basis = format!(
            "{}; this effort lies inside its limits{} by less than {between:.6}, the {}% of its peak a peak between the moments read may lie over \
             them, in {} of its steps read at their moments alone: those decide nothing",
            s.basis,
            if tol > 0.0 { format!(" (eased by its accuracy, {tol:.6})") } else { String::new() },
            100.0 * model::OFF_LINE,
            tight.len()
        );
        s.loose.extend(tight);
    }
}

#[derive(Clone)]
pub(super) struct Rmsing {
    pub(super) shared: Arc<Shared>,
    pub(super) actuator: usize,
    pub(super) owns: [usize; 1],
}

impl Form for Rmsing {
    fn checks_clock(&self, source: &dyn Form, f: ink_core::graph::NodeId) -> bool {
        // check_loads checks the actual forces and torques on the whole
        // duty, even when the caller asked about one pose.
        (source as &dyn std::any::Any).downcast_ref::<crate::Load>().is_some_and(|l| l.run && (l.force.contains(&f) || l.torque.contains(&f)))
    }

    fn name(&self) -> &str {
        "effort-rms"
    }

    fn provider(&self, _: &Doc) -> Option<Arc<dyn ParamProvider>> {
        Some(Arc::new(self.clone()))
    }
}

impl ParamProvider for Rmsing {
    fn name(&self) -> &str {
        "the RMS of an actuator's effort over the file's span (ink effort's rms; (effort-rms PATH))"
    }

    fn owns(&self) -> &[usize] {
        &self.owns
    }

    fn uses_t(&self) -> bool {
        false
    }

    fn on_demand(&self) -> bool {
        true
    }

    fn warm_starts(&self) -> bool {
        false
    }

    fn refusal(&self, params: &[f64], t: f64) -> Option<Refused> {
        let (model, index) = match self.shared.model() {
            Ok(m) => m,
            Err(why) => return Some(why),
        };
        if let Some(why) = &model.actuators[index[self.actuator]].rms_refusal {
            return Some(Refused::from(why.as_str()));
        }
        match (model.span, self.shared.sprung(self.actuator)) {
            (None, _) | (_, Ok(Sprung::Spring { .. })) => self.provide(&mut params.to_vec(), t).err(),
            (_, Err(why)) => Some(why),
            (Some(_), Ok(Sprung::No)) => model.missing_effort_at(index[self.actuator], t).or_else(|| model.left_out(index[self.actuator])),
        }
    }

    fn provide(&self, params: &mut [f64], _t: f64) -> Result<Option<String>, Refused> {
        let (model, index) = self.shared.model()?;
        let a = index[self.actuator];
        if let Some(why) = model.missing_effort_at(a, _t) {
            return Err(why);
        }
        if let Some(why) = &model.actuators[a].rms_refusal {
            return Err(Refused::from(why.as_str()));
        }
        let span = model.span.ok_or_else(|| format!("an RMS effort is over the file's span: it declares no (t-span A B) ({RMS_USAGE})"))?;
        if let Sprung::Spring { sim, i, k } = self.shared.sprung(self.actuator)? {
            if let Some(why) = model.wire_omission(a) {
                return Err(format!("Wire contact is absent from the spring simulation. {why}").into());
            }
            params[self.owns[0]] = k * sim.rms(i, span)?;
            return Ok(model.effort_wires(a));
        }
        params[self.owns[0]] = model.rms(a, span)?.0;
        Ok(unmeasured(&model.unsettled, model.wire_omission(a)))
    }

    fn reads(&self) -> Option<Vec<usize>> {
        let sim = match self.shared.sprung(self.actuator).ok()? {
            Sprung::Spring { sim, .. } => Some(sim),
            Sprung::No => None,
        };
        self.shared.effort_reads(sim)
    }

    fn error(&self, params: &[f64], t: f64) -> Option<Vec<f64>> {
        Some(self.error_intervals(params, t)?.into_iter().map(ink_core::interval::mag).collect())
    }

    fn error_intervals(&self, _: &[f64], _: f64) -> Option<Vec<ink_core::interval::I>> {
        let (model, index) = self.shared.model().ok()?;
        if let Ok(Sprung::Spring { sim, i, k }) = self.shared.sprung(self.actuator) {
            let w = k * sim.rms_band(i, model.span?);
            return Some(vec![ink_core::interval::I::new(-w, w)]);
        }
        let band = model.rms_interval(index[self.actuator], model.span?).ok()?.1;
        (band.lo < 0.0 || band.hi > 0.0).then(|| vec![band])
    }

    fn left_out(&self) -> Option<String> {
        self.shared.omits(self.actuator)
    }

    fn note(&self) -> Option<String> {
        let method = self.integration_note()?;
        let Some(Ok((model, index))) = self.shared.model.get() else { return Some(method) };
        let drive = &model.actuators[index[self.actuator]];
        let mut notes = vec![method];
        notes.extend(model.screw_note(index[self.actuator]));
        if !drive.estimated_inputs.is_empty() {
            notes.push(format!("Estimated inputs include {}.", drive.estimated_inputs.join(", ")));
        }
        if drive.estimated_join && matches!(self.shared.sprung(self.actuator), Ok(Sprung::No)) {
            notes.push(format!("RMS includes an allowance of {}% of peak effort for changes between samples.", model::OFF_LINE * 100.0));
        }
        Some(notes.join(" "))
    }
}

impl Rmsing {
    fn integration_note(&self) -> Option<String> {
        if let Ok(Sprung::Spring { .. }) = self.shared.sprung(self.actuator) {
            return Some(
                "its joint is released for the springs of the file's simulation: its RMS effort is its spring's force's, its stiffness times its \
                 following error's RMS (Gauss-Legendre over each step of the simulation), an estimate known either way to within its stiffness \
                 times the following error's band at the span's end, the most the masses move it over the span, and each step across a \
                 switch's band there weighed by its share of the span (measured, no bound: the simulation's note says how)"
                    .into(),
            );
        }
        Some(
            "RMS is estimated by integrating the square of the curve through each step's middle sample and its two neighbours, using only the middle sample on loose steps. \
             A direct upper limit must accommodate the high end of the estimated RMS range."
                .into(),
        )
    }
}
