//! Loads at a moment: a support's share, a joint's reaction across and along its axis, and its moments.

use crate::num::{across, ceil3, round3, rounding_note, up};
use crate::{Effort, on_frame, open_fact, unsettled_masses, within};
use ink_claims::{About, Claims, Covers, Fact, STATED_BUT, Strength, Unavailable, Unsettled, Verdict};
use ink_dynamics::{Read, add_up, sum_up};
use ink_lang::{Body, Doc, Value, Xf};

/// As for a named support, the record's roll, pitch or yaw rating identifies a guide.
pub(super) fn is_guide(doc: &Doc, body: &Body) -> bool {
    let Some(spec) = ink_lang::materials::spec_json(&body.attrs).or_else(|| {
        if !body.frames.iter().any(|(name, _)| name == "load") {
            return None;
        }
        let name = body.of.as_ref().unwrap_or(&body.name);
        let spec = name.rsplit_once('.').map_or_else(|| "spec".to_string(), |(space, _)| format!("{space}.spec"));
        let (_, Value::Data(data)) = doc.defs.iter().rev().find(|(name, _)| *name == spec)? else { return None };
        Some(data.value())
    }) else {
        return false;
    };
    let moments = &spec["load-ratings"]["moment-rating-Nm"];
    ["MR", "MP", "MY"].iter().any(|key| moments.get(*key).is_some())
}

pub(super) fn fixed_frame(doc: &Doc, ctx: &ink_dynamics::Ctx, frame: &Xf) -> Option<[f64; 12]> {
    let nodes: Vec<_> = frame.r.iter().flatten().chain(&frame.t).copied().collect();
    if nodes.iter().any(|&n| doc.g.depends_on_t(n)) || !doc.solves_read(&nodes).is_empty() || doc.params_read(&nodes).iter().any(|&k| ctx.p_spans.get(k as u32).is_some()) {
        return None;
    }
    let at = ink_dynamics::placement_at(doc, frame, ctx);
    at.iter().all(|n| n.is_finite()).then_some(at)
}

/// The support moves in the world. Only its load frame relative to the part must be constant.
pub(super) fn fixed_support(doc: &mut Doc, ctx: &ink_dynamics::Ctx, path: &str) -> bool {
    // As in dynamics' load_frame, use the named part's frame first, then
    // the unique descendant with that frame. Other children can be spacers.
    fn fixed(doc: &Doc, ctx: &ink_dynamics::Ctx, name: &str) -> Option<bool> {
        let assembly = doc.assembly(name);
        let frames = doc.body(name).map(|b| &b.frames).or_else(|| assembly.map(|a| &a.frames))?;
        if let Some((_, frame)) = frames.iter().find(|(n, _)| n == "load") {
            return Some(fixed_frame(doc, ctx, frame).is_some());
        }
        let mut below = assembly?.instances.iter().filter_map(|child| Some(fixed(doc, ctx, &child.child)? && fixed_frame(doc, ctx, &child.at).is_some()));
        Some(below.next()? && below.next().is_none())
    }
    doc.placement(path).and_then(|(_, name)| fixed(doc, ctx, &name)) == Some(true)
}

fn four_way_bound(change: &[f64]) -> f64 {
    add_up(change[1].abs(), change[2].abs())
}

impl<'a> Effort<'a> {
    fn division_shares(&self, run: &Read, d: usize, moment: usize, t: f64) -> Result<(Vec<[f64; 6]>, Option<f64>), String> {
        let division = &self.divided[d];
        self.shares
            .borrow_mut()
            .entry((d, moment))
            .or_insert_with(|| division.shares(run, t, &self.view.borrow().ctx.params).unwrap_or_else(|| Err(format!("the run reads no reaction of {}", division.path))))
            .clone()
    }

    /// A load at moment `moment`, as a size: on a support, `radial-load`/`axial-load` (N, its share across
    /// and along its load frame's z; a guide's across x) and `speed`; on a joint's part (path or frame),
    /// `radial-load`/`axial-load` across and along the joint axis (0 where divided among supports), and
    /// `moment-x|y|z` (N*mm) about the instance's own axes. A guide also offers `four-way-load`,
    /// |Fy| + |Fz| in the frame of its moment ratings.
    pub(crate) fn load(&self, about: &About, moment: usize, early: bool, claims: &Claims) -> Option<Fact> {
        let four_way = about.what == "four-way-load";
        let what = if four_way { 0 } else { ["radial-load", "axial-load", "speed", "moment-x", "moment-y", "moment-z"].iter().position(|w| *w == about.what)? };
        let mut supports = self.divided.iter().enumerate().filter_map(|(d, division)| Some((d, division.supports.iter().position(|s| within(&about.on, s))?)));
        let support = supports.next();
        let joint = self.joints.iter().find(|(path, frames, _)| about.on == *path || on_frame(&about.on, path, frames));
        let guide = support.is_some_and(|(d, k)| self.divided[d].guides[k]);
        // An actuator's own speed is `AtMoment::ask`'s.
        if what == 2 {
            let path = match (support, joint) {
                (Some((d, _)), _) => &self.divided[d].path,
                (None, Some((path, ..))) if !self.actuators.iter().any(|(p, ..)| p == path) => path,
                (None, None) if claims.weighing() && about.on.starts_with(&format!("{}/", self.target)) => return self.speed_beside(about, moment, early),
                _ => return None,
            };
            let j = self.joints.iter().position(|(p, ..)| p == path)?;
            let said = support.map(|(d, _)| format!("the speed of {path}, which it carries: (supports {path} {})", self.divided[d].supports.join(" ")));
            return self.joint_speed(about, j, moment, early, said, true);
        }
        match (support, joint, what) {
            (Some((d, k)), _, 3..) if !self.divided[d].guides[k] => return None,
            (None, None, 3..) => return None,
            (None, None, _) if about.on.starts_with(&format!("{}/", self.target)) => {
                let place = about.on.split(' ').next().unwrap_or(&about.on);
                let sits = self.sits_on(place);
                let line = sits.as_ref().map(|(joint, others)| {
                    format!(
                        " It sits on the axis of {joint}: if it holds what turns there, the line is {}, at the top level, or inside their assembly with its own instance names",
                        supports_line(joint, place, others)
                    )
                });
                // Typed by hand beside a shaft that turns, the load is no check of the model's: say so.
                let but = sits.filter(|_| claims.weighing()).map(|(joint, others)| {
                    format!(
                        "{STATED_BUT}{place} sits on the axis of {joint}, which turns, and nothing says it holds what turns there, so the model does not check this load: if \
                         it does, write {} and the model works out its loads and speed beside what is stated",
                        supports_line(&joint, place, &others)
                    )
                });
                return Some(Fact {
                    about: about.clone(),
                    held: Some(Verdict::NotAvailable(Unavailable::NoSource)),
                    notes: std::iter::once(format!(
                        "nothing states it, and the model works out no load on {place}: it is on no joint (a part on a joint is held by that joint, and its load is the \
                         joint's reaction, with nothing more to write), and nothing says it holds what is on one. If it holds a body that turns or slides on another \
                         instance's joint (a bearing a shaft turns in), say so beside that joint: (supports JOINT {place} ...), JOINT the instance that turns or slides, \
                         never {place} itself; or state the load.{}",
                        line.unwrap_or_default()
                    ))
                    .chain(but)
                    .collect(),
                    ..Fact::default()
                });
            }
            (None, None, _) => return None,
            _ => {}
        }
        let unit = if what >= 3 { "N*mm" } else { "N" };
        let fact = Fact { about: about.clone(), unit: unit.into(), from: format!("ink effort on {}", self.target), ..Fact::default() };
        let undecided = Verdict::NotSettled(Unsettled::Undecided);
        // A stated force can supply a missing measurement. It cannot repair
        // contradictory geometry or determine a missing part of a known split.
        // Beside a statement the demand then has no finite upper bound.
        let invalid_guide = |mut fact: Fact, why: String| {
            if four_way && claims.weighing() {
                fact.band = Some((0.0, f64::INFINITY));
                fact.notes.push(why);
                Some(fact)
            } else {
                Some(open_fact(fact, undecided, why))
            }
        };
        let extras: Vec<_> = supports.collect();
        if four_way {
            let fixed = match (support, joint) {
                (Some(first), _) => std::iter::once(&first).chain(&extras).all(|index| self.guide_supports.contains(index)),
                (None, Some((path, ..))) => self.guides.get(path).is_some_and(Option::is_some),
                (None, None) => return None,
            };
            if !fixed {
                return invalid_guide(fact, format!("{} needs a fixed guide load frame with x along a slide", about.on));
            }
        }
        // Its share of another joint's load does not account for what its own
        // slide carries. Only use the split alone when it covers both.
        if guide
            && let Some((path, ..)) = joint
            && !self.divided.iter().any(|d| d.path == *path)
        {
            return invalid_guide(fact, format!("{path} supports another joint and carries its own load. Its support share omits its own joint reaction."));
        }
        let (run, fact) = match self.run_weighted(fact) {
            Ok(ok) => ok,
            Err(open) => return Some(open),
        };
        let held = support.map(|(d, _)| &self.divided[d].path).or(joint.map(|(path, ..)| path));
        let paths = held.into_iter().chain(extras.iter().filter(|_| four_way).map(|&(d, _)| &self.divided[d].path));
        let reactions = paths.map(|p| run.model.reactions.iter().position(|r| r.path == *p));
        for r in reactions.clone().flatten() {
            // A stationary slide can carry weight even when its coordinate moves no body.
            let unweighed = &run.model.reactions[r].without_mass;
            if four_way && !unweighed.is_empty() {
                return Some(open_fact(
                    fact,
                    Verdict::NotSettled(Unsettled::Lacks),
                    format!("bodies it carries have no mass: {} ({})", unweighed.join(", "), ink_dynamics::NO_MASS),
                ));
            }
            if let Some(said) = self.massless_under(run, r) {
                return Some(open_fact(
                    fact,
                    Verdict::NotSettled(Unsettled::Lacks),
                    format!("these moving bodies its reaction rests on have no mass: {said}: {}", ink_dynamics::NO_MASS),
                ));
            }
            if run.at.get(moment).is_some_and(|(_, m)| m.invalid_motion.is_none())
                && let Some(why) = run.model.missing_reaction_pretension(r)
            {
                return Some(open_fact(fact, Verdict::NotSettled(Unsettled::Lacks), why.why));
            }
        }
        let (m, mut fact) = match self.moment_of(run, fact, moment, early)? {
            Ok(ok) => ok,
            Err(open) => return Some(open),
        };
        if let Some(why) = self.beside_gap(run, moment) {
            return Some(open_fact(fact, undecided, why));
        }
        fact.notes.push(format!("at t = {}", m.t));
        let mut unresolved = false;
        fact.left_out.extend(unsettled_masses(run));
        for r in reactions {
            unresolved |= r.is_some_and(|r| run.model.omitted_reaction_load(r).is_some());
            fact.left_out.extend(r.map_or_else(|| run.model.any_wires(), |r| run.model.reaction_wires(r)));
        }
        if four_way {
            fact.notes.push("the sum of the transverse force magnitudes |Fy| + |Fz| in the guide's load frame".into());
        }
        if run.span.is_some() {
            fact.left_out.push("a reaction's peak between the moments read: they are chosen for the efforts".into());
        }
        (fact.strength, fact.covers) = (Some(Strength::Estimated), vec![("t".into(), Covers::One)]);
        // A guide carries nothing along its travel (x).
        let size = |share: &[f64]| match (guide, what) {
            (_, 3..) => share[what].abs(),
            (true, 0) if four_way => share[1].abs() + share[2].abs(),
            (true, 0) => share[1].hypot(share[2]),
            (true, _) => 0.0,
            (false, 0) => share[0].hypot(share[1]),
            (false, _) => share[2].abs(),
        };
        // Band: the masses' proven bounds, spinning bodies read round (`shaken`), and rounding through the
        // couplings (two opposed 1e18 N loads on a gear erase its mesh's reaction).
        // Dividing a moment among supports can change their transverse forces.
        let screw = || {
            let includes_moment = what >= 3 || (support.is_some() && (what != 1 || guide));
            held.into_iter().chain(extras.iter().map(|&(d, _)| &self.divided[d].path)).find_map(|path| {
                let r = run.model.reactions.iter().position(|r| r.path == *path)?;
                run.model.reaction_screw_note(r, includes_moment)
            })
        };
        let within_band = |mut fact: Fact, load: f64, masses: f64, shaken: f64, rounding: f64| {
            fact.value = Some(load);
            if unresolved {
                fact.band = Some((0.0, f64::INFINITY));
                fact.notes.push("The possible wire load on this support is unknown.".into());
                return fact;
            }
            let off = sum_up([masses, shaken, rounding].into_iter());
            // A NaN band is kept: Fact::range refuses it.
            if off != 0.0 {
                fact.band = Some(((-add_up(-load, off)).max(0.0), add_up(load, off)));
            }
            if masses > 0.0 {
                fact.notes.push(format!("within {} {unit} either way: what the masses it rests on can move it, each within its proven bounds", ceil3(masses)));
            }
            if shaken > 0.0 {
                fact.notes.push(format!(
                    "and within {} {unit} more either way: over the motion what spins is read round, at rest, and that is the most its departure from round moves this at any angle of its spin",
                    ceil3(shaken)
                ));
            }
            fact.notes.extend(rounding_note(rounding, unit, screw));
            fact
        };
        if let Some((d, k)) = support {
            let division = &self.divided[d];
            let mut said = format!("(supports {} {})", division.path, division.supports.join(" "));
            // A support named in several divisions sums signed shares before taking magnitudes.
            let mut div_thrusts: Vec<(&ink_dynamics::Divided, usize, f64)> = Vec::new();
            let mut shares = self.division_shares(run, d, moment, m.t).map(|(shares, thrust)| {
                let kept = thrust.filter(|_| extras.is_empty() || division.locates[k]);
                if division.locates[k]
                    && let Some(t) = kept
                {
                    div_thrusts.push((division, k, t));
                }
                (shares, kept)
            });
            for &(d2, k2) in &extras {
                let division2 = &self.divided[d2];
                let also = self.division_shares(run, d2, moment, m.t);
                shares = match (shares, also) {
                    (Ok((mut shares, thrust)), Ok((also, thrust2))) => {
                        (0..6).for_each(|i| shares[k][i] += also[k2][i]);
                        let kept2 = thrust2.filter(|_| division2.locates[k2]);
                        if let Some(t) = kept2 {
                            div_thrusts.push((division2, k2, t));
                        }
                        let thrust = match (thrust, kept2) {
                            (a, None) => a,
                            (a, Some(b)) => Some(a.unwrap_or(0.0) + b),
                        };
                        Ok((shares, thrust))
                    }
                    (Err(why), _) | (_, Err(why)) => Err(why),
                };
                said = format!("{said} and (supports {} {})", division2.path, division2.supports.join(" "));
            }
            let params = self.view.borrow().ctx.params.clone();
            let unbounded = |n: usize| [(vec![[f64::INFINITY; 6]; n], f64::INFINITY), (vec![[f64::INFINITY; 6]; n], f64::INFINITY)];
            let [(mut rounded, mut thrust_rounding), (mut spun, mut thrust_spun)] = division.share_bounds(run, m.t, &params).unwrap_or_else(|| unbounded(k + 1));
            if !division.locates[k] {
                (thrust_rounding, thrust_spun) = (0.0, 0.0);
            }
            for &(d2, k2) in &extras {
                let division2 = &self.divided[d2];
                let [(also, t2), (spun2, ts2)] = division2.share_bounds(run, m.t, &params).unwrap_or_else(|| unbounded(k2 + 1));
                rounded[k] = std::array::from_fn(|i| add_up(rounded[k][i], also[k2][i]));
                spun[k] = std::array::from_fn(|i| add_up(spun[k][i], spun2[k2][i]));
                if division2.locates[k2] {
                    thrust_rounding = add_up(thrust_rounding, t2);
                    thrust_spun = add_up(thrust_spun, ts2);
                }
            }
            let sized = |b: [f64; 6]| match (guide, what) {
                (_, 3..) => b[what],
                (true, 0) if four_way => four_way_bound(&b),
                (true, 0) => up(b[1].hypot(b[2])),
                (true, _) => 0.0,
                (false, 0) => up(b[0].hypot(b[1])),
                (false, _) => b[2],
            };
            let (share_rounding, share_spun) = (sized(rounded[k]), sized(spun[k]));
            let locates = division.locates[k] || extras.iter().any(|&(d2, k2)| self.divided[d2].locates[k2]);
            let mut moves: Vec<(Vec<[f64; 6]>, f64)> = division.share_moves(run, m.t, &params).into_iter().map(|(d, t)| (d, if division.locates[k] { t } else { 0.0 })).collect();
            for &(d2, k2) in &extras {
                let division2 = &self.divided[d2];
                moves.extend(division2.share_moves(run, m.t, &params).into_iter().map(|(d, t)| {
                    let mut only = vec![[0.0; 6]; d.len().max(k + 1)];
                    only[k] = d[k2];
                    (only, if division2.locates[k2] { t } else { 0.0 })
                }));
            }
            return match shares {
                Ok((shares, thrust)) => {
                    let changes = moves.iter().filter_map(|(d, _)| d.get(k));
                    let masses = if four_way {
                        // The changes in |Fy| and |Fz| can cancel in one direction of an error only.
                        sum_up(changes.map(|d| four_way_bound(d)))
                    } else {
                        changes.map(|d| (size(&std::array::from_fn::<f64, 6, _>(|i| shares[k][i] + d[i])) - size(&shares[k])).abs()).sum()
                    };
                    let thrust_masses = sum_up(moves.iter().map(|(_, t)| t.abs()));
                    fact.notes.push(match !extras.is_empty() {
                        true => format!("the sum of its shares of what it is named as holding, by statics: {said}"),
                        false => format!("its share of what {} carries, by statics: {said}", division.path),
                    });
                    // A thrust too small to tell from rounding may all be this locating bearing's.
                    let unread = what == 1 && thrust.is_some() && locates;
                    let (unread, unspun, unmassed, tiny) = if unread { (thrust_rounding, thrust_spun, thrust_masses, thrust.map_or(0.0, f64::abs)) } else { (0.0, 0.0, 0.0, 0.0) };
                    match thrust.filter(|total| what == 1 && *total > 1e-9 * (1.0 + size(&shares[k]))) {
                        None => {
                            let mut fact =
                                within_band(fact, size(&shares[k]), add_up(masses, unmassed), add_up(share_spun, unspun), sum_up([share_rounding, unread, tiny].into_iter()));
                            if tiny != 0.0 {
                                fact.notes.push(format!(
                                    "and up to {} {unit} more: the thrust the bearings that can locate the shaft carry between them, too small to tell from rounding, all of which this one may carry",
                                    ceil3(tiny)
                                ));
                            }
                            Some(fact)
                        }
                        Some(_) if !locates => Some(within_band(fact, 0.0, 0.0, 0.0, 0.0)),
                        Some(total) => {
                            // Statics splits thrust among locating bearings arbitrarily: this one carries the total
                            // less what the others are stated to carry.
                            let mut locating: Vec<&str> = Vec::new();
                            for &(dv, _, _) in &div_thrusts {
                                for (s, _) in dv.supports.iter().zip(&dv.locates).filter(|(_, l)| **l) {
                                    if !locating.contains(&s.as_str()) {
                                        locating.push(s);
                                    }
                                }
                            }
                            // A stated thrust covers every shaft its support holds, so another bearing's statement lowers
                            // the upper bound only if it locates no other shaft; a sole locating support carries it all.
                            let must_carry: f64 =
                                div_thrusts.iter().filter(|&&(dv, _, _)| dv.supports.iter().zip(&dv.locates).all(|(s, l)| !*l || within(&about.on, s))).map(|&(_, _, t)| t).sum();
                            let (mut least, mut most) = (total, total);
                            match div_thrusts.as_slice() {
                                &[(dv, k_dv, _)] => {
                                    for (other, _) in dv.supports.iter().zip(&dv.locates).filter(|(s, l)| **l && !within(&about.on, s)) {
                                        let on = about.on.replacen(dv.supports[k_dv].as_str(), other, 1);
                                        let other_elsewhere = self
                                            .divided
                                            .iter()
                                            .any(|d2| !std::ptr::eq(d2, dv) && d2.supports.iter().zip(&d2.locates).any(|(s, l)| *l && (within(other, s) || within(s, other))));
                                        let said: Vec<f64> =
                                            claims.stated(&About { what: about.what.clone(), on }).iter().filter(|f| f.unit == "N").filter_map(|f| f.value).map(f64::abs).collect();
                                        match said.as_slice() {
                                            [] => least = must_carry,
                                            said => {
                                                least -= said.iter().copied().fold(0.0, f64::max);
                                                if !other_elsewhere {
                                                    most -= said.iter().copied().fold(f64::INFINITY, f64::min);
                                                }
                                            }
                                        }
                                    }
                                }
                                _ => {
                                    if locating.iter().any(|s| !within(&about.on, s)) {
                                        least = must_carry;
                                    }
                                }
                            }
                            let (least, most) = (least.max(must_carry).max(0.0), most.max(must_carry).max(0.0));
                            // Weighed against a statement of this one's own, only the least it must carry is the model's.
                            let most = if claims.weighing() { least } else { most };
                            fact.value = Some(most);
                            let off = sum_up([thrust_masses, thrust_spun, thrust_rounding].into_iter());
                            fact.band = (least < most || off != 0.0).then_some(((-add_up(-least, off)).max(0.0), add_up(most, off)));
                            fact.notes.extend(rounding_note(thrust_rounding, unit, screw));
                            fact.notes.push(format!(
                                "the bearings that can locate the shaft ({}) carry {} N along it between them, and statics does not say which: the design does, by \
                                 stating each one's ((fact axial-load ...): the whole of it on the one that locates the shaft, 0N on one free to float)",
                                locating.join(", "),
                                round3(total)
                            ));
                            Some(fact)
                        }
                    }
                }
                Err(why) => invalid_guide(Fact { covers: vec![], left_out: vec![], ..fact }, format!("refused at t {}: {why}", m.t)),
            };
        }
        let (path, _, axis) = joint?;
        let axis = *axis;
        let local = match self.guides.get(path) {
            Some(None) => return Some(open_fact(fact, undecided, format!("{path} needs a fixed load frame with x along its slide to measure the guide's reaction"))),
            Some(Some(frame)) => Some(frame),
            None => None,
        };
        if let Some(division) = self.divided.iter().find(|d| d.path == *path) {
            fact.value = Some(0.0);
            fact.notes.push(format!("what {path} carries is held by its supports, which the design names: (supports {path} {})", division.supports.join(" ")));
            return Some(fact);
        }
        let index = run.model.reactions.iter().position(|r| r.path == *path)?;
        if run.model.coupled(index) {
            fact.notes.push(format!("with what the couplings on what {path} carries pull with (a belt, a mesh, a screw): the joint holds that too"));
        }
        if let Some(frame) = local {
            let (force, moment) = match ink_dynamics::reaction_in(run, path, m.t, frame)? {
                Ok(wrench) => wrench,
                Err(why) => return Some(open_fact(Fact { covers: vec![], left_out: vec![], ..fact }, undecided, format!("refused at t {}: {why}", m.t))),
            };
            let moves = ink_dynamics::reaction_moves(run, path, m.t, Some(frame));
            // At the load origin the spin allowance includes the force's lever arm.
            let [(sf, sm), (rf, rm)] = ink_dynamics::reaction_bounds(run, path, m.t, Some(frame));
            fact.notes.push(format!("the reaction in the guide's load frame, x along travel: (reaction {path} (frame-of {path} load))"));
            return Some(match what {
                0 if four_way => {
                    let masses = sum_up(moves.iter().map(|(df, _)| four_way_bound(df)));
                    within_band(fact, force[1].abs() + force[2].abs(), masses, add_up(sf, sf), add_up(rf, rf))
                }
                0 => within_band(fact, across(force, 0), sum_up(moves.iter().map(|(df, _)| up(across(*df, 0)))), sf, rf),
                1 => within_band(fact, force[0].abs(), sum_up(moves.iter().map(|(df, _)| df[0].abs())), sf, rf),
                _ => within_band(fact, moment[what - 3].abs(), sum_up(moves.iter().map(|(_, dm)| dm[what - 3].abs())), sm, rm),
            });
        }
        let reaction =
            self.reactions.borrow_mut().entry((path.clone(), moment)).or_insert_with(|| ink_dynamics::reaction(run, path, m.t).expect("its reaction is in the run")).clone();
        let moves = ink_dynamics::reaction_moves(run, path, m.t, None);
        let (rounding_f, rounding_m) = ink_dynamics::reaction_rounding(run, path, m.t, None);
        let (shaken_f, shaken_m) = ink_dynamics::reaction_bound(run, path, m.t);
        match reaction {
            Ok((_, moment)) if what >= 3 => {
                let axis = ["x", "y", "z"][what - 3];
                fact.notes.push(format!("the model's reaction at {path}, its moment about {path}'s own {axis}: (reaction {path})"));
                let masses = moves.iter().map(|(_, dm)| dm[what - 3].abs()).sum();
                Some(within_band(fact, moment[what - 3].abs(), masses, shaken_m, rounding_m))
            }
            Ok((force, moment)) => {
                let (along, across_f) = (force[axis].abs(), across(force, axis));
                fact.notes.push(format!("the model's reaction at {path}, {} its axis: (reaction {path})", if what == 0 { "across" } else { "along" }));
                let masses: f64 = moves
                    .iter()
                    .map(|(df, _)| match what {
                        0 => (across(std::array::from_fn(|k| force[k] + df[k]), axis) - across_f).abs(),
                        _ => df[axis].abs(),
                    })
                    .sum();
                let mut fact = within_band(fact, if what == 0 { across_f } else { along }, masses, shaken_f, rounding_f);
                let tilt = across(moment, axis);
                if what == 0 && tilt > 1e-6 * (1.0 + across_f) {
                    fact.left_out.push("the moment across its axis: where along the shaft the load acts is not held against the rating's point".into());
                    fact.notes.push(format!("the moment across its axis there is {} N*mm about the joint's frame", round3(tilt)));
                }
                Some(fact)
            }
            Err(why) => Some(open_fact(Fact { covers: vec![], left_out: vec![], ..fact }, undecided, format!("refused at t {}: {why}", m.t))),
        }
    }
}

/// The line that says `place`, and the other rated parts on `joint`'s axis, hold what turns there.
pub(crate) fn supports_line(joint: &str, place: &str, others: &[String]) -> String {
    let all: Vec<&str> = std::iter::once(place).chain(others.iter().map(String::as_str)).collect();
    format!("(supports {joint} {})", all.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ink_claims::{Design, Tool, about};
    use ink_lang::{Registry, view::ModelView};
    use std::cell::RefCell;
    use std::path::Path;

    fn load(src: &str, path: &str, what: &str) -> Fact {
        static REGISTRY: Registry = Registry::new(&[&ink_dynamics::Dynamics]);
        let src = format!(
            r#"(import "std") (gravity -3m/s2 -4m/s2 0)
            (def spec (get (read-json "../tests/fixtures/dynamics/ratings.json") "carriage"))
            {src}"#
        );
        let doc = Doc::load_str_in(&REGISTRY, &src, "guide.ink", Path::new("."), &[]).unwrap_or_else(|e| panic!("{}", e.message));
        let ctx = doc.ctx(&[], 0.0).unwrap();
        let view = RefCell::new(ModelView::new(doc, ctx));
        let effort = Effort::new(&view, "root").unwrap();
        let moment = effort.at(0).unwrap();
        Claims::new(&Design::default(), &[&moment as &dyn Tool]).answer(&about(what, path))
    }

    const SLIDE: &str = r#"
        (body block (shape (box 100 100 100)) (attr mass 1kg) (attr spec spec)
          (frame load (at (rot-y -90) (move 16 0 0))))
        (assembly root (instance c block (at) (slide z 0)))"#;

    #[test]
    fn a_carriages_roll_is_about_its_rail_even_when_mounted_off_axis() {
        // The 4 N lateral force acts 16 mm from the rail. The joint itself sees no moment.
        let roll = load(SLIDE, "root/c", "moment-x");
        assert!(roll.value.is_some_and(|x| (x - 64.0).abs() < 1e-8), "{roll:?}");
    }

    #[test]
    fn four_way_and_radial_loads_differ_on_a_diagonal() {
        for (what, want) in [("four-way-load", 7.0), ("radial-load", 5.0)] {
            let fact = load(SLIDE, "root/c", what);
            assert!(fact.value.is_some_and(|x| (x - want).abs() < 1e-8), "{fact:?}");
        }
        for bad in [SLIDE.replace("slide z", "slide x"), SLIDE.replace("slide z", "turn z"), SLIDE.replace("move 16", "move (* 1mm/s t)")] {
            let fact = load(&bad, "root/c", "four-way-load");
            assert!(fact.value.is_none() && fact.open(), "{fact:?}");
        }
    }

    #[test]
    fn a_guide_sums_signed_shares_before_taking_the_two_magnitudes() {
        // The two slides need (3, 4) and (-3, 4) N in world x,y.
        let src = r#"
            (body block (shape (box 100 100 100)) (attr mass 1kg))
            (body guide (shape (box 30 30 30)) (attr spec spec) (frame load (at (rot-y -90))))
            (assembly root (instance a block (at) (slide z 0)) (instance b block (at) (slide z 0))
              (instance c guide) (supports a c) (supports b c))
            (load opposite root/b (force 6N 0 0))"#;
        let fact = load(src, "root/c", "four-way-load");
        assert!(fact.value.is_some_and(|x| (x - 8.0).abs() < 1e-8), "{fact:?}");
        let wrapped = src
            .replace("(assembly root", "(assembly carrier (instance c guide) (instance spacer block)) (assembly root")
            .replace("(instance c guide) (supports", "(instance c carrier) (supports");
        let inside = load(&wrapped, "root/c/c", "four-way-load");
        assert_eq!(inside.value, fact.value, "{inside:?}");
        let other = src.replace("(body guide", "(body unweighed (shape (box 100 100 100))) (body guide").replace("instance b block", "instance b unweighed");
        let missing = load(&other, "root/c", "four-way-load");
        assert!(missing.value.is_none() && missing.held == Some(Verdict::NotSettled(Unsettled::Lacks)), "{missing:?}");
        assert!(missing.notes.iter().any(|n| n.contains("root/b")), "{missing:?}");
        let both = src.replace("(instance c guide)", "(instance c guide (at) (slide z 0))").replace("(attr spec spec)", "(attr mass 1kg) (attr spec spec)");
        for what in ["four-way-load", "radial-load", "moment-x"] {
            let fact = load(&both, "root/c", what);
            assert!(fact.open() && fact.notes.iter().any(|n| n.contains("own joint reaction")), "{fact:?}");
        }
    }
}
