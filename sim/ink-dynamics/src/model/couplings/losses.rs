use super::bounds::{enters, linear, losses, stage_worst, without_refused};
use super::validate::CouplingGeom;
use super::{Acts, Friction, Linear, PartActs, Site, along_joint, attach_component_error, joint_of, rate_of, unit_of};
use crate::couple::{Balance, Blocks, Lift, Line as CoupleLine, Moved, Slopes};
use crate::model::{Input, Model, Num, ROUNDING, V3, mul, rot, tr, vee};
use ink_core::eval::Ctx;
use ink_core::interval::add_up;
use ink_core::v3::{add, cross, dot, norm, scale, sub};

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

pub(super) struct LossDiscovery {
    pub(super) sites: Vec<Site>,
    pub(super) reads: Vec<(Vec<(usize, f64)>, Option<usize>, usize, bool)>,
    pub(super) acts: Vec<Acts>,
    pub(super) written: Vec<Option<Input>>,
    pub(super) lossless: Vec<usize>,
    pub(super) groups: Vec<((bool, usize), Vec<usize>)>,
}

pub(super) struct FrictionUnits {
    pub(super) unit: Vec<Vec<Friction>>,
    pub(super) unit_needs: Vec<Vec<f64>>,
    pub(super) split: Vec<bool>,
    pub(super) parts_unit: Vec<Vec<Option<Friction>>>,
    pub(super) parts_needs: Vec<Vec<Vec<f64>>>,
    pub(super) dirs: Vec<Vec<f64>>,
    pub(super) feeds: Vec<Option<bool>>,
    pub(super) stage_of: Vec<usize>,
}

pub(super) struct SettledLosses {
    pub(super) x: Vec<f64>,
    pub(super) start: Vec<f64>,
    pub(super) ways: Vec<Vec<f64>>,
    pub(super) taken: Vec<Vec<usize>>,
    pub(super) slopes: Slopes,
    pub(super) unit_moves: Vec<Moved>,
    pub(super) slip: Vec<Vec<Vec<(usize, f64)>>>,
    pub(super) lins: Vec<Option<std::sync::Arc<Linear>>>,
    pub(super) fed: Vec<usize>,
}

pub(super) fn pulls_of(acts: &[Acts], tensions: &[f64], j: usize) -> Vec<f64> {
    acts[j].parts.iter().map(|(_, coef, _)| coef.iter().map(|&(l, c)| c * tensions[l]).sum::<f64>().abs()).collect()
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
    /// Discover per-stage loss sites, idle couplings, and lossless couplings from the lossless tension solve.
    pub(super) fn discover_loss_sites(
        &self,
        ctx: &Ctx,
        geom: &CouplingGeom,
        owner: &[usize],
        tensions: &[f64],
        modes: &[Option<usize>],
        idle: &mut Vec<(usize, Vec<(usize, f64)>, f64)>,
    ) -> Result<LossDiscovery, (String, Vec<usize>, Vec<Site>)> {
        let mut sites: Vec<Site> = Vec::new();
        let mut reads: Vec<(Vec<(usize, f64)>, Option<usize>, usize, bool)> = Vec::new();
        let mut acts: Vec<Acts> = Vec::new();
        let mut written: Vec<Option<Input>> = Vec::new();
        let mut site = |inp: &Input, coef: Vec<(usize, f64)>, eff: f64, worst: f64, stage: usize, solo: bool, act: Acts, own: bool| {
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
            sites.push(Site { held, held_roundoff, rate: rate_of(inp, ctx), eff, worst, weights, gain: Vec::new(), total: held, shared: false, unfed: 0.0, stage, lin: None });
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
        let mut lossless = Vec::new();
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
                let moves = |inp: &Input| rate_of(inp, ctx) != 0.0 || inp.along.iter().any(|(_, d)| d.at(ctx) != 0.0);
                let apart = [0, 1].map(|e| c.ends[e].chain().filter(|inp| Some(inp.joint.as_str()) != own(e) && moves(inp) && !shared(e, inp)).collect::<Vec<_>>());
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
                    if rate_of(inp, ctx) != 0.0 {
                        passes |= held != 0.0;
                        turns_on.push(coef.clone());
                    }
                    if let Some((e, b)) = eff {
                        let (eff, worst) = if end == 0 { (e, stage_worst(e, true)) } else { (b, stage_worst(b, false)) };
                        let act = Acts {
                            joint: (turn, a, o),
                            parts: vec![(vec![(*ci, end)], coef.clone(), None)],
                            all: vec![(*ci, 0), (*ci, 1)],
                            partner: Some(((*ci, 1 - end), moved_by(1 - end).map(|i| joint_of(i, ctx)))),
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
            let mut parts: Vec<(&Input, f64, Vec<(usize, f64)>, Vec<PartActs>)> = Vec::new();
            for (inp, ends) in moving(&cs) {
                let (turn, a, o) = joint_of(inp, ctx);
                let paths: Vec<&str> = ends.iter().map(|&(c, e)| self.couplings[c].ends[e].path.as_str()).collect();
                if all.iter().all(|&(c, e)| paths.contains(&self.couplings[c].ends[e].path.as_str())) {
                    continue;
                }
                let mut each: Vec<PartActs> = Vec::new();
                for &(c, e) in &ends {
                    let end = &self.couplings[c].ends[e];
                    let coef: Vec<(usize, f64)> = group.iter().filter(|&&l| owner[l] == c).map(|&l| (l, if e == 0 { -1.0 } else { 1.0 } * geom.along(l, o, a, turn))).collect();
                    let axle = (end.input.as_ref().is_none_or(|i| i.joint != inp.joint)).then(|| match &end.input {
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
                parts.push((inp, coef.iter().map(|&(l, c)| c * tensions[l]).sum(), coef, each));
            }
            let given = parts.iter().any(|p| enters(p.1, rate_of(p.0, ctx)));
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
                for (inp, _, coef, parts) in parts {
                    site(inp, coef, e, stage_worst(e, true), stage, false, Acts { joint: joint_of(inp, ctx), parts, all: all.clone(), partner: None }, false);
                }
            } else if given {
                lossless.extend(&cs);
            } else {
                for (_, held, coef, _) in parts.into_iter().filter(|p| rate_of(p.0, ctx) != 0.0) {
                    idle.extend(cs.iter().map(|&c| (c, coef.clone(), held.abs())));
                }
            }
        }
        Ok(LossDiscovery { sites, reads, acts, written, lossless, groups })
    }

    /// Build per-site unit friction wrenches, balance directions, split-part units, and feed flags.
    pub(super) fn build_friction_units(&self, ctx: &Ctx, geom: &CouplingGeom, eqs: &[Balance], tensions: &[f64], discovery: &LossDiscovery) -> FrictionUnits {
        let vals = |n: &[Num]| -> Vec<f64> { n.iter().map(|e| e.at(ctx)).collect() };
        let acts = &discovery.acts;
        let sites = &discovery.sites;
        let reads = &discovery.reads;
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
            Some(Friction { on: on.clone(), all: a.all.clone(), force, moment, paired: false })
        };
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
                    if let Some(k) = k.filter(|&k| rel(k).abs() > 1e-12) {
                        let m = sites[j].weights[k] / rel(k);
                        let moment = u.map(|v| m * v);
                        return vec![
                            Friction { on: vec![(c, 1)], all: a.all.clone(), force: [0.0; 3], moment, paired: true },
                            Friction { on: vec![(c, 0)], all: a.all.clone(), force: [0.0; 3], moment: moment.map(|v| -v), paired: true },
                        ];
                    }
                }
            }
            let level = a.partner.map(|((c, _), _)| geom.lines[self.couplings[c].first].0);
            if let Some((q, other)) = a.partner
                && let Some((force, moment)) = pair((turn, axis, o), other, level)
            {
                return vec![
                    Friction { on: a.parts[0].0.clone(), all: a.all.clone(), force: force.map(|v| -v), moment: moment.map(|v| -v), paired: true },
                    Friction { on: vec![q], all: a.all.clone(), force, moment, paired: true },
                ];
            }
            // Unpaired: shared by the size of each part's pull.
            let pulls = pulls_of(acts, tensions, j);
            let all: f64 = pulls.iter().sum();
            pulls.iter().enumerate().filter_map(|(i, pull)| part_friction(j, i, if all > 0.0 { pull / all } else { 1.0 / a.parts.len() as f64 })).collect()
        };
        let unit: Vec<Vec<Friction>> = (0..acts.len()).map(unit_wrenches).collect();
        let need_of = |fr: &[Friction]| -> Vec<f64> {
            self.balances
                .iter()
                .zip(&geom.balance_joints)
                .map(|(b, &joint)| fr.iter().filter(|x| self.bears(x, b.reaction)).map(|x| along_joint(joint, x.force, x.moment)).sum())
                .collect()
        };
        let unit_needs: Vec<Vec<f64>> = unit.iter().map(|fr| need_of(fr)).collect();
        let split: Vec<bool> = acts.iter().map(|a| a.partner.is_none() && a.parts.len() > 1).collect();
        let parts_unit: Vec<Vec<Option<Friction>>> =
            (0..acts.len()).map(|j| if split[j] { (0..acts[j].parts.len()).map(|i| part_friction(j, i, 1.0)).collect() } else { Vec::new() }).collect();
        let parts_needs: Vec<Vec<Vec<f64>>> = parts_unit.iter().map(|ps| ps.iter().map(|fr| need_of(fr.as_slice())).collect()).collect();
        let dirs: Vec<Vec<f64>> = reads
            .iter()
            .zip(acts)
            .zip(&unit_needs)
            .map(|(((_, b, _, _), act), dn)| {
                let partner = act.partner.and_then(|((c, e), _)| self.couplings[c].ends[e].input.as_ref());
                let skip = partner.and_then(|i| self.balances.iter().position(|b| self.reactions[b.reaction].path == i.joint));
                let big = dn.iter().fold(0.0f64, |m, x| m.max(x.abs()));
                let pair_dir = |i: usize, d: f64| if Some(i) == skip || d.abs() <= 1e-12 * big { 0.0 } else { d };
                match b {
                    Some(b) if act.partner.is_some() => (0..eqs.len()).map(|i| if i == *b { 1.0 } else { pair_dir(i, dn[i]) }).collect(),
                    Some(b) => (0..eqs.len()).map(|i| f64::from(u8::from(i == *b))).collect(),
                    None => dn.iter().enumerate().map(|(i, &d)| pair_dir(i, d)).collect(),
                }
            })
            .collect();
        let mut stage_of = vec![0; geom.lines.len()];
        for (g, (_, ls)) in discovery.groups.iter().enumerate() {
            for &l in ls {
                stage_of[l] = g;
            }
        }
        let reads_other_stage = |b: usize, g: usize| eqs[b].row.iter().zip(&stage_of).any(|(&coef, &stage)| stage != g && coef != 0.0);
        let feeds: Vec<Option<bool>> = reads
            .iter()
            .zip(&dirs)
            .map(|((_, _, g, solo), dir)| {
                let moved: Vec<usize> = (0..dir.len()).filter(|&i| dir[i] != 0.0).collect();
                (!moved.is_empty()).then(|| *solo || !moved.iter().any(|&b| reads_other_stage(b, *g)))
            })
            .collect();
        FrictionUnits { unit, unit_needs, split, parts_unit, parts_needs, dirs, feeds, stage_of }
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
        reads: &[(Vec<(usize, f64)>, Option<usize>, usize, bool)],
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
        let fed: Vec<usize> = (0..sites.len()).filter(|&k| units_info.feeds[k] == Some(true)).collect();
        let fed_here = |j: usize| {
            let fed = &fed;
            fed.iter().copied().filter(move |&k| !(reads[k].2 == reads[j].2 && k != j))
        };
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
            fed_here(j).map(|k| (k, -per_need.iter().zip(&units_info.dirs[k]).map(|(y, d)| y * d).sum::<f64>())).filter(|x| x.1 != 0.0).collect()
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
                for (((s, x), total), fed_flag) in sites.iter_mut().zip(&x).zip(total).zip(&units_info.feeds) {
                    s.total = total;
                    s.shared = *fed_flag == Some(false);
                    s.unfed = if s.shared { *x } else { 0.0 };
                    for (k, w) in s.weights.iter().enumerate() {
                        f[k] -= x * w;
                        scale[k] += (x * w).abs();
                    }
                }
                for (s, h) in sites.iter_mut().zip(&start) {
                    s.held_roundoff = add_up(s.held_roundoff, h.1);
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
        Ok(SettledLosses { x, start, ways, taken, slopes, unit_moves, slip, lins, fed })
    }
}
