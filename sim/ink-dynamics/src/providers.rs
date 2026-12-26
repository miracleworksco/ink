use crate::mechanism::build_as;
use crate::simulation::Run;
use crate::{Model, simulate};
use ink_lang::{Refused, Reload, Steps};
use std::sync::{Arc, OnceLock};

#[derive(Clone)]
pub(crate) struct EffortCheck {
    pub refusal: Option<Refused>,
    pub missing: Option<ink_lang::MissingMass>,
}

pub(super) type EffortChecks = OnceLock<Result<Vec<EffortCheck>, Refused>>;

pub(super) struct Shared {
    pub(super) checks: Option<EffortChecks>,
    pub(super) reload: Reload,
    pub(super) gravity: [f64; 3],
    pub(super) paths: Vec<String>,
    pub(super) reactions: Vec<String>,
    pub(super) held: Vec<(String, Vec<String>)>,
    pub(super) names: Vec<String>,
    pub(super) model: OnceLock<Result<(Model, Vec<usize>), Refused>>,
    pub(super) run: Option<Arc<Run>>,
}

pub(crate) enum Sprung {
    Spring { sim: Arc<simulate::Simulation>, i: usize, k: f64 },
    No,
}

pub(crate) fn with_springs(sim: Option<Result<Arc<simulate::Simulation>, String>>) -> Option<Result<Arc<simulate::Simulation>, String>> {
    match sim? {
        Ok(s) if s.model().released().is_empty() => None,
        other => Some(other),
    }
}

impl Sprung {
    pub(crate) fn of(sim: &Result<Arc<simulate::Simulation>, String>, model: &Model, a: usize) -> Result<Sprung, String> {
        let sim = sim.as_ref().map_err(Clone::clone)?;
        if model.commanded(a) {
            return Ok(Sprung::No);
        }
        let path = model.actuators[a].path.as_str();
        let sm = sim.model();
        if let Some(j) = sm.released().iter().position(|r| r.0 == path) {
            // A simulated deflection cannot restore the load evidence missing
            // from the rigid model. This also applies to effort and RMS claims.
            if let Some(why) = &model.actuators[a].unverified_load {
                return Err(why.clone());
            }
            let sim = sim.followed(path)?;
            let (i, _) = sim.released(path)?;
            return Ok(Sprung::Spring { sim, i, k: sm.released_stiffness(j) });
        }
        let behind = sm.springs_behind(path);
        if behind.is_empty() {
            return Ok(Sprung::No);
        }
        Err(format!(
            "its coordinates move what the file's simulation releases for its springs ({}): its load runs through them, so its effort is not the rigid \
             model's along the written motion, and is not found",
            behind.join(", ")
        ))
    }
}

/// A simulated value as ink reads one, and how far that is from it: ink has no number under 1e-100 in size but 0, and
/// the first touch of a push that builds from nothing gives one.
pub(crate) fn readable(x: f64) -> (f64, f64) {
    if x.abs() < 1.0 && ink_core::graph::wild(x) { (0.0, 1e-100) } else { (x, 0.0) }
}

pub(crate) fn spring_effort(sim: &simulate::Simulation, i: usize, k: f64, t: f64) -> Result<(f64, f64), String> {
    Ok(readable(-k * sim.at(i, t)?[0]))
}

pub(crate) fn spring_steps(model: &Model, a: usize, sim: &simulate::Simulation, i: usize, k: f64, span: (f64, f64), tol: f64) -> Steps {
    let mut ends = model.steps_eased(span, a, tol).ends;
    for m in sim.moments(i, span) {
        if span.0 < m && m < span.1 {
            ends.extend([m.next_down(), m.next_up()]);
        }
    }
    ends.sort_by(f64::total_cmp);
    ends.dedup();
    let loose = ends
        .windows(2)
        .map(|w| (w[0], w[1]))
        .filter(|&s| {
            let t = ink_core::eval::span_mid(s);
            spring_effort(sim, i, k, t).is_ok_and(|(e, _)| {
                (model.limit_undecided(a, s, e, tol) || model.rating_dip(a, s, e, tol)) && {
                    use ink_core::interval::{I, add_o, sub_o};
                    let m = model.at(t);
                    let lo = if m.lo[a] == f64::NEG_INFINITY { m.lo[a] } else { sub_o(I::point(m.lo[a]), I::point(tol)).lo };
                    let hi = if m.hi[a] == f64::INFINITY { m.hi[a] } else { add_o(I::point(m.hi[a]), I::point(tol)).hi };
                    lo <= e && e <= hi
                }
            })
        })
        .collect();
    Steps {
        ends,
        unchecked: Vec::new(),
        loose,
        strays: Vec::new(),
        basis: "its spring's force, measured at the efforts' steps (each moment an actuator's limit may jump a step of its own) and where it turns \
                back (its extremes), each the middle of a step of its own: an estimate between them; a step a limit may jump in across it is loose"
            .into(),
    }
}

impl Shared {
    pub(super) fn springs(&self) -> Option<Result<Arc<simulate::Simulation>, String>> {
        with_springs(self.run.as_ref().map(|r| r.sim()))
    }

    pub(super) fn sprung(&self, a: usize) -> Result<Sprung, Refused> {
        let Some(sim) = self.springs() else { return Ok(Sprung::No) };
        let (model, index) = self.model()?;
        Ok(Sprung::of(&sim, model, index[a])?)
    }

    pub(super) fn check(&self, checks: &EffortChecks, a: usize) -> Option<Refused> {
        let results = ink_kernel::once::get_or_compute(checks, || {
            let efforts = crate::mechanism::prepared(&self.reload, "root", 0.0, &self.held).and_then(|mut v| Model::check_efforts(&mut v, self.gravity)).map_err(refusal)?;
            self.paths
                .iter()
                .map(|p| {
                    efforts
                        .iter()
                        .find(|(path, _)| path == p)
                        .map(|(_, why)| why.clone())
                        .ok_or_else(|| Refused::from(format!("actuator {p} is not placed in the load with coordinates")))
                })
                .collect()
        });
        match results {
            Ok(all) => all[a].refusal.clone(),
            Err(why) => Some(why.clone()),
        }
    }

    pub(super) fn model(&self) -> Result<&(Model, Vec<usize>), Refused> {
        let m = ink_kernel::once::get_or_compute(&self.model, || {
            let model = build_as(&self.reload, "root", self.gravity, 0.0, &self.reactions, true, true, &self.held).map_err(refusal)?;
            let index = self
                .paths
                .iter()
                .map(|p| model.actuators.iter().position(|a| a.path == *p).ok_or_else(|| format!("actuator {p} is not placed in the load with coordinates")))
                .collect::<Result<_, _>>()?;
            Ok((model, index))
        });
        m.as_ref().map_err(Clone::clone)
    }
}

fn refusal(e: ink_lang::InkError) -> Refused {
    Refused { why: e.hint.as_ref().map_or(e.message.clone(), |h| format!("{}: {h}", e.message)), open: e.open }
}

pub(super) const FIXED_SHORTFALL: &str = "where a fixed-effort drive's required effort differs from its rating within the rounding of its load (its effort claim \
     is unknown there), the motion is that drive's to that rounding, and this is read to the shortfall's share of its own rounding either way";

/// Why an answer is short of its accuracy, whatever that says: masses not measured to it, and wires it leaves out.
pub(super) fn unmeasured<'a>(names: impl IntoIterator<Item = &'a String>, wires: Option<String>) -> Option<String> {
    let names: Vec<&str> = names.into_iter().map(String::as_str).collect();
    let masses = (!names.is_empty()).then(|| format!("masses it rests on are not measured to 2%: {}", names.join("; ")));
    let said: Vec<String> = masses.into_iter().chain(wires).collect();
    (!said.is_empty()).then(|| said.join(". And "))
}

pub(super) fn unseparated(model: &Model) -> Option<String> {
    (!model.unseparated.is_empty()).then(|| {
        format!(
            "the couplings' tensions rest on the balances of the joints they reach, which leave out what these bodies moving with them exert, \
             carried by no actuated joint or balancing one (a linkage's coupler on a driven crank, a belt's own mass): {}",
            model.unseparated.join(", ")
        )
    })
}
