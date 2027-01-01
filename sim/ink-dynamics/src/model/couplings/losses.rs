use super::bounds::{enters, linear, losses, stage_worst, without_refused};
use super::validate::CouplingGeom;
use super::{Acts, Felt, Friction, Linear, PartActs, Site, along_joint, attach_component_error, joint_of, rate_of, unit_of};
use crate::couple::{Balance, Blocks, Lift, Line as CoupleLine, Moved, Slopes};
use crate::model::refusal::LOSS_AS_LOAD;
use crate::model::{InBearing, Input, Model, Num, ROUNDING, StaticScrew, Thread, V3, mul, rot, tr, vee};
use ink_core::eval::Ctx;
use ink_core::interval::add_up;
use ink_core::v3::{add, cross, dot, norm, scale, sub};
use std::borrow::Cow;

/// Newton's third law: the least wrench on Q (its opposite on P) doing unit friction along P's joint and nothing
/// along Q's: a moment alone where one does, else a force through Q's axis. None for coaxial or collinear joints.
fn pair(p: (bool, V3, V3), q: Option<(bool, V3, V3)>, level: Option<V3>) -> Option<(V3, V3)> {
    let (pt, a, op) = p;
    let at = |u: V3, o: V3| -> V3 {
        match level {
            Some(l) => {
                let s = (0..3).map(|k| (l[k] - o[k]) * u[k]).sum::<f64>();
                std::array::from_fn(|k| o[k] + s * u[k])
            }
            None => o,
        }
    };
    // The least m in span(a, b) with m.a = -1, m.b = 0.
    let two = |a: V3, b: V3| -> Option<V3> {
        let c = dot(a, b);
        (1.0 - c * c > 1e-12).then(|| add(scale(a, -1.0 / (1.0 - c * c)), scale(b, c / (1.0 - c * c))))
    };
    match (pt, q) {
        (true, None) | (true, Some((false, _, _))) => Some(([0.0; 3], scale(a, -1.0))),
        (true, Some((true, b, oq))) => match two(a, b) {
            Some(m) => Some(([0.0; 3], m)),
            None => {
                let d = sub(oq, op);
                let across: V3 = add(d, scale(a, -dot(d, a)));
                let n2 = dot(across, across);
                if n2 <= 1e-18 * (1.0 + dot(d, d)) {
                    return None;
                }
                let f = scale(cross(a, across), -1.0 / n2);
                Some((f, cross(at(b, oq), f)))
            }
        },
        (false, None) => {
            let f = scale(a, -1.0);
            Some((f, cross(op, f)))
        }
        (false, Some((true, b, oq))) => {
            let f = scale(a, -1.0);
            Some((f, cross(at(b, oq), f)))
        }
        (false, Some((false, b, _))) => two(a, b).map(|f| (f, cross(op, f))),
    }
}

/// What a site is charged on: its lines and what each puts on it, its own balance, its stage, and whether one coupling is all of it.
pub(super) type SiteRead = (Vec<(usize, f64)>, Option<usize>, usize, bool);

pub(super) struct LossDiscovery {
    pub(super) sites: Vec<Site>,
    pub(super) reads: Vec<SiteRead>,
    pub(super) acts: Vec<Acts>,
    pub(super) written: Vec<Option<Input>>,
    pub(super) lossless: Vec<usize>,
    pub(super) groups: Vec<((bool, usize), Vec<usize>)>,
    /// Couplings a turning part carries some of the wheels of, tightened together: what each wheel loses there is not found.
    pub(super) unsplit: Vec<(usize, String)>,
}

/// A belt as the turning part that carries some of its wheels sees it.
struct Framed {
    arm: String,
    /// The ends it carries.
    carried: Vec<(usize, usize)>,
    /// Each wheel it turns past, or part that stands: its turn as the arm sees it, about the arm's axis, and its ends.
    off: Vec<(Input, Vec<(usize, usize)>)>,
}

/// The couplings with their losses in them, to share those by again.
pub(super) struct Lossy {
    /// By site, each line's tension with the losses that reach the site in it.
    lines: Vec<Vec<f64>>,
    /// By site, the moment the power entering by it is of, its own loss in it.
    gives: Vec<f64>,
}

pub(super) struct FrictionUnits {
    pub(super) unit: Vec<Vec<Friction>>,
    pub(super) unit_needs: Vec<Vec<f64>>,
    /// Per site, the pulls its unit friction is shared by: each part's, or each wheel's its loss is at. Empty where it is whole.
    pub(super) pulls: Vec<Vec<Vec<(usize, f64)>>>,
    /// What those come to: of a wheel, what is left of its lines' for the loss (`passes`), which moves by no more than they do.
    pub(super) pulled: Vec<f64>,
    pub(super) parts_unit: Vec<Vec<Vec<Friction>>>,
    pub(super) parts_needs: Vec<Vec<Vec<f64>>>,
    pub(super) dirs: Vec<Vec<f64>>,
    pub(super) stage_of: Vec<usize>,
    /// Per site, where its loss is moments on its lines' wheels: each wheel's site and moment per unit of it. None where it
    /// acts on the part, `Some(None)` where no wheel can take it.
    pub(super) wheels: Vec<Option<Option<Vec<(usize, f64)>>>>,
    /// Each line's tension with nothing lost.
    pub(super) tensions: Vec<f64>,
    /// Per site: the moments its lines' tensions make on it, summed by size.
    pub(super) gross: Vec<f64>,
    /// Per site, where a turning part carries a wheel: whether the loss is charged on a part with no bearing for it (one its
    /// lines are tied to or that slides; for a span, `Acts::still` too).
    pub(super) off_wheels: Vec<bool>,
    /// Per site, the work its unit friction does along each coordinate past its weights, which are as the arm sees it: the
    /// arm's own turning, where a wheel off the arm loses it in its own bearing.
    pub(super) with_arm: Vec<Vec<f64>>,
}

/// The sites whose losses move the pull site `j` is charged on. Of one coupling's two ends one is charged: a self-locking
/// screw loses more than its load gives it, and its motor, giving the rest, is not asked the loss again.
pub(super) fn reaching(reads: &[SiteRead], j: usize) -> impl Iterator<Item = usize> {
    (0..reads.len()).filter(move |&k| k == j || reads[k].2 != reads[j].2 || !reads[j].3)
}

impl FrictionUnits {
    /// What of a unit of site `k`'s loss acts on site `j`'s part, over its own (`losses` takes each part's loss to act on it):
    /// what enters by a part is its lines' pull and the friction on it.
    fn landing(&self, k: usize, j: usize) -> f64 {
        let own = f64::from(u8::from(j == k));
        self.wheels[k].as_ref().and_then(|w| w.as_ref()).map_or(0.0, |on| on.iter().filter(|x| x.0 == j).map(|x| x.1).sum::<f64>() - own)
    }
}

pub(super) struct SettledLosses {
    pub(super) x: Vec<f64>,
    pub(super) start: Vec<f64>,
    pub(super) ways: Vec<Vec<f64>>,
    pub(super) taken: Vec<Vec<usize>>,
    pub(super) slopes: Slopes,
    pub(super) unit_moves: Vec<Moved>,
    pub(super) slip: Vec<Vec<Vec<(usize, f64)>>>,
    pub(super) own_moves: Vec<Vec<(f64, f64)>>,
    pub(super) lins: Vec<Option<std::sync::Arc<Linear>>>,
    /// Couplings whose loss no wheel is found to take, and why: their efforts are right, and what carries the friction is not known.
    pub(super) unplaced: Vec<(usize, String)>,
    /// Where a wheel is given more than it can take, what to share the losses by again: what each passes with them.
    pub(super) lossy: Option<Lossy>,
}

fn pulls_of(pulls: &[Vec<(usize, f64)>], tensions: &[f64]) -> Vec<f64> {
    pulls.iter().map(|coef| coef.iter().map(|&(l, c)| c * tensions[l]).sum::<f64>().abs()).collect()
}

pub(super) fn lift_at(l: &Lift, c: usize, way: &[f64]) -> (f64, f64) {
    let (v, d) = &l.candidates[c];
    d.iter().zip(way).fold((*v, v.abs()), |(s, size), (d, w)| (s + d * w, size + (d * w).abs()))
}

pub(super) fn ahead(l: &Lift, c: usize, m: usize, way: &[f64], by: &[f64]) -> bool {
    use ink_core::interval::{I, mag, sub_o};
    let ((vc, rc), (vm, rm)) = (lift_at(l, c, way), lift_at(l, m, way));
    let drift = l.candidates[c].1.iter().zip(&l.candidates[m].1).zip(by).fold(0.0, |s, ((a, b), r)| add_up(s, super::times_up(mag(sub_o(I::point(*a), I::point(*b))), *r)));
    vc - vm > add_up(super::times_up(drift, 1.0 + 1e-9), super::times_up(ROUNDING, add_up(rc, rm)))
}

impl Model {
    /// Static friction is ambiguous even when the load changes, or two screws have a
    /// declared thrust split. Only an isolated thread with constant inputs earns credit.
    pub(in crate::model) fn static_screw(&self, a: usize, ctx: &Ctx, fixed: bool, explicit_reverse: impl FnOnce(usize) -> bool) -> Option<StaticScrew> {
        let motor = &self.actuators[a];
        if !motor.turn || motor.command.is_some() || self.own_coords(a).any(|k| self.coords[k].moves()) {
            return None;
        }
        let mut screws = Vec::new();
        for (k, c) in self.couplings.iter().enumerate() {
            // An intermediate shaft or belt carries the uncertainty back to the
            // motor too. A moving carrier alone doesn't turn a parked screw.
            if c.joint()
                || c.lines.iter().all(|l| matches!(l.2, Num::C(0.0)))
                || !c.moves(&motor.coupled)
                || c.ends.iter().filter_map(|end| end.input.as_ref()).any(|i| i.along.iter().any(|&(k, _)| self.coords[k].moves()))
                || matches!(c.efficiency, Some((Num::C(1.0), Num::C(1.0))))
            {
                continue;
            }
            if fixed
                && c.ends[0].input.as_ref().is_some_and(|i| i.joint == motor.path)
                && let Some((e, eb)) = &c.efficiency
                && c.unsound(ctx).is_none()
                && let Some(pitch) = self.direct_pitch(a, k, ctx)
            {
                let (e, eb) = (e.at(ctx), eb.at(ctx));
                return (e != 1.0 || eb != 1.0).then_some(StaticScrew::Direct(Thread { coupling: k, pitch, e, eb, explicit_reverse: explicit_reverse(k) }));
            }
            screws.push(k);
        }
        (!screws.is_empty()).then_some(StaticScrew::Unresolved(screws))
    }

    /// Signed advance per motor radian. No shared balance or other stage may
    /// depend on how much the thread holds.
    fn direct_pitch(&self, a: usize, ci: usize, ctx: &Ctx) -> Option<f64> {
        let motor = &self.actuators[a];
        let [k] = motor.coupled.as_slice() else { return None };
        if self.actuators.iter().filter(|m| m.coupled.contains(k)).count() != 1 {
            return None;
        }
        let mut trains = self.moving_trains(&motor.coupled);
        if trains.next()? != ci || trains.next().is_some() || self.trains.iter().filter(|&&t| t == ci).count() != 1 {
            return None;
        }
        let c = &self.couplings[ci];
        let nut = c.ends[1].input.as_ref()?;
        let mut balances = self.balances.iter().map(|b| b.reaction).filter(|&r| c.side[r] != 0);
        let r = balances.next()?;
        if !self.unseparated.is_empty()
            || balances.next().is_some()
            || self.reactions[r].path != nut.joint
            || c.side[r] != 1
            || c.ends.iter().any(|e| !e.carriers.is_empty() || matches!(e.outside, Some((_, _, true))))
        {
            return None;
        }
        self.thread_pitch(ci, *k, ctx)
    }

    /// Cut the mechanism at a stationary slide. Only the screw crosses the cut.
    /// The shaft coupling passes pure torque on the other side, so it cannot
    /// change the thrust needed at the nut. Count the thread once even when
    /// several motors' coordinates include the same translating carrier.
    pub(in crate::model) fn guide_thread(&self, r: usize, ctx: &Ctx, explicit_reverse: impl FnOnce(usize) -> bool) -> Option<Thread> {
        let mut across = self.couplings.iter().enumerate().filter(|(_, c)| c.side[r] != 0);
        let (ci, c) = across.next()?;
        if across.next().is_some() || c.side[r] != 1 || c.joint() || c.share.is_some() || c.unsound(ctx).is_some() || !self.unseparated.is_empty() {
            return None;
        }
        let (e, eb) = c.efficiency.as_ref()?;
        let [Some(screw), Some(nut)] = c.ends.each_ref().map(|end| end.input.as_ref()) else { return None };
        let [(k, _)] = screw.along.as_slice() else { return None };
        let mut stages = self.couplings.iter().enumerate().filter_map(|(d, stage)| (d != ci && self.trains[d] == self.trains[ci]).then_some(stage));
        let shaft = stages.next()?;
        if stages.next().is_some() || !shaft.torque || self.reactions[r].path != nut.joint {
            return None;
        }
        let index = shaft.ends.iter().position(|end| end.path == c.ends[0].path)?;
        let rotor = shaft.ends[1 - index].input.as_ref()?;
        let motor = self.actuators.iter().find(|a| a.path == rotor.joint)?;
        if !matches!(&motor.holding_screw, Some(StaticScrew::Unresolved(cs)) if cs.contains(&ci))
            || !self.balances.iter().any(|b| b.turn && self.reactions[b.reaction].path == screw.joint)
        {
            return None;
        }
        // Allow only translations shared by both shafts and the nut.
        let base = &c.ends[0].carriers;
        if base.iter().any(|i| i.turn) || c.ends.iter().chain(&shaft.ends).any(|end| !end.carriers.iter().map(|i| &i.joint).eq(base.iter().map(|i| &i.joint))) {
            return None;
        }
        let pitch = self.thread_pitch(ci, *k, ctx)?;
        let line = c.line_at(0, ctx);
        if line.p != c.line_at(1, ctx).p || shaft.off_axis(line.p, line.u, ctx).is_some() {
            return None;
        }
        Some(Thread { coupling: ci, pitch, e: e.at(ctx), eb: eb.at(ctx), explicit_reverse: explicit_reverse(ci) })
    }

    fn thread_pitch(&self, ci: usize, k: usize, ctx: &Ctx) -> Option<f64> {
        let c = &self.couplings[ci];
        let [Some(screw), Some(nut)] = c.ends.each_ref().map(|end| end.input.as_ref()) else { return None };
        if !screw.turn || nut.turn {
            return None;
        }
        // The two directions of a single thread. The slide must advance by the
        // signed pitch per radian, even when the coordinate itself is rescaled.
        let [forward, back] = c.lines.as_slice() else { return None };
        let h = forward.2.at(ctx);
        // The torque range uses net thrust. Opposing preloads can cancel
        // in thrust while both contacts still contribute friction.
        if c.pretension.as_ref()?.at(ctx) != 0.0 {
            return None;
        }
        let u = c.line_at(0, ctx).u;
        if h == 0.0 || h != back.2.at(ctx) || c.line_at(1, ctx).u != u.map(|x| -x) {
            return None;
        }
        let along = |i: &Input| {
            let [(j, d)] = i.along.as_slice() else { return None };
            let axis = joint_of(i, ctx).1;
            (*j == k && i.rate.at(ctx) == 0.0 && norm(cross(u, axis)) <= super::CLOSES).then(|| d.at(ctx) * unit_of(i.turn) * dot(u, axis))
        };
        let (advance, travel) = (h * along(screw)?, along(nut)?);
        (advance.is_finite() && advance != 0.0 && (advance - travel).abs() <= super::CLOSES * advance.abs()).then(|| h * dot(u, joint_of(screw, ctx).1).signum())
    }

    /// Discover per-stage loss sites, idle couplings, and lossless couplings from the lossless tension solve.
    pub(super) fn discover_loss_sites(
        &self,
        ctx: &Ctx,
        geom: &CouplingGeom,
        owner: &[usize],
        tensions: &[f64],
        modes: &[Option<usize>],
        idle: &mut Vec<(usize, Vec<(usize, f64)>, f64)>,
        creep: &[f64],
    ) -> Result<LossDiscovery, (String, Vec<usize>, Vec<Site>)> {
        let mut sites: Vec<Site> = Vec::new();
        let mut reads: Vec<SiteRead> = Vec::new();
        let mut acts: Vec<Acts> = Vec::new();
        let mut written: Vec<Option<Input>> = Vec::new();
        let mut site = |inp: &Input, coef: Vec<(usize, f64)>, eff: f64, worst: f64, stage: usize, solo: bool, act: Acts, own: bool| {
            // On B only. The two creeping solutions still use the moving law.
            let holding = eff <= 0.0 && creep.is_empty() && matches!(act.partner, Some(((c, 0), _)) if self.actuators.iter().any(|a| a.locked_screw() == Some(c)));
            acts.push(act);
            written.push(own.then(|| inp.clone()));
            let u = unit_of(inp.turn);
            let mut weights = vec![0.0; self.coords.len()];
            for (k, dk) in &inp.along {
                weights[*k] = u * dk.at(ctx);
            }
            let held = coef.iter().map(|&(l, c)| c * tensions[l]).sum();
            let held_roundoff = f64::EPSILON * coef.len() as f64 * coef.iter().map(|&(l, c)| (c * tensions[l]).abs()).sum::<f64>();
            let balance = self.balances.iter().position(|b| self.reactions[b.reaction].path == inp.joint);
            reads.push((coef, balance, stage, solo));
            sites.push(Site { held, held_roundoff, rate: rate_of(inp, ctx, creep), holding, eff, worst, weights, gain: Vec::new(), total: held, stage, lin: None });
        };
        let moving = |cs: &[usize]| -> Vec<(&Input, Vec<(usize, usize)>)> {
            let mut out: Vec<(&Input, Vec<(usize, usize)>)> = Vec::new();
            for &c in cs {
                for e in 0..2 {
                    for inp in self.couplings[c].ends[e].chain() {
                        match out.iter_mut().find(|(i, _)| i.joint == inp.joint) {
                            Some((_, es)) => es.push((c, e)),
                            None => out.push((inp, vec![(c, e)])),
                        }
                    }
                }
            }
            out
        };
        let mut groups: Vec<((bool, usize), Vec<usize>)> = Vec::new();
        for l in 0..geom.lines.len() {
            let key = modes[l].map_or((false, owner[l]), |m| (true, m));
            match groups.iter_mut().find(|g| g.0 == key) {
                Some(g) => g.1.push(l),
                None => groups.push((key, vec![l])),
            }
        }
        let (mut lossless, mut unsplit) = (Vec::new(), Vec::new());
        for (stage, (_, group)) in groups.iter().enumerate() {
            let mut cs: Vec<usize> = group.iter().map(|&l| owner[l]).collect();
            cs.dedup();
            if let [ci] = cs.as_slice() {
                let c = &self.couplings[*ci];
                // Validated torque-only couplings pass torque with no loss; keep them out of loss discovery
                // so pair()'s tighter collinearity check cannot contradict off_axis(). A loop's closure is a joint
                // too: it passes its force whole.
                if c.joint() || c.pretension.is_none() {
                    continue;
                }
                let eff = c.efficiency.as_ref().map(|(e, b)| (e.at(ctx), b.at(ctx)));
                // Willis's method: where a moving joint carries one end's axle and not the other's (a planet's carrier, a
                // carriage), the loss is charged on the ends' motion in that carrier's frame.
                let own = |e: usize| c.ends[e].input.as_ref().map(|i| i.joint.as_str());
                let shared = |e: usize, inp: &Input| c.ends[1 - e].chain().any(|o| o.joint == inp.joint);
                let apart = [0, 1].map(|e| c.ends[e].chain().filter(|inp| Some(inp.joint.as_str()) != own(e) && inp.moves(ctx) && !shared(e, inp)).collect::<Vec<_>>());
                let past = apart.iter().flatten().next().map(|cr| cr.joint.as_str());
                let relative = match (apart[0].as_slice(), apart[1].as_slice()) {
                    ([], []) => Some([None, None]),
                    (&[cr], []) | ([], &[cr]) => {
                        let other = usize::from(apart[1].is_empty());
                        let (_, ca, co) = joint_of(cr, ctx);
                        let mine = c.ends[other].input.as_ref().filter(|m| !shared(other, m));
                        let along_it = mine.is_none_or(|m| {
                            let (_, ma, mo) = joint_of(m, ctx);
                            let off: V3 = std::array::from_fn(|k| mo[k] - co[k]);
                            let across = norm(std::array::from_fn(|k| off[k] - dot(off, ca) * ca[k]));
                            m.turn == cr.turn && dot(ma, ca).abs() >= 1.0 - 1e-9 && (!cr.turn || across <= 1e-6 * (1.0 + norm(off)))
                        });
                        (c.ends[1 - other].input.is_some() && along_it).then(|| {
                            let sign = mine.map_or(1.0, |m| dot(joint_of(m, ctx).1, ca).signum());
                            let mut along: Vec<(usize, f64)> = cr.along.iter().map(|(k, d)| (*k, -d.at(ctx))).collect();
                            let mut rate = -cr.rate.at(ctx);
                            if let Some(m) = mine {
                                rate += sign * m.rate.at(ctx);
                                for (k, d) in &m.along {
                                    match along.iter_mut().find(|x| x.0 == *k) {
                                        Some(x) => x.1 += sign * d.at(ctx),
                                        None => along.push((*k, sign * d.at(ctx))),
                                    }
                                }
                            }
                            let moved = Input {
                                joint: mine.map_or_else(|| format!("{} (in its carrier)", c.ends[other].path), |m| m.joint.clone()),
                                frame: cr.frame.each_ref().map(|n| Num::C(n.at(ctx))),
                                axis: cr.axis,
                                turn: cr.turn,
                                rate: Num::C(rate),
                                partial_t: Num::C(0.0),
                                along: along.into_iter().map(|(k, d)| (k, Num::C(d))).collect(),
                            };
                            let mut r = [None, None];
                            r[other] = Some(moved);
                            r
                        })
                    }
                    _ => None,
                };
                let unfound = relative.is_none() && eff.is_none_or(|(e, b)| e != 1.0 || b != 1.0);
                let [a, b] = c.ends.each_ref().map(|end| end.input.as_ref().map(|i| joint_of(i, ctx)));
                let one_line = matches!((a, b), (Some(p), q @ Some(_)) if pair(p, q, None).is_none());
                let eff = eff.filter(|_| !unfound && !one_line);
                let mut passes = unfound && group.iter().any(|&l| tensions[l] != 0.0);
                let moved_by = |e: usize| relative.as_ref().and_then(|r| r[e].as_ref()).or(c.ends[e].input.as_ref());
                let mut turns_on: Vec<Vec<(usize, f64)>> = if unfound { group.iter().map(|&l| vec![(l, 1.0)]).collect() } else { Vec::new() };
                for (end, sign) in [(0, -1.0), (1, 1.0)] {
                    let Some(inp) = moved_by(end) else { continue };
                    let (turn, a, o) = joint_of(inp, ctx);
                    let coef: Vec<(usize, f64)> = group.iter().map(|&l| (l, sign * geom.along(l, o, a, turn))).collect();
                    let held: f64 = coef.iter().map(|&(l, c)| c * tensions[l]).sum();
                    if rate_of(inp, ctx, creep) != 0.0 {
                        passes |= held != 0.0;
                        turns_on.push(coef.clone());
                    }
                    if let Some((e, b)) = eff {
                        let (eff, worst) = if end == 0 { (e, stage_worst(e, true)) } else { (b, stage_worst(b, false)) };
                        let act = Acts {
                            by: inp.joint.clone(),
                            joint: (turn, a, o),
                            parts: vec![(vec![(*ci, end)], coef.clone(), None)],
                            all: vec![(*ci, 0), (*ci, 1)],
                            partner: Some(((*ci, 1 - end), moved_by(1 - end).map(|i| joint_of(i, ctx)))),
                            still: relative.as_ref().is_some_and(|r| r[end].is_some()) && c.ends[end].input.as_ref().is_none_or(|m| shared(end, m)),
                            arm: past.filter(|_| turn && relative.as_ref().is_some_and(|r| r[end].is_some())).and_then(|p| Some(((*ci, 1 - end), c.ends[1 - end].at(p)?))),
                            framed: None,
                        };
                        let own = relative.as_ref().and_then(|r| r[end].as_ref()).is_none();
                        site(inp, coef, eff, worst, stage, true, act, own);
                    }
                }
                if eff.is_none() && !one_line {
                    match passes {
                        true => lossless.push(*ci),
                        false => idle.extend(turns_on.into_iter().map(|coef| (*ci, coef, 0.0))),
                    }
                }
                continue;
            }
            if cs.iter().all(|&ci| self.couplings[ci].joint()) {
                continue;
            }
            let all: Vec<(usize, usize)> = cs.iter().flat_map(|&c| [(c, 0), (c, 1)]).collect();
            let framed = self.framed(ctx, &all);
            let mut parts: Vec<(Cow<Input>, f64, Vec<(usize, f64)>, Vec<PartActs>)> = Vec::new();
            let on_ground = moving(&cs).into_iter().filter(|(inp, ends)| framed.as_ref().is_none_or(|f| f.arm != inp.joint && f.carried.contains(&ends[0])));
            let seen = framed.iter().flat_map(|f| f.off.iter().map(|(inp, ends)| (Cow::Owned(inp.clone()), ends.clone())));
            for (inp, ends) in on_ground.map(|(inp, ends)| (Cow::Borrowed(inp), ends)).chain(seen).collect::<Vec<_>>() {
                let inp = &inp;
                let (turn, a, o) = joint_of(inp, ctx);
                let paths: Vec<&str> = ends.iter().map(|&(c, e)| self.couplings[c].ends[e].path.as_str()).collect();
                if all.iter().all(|&(c, e)| paths.contains(&self.couplings[c].ends[e].path.as_str())) {
                    continue;
                }
                let mut each: Vec<PartActs> = Vec::new();
                for &(c, e) in &ends {
                    let end = &self.couplings[c].ends[e];
                    let coef: Vec<(usize, f64)> = group.iter().filter(|&&l| owner[l] == c).map(|&l| (l, if e == 0 { -1.0 } else { 1.0 } * geom.along(l, o, a, turn))).collect();
                    let axle = (end.input.as_ref().is_none_or(|i| i.joint != inp.joint) && framed.as_ref().is_none_or(|f| f.carried.contains(&(c, e)))).then(|| match &end.input {
                        Some(i) => joint_of(i, ctx).2,
                        None => std::array::from_fn(|k| end.on[9 + k].at(ctx)),
                    });
                    match each.iter_mut().find(|p| self.couplings[p.0[0].0].ends[p.0[0].1].path == end.path) {
                        Some(p) => {
                            p.0.push((c, e));
                            p.1.extend(coef);
                        }
                        None => each.push((vec![(c, e)], coef, axle)),
                    }
                }
                let coef: Vec<(usize, f64)> = each.iter().flat_map(|p| p.1.iter().copied()).collect();
                parts.push((inp.clone(), coef.iter().map(|&(l, c)| c * tensions[l]).sum(), coef, each));
            }
            let given = parts.iter().any(|p| enters(p.1, rate_of(&p.0, ctx, creep)));
            let effs: Vec<Option<(f64, f64)>> = cs.iter().map(|&c| self.couplings[c].efficiency.as_ref().map(|(e, b)| (e.at(ctx), b.at(ctx)))).collect();
            // Refused whether or not it passes power here: at a high pretension a small load rounds to passing none.
            if let Some(&(e, _)) = effs.iter().flatten().next() {
                let named = || cs.iter().map(|&c| self.couplings[c].name.as_str()).collect::<Vec<_>>().join(", ");
                let none: Vec<&str> = cs.iter().zip(&effs).filter(|x| x.1.is_none()).map(|x| self.couplings[*x.0].name.as_str()).collect();
                if !none.is_empty() {
                    let why = format!("{} tighten together as one belt, and {} gives no efficiency where the others give one: give each its drive's one", named(), none.join(", "));
                    return Err((why, lossless, sites));
                }
                if effs.iter().flatten().any(|&(x, b)| x != e || b != e) {
                    let why = format!("{} tighten together as one belt and give different efficiencies: give each its drive's one", named());
                    return Err((why, lossless, sites));
                }
                // Each wheel loses as it turns on the part that carries it, and these are charged as they turn against the ground.
                let turning = parts.iter().find(|p| framed.is_none() && p.0.turn && p.0.moves(ctx) && p.3.iter().any(|on| on.2.is_some()));
                if let Some((arm, ..)) = turning.filter(|_| e != 1.0) {
                    let why = format!(
                        "{} tighten together as one belt, and {}, which turns, carries only some of the parts it passes, so what the belt loses there is not \
                         found. For an answer, {LOSS_AS_LOAD}",
                        named(),
                        arm.joint
                    );
                    unsplit.extend(cs.iter().map(|&c| (c, why.clone())));
                }
                for (inp, _, coef, parts) in parts {
                    let inp = &*inp;
                    let arm = framed.as_ref().filter(|f| !f.carried.contains(&parts[0].0[0])).and_then(|f| {
                        let (c, e) = f.carried[0];
                        Some(((c, e), self.couplings[c].ends[e].at(&f.arm)?))
                    });
                    let still = arm.is_some() && all.iter().all(|&(c, e)| self.couplings[c].ends[e].chain().all(|i| i.joint != inp.joint));
                    site(
                        inp,
                        coef,
                        e,
                        stage_worst(e, true),
                        stage,
                        false,
                        Acts {
                            by: inp.joint.clone(),
                            joint: joint_of(inp, ctx),
                            parts,
                            all: all.clone(),
                            partner: None,
                            still,
                            arm,
                            framed: framed.as_ref().map(|f| f.arm.clone()),
                        },
                        false,
                    );
                }
            } else if given {
                lossless.extend(&cs);
            } else {
                for (_, held, coef, _) in parts.into_iter().filter(|p| rate_of(&p.0, ctx, creep) != 0.0) {
                    idle.extend(cs.iter().map(|&c| (c, coef.clone(), held.abs())));
                }
            }
        }
        Ok(LossDiscovery { sites, reads, acts, written, lossless, groups, unsplit })
    }

    /// Where one turning part carries some of the wheels a belt passes and the others stand or turn about its own axis, that
    /// belt as the turning part sees it: Willis's method, of any number of wheels. None where no such part is, or a wheel off
    /// it lies off its axis.
    fn framed(&self, ctx: &Ctx, all: &[(usize, usize)]) -> Option<Framed> {
        let end = |&(c, e): &(usize, usize)| &self.couplings[c].ends[e];
        let has = |at: &(usize, usize), joint: &str| end(at).chain().any(|i| i.joint == joint);
        let every = |joint: &str| all.iter().all(|at| has(at, joint));
        let mut arms = all.iter().flat_map(|at| end(at).carriers.iter().filter(|i| i.turn && i.moves(ctx) && !every(&i.joint)));
        let arm = arms.next()?;
        if arms.any(|i| i.joint != arm.joint) {
            return None;
        }
        let (carried, off): (Vec<(usize, usize)>, Vec<(usize, usize)>) = all.iter().partition(|at| has(at, &arm.joint));
        // What carries all the arm carries, and the arm not, is between them: the arm's opposite moment would pass through it.
        if end(&carried[0]).carriers.iter().any(|i| i.joint != arm.joint && !every(&i.joint) && carried.iter().all(|at| has(at, &i.joint))) {
            return None;
        }
        let (_, axis, o) = joint_of(arm, ctx);
        let mut seen: Vec<(Input, Vec<(usize, usize)>)> = Vec::new();
        for at in off {
            let mut own = end(&at).chain().filter(|i| !every(&i.joint));
            let mine = own.next();
            if own.next().is_some() {
                return None;
            }
            let name = mine.map_or_else(|| format!("{} (in its carrier)", end(&at).path), |m| m.joint.clone());
            if let Some((_, ends)) = seen.iter_mut().find(|x| x.0.joint == name) {
                ends.push(at);
                continue;
            }
            let mut along: Vec<(usize, f64)> = arm.along.iter().map(|(k, d)| (*k, -d.at(ctx))).collect();
            let mut rate = -arm.rate.at(ctx);
            if let Some(m) = mine {
                let (turn, ma, mo) = joint_of(m, ctx);
                let from = sub(mo, o);
                let across = norm(sub(from, axis.map(|v| dot(from, axis) * v)));
                if !turn || dot(ma, axis).abs() < 1.0 - 1e-9 || across > 1e-6 * (1.0 + norm(from)) {
                    return None;
                }
                let sign = dot(ma, axis).signum();
                rate += sign * m.rate.at(ctx);
                for (k, d) in &m.along {
                    match along.iter_mut().find(|x| x.0 == *k) {
                        Some(x) => x.1 += sign * d.at(ctx),
                        None => along.push((*k, sign * d.at(ctx))),
                    }
                }
            }
            let moved = Input {
                joint: name,
                frame: arm.frame.each_ref().map(|n| Num::C(n.at(ctx))),
                axis: arm.axis,
                turn: true,
                rate: Num::C(rate),
                partial_t: Num::C(0.0),
                along: along.into_iter().map(|(k, d)| (k, Num::C(d))).collect(),
            };
            seen.push((moved, vec![at]));
        }
        Some(Framed { arm: arm.joint.clone(), carried, off: seen })
    }

    /// Build per-site unit friction wrenches, balance directions, split-part units, and feed flags.
    pub(super) fn build_friction_units(
        &self,
        ctx: &Ctx,
        geom: &CouplingGeom,
        eqs: &[Balance],
        tensions: &[f64],
        discovery: &LossDiscovery,
        lossy: Option<&Lossy>,
        both_sides: bool,
        creep: &[f64],
        in_bearing: &[InBearing],
    ) -> FrictionUnits {
        let vals = |n: &[Num]| -> Vec<f64> { n.iter().map(|e| e.at(ctx)).collect() };
        let acts = &discovery.acts;
        let sites = &discovery.sites;
        let reads = &discovery.reads;
        let mut stage_of = vec![0; geom.lines.len()];
        for (g, (_, ls)) in discovery.groups.iter().enumerate() {
            for &l in ls {
                stage_of[l] = g;
            }
        }
        // A part that turns but stands at this moment, whatever moves, holds what it carries as a bracket does.
        let turning = |i: &Input| i.turn && i.moves(ctx);
        let straight = |j: usize| acts[j].all.iter().all(|&(c, e)| !self.couplings[c].ends[e].carriers.iter().any(turning));
        let wound = |k: usize| acts[k].joint.0 && acts[k].parts.iter().any(|p| p.2.is_none() && !p.0.iter().all(|&(c, e)| self.couplings[c].ends[e].tied(ctx)));
        let spans = |j: usize| acts[j].all.iter().any(|&(c, e)| self.couplings[c].ends[e].meets.is_some());
        // A wheel loses in its own bearing: its joint feels that, and nothing that carries it or that its lines are tied to does
        // (a carriage's guide). Not where a turning joint carries only some of its coupling's ends.
        let borne_level = |j: usize| {
            let ends = || acts[j].all.iter().map(|&(c, e)| &self.couplings[c].ends[e]);
            ends().all(|end| end.carriers.iter().filter(|i| turning(i)).all(|i| ends().all(|o| o.chain().any(|x| x.joint == i.joint))))
        };
        let part_friction = |j: usize, i: usize, xi: f64| -> Option<Friction> {
            let a = &acts[j];
            let (turn, axis, o) = a.joint;
            let (on, _, axle) = &a.parts[i];
            if xi == 0.0 {
                return None;
            }
            let (force, moment) = match axle {
                // A force at its axle with F . v = xi, v how the joint moves the axle.
                Some(p) => {
                    let v = if turn { cross(axis, std::array::from_fn(|k| p[k] - o[k])) } else { axis };
                    let vv = dot(v, v);
                    if vv <= 0.0 {
                        return None;
                    }
                    let f = v.map(|c| xi * c / vv);
                    (f, cross(*p, f))
                }
                None if turn => ([0.0; 3], axis.map(|v| xi * v)),
                None => {
                    let f = axis.map(|v| xi * v);
                    (f, cross(o, f))
                }
            };
            Some(Friction {
                on: on.clone(),
                all: a.all.clone(),
                force,
                moment,
                paired: false,
                felt: match a.framed.as_deref().map(|arm| self.couplings[on[0].0].ends[on[0].1].at(arm)) {
                    framed if axle.is_none() && wound(j) && (framed.is_some() || borne_level(j)) => Felt::Bearing,
                    Some(Some(arm)) => Felt::PastArm(arm),
                    _ => Felt::All,
                },
                open: None,
            })
        };
        let own_pulls = |j: usize| -> Vec<Vec<(usize, f64)>> { acts[j].parts.iter().map(|p| p.1.clone()).collect() };
        let unit_wrenches = |j: usize| -> Vec<Friction> {
            let a = &acts[j];
            let (turn, axis, o) = a.joint;
            // A screw's thread friction is a moment about its axis on both parts whichever end drives (Rexroth's drive
            // torque): M (wB - wA).U = x w along each coordinate.
            if let Some(((c, _), _)) = a.partner {
                let cp = &self.couplings[c];
                if let Some(l) = (0..cp.lines.len()).find(|&i| geom.lines[cp.first + i].2 != 0.0) {
                    let u = geom.lines[cp.first + l].1;
                    let turning = |e: usize| -> Vec<(usize, V3)> {
                        let r = rot(&vals(&cp.ends[e].on)[..9]);
                        cp.ends[e].dq.iter().map(|(k, d)| (*k, vee(&mul(&rot(&vals(d)[..9]), &tr(&r))))).collect()
                    };
                    let (wa, wb) = (turning(0), turning(1));
                    let rel = |k: usize| -> f64 {
                        let w = |ws: &[(usize, V3)]| ws.iter().find(|x| x.0 == k).map_or([0.0; 3], |x| x.1);
                        dot(std::array::from_fn(|i| w(&wb)[i] - w(&wa)[i]), u)
                    };
                    let k = (0..sites[j].weights.len()).max_by(|&p, &q| rel(p).abs().total_cmp(&rel(q).abs()));
                    // At a hold cancel the thread moment per unit of slide force.
                    // This is independent of how small a turn one coordinate unit gives.
                    let m =
                        if sites[j].holding { Some(-geom.lines[cp.first + l].2 / dot(u, axis)) } else { k.filter(|&k| rel(k).abs() > 1e-12).map(|k| sites[j].weights[k] / rel(k)) };
                    if let Some(m) = m {
                        let moment = u.map(|v| m * v);
                        return vec![
                            Friction { on: vec![(c, 1)], all: a.all.clone(), force: [0.0; 3], moment, paired: true, felt: Felt::All, open: None },
                            Friction { on: vec![(c, 0)], all: a.all.clone(), force: [0.0; 3], moment: moment.map(|v| -v), paired: true, felt: Felt::All, open: None },
                        ];
                    }
                }
            }
            let turned = |on: Vec<(usize, usize)>, m: f64, felt| Friction { on, all: a.all.clone(), force: [0.0; 3], moment: axis.map(|v| m * v), paired: true, felt, open: None };
            // One line pulls along itself alone, so what a drum loses to its cord is a moment on the drum, whatever the other
            // end is on. A closed belt's two runs hold it as a couple between its shafts, where both turn.
            let cord = a.partner.is_some_and(|((c, _), other)| spans(j) && wound(j) && (self.couplings[c].lines.len() == 1 || other.is_none_or(|q| !q.0)));
            // What a wheel an arm turns past loses, it loses as it turns on the arm: a moment on it, and its opposite on the arm.
            // An arm parked at this moment holds what it carries as a bracket does, and the wheel loses that in its own bearing.
            // While the arm turns, that bearing could take it as well, wherever the wheel turns in it the same way.
            if let Some((on, arm)) = a.arm.filter(|_| cord || a.partner.is_none()) {
                let hub = a.parts[0].0[0];
                let past = self.arm_past(a).expect("an arm of its chain");
                let bearing = self.couplings[hub.0].ends[hub.1].input.as_ref().filter(|_| !a.still);
                let turns_so = |i: &Input| rate_of(i, ctx, creep) * dot(joint_of(i, ctx).1, axis) * sites[j].rate > 0.0;
                let parked = rate_of(past, ctx, creep) == 0.0 && !past.along.iter().any(|(k, _)| self.simulated.iter().any(|s| s.0 == *k));
                let could = bearing.is_some_and(turns_so);
                let share = if parked { 1.0 } else { in_bearing.iter().find(|x| x.0 == hub).map_or(0.0, |x| x.1) };
                let open = could.then_some(hub);
                let on_arm = |m: f64| [Friction { open, ..turned(a.parts[0].0.clone(), m, Felt::All) }, Friction { open, ..turned(vec![on], -m, Felt::Arm(arm)) }];
                return match share {
                    s if s == 0.0 || !could => on_arm(1.0).into(),
                    1.0 => vec![turned(a.parts[0].0.clone(), 1.0, Felt::Bearing)],
                    s => [turned(a.parts[0].0.clone(), s, Felt::Bearing)].into_iter().chain(on_arm(1.0 - s)).collect(),
                };
            }
            if cord {
                return vec![turned(a.parts[0].0.clone(), 1.0, Felt::Bearing)];
            }
            let level = a.partner.map(|((c, _), _)| geom.lines[self.couplings[c].first].0);
            if let Some((q, other)) = a.partner
                && let Some((force, moment)) = pair((turn, axis, o), other, level)
            {
                let on = |on, force, moment| Friction { on, all: a.all.clone(), force, moment, paired: true, felt: Felt::All, open: None };
                return vec![on(a.parts[0].0.clone(), force.map(|v| -v), moment.map(|v| -v)), on(vec![q], force, moment)];
            }
            // Unpaired: shared by the size of each part's pull.
            let pulls = pulls_of(&own_pulls(j), tensions);
            let all: f64 = pulls.iter().sum();
            pulls.iter().enumerate().filter_map(|(i, pull)| part_friction(j, i, if all > 0.0 { pull / all } else { 1.0 / a.parts.len() as f64 })).collect()
        };
        // Lines act on a part that slides or that they are tied to, and on one whose slide carries their wheels, by their pull
        // alone: a belt is clamped to a carriage, a rack's teeth push it as it pushes them, and neither slips there. So such
        // a part's own balance reads the lines with no friction in it, whichever way power passes. What the power entering
        // by it loses is lost where the lines turn a wheel: moments on their wheels, doing along every coordinate the work
        // the friction on the part would. Where one coordinate moves them all, each wheel's share of the loss is as its
        // lines' pull times its speed, less what power entering by the wheel itself takes of it, so one whose lines are slack,
        // or that barely turns, loses no more than they pass. Where
        // an arm carries some of the wheels, all of it is as the arm sees it; a drive between two parts is left on the part.
        // A screw's thread turns on its nut, whichever moves: its friction is found above.
        let threads = |j: usize| acts[j].partner.is_some_and(|((c, _), _)| geom.lines[self.couplings[c].line_range()].iter().any(|l| l.2 != 0.0));
        let gross: Vec<f64> = reads.iter().map(|(coef, ..)| coef.iter().map(|&(l, c)| (c * tensions[l]).abs()).sum()).collect();
        // What wheel `k` passes, to lose site `j`'s power from, less what the wheel itself gives, whose loss it has.
        let passes = |j: usize, k: usize| {
            let lines = lossy.map_or(tensions, |x| x.lines[j].as_slice());
            let gives = lossy.map_or_else(|| if enters(sites[k].held, sites[k].rate) { sites[k].held.abs() } else { 0.0 }, |x| x.gives[k]);
            let passed = if both_sides { reads[k].0.iter().map(|&(l, c)| (c * lines[l]).abs()).sum() } else { Self::passed(acts, reads, j, k, |l| lines[l], gives) };
            (passed - gives).max(0.0)
        };
        let at_wheels = |j: usize| -> Option<Vec<(usize, f64)>> {
            let here: Vec<usize> = (0..acts.len()).filter(|&k| k != j && sites[k].stage == sites[j].stage && wound(k)).collect();
            // A part with a drive of its own gives what it loses to the lines, which carry it to the wheels no drive holds.
            let on: Vec<usize> = match (acts[j].partner, reads[j].1) {
                (None, None) => here.into_iter().filter(|&k| reads[k].1.is_some()).collect(),
                _ => here,
            };
            // The least moments m with sum m w = this part's own weights, coordinate by coordinate, each part's weights over
            // its own largest: under 1e-12 of that is the rounding of a coordinate it does not move along.
            let most = |k: usize| sites[k].weights.iter().fold(0.0f64, |m, x| m.max(x.abs()));
            let small = |k: usize, c: usize| sites[k].weights[c].abs() <= 1e-12 * most(k);
            let rows: Vec<(usize, f64)> = (0..sites[j].weights.len())
                .map(|c| (c, on.iter().chain([&j]).filter(|&&k| !small(k, c)).fold(0.0f64, |m, &k| m.max(sites[k].weights[c].abs()))))
                .filter(|r| r.1 > 0.0)
                .collect();
            if let ([(c, _)], None) = (rows.as_slice(), acts[j].partner) {
                let turned: Vec<usize> = on.into_iter().filter(|&k| !small(k, *c)).collect();
                let each: Vec<f64> = turned.iter().map(|&k| passes(j, k) * sites[k].weights[*c].abs()).collect();
                let all: f64 = each.iter().sum();
                let share = |i: usize| if all > 0.0 { each[i] / all } else { 1.0 / turned.len() as f64 };
                let m = |i: usize| sites[j].weights[*c] / sites[turned[i]].weights[*c] * share(i);
                return (!turned.is_empty()).then(|| turned.iter().enumerate().map(|(i, &k)| (k, m(i))).collect());
            }
            let w = |k: usize, r: &(usize, f64)| if small(k, r.0) { 0.0 } else { sites[k].weights[r.0] / r.1 };
            let gram: Vec<Vec<f64>> = rows.iter().map(|a| rows.iter().map(|b| on.iter().map(|&k| w(k, a) * w(k, b)).sum()).collect()).collect();
            let want: Vec<f64> = rows.iter().map(|r| w(j, r)).collect();
            let by: Vec<f64> = crate::model::pinv(&gram).iter().map(|p| p.iter().zip(&want).map(|(p, x)| p * x).sum()).collect();
            let m: Vec<f64> = on.iter().map(|&k| rows.iter().zip(&by).map(|(r, y)| w(k, r) * y).sum()).collect();
            let does = rows.iter().zip(&want).all(|(r, x)| (on.iter().zip(&m).map(|(&k, m)| w(k, r) * m).sum::<f64>() - x).abs() <= 1e-9);
            does.then(|| on.into_iter().zip(m).filter(|x| x.1 != 0.0).collect())
        };
        let wheels: Vec<Option<Option<Vec<(usize, f64)>>>> =
            (0..acts.len()).map(|j| ((straight(j) || acts[j].framed.is_some()) && !wound(j) && !threads(j)).then(|| at_wheels(j))).collect();
        let off_wheels = (0..acts.len())
            .map(|j| acts[j].framed.is_none() && !straight(j) && !threads(j) && if spans(j) { acts[j].still || !wound(j) } else { !acts[j].still && !wound(j) })
            .collect();
        // On the part power enters by: what the stages past it carry, its lines' slope taking the friction to them alike.
        let on_part: Vec<Vec<Friction>> = (0..acts.len()).map(unit_wrenches).collect();
        // A belt's wheel of one part or of several on one shaft: a moment about it, however its lines share it.
        let at_wheel = |k: usize, m: f64| Friction {
            on: acts[k].parts.iter().find(|p| p.2.is_none()).expect("a wheel's own end").0.clone(),
            all: acts[k].all.clone(),
            force: [0.0; 3],
            moment: acts[k].joint.1.map(|v| m * v),
            paired: false,
            felt: Felt::Bearing,
            open: None,
        };
        let on_wheel = |k: usize, m: f64| -> Vec<Friction> {
            let own = |fr: &Friction| Friction { force: fr.force.map(|v| m * v), moment: fr.moment.map(|v| m * v), ..fr.clone() };
            if acts[k].partner.is_some() || acts[k].arm.is_some() { on_part[k].iter().map(own).collect() } else { vec![at_wheel(k, m)] }
        };
        let moved: Vec<Option<Vec<Friction>>> = wheels.iter().map(|w| Some(w.as_ref()?.as_ref()?.iter().flat_map(|&(k, m)| on_wheel(k, m)).collect())).collect();
        let unit: Vec<Vec<Friction>> = moved.iter().zip(&on_part).map(|(m, p)| m.as_ref().unwrap_or(p).clone()).collect();
        // A wheel an arm turns past is charged as it turns on the arm: lost in its own bearing, it is lost as the arm turns too.
        let ncoords = self.coords.len();
        let turned_with = |k: usize| -> f64 {
            let own = |fr: &&Friction| fr.felt == Felt::Bearing;
            match &on_part[k] {
                _ if acts[k].arm.is_none() => 0.0,
                on if on.iter().all(|fr| own(&fr)) => 1.0,
                on => on.iter().filter(own).map(|fr| dot(fr.moment, acts[k].joint.1)).sum(),
            }
        };
        let by_arm = |k: usize, m: f64, w: &mut Vec<f64>| {
            let share = turned_with(k);
            for (c, d) in self.arm_past(&acts[k]).filter(|_| share != 0.0).iter().flat_map(|i| &i.along) {
                w[*c] += share * m * unit_of(true) * d.at(ctx);
            }
        };
        let with_arm: Vec<Vec<f64>> = wheels
            .iter()
            .enumerate()
            .map(|(j, w)| {
                let mut out = vec![0.0; ncoords];
                match w {
                    Some(Some(on)) => on.iter().for_each(|&(k, m)| by_arm(k, m, &mut out)),
                    _ => by_arm(j, 1.0, &mut out),
                }
                out
            })
            .collect();
        let need_of = |fr: &[Friction]| -> Vec<f64> {
            self.balances
                .iter()
                .zip(&geom.balance_joints)
                .map(|(b, &joint)| fr.iter().filter(|x| self.bears(x, b.reaction)).map(|x| along_joint(joint, x.force, x.moment)).sum())
                .collect()
        };
        let unit_needs: Vec<Vec<f64>> = unit.iter().map(|fr| need_of(fr)).collect();
        let part_needs: Vec<Vec<f64>> = on_part.iter().map(|fr| need_of(fr)).collect();
        // Each part's friction, or each wheel's, were all the site's on it.
        let one_coordinate = |j: usize| -> Option<usize> {
            let mut on = (0..self.coords.len()).filter(|&c| (0..acts.len()).any(|k| sites[k].stage == sites[j].stage && sites[k].weights[c] != 0.0));
            on.next().filter(|_| on.next().is_none())
        };
        let (mut pulls, mut pulled, mut parts_unit) = (Vec::new(), Vec::new(), Vec::new());
        for (j, a) in acts.iter().enumerate() {
            let (pull, unit): (Vec<Vec<(usize, f64)>>, Vec<Vec<Friction>>) = match (&wheels[j], one_coordinate(j)) {
                _ if a.partner.is_some() => Default::default(),
                (None, _) if a.parts.len() > 1 => (own_pulls(j), (0..a.parts.len()).map(|i| part_friction(j, i, 1.0).into_iter().collect()).collect()),
                (Some(Some(on)), Some(c)) if on.len() > 1 => on
                    .iter()
                    .map(|&(k, _)| {
                        let (mine, its) = (sites[j].weights[c], sites[k].weights[c]);
                        (reads[k].0.iter().map(|&(l, x)| (l, (x * its).abs())).collect(), on_wheel(k, mine / its))
                    })
                    .unzip(),
                _ => Default::default(),
            };
            pulled.push(match (&wheels[j], one_coordinate(j)) {
                (Some(Some(on)), Some(c)) => on.iter().map(|&(k, _)| passes(j, k) * sites[k].weights[c].abs()).sum(),
                _ => pulls_of(&pull, tensions).iter().sum(),
            });
            pulls.push(pull);
            parts_unit.push(unit);
        }
        let parts_needs: Vec<Vec<Vec<f64>>> = parts_unit.iter().map(|ps| ps.iter().map(|fr| need_of(fr)).collect()).collect();
        let mut dirs: Vec<Vec<f64>> = reads
            .iter()
            .zip(acts)
            .zip(&part_needs)
            .map(|(((_, b, _, _), act), dn)| {
                let partner = act.partner.and_then(|((c, e), _)| self.couplings[c].ends[e].input.as_ref());
                let skip = partner.and_then(|i| self.balances.iter().position(|b| self.reactions[b.reaction].path == i.joint));
                let big = dn.iter().fold(0.0f64, |m, x| m.max(x.abs()));
                let pair_dir = |i: usize, d: f64| if Some(i) == skip || d.abs() <= 1e-12 * big { 0.0 } else { d };
                match b {
                    Some(b) if act.partner.is_some() || act.arm.is_some() => (0..eqs.len()).map(|i| if i == *b { 1.0 } else { pair_dir(i, dn[i]) }).collect(),
                    Some(b) => (0..eqs.len()).map(|i| f64::from(u8::from(i == *b))).collect(),
                    None => dn.iter().enumerate().map(|(i, &d)| pair_dir(i, d)).collect(),
                }
            })
            .collect();
        // What a loss charged at the lines' wheels moves, they move.
        let at_the_wheels: Vec<Option<Vec<f64>>> =
            wheels.iter().map(|w| w.as_ref()?.as_ref().map(|on| (0..eqs.len()).map(|b| on.iter().map(|&(k, m)| m * dirs[k][b]).sum()).collect())).collect();
        dirs.iter_mut().zip(at_the_wheels).filter_map(|(d, by)| Some((d, by?))).for_each(|(d, by)| *d = by);
        FrictionUnits { unit, unit_needs, pulls, pulled, parts_unit, parts_needs, dirs, stage_of, wheels, tensions: tensions.to_vec(), gross, off_wheels, with_arm }
    }

    /// The turning part this wheel turns past.
    fn arm_past(&self, a: &Acts) -> Option<&Input> {
        a.arm.and_then(|((c, e), i)| self.couplings[c].ends[e].chain().nth(i))
    }

    /// What wheel `k`'s lines pass, as a moment on it, to lose the power of site `j` from: what the tighter side of them pulls,
    /// and where `j` carries the wheel along them, what both pull it by and what the wheel gives them.
    fn passed(acts: &[Acts], reads: &[SiteRead], j: usize, k: usize, tension: impl Fn(usize) -> f64, gives: f64) -> f64 {
        let (up, down) = reads[k].0.iter().map(|&(l, c)| c * tension(l)).fold((0.0, 0.0), |(up, down), t: f64| (up + t.max(0.0), down + (-t).max(0.0)));
        let rides = acts[j].parts.iter().any(|p| p.2.is_some() && p.0.iter().any(|x| acts[k].all.contains(x)));
        if rides { up + down + gives } else { up.max(down) }
    }

    /// The sites whose losses the wheels they are given to cannot take: a wheel loses no more, its own power's loss and all it
    /// is given, than its share of what its lines pass (`passed`, with the losses in them), or its own alone.
    fn not_held(x: &[f64], passed: &dyn Fn(usize, usize) -> f64, sites: &[Site], units: &FrictionUnits) -> Vec<usize> {
        let given = |j: usize| units.wheels[j].iter().flatten().flatten().copied();
        let own: Vec<f64> = x.iter().zip(&units.wheels).map(|(x, w)| if w.is_none() { x.abs() } else { 0.0 }).collect();
        let mut asked = own.clone();
        for (j, x) in x.iter().enumerate() {
            given(j).for_each(|(k, m)| asked[k] += (x * m).abs());
        }
        let over = |j: usize, k: usize| asked[k] > own[k].max((1.0 - sites[k].eff) * passed(j, k)) * (1.0 + 1e-6) + 1e-9 * units.gross[k];
        let held = |j: usize| match &units.wheels[j] {
            None => !units.off_wheels[j],
            Some(None) => false,
            Some(Some(on)) => !on.iter().any(|&(k, m)| x[j] * m != 0.0 && over(j, k)),
        };
        (0..sites.len()).filter(|&j| x[j] != 0.0 && !held(j)).collect()
    }

    /// Why the tensions and reactions of a coupling's train are not known: no wheel of it is found to take its loss.
    fn no_wheel_takes(&self, c: usize) -> String {
        let c = &self.couplings[c];
        if c.ends.iter().any(|e| e.carriers.iter().any(|i| i.turn)) {
            return format!(
                "a turning part carries {}, and its loss is charged on a part it is tied to, not on a wheel's bearing, where it is lost, so what its lines \
                 and its train's joints carry is not known: its drives' efforts are. For a tension, give it an efficiency of 1 and raise the load it moves \
                 by 1/E where the load is moved, or by E where the load drives",
                c.name
            );
        }
        format!(
            "what {} loses is lost where its lines turn a wheel, and none of them passes what is charged here (its lines are tied to what moves, or \
             carry too little on wheels that turn, as they do where a part and the wheels' own carrier move all but together), so where it is lost, \
             whose friction the reactions and tensions of its train carry, is not known: its drives' efforts are",
            c.name
        )
    }

    /// Couplings tightened together whose loss is not found: where a slide carries some of their wheels past others.
    pub(super) fn not_split(&self, discovery: &LossDiscovery, units: &FrictionUnits, settled: &SettledLosses, eqs: &[Balance], rounding: &[f64]) -> Vec<(usize, String)> {
        let (sites, reads, acts) = (&discovery.sites, &discovery.reads, &discovery.acts);
        let mut out = Vec::new();
        // No surer than the tensions it is a sum of: a belt that passes nothing reads their rounding.
        let least_of = |j: usize| 1e-9 * units.gross[j] + reads[j].0.iter().map(|&(l, c)| c.abs() * rounding[l]).sum::<f64>();
        let mut refuse = |j: usize, slide: &str| {
            let mut cs: Vec<usize> = acts[j].all.iter().map(|x| x.0).collect();
            cs.dedup();
            let why = format!(
                "{} tighten together as one belt, and {slide} slides and carries only some of the parts it passes (as a CoreXY's gantry does), so \
                 what it loses at each is not found. For an answer, {LOSS_AS_LOAD}. For each belt its \
                 drive's own wheel is the simplest, where it turns: a CoreXY's gives power to its gantry or takes it, as well as its head",
                cs.iter().map(|&c| self.couplings[c].name.as_str()).collect::<Vec<_>>().join(", ")
            );
            out.extend(cs.into_iter().filter(|c| !out.iter().any(|(k, _): &(usize, String)| k == c)).map(|c| (c, why.clone())).collect::<Vec<_>>());
        };
        for j in (0..sites.len()).filter(|&j| !reads[j].3 && sites[j].eff != 1.0) {
            // A slide with no drive of its own that carries some of its wheels past two parts that pull on it (a gantry, its head
            // and a drive), and that another belt holds too (a CoreXY's), or that moves apart from them (an H-bot's): what each
            // belt pulls on it rests on which wheels lose what the power entering at a part they are tied to does.
            let here = || (0..sites.len()).filter(|&k| reads[k].2 == reads[j].2);
            let pull = |but: usize| here().filter(|&k| k != but && sites[k].held.abs() > least_of(k)).count() > 1;
            let another = |b: usize| eqs[b].row.iter().zip(&units.stage_of).any(|(&coef, &g)| coef != 0.0 && g != reads[j].2);
            if let Some(b) = reads[j].1.filter(|_| !acts[j].joint.0 && acts[j].parts.iter().any(|p| p.2.is_some())) {
                let ways = (0..self.coords.len()).filter(|&c| here().any(|k| sites[k].weights[c] != 0.0)).count();
                let given = here().any(|k| settled.x[k].abs() > least_of(k) && (sites[j].rate != 0.0 || units.wheels[k].is_some()));
                if (ways > 1 || another(b)) && given && pull(j) {
                    refuse(j, &acts[j].by);
                    continue;
                }
            }
            // So does one that stands, with no motion of its own.
            let stands = |b: usize| eqs[b].row.iter().zip(&units.stage_of).any(|(&coef, &g)| coef != 0.0 && g == reads[j].2) && !reads.iter().any(|r| r.1 == Some(b));
            if units.wheels[j].is_some()
                && settled.x[j].abs() > least_of(j)
                && pull(usize::MAX)
                && let Some(b) = (0..eqs.len()).find(|&b| stands(b) && another(b))
            {
                refuse(j, &eqs[b].joint);
            }
        }
        out
    }

    /// Compute tension slopes, refuse components with spill or overflowing slopes, and settle losses + lift choices.
    pub(super) fn solve_losses_fixed_point(
        &self,
        basis: &Blocks,
        read: &[CoupleLine],
        eqs: &[Balance],
        name: &dyn Fn(usize) -> String,
        components_of_coupling: &[Vec<usize>],
        refused_component: &mut [Option<String>],
        joint_errors: &mut Vec<(usize, String)>,
        sites: &mut [Site],
        reads: &[SiteRead],
        acts: &[Acts],
        written: Vec<Option<Input>>,
        units_info: &FrictionUnits,
        f: &mut [f64],
        scale: &mut [f64],
        nominal_only: bool,
    ) -> Result<SettledLosses, String> {
        let units: Vec<Vec<f64>> = (0..self.balances.len()).map(|b| (0..self.balances.len()).map(|c| f64::from(u8::from(b == c))).collect()).collect();
        let mut slopes = crate::couple::tension_slopes_blocks(basis, read, &units);
        let clear_refused_slopes = |slopes: &mut Slopes, refused: &[Option<String>]| {
            let is_refused = |l: usize| refused[basis.component_of_line(l)].is_some();
            for s in slopes.least.iter_mut() {
                for l in 0..s.len() {
                    if is_refused(l) {
                        s[l] = 0.0;
                    }
                }
            }
            for lift in slopes.lifts.iter_mut() {
                if lift.lines.iter().any(|&(l, _)| is_refused(l)) {
                    for (v, per) in lift.candidates.iter_mut() {
                        *v = 0.0;
                        per.iter_mut().for_each(|x| *x = 0.0);
                    }
                }
            }
        };
        for b in 0..basis.components() {
            if !basis.components[b].basis.has_spill()
                || refused_component[b].is_some()
                || !reads.iter().any(|(coef, ..)| coef.iter().any(|&(l, _)| basis.component_of_line(l) == b))
            {
                continue;
            }
            let why = "a tension its balances leave free reaches another's lines through a share under a millionth, which the slopes a loss is \
                       found from leave out, so no coupling's loss is found there"
                .to_string();
            refused_component[b] = Some(why.clone());
            attach_component_error(components_of_coupling, b, &why, joint_errors);
        }
        clear_refused_slopes(&mut slopes, refused_component);
        if !sites.is_empty() {
            while let Some(l) = slopes.lost() {
                let b = basis.component_of_line(l);
                if refused_component[b].is_some() {
                    break;
                }
                let why = format!(
                    "the tension of {} per unit of its balances' needs is not a finite number (they read it through a coefficient too small to divide by), so \
                     no coupling's loss is found from it",
                    name(l)
                );
                refused_component[b] = Some(why.clone());
                attach_component_error(components_of_coupling, b, &why, joint_errors);
                clear_refused_slopes(&mut slopes, refused_component);
            }
        }
        let refused_line = |l: usize| refused_component[basis.component_of_line(l)].is_some();
        let unit_moves: Vec<Moved> =
            if nominal_only { Vec::new() } else { units.iter().map(|u| without_refused(crate::couple::tension_move_blocks(basis, read, u), refused_line)).collect() };
        let fed_here = |j: usize| reaching(reads, j);
        let (mut slip, mut lins) = (Vec::new(), Vec::new());
        if !nominal_only {
            for (j, (spread, lin)) in linear(reads, written, &unit_moves, read).into_iter().enumerate() {
                let by = |k: usize, s: &[f64]| units_info.dirs[k].iter().zip(s).fold(0.0, |m, (d, s)| add_up(m, super::times_up(2.0, super::times_up(d.abs(), *s))));
                slip.push(spread.iter().map(|s| fed_here(j).map(|k| (k, by(k, s))).filter(|x| x.1 != 0.0).collect::<Vec<_>>()).collect::<Vec<_>>());
                lins.push(lin);
            }
        }
        let gains_at = |j: usize, slopes: &[Vec<f64>]| -> Vec<(usize, f64)> {
            let coef = &reads[j].0;
            let per_need: Vec<f64> = slopes.iter().map(|s| coef.iter().map(|&(l, c)| c * s[l]).sum()).collect();
            let gain = |k: usize| {
                let (on, by) = (units_info.landing(k, j), -per_need.iter().zip(&units_info.dirs[k]).map(|(y, d)| y * d).sum::<f64>());
                // Two of a size that cancel leave their rounding.
                if (on + by).abs() <= 1e-12 * on.abs().max(by.abs()) { 0.0 } else { on + by }
            };
            fed_here(j).map(|k| (k, gain(k))).filter(|x| x.1 != 0.0).collect()
        };
        let along: Vec<Vec<(f64, f64)>> = reads
            .iter()
            .map(|(coef, ..)| {
                slopes
                    .lifts
                    .iter()
                    .map(|l| {
                        let terms = l.lines.iter().map(|&(ln, k)| k * coef.iter().filter(|x| x.0 == ln).map(|x| x.1).sum::<f64>());
                        terms.fold((0.0, 0.0), |(a, size), t| (a + t, size + t.abs()))
                    })
                    .collect()
            })
            .collect();
        let lossless_held: Vec<f64> = sites.iter().map(|s| s.held).collect();
        let held_at = |j: usize, taken: &[usize]| -> (f64, f64) {
            slopes.lifts.iter().zip(taken).zip(&along[j]).fold((lossless_held[j], 0.0), |(h, r), ((l, &c), &(a, size))| {
                let by = l.candidates[c].0 - l.candidates[l.active].0;
                if c == l.active || a == 0.0 { (h, r) } else { (h + by * a, r + f64::EPSILON * (l.lines.len() + 2) as f64 * (by.abs() * size + (by * a).abs())) }
            })
        };
        let way_of = |j: usize, x: &[f64]| -> Vec<f64> { (0..eqs.len()).map(|b| -fed_here(j).map(|k| x[k] * units_info.dirs[k][b]).sum::<f64>()).collect() };
        let n = sites.len();
        let mut taken: Vec<Vec<usize>> = vec![slopes.lifts.iter().map(|l| l.active).collect(); n];
        let mut tried: Vec<Vec<Vec<usize>>> = Vec::new();
        let (mut unplaced, mut lossy) = (Vec::new(), None);
        let (x, start, ways) = loop {
            for (j, s) in sites.iter_mut().enumerate() {
                s.gain = gains_at(j, &slopes.with(&taken[j]));
            }
            let start: Vec<(f64, f64)> = (0..n).map(|j| held_at(j, &taken[j])).collect();
            let (x, total) = losses(sites, &start.iter().map(|h| h.0).collect::<Vec<_>>())?;
            let ways: Vec<Vec<f64>> = (0..n).map(|j| way_of(j, &x)).collect();
            let next: Vec<Vec<usize>> = (0..n)
                .map(|j| slopes.lifts.iter().map(|l| (0..l.candidates.len()).fold(0, |m, c| if lift_at(l, c, &ways[j]).0 > lift_at(l, m, &ways[j]).0 { c } else { m })).collect())
                .collect();
            if next == taken {
                for ((s, x), total) in sites.iter_mut().zip(&x).zip(total) {
                    s.total = total;
                    for (k, w) in s.weights.iter().enumerate() {
                        f[k] -= x * w;
                        scale[k] += (x * w).abs();
                    }
                }
                for (s, h) in sites.iter_mut().zip(&start) {
                    s.held_roundoff = add_up(s.held_roundoff, h.1);
                }
                // Each line with the losses site `j` reads in it.
                let lines = |j: usize| -> Vec<f64> {
                    let mut t = units_info.tensions.clone();
                    for (lift, &c) in slopes.lifts.iter().zip(&taken[j]).filter(|(lift, c)| **c != lift.active) {
                        lift.lines.iter().for_each(|&(l, on)| t[l] += on * (lift.candidates[c].0 - lift.candidates[lift.active].0));
                    }
                    for (s, w) in slopes.with(&taken[j]).iter().zip(&ways[j]).filter(|x| *x.1 != 0.0) {
                        t.iter_mut().zip(s).for_each(|(t, s)| *t += s * w);
                    }
                    t
                };
                let shared = |j: usize| units_info.wheels[j].as_ref().is_some_and(|w| w.is_some());
                let with: Vec<Vec<f64>> = (0..n).map(|j| if shared(j) { lines(j) } else { Vec::new() }).collect();
                let gives: Vec<f64> = sites.iter().map(|s| if enters(s.total, s.rate) { s.total.abs() / s.eff } else { 0.0 }).collect();
                let not_held = Self::not_held(&x, &|j, k| Self::passed(acts, reads, j, k, |l| with[j][l], gives[k]), sites, units_info);
                for &j in &not_held {
                    let of = |l: usize| self.couplings.iter().rposition(|c| c.first <= l);
                    unplaced.extend(reads[j].0.iter().filter_map(|x| of(x.0)).map(|c| (c, self.no_wheel_takes(c))));
                }
                if not_held.iter().any(|&j| units_info.wheels[j].as_ref().is_some_and(|w| w.as_ref().is_some_and(|w| w.len() > 1))) {
                    lossy = Some(Lossy { lines: with, gives });
                }
                break (x, start.into_iter().map(|h| h.0).collect::<Vec<_>>(), ways);
            }
            tried.push(std::mem::replace(&mut taken, next));
            if tried.contains(&taken) {
                return Err("the couplings' losses do not settle: which span takes a belt's pretension rests on the losses, and neither gives losses \
                            that leave it so"
                    .into());
            }
        };
        // How far a site's own gain moves, each way, as each free set's lift switches to another of its lines.
        let own_moves: Vec<Vec<(f64, f64)>> = (0..n)
            .map(|j| {
                let per = |lift: &Lift, c: usize| lift.candidates[c].1.iter().zip(&units_info.dirs[j]).map(|(s, d)| s * d).sum::<f64>();
                let each = slopes.lifts.iter().zip(&taken[j]).zip(&along[j]).map(|((lift, &t), &(a, _))| {
                    (0..lift.candidates.len()).map(|c| -a * (per(lift, c) - per(lift, t))).fold((0.0f64, 0.0f64), |(lo, hi), by| (lo.min(by), hi.max(by)))
                });
                each.collect()
            })
            .collect();
        Ok(SettledLosses { own_moves, x, start, ways, taken, slopes, unit_moves, slip, lins, unplaced, lossy })
    }
}
