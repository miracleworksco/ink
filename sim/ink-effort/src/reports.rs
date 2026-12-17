//! What the design leaves unsaid or unheld: joints that hold a pull, what nothing supplies, assumed losses.

use crate::Effort;
use crate::num::{across, norm3, round3};

impl<'a> Effort<'a> {
    /// The joints that hold a coupling's pull or bend an actuator's output, each with why; joints whose
    /// load is divided among supports are left to those.
    pub fn holds(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = vec![];
        {
            let doc = &mut self.view.borrow_mut().doc;
            let mut items: Option<Option<Vec<ink_lang::Item>>> = None;
            for related in ink_dynamics::coupling::related(doc, &self.target).iter().filter(|r| r.couple.is_some()) {
                for end in [&related.a, &related.b] {
                    let Some(items) = items.get_or_insert_with(|| doc.items(&self.target).ok()) else { continue };
                    let Some(joint) = ink_dynamics::riding(items, &self.target, end) else { continue };
                    if self.divided.iter().any(|d| d.path == joint) || out.iter().any(|(j, _)| *j == joint) {
                        continue;
                    }
                    let on = if joint == *end { "it".to_string() } else { format!("{end}, which it carries") };
                    out.push((joint, format!("a coupling pulls on {on}, across or along its joint")));
                }
            }
        }
        // A hobby servo's spline is not a bearing: said where bending tops a quarter of its most torque.
        if let Some(Ok(run)) = self.run.get() {
            for (a, act) in run.model.actuators.iter().enumerate() {
                if self.divided.iter().any(|d| d.path == act.path) || out.iter().any(|(j, _)| *j == act.path) {
                    continue;
                }
                let (Some(r), Some((_, _, axis))) = (run.model.reactions.iter().position(|r| r.path == act.path), self.joints.iter().find(|(p, ..)| *p == act.path)) else {
                    continue;
                };
                let mut most: Option<(f64, f64, f64)> = None;
                for (_, m) in run.at.iter().filter(|(_, m)| m.unsolved.is_none()) {
                    if self.massless_under(run, r).is_some() || run.model.reaction_refused_lossless(r, m).is_some() {
                        most = None;
                        break;
                    }
                    let (force, moment) = m.reactions[r].local();
                    let bending = across(moment, *axis);
                    if most.is_none_or(|b| bending > b.1) {
                        most = Some((across(force, *axis), bending, m.t));
                    }
                }
                let turned = run.at.iter().map(|(_, m)| m.effort[a].abs()).fold(0.0, f64::max);
                if let Some((force, bending, t)) = most.filter(|b| b.1 > 0.25 * turned && b.1 > 1.0) {
                    out.push((
                        act.path.clone(),
                        format!(
                            "what it carries bends its output with {} N*mm across its axis and pushes {} N across it at t = {}, beside the {} N*mm at most it turns with",
                            round3(bending),
                            round3(force),
                            round3(t),
                            round3(turned)
                        ),
                    ));
                }
            }
        }
        out
    }

    /// What the motion needs that nothing in the design supplies or holds, each said: unpowered coordinates,
    /// still joints nothing holds, actuators that drive nothing, bodies moved through no joint, unlinked
    /// couplings, loads to ground and floating supports. Starts the run where a gravity is declared.
    pub fn unheld(&self) -> Vec<String> {
        // Ratings need the solver's actual omissions. Shared inputs are a
        // loaded-motion warning, not evidence that a rated part is unsupported.
        let mut out = vec![];
        if ink_dynamics::gravity(&self.view.borrow().doc).is_some()
            && let Ok(run) = self.run()
        {
            for (k, coord) in run.model.coords.iter().enumerate() {
                let most = run.at.iter().filter_map(|(_, m)| Some((m.unpowered[k]?, m.t))).max_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
                if let Some((effort, t)) = most {
                    out.push(format!(
                        "the motion as written needs {} (N on a slide, N*mm per degree turned) along {} at t = {} that no actuator supplies: nothing drives what moves \
                         along it, and nothing joins it to what does, so the efforts found leave it out. Join it: place it on the frame of the part that moves it, write \
                         its motion as a formula of that part's ((slide y (* r (/ angle 1rad))) for what a drum of radius r winds) and relate the two by what is \
                         between them ((cord 10mm)), or give its joint an (actuator)",
                        round3(effort).abs(),
                        coord.name,
                        round3(t)
                    ));
                }
            }
            let doc = &self.view.borrow().doc;
            for (j, (path, _, axis)) in self.joints.iter().enumerate() {
                let (rate, turn) = self.moved[j];
                let still = rate.is_some_and(|rate| doc.g.as_const(rate) == Some(0.0));
                if !still || self.actuators.iter().any(|(p, ..)| p == path) {
                    continue;
                }
                let Some(r) = run.model.reactions.iter().position(|r| r.path == *path) else { continue };
                let Some((_, m)) = run.at.first() else { continue };
                if run.model.reaction_refused_lossless(r, m).is_some() || !run.model.blocks_reaction(r).is_empty() {
                    continue;
                }
                let (force, moment) = m.reactions[r].local();
                let (along, all) = if turn { (moment[*axis], norm3(moment)) } else { (force[*axis], norm3(force)) };
                // A mass measured to a part in a thousand may leave this much: a balanced roller is not unheld.
                if along.abs() > 1e-3 * all + 0.01 {
                    out.push(format!(
                        "{path} is free to {} and does not move, and what it carries needs {} {} there that nothing supplies: nothing holds it, and it would not stay. Say \
                         what holds it: an (actuator) or (effort-limits LO HI) on its joint (a motor, a brake), a coupling to what does, or place it without the joint",
                        if turn { "turn" } else { "slide" },
                        round3(along).abs(),
                        if turn { "N*mm about its axis" } else { "N along it" }
                    ));
                }
            }
            // "No effort": under 1e-5 of the largest force any joint holds, at a millimetre.
            let held = run.at.iter().flat_map(|(_, m)| m.reactions.iter()).map(|w| norm3(w.force)).fold(0.0, f64::max);
            let massive = held > 1e-9;
            for (a, act) in run.model.actuators.iter().enumerate() {
                let (effort, rate) = run.at.iter().fold((0.0f64, 0.0f64), |(e, r), (_, m)| (e.max(m.effort[a].abs()), r.max(m.rate[a].abs())));
                if massive && rate > 0.0 && effort <= 1e-5 * held && run.at.iter().all(|(_, m)| run.model.refusal_lossless(a, m).is_none()) {
                    out.push(format!(
                        "{} moves through the whole motion with no effort to speak of ({effort:.1e} at most): this motor drives nothing. What it was meant to move is not on the part it turns or \
                         slides: place that on the motor's moving frame ((frame-of MOTOR output), (frame-of MOTOR shaft)), not on its case",
                        act.path
                    ));
                }
            }
            if !run.model.driven_by_nothing.is_empty() {
                out.push(format!(
                    "these bodies are moved by a formula of t through no joint, so no actuator is charged for moving them: {}. Put each on a joint ((turn ...), (slide ...))",
                    run.model.driven_by_nothing.join(", ")
                ));
            }
        }
        if let Some(Ok(run)) = self.run.get() {
            for (joint, by) in &run.model.unlinked {
                out.push(format!(
                    "{joint} moves by {}'s coordinate, and no part between them is in the model: nothing relates them (a belt, a cord, a mesh) and it does not ride \
                     {}'s moving frame. What such a part adds (its mass, its tension, its stiffness, its losses and its own rating) is not checked. Relate \
                     {joint} to what moves it by what is between them: (relate DRUM {joint} (cord 10mm)), (belt-span ...), (gear-mesh ...), (rack-mesh ...), \
                     a pinned link or a loop's pin (a link's lines, (vec \"link\" P U): docs/DYNAMICS.md, Loops); \
                     or, if it is fixed to the motor's output, place it there ((frame-of MOTOR shaft)) with no joint of its own",
                    by.join(" and "),
                    by.join(" or ")
                ));
            }
        }
        out.extend(ink_dynamics::loads_to_ground(&mut self.view.borrow_mut().doc, &self.target));
        let held: Vec<(String, Vec<String>)> = self.divided.iter().map(|d| (d.path.clone(), d.supports.clone())).collect();
        for (support, joint) in ink_dynamics::supports_floating(&mut self.view.borrow_mut(), &self.target, &held) {
            out.push(format!(
                "{support} is named as holding {joint} and touches nothing else: its box is clear of every other part by more than 1 mm, so nothing passes its load on. \
                 Place it in what holds it (a bearing in its housing), or model that part"
            ));
        }
        out
    }

    /// What the answers assume because the design does not say: couplings with no stated efficiency (or
    /// none findable) taken as lossless, so efforts through them are the least the motion can need.
    pub fn assumed(&self) -> Vec<String> {
        let Some(Ok(run)) = self.run.get() else { return vec![] };
        let mut names: Vec<&str> = vec![];
        for (_, m) in &run.at {
            for k in 0..run.model.actuators.len() {
                for name in run.model.unknown_losses(k, m) {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
            }
        }
        let (carried, names): (Vec<&str>, Vec<&str>) =
            names.into_iter().partition(|name| run.model.gives_efficiency(name.rsplit_once(" (").map_or(name, |(n, _)| n)) || run.model.gives_efficiency(name));
        let on_carrier = (!carried.is_empty()).then(|| {
            format!(
                "no loss in {}: its parts move apart in no one carrier's frame (a part on each of two carriers, or on two its partner does not ride, or a fixed pulley belted to one on a carriage), and its loss, on their motion in such a frame, is \
                 not found, so the efforts through it are the least the motion can need",
                carried.join(", ")
            )
        });
        if names.is_empty() {
            return on_carrier.into_iter().collect();
        }
        let mut kinds: Vec<&str> = names.iter().filter_map(|name| name.rsplit_once(" (").map(|(_, kind)| kind.trim_end_matches(')'))).collect();
        kinds.dedup();
        let forms: Vec<String> = kinds.iter().map(|kind| format!("({kind} ... 0.95)")).collect();
        let unstated = format!(
            "no loss in {}: {} no efficiency, so the efforts through {} are the least the motion can need. To count its loss, write the share of power it passes last \
             in its kind, after what is there: {}, with the maker's number in place of 0.95",
            names.join(", "),
            if names.len() == 1 { "it states" } else { "they state" },
            if names.len() == 1 { "it" } else { "them" },
            forms.join(", ")
        );
        std::iter::once(unstated).chain(on_carrier).collect()
    }

    /// The imported files' loads this design does not carry though it places what they are on, each said.
    pub fn loads_left(&self) -> Vec<String> {
        ink_dynamics::loads_not_applied(&mut self.view.borrow_mut().doc, &self.target).iter().map(|l| l.said()).collect()
    }
}
