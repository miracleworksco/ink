use super::couplings::times_up;
use super::drives::UNCERTAIN_DRIVES;
use super::{InBearings, Model, Moment, NO_MASS, Num, dot_n};
use ink_core::eval::Ctx;
use ink_core::interval::{add_up, sum_up};
use ink_lang::Refused;

/// Scale-invariant (1e-200 mm does not square to 0), and exactly 0 at one point so an unbounded force there moves no moment.
pub(crate) fn arm(p: [f64; 3], o: [f64; 3]) -> f64 {
    let d = (p[0] - o[0]).abs().hypot(p[1] - o[1]).hypot(p[2] - o[2]);
    if d == 0.0 { 0.0 } else { (d * (1.0 + 1e-12)).next_up() }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointEffort {
    pub effort: f64,
    pub band: f64,
    pub measured: bool,
    pub holds: bool,
}

/// Rounded outward: to nearest, a margin of 1 - 1e-17 reads as 1 and meets a band of 1.
pub(crate) fn within(effort: f64, band: f64, lo: f64, hi: f64, tol: f64) -> Option<bool> {
    use ink_core::interval::{I, add_o, sub_o};
    let numbers = effort.is_finite() && (0.0..f64::INFINITY).contains(&band) && (0.0..f64::INFINITY).contains(&tol) && !lo.is_nan() && !hi.is_nan();
    if !numbers {
        return None;
    }
    let x = add_o(I::point(effort), I::new(-band, band));
    // An unbounded side bounds nothing (and Inf less Inf is no margin).
    let open = I::point(f64::INFINITY);
    let above = if lo == f64::NEG_INFINITY { open } else { sub_o(x, I::point(lo)) };
    let below = if hi == f64::INFINITY { open } else { sub_o(I::point(hi), x) };
    let eased = add_o(I::new(above.lo.min(below.lo), above.hi.min(below.hi)), I::point(tol));
    if eased.lo >= 0.0 {
        Some(true)
    } else if eased.hi < 0.0 {
        Some(false)
    } else {
        None
    }
}

/// Rounded to ease no more: to nearest, an upper limit of 1 + 2^-52 eased by 2^-53 reads 1 + 2^-51.
pub(crate) fn eased(r: ink_core::interval::I, tol: f64) -> (f64, f64) {
    use ink_core::interval::{I, add_o, sub_o};
    let keep = |x: f64, e: f64| if x.is_infinite() && tol.is_finite() && tol >= 0.0 { x } else { e };
    (keep(r.hi, sub_o(r, I::point(tol)).hi), keep(r.lo, add_o(r, I::point(tol)).lo))
}

/// Rounded down: to nearest, 28.95 N under -9_999_999_999_999_970 N eased by 1e16 N reads 2 N inside, not 1.05 N.
pub(crate) fn eased_margin(effort: f64, lo: f64, hi: f64, tol: f64) -> f64 {
    use ink_core::interval::{I, add_o, sub_o};
    if !tol.is_finite() || tol < 0.0 {
        return f64::NAN;
    }
    let side = |x: f64, y: f64| match x.is_finite() && y.is_finite() {
        false => x - y,
        true => add_o(sub_o(I::point(x), I::point(y)), I::point(tol)).lo,
    };
    let (above, below) = (side(effort, lo), side(hi, effort));
    if above.is_nan() || below.is_nan() { f64::NAN } else { above.min(below) }
}

/// The way to an answer where a coupling's loss is not found: a wheel's friction and its opposite, on what carries it.
pub(super) const LOSS_AS_LOAD: &str = "give it and what tightens with it an efficiency of 1 and write what they lose as a load on a wheel they pass, against its \
                                       turn, (load NAME WHEEL (torque ...)). They lose 1/E - 1 of the power they then give all they move, or where a drive holds \
                                       back what moves them, and with this load still does, 1 - E of the power they are given: over the wheel's speed, all as \
                                       the part that carries the wheel sees them. Where that part moves too, load it with the opposite torque, which it holds \
                                       the wheel with";

/// What the joint of reaction `r` carries along its own axis, where it is more than a mass measured to a part in a thousand may leave.
fn along_axis(m: &Moment, r: usize, turn: bool, axis: usize) -> Option<f64> {
    let (force, moment) = m.reactions[r].local();
    let load = if turn { moment } else { force };
    Some(load[axis].abs()).filter(|&x| x > 1e-3 * dot_n(&load, &load).sqrt() + 0.01)
}

impl Model {
    fn blocking_bodies(&self, a: usize) -> impl Iterator<Item = (&str, &str)> {
        let coupled = &self.actuators[a].coupled;
        // A compiled actuator's coupled coordinates already include their entire sets.
        self.massless.iter().filter(|(_, _, along)| along.iter().any(|k| coupled.contains(k))).map(|(label, def, _)| (label.as_str(), def.as_str()))
    }

    pub fn blocked(&self, a: usize) -> Vec<&str> {
        self.blocking_bodies(a).map(|(label, _)| label).collect()
    }

    pub fn blocks_reaction(&self, r: usize) -> Vec<&str> {
        self.massless_in(&self.reactions[r].coords)
    }

    pub fn blocks_coupling(&self, c: usize) -> Vec<&str> {
        let ends = self.couplings[c].ends.iter();
        let coords: Vec<usize> = ends.flat_map(|e| e.dq.iter().map(|(k, _)| *k).chain(e.input.iter().flat_map(|i| i.along.iter().map(|(k, _)| *k)))).collect();
        self.massless_in(&coords)
    }

    pub fn blocks_coord(&self, k: usize) -> Vec<&str> {
        self.massless_in(&[k])
    }

    fn massless_in(&self, coords: &[usize]) -> Vec<&str> {
        let sets: Vec<usize> = coords.iter().map(|&k| self.sets[k]).collect();
        self.massless.iter().filter(|(_, _, along)| along.iter().any(|k| sets.contains(&self.sets[*k]))).map(|(label, ..)| label.as_str()).collect()
    }

    /// A coordinate needing zero effort at the sampled moments can still lack a drive.
    pub(crate) fn undriven(&self, k: usize) -> bool {
        self.coords[k].moves && self.actuators.iter().all(|a| matches!(a.along[k], Num::C(0.0)))
    }

    fn reaction(&self, path: &str) -> Option<usize> {
        self.reactions.iter().position(|r| r.path == path)
    }

    /// Whether the joint at `path` is written to move by a coordinate nothing drives.
    pub(crate) fn moves_undriven(&self, path: &str) -> bool {
        self.reaction(path).is_some_and(|r| self.reactions[r].coords.iter().any(|&k| self.undriven(k) && !self.simulated.iter().any(|s| s.0 == k)))
    }

    /// Whether the joint at `path`, still through all these moments, is loaded through what couples it with nothing to hold it: it
    /// is loaded along its axis, what moves it needs effort, no actuator gives any along that, and the couplings' balance is not met
    /// without.
    pub(crate) fn loaded_still<'a>(&self, path: &str, turn: bool, axis: usize, mut at: impl Iterator<Item = &'a Moment>) -> bool {
        let Some(r) = self.reaction(path) else { return false };
        let coords = &self.reactions[r].coords;
        let simulated = |k: usize| self.simulated.iter().any(|s| s.0 == k);
        let free = |&&k: &&usize| !simulated(k) && self.actuators.iter().all(|a| matches!(a.along[k], Num::C(0.0)));
        if coords.iter().any(|&k| self.coords[k].moves) || !self.blocks_reaction(r).is_empty() {
            return false;
        }
        let needs = |m: &Moment, k: usize| m.f[k].abs() > m.bound_f[k] + 16.0 * m.rounding(k);
        at.any(|m| {
            m.unsolved.is_none() && along_axis(m, r, turn, axis).is_some() && self.reaction_refused_lossless(r, m).is_some() && coords.iter().filter(free).any(|&k| needs(m, k))
        })
    }

    /// The couplings that hold the joint at `path` to another and lose some of what they pass, or may.
    pub(crate) fn loses(&self, path: &str, t: f64) -> bool {
        self.reaction(path).is_some_and(|r| self.losing(&self.reactions[r].coords, t).next().is_some())
    }

    /// The most a joint that is no actuator's needs along its own axis at these moments, and when, where nothing supplies it:
    /// nothing drives what moves it, or it is still and nothing holds it.
    pub(crate) fn unsupplied_along<'a>(&self, path: &str, turn: bool, axis: usize, at: impl Iterator<Item = &'a Moment>) -> Option<(f64, f64)> {
        let r = self.reaction(path)?;
        let still = !self.reactions[r].coords.iter().any(|&k| self.coords[k].moves);
        if !self.blocks_reaction(r).is_empty() || !still && !self.moves_undriven(path) {
            return None;
        }
        let needs = |m: &Moment| {
            let known = m.unsolved.is_none() && (!still || self.reaction_refused_lossless(r, m).is_none());
            along_axis(m, r, turn, axis).filter(|_| known).map(|load| (load, m.t))
        };
        at.filter_map(needs).max_by(|a, b| a.0.total_cmp(&b.0))
    }

    pub(super) fn needs_drive(&self, k: usize) -> bool {
        !self.simulated.iter().any(|s| s.0 == k) && (self.coords[k].moves || self.actuators.iter().any(|a| !matches!(a.along[k], Num::C(0.0))))
    }

    pub fn leaves_out(&self, a: usize) -> Option<String> {
        self.left_out(a).map(String::from)
    }

    pub fn left_out(&self, a: usize) -> Option<Refused> {
        let out = &self.actuators[a].leaves_out;
        (!out.is_empty()).then(|| {
            Refused::outside(format!("its effort leaves out bodies whose shape moves with what moves it, or whose mass changes, whose inertia is not counted: {}", out.join(", ")))
        })
    }

    pub fn refusal(&self, a: usize, m: &Moment) -> Option<String> {
        self.refusal_words(a, m, false)
    }

    pub fn refusal_lossless(&self, a: usize, m: &Moment) -> Option<String> {
        self.refusal_words(a, m, true)
    }

    pub(crate) fn effort_check(&self, a: usize) -> crate::providers::EffortCheck {
        let refusal = self.missing_mass(a);
        let missing = refusal.as_ref().map(|_| {
            let mut definitions: Vec<_> = self.blocking_bodies(a).map(|(_, def)| def.to_owned()).collect();
            definitions.sort();
            definitions.dedup();
            ink_lang::MissingMass { actuator: self.actuators[a].path.clone(), definitions, hint: NO_MASS }
        });
        crate::providers::EffortCheck { refusal: refusal.or_else(|| self.left_out(a)), missing }
    }

    pub fn missing_mass(&self, a: usize) -> Option<Refused> {
        let without = self.blocked(a);
        (!without.is_empty()).then(|| Refused::lacks(format!("these moving bodies have no mass: {}: {NO_MASS}", self.massless_said(&without))))
    }

    pub(crate) fn missing_installation(&self, uses: impl Fn(usize) -> bool) -> Option<Refused> {
        let (belt, _) = self.couplings.iter().zip(&self.trains).find(|(c, train)| c.pretension.is_none() && uses(**train))?;
        Some(Refused::lacks(format!("{} has unknown installed pretension: give the installed force per span", belt.name)))
    }

    // Dependence is structural. A stopped joint still holds a load, and a shaft on the
    // same train can carry it even when the belt does not meet the motor directly.
    pub(crate) fn missing_pretension(&self, coords: &[usize]) -> Option<Refused> {
        self.missing_installation(|train| self.moving_trains(coords).any(|t| t == train))
    }

    pub(super) fn moving_trains(&self, coords: &[usize]) -> impl Iterator<Item = usize> {
        let moves = move |c: &super::Coupled| c.moves(coords) || c.ends.iter().any(|e| e.dq.iter().any(|(k, _)| coords.contains(k)));
        self.couplings.iter().zip(&self.trains).filter_map(move |(c, &t)| moves(c).then_some(t))
    }

    pub fn missing_reaction_pretension(&self, r: usize) -> Option<Refused> {
        self.missing_installation(|train| self.trains.iter().enumerate().any(|(c, &t)| train == t && self.reaches(c, r)))
    }

    pub fn missing_effort_pretension(&self, a: usize) -> Option<Refused> {
        self.missing_pretension(&self.actuators[a].coupled)
    }

    fn missing_load(&self, a: usize) -> Option<Refused> {
        self.actuators[a].unverified_load.as_deref().map(Refused::from).or_else(|| self.missing_mass(a))
    }

    pub(crate) fn missing_effort_at(&self, a: usize, t: f64) -> Option<Refused> {
        self.missing_load(a).or_else(|| {
            let missing = self.missing_effort_pretension(a)?;
            Some(self.at(t).invalid_motion.as_deref().map(Refused::from).unwrap_or(missing))
        })
    }

    pub(super) fn missing_effort_data(&self, a: usize, m: &Moment) -> Option<Refused> {
        self.actuators[a]
            .unavailable
            .as_deref()
            .map(Refused::from)
            .or_else(|| self.missing_load(a))
            .or_else(|| self.missing_effort_pretension(a).map(|missing| m.invalid_motion.as_deref().map(Refused::from).unwrap_or(missing)))
    }

    pub fn refused(&self, a: usize, m: &Moment) -> Option<Refused> {
        if let Some(why) = &m.unsolved {
            return Some(Refused::from(why.clone()));
        }
        if let Some(why) = self.missing_effort_data(a, m) {
            return Some(why);
        }
        self.refusal_words(a, m, false).map(|why| match self.left_out(a) {
            Some(left) if left.why == why => left,
            _ => Refused::from(why),
        })
    }

    pub fn effort_band(&self, a: usize, m: &Moment) -> f64 {
        if self.missing_effort_pretension(a).is_some() {
            return f64::INFINITY;
        }
        if self.commanded(a) {
            return 0.0;
        }
        let b = ink_core::interval::sum_up([m.noise[a], m.bound[a], m.mass[a], m.loss_bound[a]].into_iter());
        if b.is_nan() { f64::INFINITY } else { b }
    }

    /// How far below and above effort `a` of `m` it would be with the losses in their wheels' own bearings, as in `there`
    /// (`Model::in_bearings`), past what `m` is itself read to.
    fn effort_moves(&self, a: usize, m: &Moment, there: &InBearings) -> [f64; 2] {
        let band = self.effort_band(a, m);
        there.0.iter().fold([0.0; 2], |[less, more], lot| {
            let [below, above] = lot.ends(2.0 * m.noise[a], |x| {
                // Not found there, or not all given by a motor. No refusal by its limits is asked: those read this.
                let lost = self.coupling_refusal(&self.actuators[a].coupled, x, false).or_else(|| self.unmet(a, x)).is_some();
                (if lost { f64::INFINITY } else { x.effort[a] - m.effort[a] }, (self.effort_band(a, x) - band).max(0.0))
            });
            [add_up(less, below), add_up(more, above)]
        })
    }

    /// How far below and above what effort `a` reads, past its band, it may be: efficiency does not say whether a wheel that a
    /// turning part turns past loses against that part, as read, or in its own bearing, which that part does not feel.
    pub fn effort_open(&self, a: usize, m: &Moment) -> [f64; 2] {
        if self.commanded(a) || m.frictions.iter().all(|fr| fr.open.is_none()) {
            return [0.0; 2];
        }
        let (at, there) = self.bearings(m.t);
        self.effort_moves(a, &at, &there)
    }

    /// Peak and RMS ratings must cover every possible static balance.
    pub fn effort_ends(&self, a: usize, m: &Moment) -> [f64; 2] {
        let [lo, hi] = self.chosen_ends(a, m);
        if self.actuators[a].holding_screw.is_none() {
            return [lo, hi];
        }
        let range = ink_core::interval::add_o(ink_core::interval::I::new(lo, hi), self.thread_shift(a, m));
        [range.lo, range.hi]
    }

    /// Effort limits ask whether the chosen holding balance is feasible.
    pub(crate) fn chosen_ends(&self, a: usize, m: &Moment) -> [f64; 2] {
        let [less, more] = self.effort_open(a, m);
        [m.effort[a] - less, m.effort[a] + more]
    }

    pub fn effort_within(&self, a: usize, m: &Moment, tol: f64) -> Option<bool> {
        self.within_limits(a, m, m.effort[a], tol)
    }

    /// Whether actuator `a` giving `effort`, known as far as the effort of `m` is, is within its limits.
    pub(super) fn within_limits(&self, a: usize, m: &Moment, effort: f64, tol: f64) -> Option<bool> {
        let [less, more] = self.effort_open(a, m);
        within(effort + 0.5 * (more - less), add_up(self.effort_band(a, m), 0.5 * add_up(less, more)), m.lo[a], m.hi[a], tol)
    }

    pub(crate) fn eased_margin(&self, a: usize, m: &Moment, tol: f64) -> f64 {
        let [least, most] = self.chosen_ends(a, m);
        eased_margin(least, m.lo[a], m.hi[a], tol).min(eased_margin(most, m.lo[a], m.hi[a], tol))
    }

    pub fn point_effort(&self, a: usize, t: f64, tol: f64) -> Result<PointEffort, Refused> {
        let m = self.read(t);
        let reading = |m: &Moment, holds: bool| PointEffort { effort: m.effort[a], band: self.effort_band(a, m), measured: m.mass[a] > 0.0, holds };
        if let Some(why) = self.refused(a, &m) {
            return if self.past_them_all(a, &m, tol) { Ok(reading(&m, false)) } else { Err(why) };
        }
        let outside = |m: &Moment| {
            if let Some(why) = self.held_by_friction(a, m, tol) {
                return Err(why.into());
            }
            Ok(reading(m, false))
        };
        if let Some(holds) = self.effort_within(a, &m, tol) {
            if !holds {
                return outside(&m);
            }
            if let Some(why) = self.wires_may_take(a, &m, tol) {
                return Err(why.into());
            }
            return Ok(reading(&m, true));
        }
        if m.bound[a] > 0.0 {
            let real = self.at(t);
            if self.refused(a, &real).is_none() && self.effort_within(a, &real, tol) == Some(false) {
                return outside(&real);
            }
        }
        Err(Refused::from(self.undecided(a, &m, tol)))
    }

    /// The couplings that move with `coords` and lose some of what they pass, or may.
    pub(super) fn losing<'a>(&'a self, coords: &'a [usize], t: f64) -> impl Iterator<Item = &'a super::Coupled> {
        let ctx = Ctx::new(t, self.params.clone());
        self.couplings.iter().filter(move |c| c.moves(coords) && !c.joint() && !c.efficiency.as_ref().is_some_and(|(e, b)| e.at(&ctx) == 1.0 && b.at(&ctx) == 1.0))
    }

    /// Why motor `a`, standing still, is not known to be asked too much where the chosen effort is past its limits: at rest
    /// its couplings' friction holds what it can of it, anything between what creeping either way would ask of the motor.
    fn held_by_friction(&self, a: usize, m: &Moment, tol: f64) -> Option<String> {
        if m.rate[a] != 0.0 || self.springs.is_some() || self.commanded(a) {
            return None;
        }
        let lossy = self.losing(&self.actuators[a].coupled, m.t).next()?;
        if matches!(self.actuators[a].holding_screw, Some(super::StaticScrew::Direct(_))) {
            let [least, most] = self.effort_ends(a, m);
            let band = add_up(self.effort_band(a, m), tol);
            return (!(least > add_up(m.hi[a], band)) && !(most < -add_up(-m.lo[a], band))).then(|| {
                format!(
                    "static friction in {} allows motor torque from {least:.6} to {most:.6} N mm. Another balance may meet its limits [{:.6}, {:.6}]",
                    lossy.name, m.lo[a], m.hi[a]
                )
            });
        }
        let creeping = |way: f64| {
            let creep: Vec<f64> = m.bm[a].iter().map(|b| if *b == 0.0 { 0.0 } else { way * 1e-9 * b.signum() }).collect();
            let x = self.compute_creeping(m.t, &creep, &[]);
            let [less, more] = self.effort_moves(a, &x, &self.in_bearings(&x, &creep));
            let band = self.effort_band(a, &x);
            (self.refused(a, &x).is_none() && x.effort[a].is_finite()).then(|| (x.effort[a], x.effort[a] - less - band, x.effort[a] + more + band))
        };
        let of = if self.actuators[a].turn { "N mm" } else { "N" };
        let friction = format!(
            "it stands still here, and at rest the friction of its couplings ({}) may hold some of its load, or all of it, which Ink does not judge. A motor that can give {:.6} {of} there holds it with no friction; or write what friction holds as a load on it (load NAME PATH (force ...) or (torque ...))",
            lossy.name, m.effort[a]
        );
        // More than one coordinate may creep each its own way.
        let ways = (m.bm[a].iter().filter(|b| **b != 0.0).count() == 1).then(|| (creeping(1.0), creeping(-1.0)));
        let Some((Some((x, least, most)), Some((y, l, h)))) = ways else { return Some(friction) };
        let (least, most) = (least.min(l), most.max(h));
        (!(least > m.hi[a] + tol) && !(most < m.lo[a] - tol))
            .then(|| format!("{friction}. Creeping one way it would need {x:.6} {of} and the other {y:.6}, and it can give {:.6} to {:.6}", m.lo[a], m.hi[a]))
    }

    pub(crate) fn undecided(&self, a: usize, m: &Moment, tol: f64) -> String {
        let (e, lo, hi) = (m.effort[a], m.lo[a], m.hi[a]);
        if !e.is_finite() {
            return format!("its effort here is not a finite number ({e}): it has no margin to its limits");
        }
        if lo.is_nan() || hi.is_nan() {
            return format!("its limits here are not numbers ([{lo}, {hi}]): its effort, {e:.6}, has no margin to them");
        }
        if within(e, self.effort_band(a, m), lo, hi, tol).is_some() {
            let [least, most] = self.chosen_ends(a, m);
            let range = match least.is_finite() && most.is_finite() {
                true => format!("its effort may be {least:.6} to {most:.6}, reading {e:.6}, and its limits [{lo:.6}, {hi:.6}] hold only some of that"),
                false => format!(
                    "its effort reads {e:.6}, and how far from that it may be is not found (with one of those losses in its bearing no motor gives it, or too many of them move the same line's pull)"
                ),
            };
            return format!(
                "a wheel off a turning part drives what that part carries, and efficiency does not say whether it loses against that part or in its own bearing: \
                 {range}: undecided here. For an answer, {LOSS_AS_LOAD}"
            );
        }
        let loss = format!(
            "its couplings' loss, which rests on tensions that leave out what {} exert, moving with its coordinates through nothing a joint or \
             coupling declares (place them on the joint they ride, or relate them)",
            self.unseparated.join(", ")
        );
        let parts = [
            (m.noise[a], "the rounding of its load (a margin only within rounding decides nothing)".to_string()),
            (m.bound[a], "the departure from round of the bodies read with their spin at rest read round, at any angle of their spins (motion.basis)".into()),
            (m.mass[a], "what its bodies' measures are known to (none bounds it where they, or a balance's rounding, may take a one-way line past 0, to push)".into()),
            (m.loss_bound[a], loss),
        ];
        let by = |b: f64| if b.is_nan() { "no bound (not a number)".to_string() } else { format!("{b:.6e}") };
        let parts: Vec<String> = parts.iter().filter(|p| p.0 != 0.0).map(|(b, what)| format!("{}, {what}", by(*b))).collect();
        let parts = if parts.is_empty() { "the rounding of its margin".to_string() } else { parts.join("; ") };
        let eased = if tol > 0.0 { format!(" (eased by its accuracy, {tol:.6})") } else { String::new() };
        format!(
            "its effort, {e:.6}, has a margin of {:.6} to its limits [{lo:.6}, {hi:.6}]{eased}, which what it is read to can move by {} ({parts}): \
             undecided here; a margin beyond that decides",
            m.margin(a),
            by(self.effort_band(a, m)),
        )
    }

    fn refusal_words(&self, a: usize, m: &Moment, lossless: bool) -> Option<String> {
        self.unfound(a, m, lossless).or_else(|| self.crossed(a, m).find_map(|b| self.crossed_at(b, m))).or_else(|| self.unmet(a, m))
    }

    /// The actuators whose limits here hold no effort, by which `a` is refused: its own, and any it shares a coordinate with.
    fn crossed<'a>(&'a self, a: usize, m: &'a Moment) -> impl Iterator<Item = usize> + 'a {
        // A valid bound cannot refuse another actuator, regardless of their shared coordinates.
        let reads = |n: &Num| !matches!(n, Num::C(x) if *x == 0.0);
        let shares = move |b: usize| self.actuators[a].along.iter().zip(&self.actuators[b].along).any(|(x, y)| reads(x) && reads(y));
        (0..self.actuators.len()).filter(move |&b| !(m.lo[b] <= m.hi[b]) && (b == a || shares(b)))
    }

    /// Whether `m.effort[a]` is all actuator `a` gives: no refusal, or one of limits it does not rest on.
    pub(crate) fn effort_whole(&self, a: usize, m: &Moment) -> bool {
        // Limits say an effort where they clamp a command, or split a load among more drives than it takes.
        let shared = || self.drives.iter().any(|d| d.motors.contains(&a) || d.held.contains(&a)) && !self.reads_joint_alone(a, m);
        let rests = self.commanded(a) || shared();
        self.unfound(a, m, false).is_none() && !(rests && self.crossed(a, m).next().is_some()) && self.unmet(a, m).is_none()
    }

    /// Why the effort of actuator `a` is not found.
    fn unfound(&self, a: usize, m: &Moment, lossless: bool) -> Option<String> {
        if let Some(why) = &m.unsolved {
            return Some(why.clone());
        }
        if let Some(why) = self.missing_effort_data(a, m) {
            return Some(why.why);
        }
        if m.pm[a].iter().any(|p| !p.is_finite()) {
            return Some(UNCERTAIN_DRIVES.into());
        }
        if let Some(why) = self.own_refusal(a, m, lossless) {
            return Some(why);
        }
        if !self.reads_joint_alone(a, m)
            && let Some(why) = self.coupling_refusal(&self.actuators[a].coupled, m, lossless)
        {
            return Some(why);
        }
        self.leaves_out(a)
    }

    /// What the coordinates of actuator `a` need that no actuator supplies.
    fn unmet(&self, a: usize, m: &Moment) -> Option<String> {
        if self.reads_joint_alone(a, m) {
            return None;
        }
        self.actuators[a].coupled.iter().find_map(|&k| {
            let (r, b) = (m.unpowered[k].unwrap_or(0.0), m.bound_u[k]);
            if m.unpowered[k].is_some() && (!r.is_finite() || r.abs() > b) {
                return Some(self.unsupplied(m, k, r));
            }
            (self.needs_drive(k) && b > m.noise_f[k]).then(|| {
                format!(
                    "the motion as written may need up to {:.6} N mm per unit of {} that no actuator supplies, at some angle of the bodies read with their spin at rest (motion.basis): undecided",
                    r.abs() + b,
                    self.coords[k].name
                )
            })
        })
    }

    fn coupling_refusal(&self, coords: &[usize], m: &Moment, lossless: bool) -> Option<String> {
        if m.lossless.is_empty() && m.coupling.is_none() && m.coupling_refusals.iter().all(Option::is_none) {
            return None;
        }
        // A refusal anywhere on a coupling's train reaches every effort through it (shafts, lossless belts,
        // and lossless queries included): a failed component leaves no valid effort on that train, matching
        // the standalone refusal when that train runs alone. Another train's refusal reaches none of these.
        let on_train = |ci: usize| (0..self.couplings.len()).filter(|&cj| self.trains[cj] == self.trains[ci]).find_map(|cj| m.coupling_refusals.get(cj).and_then(Option::as_ref));
        for (ci, c) in self.couplings.iter().enumerate() {
            if self.passes_whole(ci, m) {
                continue;
            }
            // A torque-only coupling's ends turn as one (no loss), but still refuses invalid shaft geometry or motion
            // whenever any coordinate moves either end (through its joint drive or its placement). So does a loop's
            // closure whose parts do not move as one where it joins them: the effort is another mechanism's.
            if c.joint() {
                if c.moves(coords) || c.ends.iter().any(|e| e.dq.iter().any(|(k, _)| coords.contains(k))) {
                    if let Some((_, why)) = m.joint_errors.iter().find(|(k, _)| *k == ci) {
                        return Some(why.clone());
                    }
                    // All-refused rollback clears `joint_errors`, so the whole-mechanism refusal
                    // reaches a joint-type coupling only through `m.coupling`.
                    if let Some(why) = m.coupling.as_ref().or(on_train(ci)) {
                        return Some(why.clone());
                    }
                }
                continue;
            }
            if !c.moves(coords) {
                continue;
            }
            // The global `m.coupling` refuses regardless of efficiency or losslessness: a whole-mechanism
            // failure (pre-partition, every component refused, `belts_off`) leaves no valid effort to
            // report, even for the lossless pass where a unit-efficiency transmission would otherwise
            // bypass loss discovery. Checked, with the train's own refusals, BEFORE the lossless `continue`
            // so `refusal_lossless` does not publish an effort that reads from a torn-down train.
            if let Some(why) = m.coupling.as_ref().or(on_train(ci)) {
                return Some(format!("{} passes power along its coordinates, and its loss rests on its tensions, which are not found: {why}", c.name));
            }
            if m.lossless.contains(&ci) {
                if lossless {
                    continue;
                }
                if c.efficiency.is_some() {
                    return Some(format!("{}, so its loss is unknown. For an answer, {LOSS_AS_LOAD}", self.loss_on_a_carrier(ci)));
                }
                return Some(format!(
                    "{} passes power along its coordinates and gives no efficiency, so its loss is unknown (belt-drive, chain-drive, belt-span, \
                     the gear meshes and lead-screw take a published one last)",
                    c.name
                ));
            }
        }
        None
    }

    fn transmissions(&self, coords: &[usize]) -> impl Iterator<Item = &super::Coupled> {
        let on: Vec<usize> = self.moving_trains(coords).collect();
        self.couplings.iter().zip(&self.trains).filter(move |(c, t)| on.contains(t) && !c.joint()).map(|(c, _)| c)
    }

    /// Whether what moves with `coords` goes through a coupling that states it loses power.
    pub(crate) fn states_a_loss(&self, coords: &[usize], m: &Moment) -> bool {
        let ctx = Ctx::new(m.t, self.params.clone());
        self.transmissions(coords).any(|c| c.efficiency.as_ref().is_some_and(|(e, b)| e.at(&ctx) != 1.0 || b.at(&ctx) != 1.0))
    }

    /// A coupling what moves with `coords` goes through that does not say what it loses.
    pub(crate) fn no_loss_stated(&self, coords: &[usize]) -> Option<&str> {
        self.transmissions(coords).find(|c| c.efficiency.is_none()).map(|c| c.name.as_str())
    }

    /// Whether every coupling on `ci`'s train passes power whole (a joint, or an efficiency of exactly 1 both ways) and every
    /// refusal on it is only how lines in parallel share a tension every one-way line can take (`Moment::shared`): the
    /// power each coordinate puts in is then what reaches the others, however the lines share it, so its efforts are found.
    fn passes_whole(&self, ci: usize, m: &Moment) -> bool {
        let ctx = Ctx::new(m.t, self.params.clone());
        let mut on_train = (0..self.couplings.len()).filter(|&cj| self.trains[cj] == self.trains[ci]);
        let mut refused = false;
        let whole = on_train.all(|cj| {
            let c = &self.couplings[cj];
            let lossless = c.joint() || c.efficiency.as_ref().is_some_and(|(e, b)| e.at(&ctx) == 1.0 && b.at(&ctx) == 1.0);
            let own = m.coupling.is_some() || m.coupling_refusals.get(cj).is_some_and(Option::is_some) || m.joint_errors.iter().any(|(k, _)| *k == cj);
            refused |= own;
            lossless && (!own || m.shared.get(cj).copied().unwrap_or(false))
        });
        whole && refused
    }

    pub(crate) fn forward_refusal(&self, m: &Moment) -> Option<String> {
        let sims: Vec<usize> = self.simulated.iter().map(|s| s.0).collect();
        if let Some(why) = self.coordinate_refusal(&sims, m).or_else(|| self.coupling_refusal(&sims, m, false)) {
            return Some(why);
        }
        if let Some(why) = self.missing_pretension(&sims) {
            return Some(why.why);
        }
        let ctx = Ctx::new(m.t, self.params.clone());
        if !self.unseparated.is_empty() && self.couplings.iter().any(|c| c.moves(&sims) && c.efficiency.as_ref().is_some_and(|(e, b)| e.at(&ctx) != 1.0 || b.at(&ctx) != 1.0)) {
            return Some(format!(
                "a coupling's loss along the simulated coordinates rests on tensions that leave out what {} exert (moving with the joints whose balances \
                 give them, carried by no actuated or balancing joint): its forces are not found",
                self.unseparated.join(", ")
            ));
        }
        let left: Vec<&str> = self.leaves.iter().filter(|(_, reads)| reads.iter().any(|k| sims.contains(k))).map(|(l, _)| l.as_str()).collect();
        (!left.is_empty()).then(|| format!("bodies whose shape moves move with the simulated coordinates, their inertia not counted: {}", left.join(", ")))
    }

    pub fn reaction_refusal(&self, r: usize, m: &Moment) -> Option<String> {
        self.reaction_refused(r, m).map(String::from)
    }

    pub fn reaction_refused(&self, r: usize, m: &Moment) -> Option<Refused> {
        self.reaction_refused_as(r, m, false)
    }

    pub fn reaction_refused_lossless(&self, r: usize, m: &Moment) -> Option<Refused> {
        self.reaction_refused_as(r, m, true)
    }

    fn reaction_refused_as(&self, r: usize, m: &Moment, lossless: bool) -> Option<Refused> {
        if let Some(why) = &m.unsolved {
            return Some(Refused::from(why.clone()));
        }
        if let Some(why) = self.static_refusal(r).or_else(|| self.missing_reaction_pretension(r).map(|missing| m.invalid_motion.as_deref().map(Refused::from).unwrap_or(missing))) {
            return Some(why);
        }
        let (re, why) = (&self.reactions[r], self.reaction_words(r, m, lossless)?);
        Some(if re.moved_by_t.is_empty() && !re.moves_with.is_empty() { Refused::outside(why) } else { Refused::from(why) })
    }

    pub(super) fn moved_by_t(&self, r: usize) -> Option<String> {
        let re = &self.reactions[r];
        (!re.moved_by_t.is_empty()).then(|| {
            format!(
                "it carries bodies placed by a formula of t, through no coordinate or joint, which nothing the model declares moves or holds \
                 (driven_by_nothing): {}. What holds them, and so the load where {} meets the rest, is not determined: place them through a \
                 coordinate (an argument of their assembly), or on a joint that moves them",
                re.moved_by_t.join(", "),
                re.path
            )
        })
    }

    fn reaction_words(&self, r: usize, m: &Moment, lossless: bool) -> Option<String> {
        let re = &self.reactions[r];
        if let Some(why) = self.moved_by_t(r) {
            return Some(why);
        }
        if !re.moves_with.is_empty() {
            return Some(format!(
                "it is not the load where {} meets the rest: {} moves with it and is not on it, and nothing says what joins them, so the push between them \
                 is not known (moves_with). Put what it moves on its frame, (instance NAME CHILD (frame-of ITS-PART FRAME)): a drum on a motor's shaft is \
                 (frame-of motor shaft). Or relate the two by a coupling: (relate A B KIND), KIND std's (cord R) for what hangs from a drum, \
                 (belt-span ...), (lead-screw LEAD), a gear mesh, a shaft coupling (torque-only lines, (vec \"torque\" P U)) for a shaft turning \
                 on its own joint and bearings, coaxial with what turns it, or a pinned link or a pin closing a loop (a link's lines, \
                 (vec \"link\" P U), which push as they pull: docs/DYNAMICS.md, Loops)",
                re.path,
                re.moves_with.join(", ")
            ));
        }
        self.reaction_unfound(r, m, lossless)
    }

    /// Why what a joint carries is not found, whatever moves beside it.
    pub(super) fn reaction_unfound(&self, r: usize, m: &Moment, lossless: bool) -> Option<String> {
        self.couplings_unfound(r, m, lossless).or_else(|| self.unpowered(&self.reactions[r].coords, m))
    }

    /// Why what the couplings put on a joint is not found.
    pub(super) fn couplings_unfound(&self, r: usize, m: &Moment, lossless: bool) -> Option<String> {
        let trains = self.trains_reaching(r);
        if !trains.is_empty()
            && let Some(why) = self.tension_refusal_in(m, &trains)
        {
            return Some(format!("its couplings' tensions are not found: {why}"));
        }
        if lossless { None } else { self.loss_unknown(m, &trains) }
    }

    pub fn spin_centre_note(&self, r: usize) -> Option<String> {
        let each: Vec<String> =
            self.spin_centres.iter().filter(|m| m.within > 0.0 && m.of.contains(&r)).map(|m| format!("{} (within {} mm)", m.body, ink_lang::claims::sig(m.within))).collect();
        (!each.is_empty()).then(|| {
            format!(
                "spinning bodies whose centre is known only as far as its measure goes: {}. What so far off it would add at their spin is in this \
                 reaction's band. To narrow it: slow the spin, or centre the body on its spin (a shape centred on its axis, or repeating about \
                 it, has its centre there exactly)",
                each.join(", ")
            )
        })
    }

    /// The wires of these that an answer leaves something of out.
    fn wires_note(&self, on: impl Fn(&super::WireLeft) -> bool) -> Option<String> {
        let named = |weighed: bool| {
            let mut names: Vec<&str> = self.wires.iter().filter(|w| w.weighed == weighed && on(w)).map(|w| w.wire.as_str()).collect();
            names.sort_unstable();
            names.dedup();
            (!names.is_empty()).then(|| names.join(", "))
        };
        let pull = named(true).map(|w| format!("it leaves out how hard these wires pull or push as they bend where parts move apart, in a cable chain or hanging: {w}"));
        let weight = named(false)
            .map(|w| format!("it leaves out what these wires weigh, for they hang between parts that move apart, are not laid, or are laid only as the model stands: {w}"));
        let said: Vec<String> = pull.into_iter().chain(weight).collect();
        (!said.is_empty()).then(|| said.join("; "))
    }

    /// The coordinates a joint reads itself: not all that moves with it.
    pub(super) fn own_coords(&self, a: usize) -> impl Iterator<Item = usize> + '_ {
        (0..self.coords.len()).filter(move |&k| !matches!(self.actuators[a].along[k], Num::C(x) if x == 0.0))
    }

    /// Those an effort leaves out: that its joint, or one a coupling joins to it, bends or carries.
    pub fn effort_wires(&self, a: usize) -> Option<String> {
        self.wires_note(|w| self.wire_on(a, w))
    }

    pub(super) fn wire_on(&self, a: usize, w: &super::WireLeft) -> bool {
        w.joints.contains(&self.actuators[a].path) || self.own_coords(a).any(|k| w.coords.contains(&k))
    }

    /// Whose friction an effort leaves out: of what turns, slides or bends as its joint moves.
    pub fn effort_friction(&self, a: usize) -> Option<String> {
        let own: Vec<usize> = self.own_coords(a).collect();
        self.friction_note(|r| own.iter().any(|k| r.coords.contains(k)))
    }

    pub fn any_friction(&self) -> Option<String> {
        self.friction_note(|r| self.actuators.iter().enumerate().any(|(a, _)| self.own_coords(a).any(|k| r.coords.contains(&k))))
    }

    fn friction_note(&self, on: impl Fn(&super::Rubs) -> bool) -> Option<String> {
        let (mut moving, mut held) = (Vec::new(), Vec::new());
        for r in self.rubs.iter().filter(|r| on(r)) {
            if r.coords.iter().any(|&k| self.coords[k].moves() || self.simulated.iter().any(|s| s.0 == k)) {
                moving.push(r.what.as_str());
            } else {
                held.push(r.what.as_str());
            }
        }
        let note = |what: &str, names: Vec<&str>| format!("{what}, except where a load of the design stands for it: {}", names.join(", "));
        let turns = "it leaves out the friction of these as they turn, slide or bend";
        let rests = "counts no holding friction at rest in these joints or cable chains";
        match (moving.is_empty(), held.is_empty()) {
            (true, true) => None,
            (false, true) => Some(note(turns, moving)),
            (true, false) => Some(format!("it {}", note(rests, held))),
            (false, false) => Some(format!("{}. It {}", note(turns, moving), note(rests, held))),
        }
    }

    /// The joint effort's allowance cannot be assigned to a support
    /// reaction without knowing the contact point and load split.
    pub fn omitted_reaction_load(&self, r: usize) -> Option<String> {
        let a = self.actuators.iter().position(|a| a.path == self.reactions[r].path)?;
        self.effort_wires_off(a)
    }

    /// Those a reaction leaves out: of what it carries, and of what the couplings that act on it join to that.
    pub fn reaction_wires(&self, r: usize) -> Option<String> {
        self.wires_note(|w| w.reactions.contains(&r) || w.lines.iter().any(|&c| self.reaches(c, r))).or_else(|| self.omitted_reaction_load(r))
    }

    /// Those the lines of these couplings leave out.
    pub fn line_wires(&self, of: &[usize]) -> Option<String> {
        self.wires_note(|w| w.lines.iter().any(|c| of.contains(c)))
    }

    pub fn any_wires(&self) -> Option<String> {
        self.wires_note(|_| true)
    }

    pub fn moved_by_t_note(&self) -> Option<String> {
        (!self.held_by_nothing.is_empty()).then(|| {
            format!(
                "bodies placed by a formula of t, through no coordinate or joint, move by nothing the model declares (driven_by_nothing): {}. No \
                 actuator is charged for their motion, and where they touch what this claim reads (a link of a linkage placed by t), their push \
                 is not in it: place them through a coordinate to have them counted",
                self.held_by_nothing.join(", ")
            )
        })
    }

    pub fn tension_refusal(&self, m: &Moment, c: usize) -> Option<String> {
        self.tension_refusal_in(m, &[self.trains[c]]).or_else(|| self.thread_changes_line(c).then(|| super::UNRESOLVED_SCREW.into()))
    }

    pub(super) fn reaction_tensions_refused(&self, r: usize, m: &Moment) -> bool {
        m.tensions.is_empty() || self.tension_refusal_in(m, &self.trains_reaching(r)).is_some()
    }

    pub fn tension_refusal_strict(&self, m: &Moment, c: usize) -> Option<String> {
        self.tension_refusal(m, c).or_else(|| self.loss_unknown(m, &[self.trains[c]]))
    }

    pub fn tension_loss_unknown(&self, m: &Moment, c: usize) -> Option<String> {
        self.loss_unknown(m, &[self.trains[c]])
    }

    pub fn reaction_loss_unknown(&self, r: usize, m: &Moment) -> Option<String> {
        let trains = self.trains_reaching(r);
        self.loss_unknown(m, &trains)
    }

    pub(crate) fn train_reaches(&self, r: usize) -> bool {
        (0..self.couplings.len()).any(|c| self.reaches(c, r))
    }

    pub fn unsplit(&self, a: usize, m: &Moment) -> Option<String> {
        self.coupling_split(&self.actuators[a].coupled, m)
    }

    /// A coordinate sums even the loads that independent motors on it carry separately.
    pub(crate) fn coordinate_refusal(&self, coords: &[usize], m: &Moment) -> Option<String> {
        coords.iter().find_map(|&k| self.coords[k].unverified_load.clone()).or_else(|| self.coupling_split(coords, m))
    }

    fn coupling_split(&self, coords: &[usize], m: &Moment) -> Option<String> {
        let trains: Vec<usize> = self.couplings.iter().zip(&self.trains).filter(|(c, _)| c.moves(coords)).map(|(_, &t)| t).collect();
        self.unsplit_on(m, &trains).map(String::from)
    }

    fn unsplit_on<'a>(&self, m: &'a Moment, trains: &[usize]) -> Option<&'a str> {
        m.unsplit.iter().find(|(c, _)| trains.contains(&self.trains[*c])).map(|(_, why)| why.as_str())
    }

    fn loss_unknown(&self, m: &Moment, trains: &[usize]) -> Option<String> {
        let c = m.lossless.iter().find(|&&c| trains.contains(&self.trains[c]))?;
        if self.couplings[*c].efficiency.is_some() {
            return Some(format!(
                "{}, so its loss, whose friction the reactions and tensions of its train carry, is unknown. For an answer, {LOSS_AS_LOAD}",
                self.loss_on_a_carrier(*c)
            ));
        }
        Some(format!(
            "{} passes power here and gives no efficiency, so its loss, whose friction the reactions and tensions of its train carry, is unknown \
             (belt-drive, chain-drive, belt-span, the gear meshes and lead-screw take a published one last)",
            self.couplings[*c].name
        ))
    }

    pub(super) fn tension_refusal_in(&self, m: &Moment, trains: &[usize]) -> Option<String> {
        if let Some(why) = m.unsolved.as_ref().or(m.invalid_motion.as_ref()) {
            return Some(why.clone());
        }
        if let Some(why) = self.unsplit_on(m, trains) {
            return Some(why.into());
        }
        if let Some((_, why)) = m.unplaced.iter().find(|(c, _)| trains.contains(&self.trains[*c])) {
            return Some(why.clone());
        }
        // A per-coupling refusal that falls in one of these trains answers first: a healthy independent train
        // alongside leaves its own slot at `None`. The global `m.coupling` is the unconditional fallback for
        // whole-mechanism failures (pre-partition, belts_off, every component refused); it is safe because
        // partial component failures never set `m.coupling` any more (couplings.rs:couple), so a healthy
        // independent train cannot be poisoned by an unrelated refusal.
        let scoped =
            self.couplings.iter().enumerate().filter(|(ci, _)| trains.contains(&self.trains[*ci])).find_map(|(ci, _)| m.coupling_refusals.get(ci).and_then(Option::as_ref));
        if let Some(why) = scoped.or(m.coupling.as_ref()) {
            return Some(why.clone());
        }
        let mut without: Vec<&str> = Vec::new();
        for b in self.train_balances(trains) {
            if let Some(why) = &self.reactions[b.reaction].unverified_load {
                return Some(why.clone());
            }
            for label in &self.reactions[b.reaction].without_mass {
                if !without.contains(&label.as_str()) {
                    without.push(label.as_str());
                }
            }
        }
        if !without.is_empty() {
            return Some(format!("bodies carried by its balances have no mass: {} ({NO_MASS})", without.join(", ")));
        }
        let mut blocked: Vec<&str> = Vec::new();
        for c in (0..self.couplings.len()).filter(|&c| trains.contains(&self.trains[c])) {
            for label in self.blocks_coupling(c) {
                if !blocked.contains(&label) {
                    blocked.push(label);
                }
            }
        }
        if !blocked.is_empty() {
            return Some(format!("these moving bodies have no mass: {}: {NO_MASS}", self.massless_said(&blocked)));
        }
        let coords: Vec<usize> = self.train_balances(trains).flat_map(|b| self.reactions[b.reaction].coords.iter().copied()).collect();
        self.unpowered(&coords, m)
    }

    pub fn shortfall(&self, r: usize, m: &Moment) -> f64 {
        let trains = self.trains_reaching(r);
        self.shortfall_in(m, &self.reactions[r].coords, &trains)
    }

    fn trains_reaching(&self, r: usize) -> Vec<usize> {
        (0..self.couplings.len()).filter(|&c| self.reaches(c, r)).map(|c| self.trains[c]).collect()
    }

    pub(super) fn train_balances<'a>(&'a self, trains: &'a [usize]) -> impl Iterator<Item = &'a super::Balancing> {
        self.balances.iter().filter(|b| (0..self.couplings.len()).any(|c| self.couplings[c].side[b.reaction] != 0 && trains.contains(&self.trains[c])))
    }

    fn shortfall_in(&self, m: &Moment, coords: &[usize], trains: &[usize]) -> f64 {
        let mut coords = coords.to_vec();
        coords.extend(self.train_balances(trains).flat_map(|b| self.reactions[b.reaction].coords.iter().copied()));
        (0..self.actuators.len())
            .filter(|&a| m.fixed_margin_unresolved(a) && self.actuators[a].coupled.iter().any(|k| coords.contains(k)))
            .map(|a| if m.noise[a].is_finite() { -(m.margin(a) / m.noise[a]) } else { f64::INFINITY })
            .fold(0.0, add_up)
    }

    pub fn reaction_rounding(&self, r: usize, m: &Moment, o: [f64; 3]) -> (f64, f64) {
        let w = &m.reactions[r];
        let (nf, nm) = w.rounding();
        let reached = (0..self.couplings.len()).any(|c| self.couplings[c].side[r] != 0 || self.reaches(c, r)) || m.frictions.iter().any(|fr| self.bears(fr, r));
        let (cf, cm) = match m.rounding_reach.r.get(r) {
            Some(x) => *x,
            None if !reached => (0.0, 0.0),
            None => (f64::INFINITY, f64::INFINITY),
        };
        let arm = |from: [f64; 3]| arm(from, o);
        let own_m = add_up(nm, times_up(nf, arm([0.0; 3])));
        let share = self.shortfall(r, m).max(0.0);
        let force = sum_up([nf, cf, times_up(share, nf)].into_iter());
        let force = if self.thread_changes_force(r) { f64::INFINITY } else { force };
        let moment = sum_up([own_m, cm, times_up(cf, arm([w.frame[9], w.frame[10], w.frame[11]])), times_up(share, own_m)].into_iter());
        let moment = match self.reactions[r].guide_thread {
            Some(thread) => add_up(moment, ink_core::interval::mag(self.static_shift(thread, m, false))),
            None => self.screws_on(r).fold(moment, |w, a| add_up(w, ink_core::interval::mag(self.thread_shift(a, m)))),
        };
        (force, moment)
    }

    pub fn line_bands(&self, m: &Moment, k: usize) -> Vec<f64> {
        let lines = self.couplings[k].line_range();
        if self.thread_changes_line(k) {
            return vec![f64::INFINITY; lines.len()];
        }
        let shortfall = self.tension_shortfall(m, k).unwrap_or_else(|| vec![0.0; lines.len()]);
        lines.zip(shortfall).map(|(l, s)| add_up(m.tension_rounding(l), s)).collect()
    }

    pub fn tension_shortfall(&self, m: &Moment, k: usize) -> Option<Vec<f64>> {
        let share = self.shortfall_in(m, &[], &[self.trains[k]]).max(0.0);
        let mass = |l: usize| m.mass_t.get(l).copied().unwrap_or(0.0);
        let noise = |l: usize| m.tension_noise.get(l).copied().unwrap_or(f64::INFINITY);
        let band: Vec<f64> = self.couplings[k].line_range().map(|l| add_up(times_up(share, add_up(m.tension_solve_rounding(l), noise(l))), mass(l))).collect();
        band.iter().any(|x| *x != 0.0).then_some(band)
    }

    pub fn fixed_reaches(&self, r: usize) -> bool {
        let coords = &self.reactions[r].coords;
        let fixed = |a: &&super::Actuator| matches!((&a.lo, &a.hi), (Num::C(lo), Num::C(hi)) if lo == hi);
        self.actuators.iter().filter(fixed).any(|a| a.coupled.iter().any(|k| coords.contains(k)))
            || (0..self.couplings.len()).any(|c| self.reaches(c, r)) && self.actuators.iter().any(|a| fixed(&a))
    }

    fn crossed_at(&self, b: usize, m: &Moment) -> Option<String> {
        let a = &self.actuators[b];
        if m.lo[b].is_nan() || m.hi[b].is_nan() {
            return Some(format!("the effort limits of {} here are not numbers ([{}, {}]), from {}: no effort is found within them", a.path, m.lo[b], m.hi[b], a.source));
        }
        if !(m.lo[b] > m.hi[b]) {
            return None;
        }
        let speed = |rate: f64| if a.turn { format!("{:.1} rpm ({rate:.6} deg/s)", rate.abs() / 6.0) } else { format!("{rate:.6} mm/s") };
        let ends = match self.crossing(b, m) {
            Some(r) => format!("ends at {}", speed(r)),
            None => "ends below that speed".into(),
        };
        Some(format!(
            "the joint of {} moves at {} here, where its effort limits (at {}) cross, no effort lying within them: its published \
             torque-speed curve {ends} (a drive past its curve's last speed, tools/drive.ink), so the motion as written is faster than its \
             data goes",
            a.path,
            speed(m.rate[b]),
            a.source
        ))
    }

    fn crossing(&self, b: usize, m: &Moment) -> Option<f64> {
        let twin = match &self.states {
            Some(_) => self,
            None => {
                let (reload, target, built) = self.twin.as_ref()?;
                ink_kernel::once::get_or_compute(built, || crate::build_states(reload, target, self.gravity).ok()).as_ref()?
            }
        };
        let tb = twin.actuators.iter().position(|x| x.path == self.actuators[b].path)?;
        let names = |m: &Model| m.coords.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        if names(twin) != names(self) {
            return None;
        }
        let crosses = |f: f64| -> Option<bool> {
            let state: Vec<[f64; 3]> = m.q.iter().map(|c| [c[0], f * c[1], c[2]]).collect();
            let (limits, _) = twin.limits_at(m.t, &state).ok()?;
            Some(limits[tb].0 > limits[tb].1)
        };
        if crosses(0.0)? || !crosses(1.0)? {
            return None;
        }
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if crosses(mid)? { hi = mid } else { lo = mid }
        }
        Some(lo * m.rate[b])
    }

    fn unpowered(&self, coords: &[usize], m: &Moment) -> Option<String> {
        if let Some(why) =
            (0..self.actuators.len()).find(|&b| m.lo[b] > m.hi[b] && self.actuators[b].coupled.iter().any(|k| coords.contains(k))).and_then(|b| self.crossed_at(b, m))
        {
            return Some(why);
        }
        // The inverse solve finds what a fixed drive would have to supply, even where it cannot.
        if let Some((a, act)) = self.actuators.iter().enumerate().find(|(a, act)| {
            m.lo[*a] == m.hi[*a] && m.effort[*a].is_finite() && m.margin(*a) < 0.0 && !m.fixed_margin_unresolved(*a) && act.coupled.iter().any(|k| coords.contains(k))
        }) {
            return Some(format!("the required effort of {} is {}, different from its fixed rating of {}: the motion's balance is undetermined", act.path, m.effort[a], m.lo[a]));
        }
        coords.iter().find_map(|&k| m.unpowered[k].map(|u| self.unsupplied(m, k, u)))
    }

    pub fn unsupplied(&self, m: &Moment, k: usize, residual: f64) -> String {
        if residual.is_finite() {
            format!("the prescribed pose or motion needs {residual:.6} N mm per unit of {} that no actuator supplies", self.coords[k].name)
        } else if m.pm.iter().any(|row| !row[k].is_finite()) {
            UNCERTAIN_DRIVES.into()
        } else {
            format!("the force balance along {} is not finite", self.coords[k].name)
        }
    }

    pub fn massless_said(&self, labels: &[&str]) -> String {
        let mut by: Vec<(&str, Vec<&str>)> = Vec::new();
        for (label, def, _) in self.massless.iter().filter(|(label, ..)| labels.contains(&label.as_str())) {
            match by.iter_mut().find(|(d, _)| *d == def.as_str()) {
                Some((_, at)) => at.push(label),
                None => by.push((def, vec![label])),
            }
        }
        by.iter().map(|(def, at)| format!("{def} ({})", at.join(", "))).collect::<Vec<_>>().join("; ")
    }

    pub(super) fn static_refusal(&self, r: usize) -> Option<Refused> {
        let re = &self.reactions[r];
        if let Some(why) = &re.unverified_load {
            return Some(Refused::from(why.as_str()));
        }
        if !re.without_mass.is_empty() {
            return Some(Refused::lacks(format!("bodies it carries have no mass: {} ({NO_MASS})", re.without_mass.join(", "))));
        }
        let blocked = self.blocks_reaction(r);
        if !blocked.is_empty() {
            return Some(Refused::lacks(format!("these moving bodies have no mass: {}: {NO_MASS}", self.massless_said(&blocked))));
        }
        if !re.unbounded.is_empty() {
            return Some(Refused::lacks(format!(
                "bodies it carries are not proven bounded, so their mass would be the window's: {} (bound each, e.g. intersect it with a box, or place it outside what the path carries)",
                re.unbounded.join(", ")
            )));
        }
        if !re.leaves_out.is_empty() {
            return Some(Refused::outside(format!(
                "it leaves out bodies it carries whose shape moves or whose mass changes, whose inertia is not counted: {}",
                re.leaves_out.join(", ")
            )));
        }
        None
    }
}
