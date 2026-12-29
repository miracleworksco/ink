use super::bounds::{shared_couplings, times, times_up};
use super::validate::CouplingGeom;
use super::{Friction, Reach, Site, along_joint, attach_component_error, push_joint_error, read_wrench};
use crate::couple::{Balance, Blocks, Closure, Line as CoupleLine, MovePlan, Moved};
use crate::model::inverse::size_of;
use crate::model::{InBearing, Model, ROUNDING, V3, Wrench, moves::Push};
use ink_core::eval::Ctx;
use ink_core::interval::add_up;
use ink_core::v3::cross;

/// Most times a train's losses are shared among its wheels before one given more than it can take is refused.
const SHARINGS: usize = 16;

/// Snapshot of pre-couple mutable outputs for atomic rollback when every line-bearing component is refused.
struct CoupleSnapshot {
    f: Vec<f64>,
    scale: Vec<f64>,
    rounded: Vec<f64>,
    mass_f: Vec<f64>,
    reactions: Vec<Wrench>,
    changes_len: usize,
    changes_inner: Vec<usize>,
    joint_errors: Vec<(usize, String)>,
}

impl CoupleSnapshot {
    fn capture(f: &[f64], scale: &[f64], rounded: &[f64], mass_f: &[f64], reactions: &[Wrench], changes: &[Vec<Push>], joint_errors: &[(usize, String)]) -> Self {
        Self {
            f: f.to_vec(),
            scale: scale.to_vec(),
            rounded: rounded.to_vec(),
            mass_f: mass_f.to_vec(),
            reactions: reactions.to_vec(),
            changes_len: changes.len(),
            changes_inner: changes.iter().map(Vec::len).collect(),
            joint_errors: joint_errors.to_vec(),
        }
    }

    fn restore_nominal(&self, f: &mut [f64], reactions: &mut [Wrench]) {
        f.copy_from_slice(&self.f);
        for (dst, src) in reactions.iter_mut().zip(&self.reactions) {
            *dst = src.clone();
        }
    }

    fn restore_core(&self, f: &mut [f64], scale: &mut [f64], rounded: &mut [f64], mass_f: &mut [f64], reactions: &mut [Wrench], changes: &mut Vec<Vec<Push>>) {
        self.restore_nominal(f, reactions);
        scale.copy_from_slice(&self.scale);
        rounded.copy_from_slice(&self.rounded);
        mass_f.copy_from_slice(&self.mass_f);
        changes.truncate(self.changes_len);
        for (ch, &len) in changes.iter_mut().zip(&self.changes_inner) {
            ch.truncate(len);
        }
    }
}

/// Whether no line-bearing component stayed healthy and at least one refusal exists.
fn all_components_refused(basis: &Blocks, refused: &[Option<String>]) -> bool {
    let any_healthy_with_lines = (0..basis.components()).any(|b| !basis.components[b].lines.is_empty() && refused[b].is_none());
    basis.components() > 0 && !any_healthy_with_lines && refused.iter().any(Option::is_some)
}

fn raw_noise(eqs: &[Balance], n_lines: usize) -> Vec<f64> {
    (0..n_lines).map(|l| eqs.iter().filter(|q| q.row[l] != 0.0).map(|q| q.noise / q.row[l].abs()).sum()).collect()
}

fn solve_noise(basis: &Blocks, eqs: &[Balance], read: &[CoupleLine]) -> Vec<f64> {
    let through = basis.noise(eqs);
    raw_noise(eqs, read.len()).into_iter().zip(through).zip(read).map(|((each, through), l)| if l.link { through } else { each.max(through) }).collect()
}

impl Model {
    pub(in crate::model) fn couple(
        &self,
        ctx: &Ctx,
        reactions: &mut [Wrench],
        f: &mut [f64],
        scale: &mut [f64],
        rounded: &mut [f64],
        mass_f: &mut [f64],
        frictions: &mut Vec<Friction>,
        tension_noise: &mut Vec<f64>,
        tension_scale: &mut Vec<f64>,
        changes: &mut Vec<Vec<Push>>,
        line_wrenches: &mut Vec<(V3, V3)>,
        mass_t: &mut Vec<f64>,
        reach: &mut Vec<Reach>,
        rounding_reach: &mut Reach,
        fixed: &mut Vec<bool>,
        tension_modes: &mut Vec<Option<usize>>,
        idle: &mut Vec<(usize, Vec<(usize, f64)>, f64)>,
        pushed: &mut Vec<usize>,
        joint_errors: &mut Vec<(usize, String)>,
        coupling_refusals: &mut Vec<Option<String>>,
        shared: &mut Vec<bool>,
        dead_point: &mut Option<String>,
        closure: &mut Closure,
        invalid_motion: &mut Option<String>,
        unplaced: &mut Vec<(usize, String)>,
        unsplit: &mut Vec<(usize, String)>,
        nominal_only: bool,
        creep: &[f64],
        in_bearing: &[InBearing],
    ) -> (Vec<f64>, Option<String>, Vec<usize>, Vec<Site>) {
        if self.couplings.is_empty() {
            return (Vec::new(), None, Vec::new(), Vec::new());
        }
        let snap = CoupleSnapshot::capture(f, scale, rounded, mass_f, reactions, changes, joint_errors);
        let geom = CouplingGeom::eval(self, ctx, reactions);
        let name = |l: usize| {
            let c = self.couplings.iter().rfind(|c| c.first <= l).unwrap();
            format!("line {} of {}", l - c.first + 1, c.name)
        };
        let (eqs, read, mut why, dead_seen) = self.validate_and_build_balances(ctx, &geom, reactions, joint_errors);
        *invalid_motion = why.clone();
        // A partial model drops the moving bodies of a coordinate set with missing mass. Refuse the
        // balances of that set locally. Other failures, including unweighed fixed loads, still roll back.
        let mut blocked = Vec::new();
        for (bi, b) in self.balances.iter().enumerate() {
            if let Some(refusal) = self.static_refusal(b.reaction) {
                let reason = format!("the balance of {} gives its couplings' tensions, and its reaction is not found: {}", eqs[bi].joint, refusal);
                let re = &self.reactions[b.reaction];
                let moving = self.blocks_reaction(b.reaction);
                let fixed = re.without_mass.iter().any(|label| !moving.contains(&label.as_str()));
                if fixed || moving.is_empty() || !re.unbounded.is_empty() || !re.leaves_out.is_empty() {
                    why = Some(reason);
                    break;
                }
                blocked.push((bi, reason));
            }
        }
        *tension_noise = raw_noise(&eqs, geom.lines.len());
        if let Some(why) = why {
            if dead_point.is_none() {
                *dead_point = dead_seen.or_else(|| self.balances.iter().zip(&eqs).find_map(|(b, eq)| self.dead_at(b, eq, &name)).map(|x| x.1.to_string()));
            }
            tension_noise.clear();
            *joint_errors = snap.joint_errors;
            return (Vec::new(), Some(why), Vec::new(), Vec::new());
        }

        // Partition into independent connected components; a coupling's lines belong together atomically.
        let basis = {
            let line_groups: Vec<Vec<usize>> = self.couplings.iter().map(|c| c.line_range().collect()).collect();
            let line_shares: Vec<Option<f64>> = self.couplings.iter().flat_map(|c| std::iter::repeat_n(c.share.as_ref().map(|w| w.at(ctx)), c.lines.len())).collect();
            Blocks::of_grouped_shared(&eqs, read.len(), &line_groups, &line_shares)
        };
        *closure = basis.closure(&eqs, &read, ctx.t);
        let components_of_coupling: Vec<Vec<usize>> = self
            .couplings
            .iter()
            .map(|c| {
                let mut comps: Vec<usize> = c.line_range().map(|l| basis.component_of_line(l)).collect();
                comps.sort_unstable();
                comps.dedup();
                comps
            })
            .collect();
        let mut component_of_balance = vec![usize::MAX; self.balances.len()];
        for (k, comp) in basis.components.iter().enumerate() {
            for &bi in &comp.balances {
                component_of_balance[bi] = k;
            }
        }
        let owned_by: Vec<Vec<usize>> = self
            .couplings
            .iter()
            .zip(&components_of_coupling)
            .map(|(c, lined)| {
                let mut comps = lined.clone();
                for (bi, b) in self.balances.iter().enumerate() {
                    let k = component_of_balance[bi];
                    if c.side[b.reaction] != 0 && basis.components[k].lines.is_empty() {
                        comps.push(k);
                    }
                }
                comps.sort_unstable();
                comps.dedup();
                comps
            })
            .collect();
        let mut refused_component: Vec<Option<String>> = vec![None; basis.components()];
        let mut shared_component = vec![false; basis.components()];
        for (bi, reason) in blocked {
            let k = component_of_balance[bi];
            let why = refused_component[k].get_or_insert(reason);
            attach_component_error(&owned_by, k, why, joint_errors);
        }
        let undetermined = crate::couple::undetermined_blocks(&basis, &read, &name);
        if let Some((links, why)) = &undetermined {
            for ci in (0..self.couplings.len()).filter(|&ci| links.iter().any(|l| self.couplings[ci].line_range().contains(l))) {
                push_joint_error(joint_errors, ci, why);
            }
            for &l in links {
                let b = basis.component_of_line(l);
                refused_component[b].get_or_insert_with(|| why.clone());
            }
        }
        for (bi, (b, eq)) in self.balances.iter().zip(&eqs).enumerate() {
            if let Some((links, reason)) = self.dead_at(b, eq, &name) {
                let why = reason.to_string();
                dead_point.get_or_insert_with(|| why.clone());
                let mut refused_here: Vec<usize> = links.iter().map(|&l| basis.component_of_line(l)).chain([component_of_balance[bi]]).collect();
                refused_here.sort_unstable();
                refused_here.dedup();
                for &cb in &refused_here {
                    refused_component[cb].get_or_insert_with(|| why.clone());
                    attach_component_error(&components_of_coupling, cb, &why, joint_errors);
                }
            }
        }
        // Rank loss across several balances can escape the individual reach checks.
        if dead_point.is_none() {
            *dead_point = undetermined.map(|(_, why)| why);
        }
        let bt = crate::couple::tensions_blocks(&basis, &eqs, &read, &name);
        for (b, outcome) in bt.outcomes.iter().enumerate() {
            if let Some(why) = &outcome.refused {
                if refused_component[b].is_none() {
                    refused_component[b] = Some(why.clone());
                    shared_component[b] = outcome.shared;
                }
                attach_component_error(&components_of_coupling, b, why, joint_errors);
            }
        }
        if all_components_refused(&basis, &refused_component) {
            *shared = shared_couplings(&refused_component, &shared_component, &owned_by, true);
            let coupling = refused_component.into_iter().find_map(|r| r);
            tension_noise.clear();
            *closure = Default::default();
            coupling_refusals.clear();
            *joint_errors = snap.joint_errors;
            return (Vec::new(), coupling, Vec::new(), Vec::new());
        }

        *tension_noise = solve_noise(&basis, &eqs, &read);
        let (tensions, mut modes) = {
            let (mut t, mut m, mut s) = (bt.x, bt.modes, bt.scale);
            for (ci, c) in self.couplings.iter().enumerate() {
                if components_of_coupling[ci].iter().any(|&b| refused_component[b].is_some()) {
                    for l in c.line_range() {
                        s[l] = f64::INFINITY;
                        m[l] = None;
                        // A missing installation supplies no force to the loss or reaction solve.
                        t[l] = if read[l].t0.is_none() { f64::NAN } else { 0.0 };
                    }
                }
            }
            *tension_scale = s;
            (t, m)
        };

        let owner: Vec<usize> = self.couplings.iter().enumerate().flat_map(|(i, c)| std::iter::repeat_n(i, c.lines.len())).collect();
        let move_plan = (!nominal_only).then(|| MovePlan::of(&basis, &read));
        let (mass_moves, mass_needs, inf_balances) = if nominal_only {
            (Vec::new(), Vec::new(), vec![false; self.balances.len()])
        } else {
            self.propagate_mass_moves(&basis, move_plan.as_ref().unwrap(), &geom, &owner, reactions.len(), changes, line_wrenches, mass_t)
        };
        let lossless_mass_t = mass_t.clone();

        let mut discovery = match self.discover_loss_sites(ctx, &geom, &owner, &tensions, &modes, idle, creep) {
            Ok(d) => d,
            Err((why, lossless, sites)) => return (tensions, Some(why), lossless, sites),
        };
        let written = std::mem::take(&mut discovery.written);
        // What a wheel's lines pass rests on the losses given to it: one given more than it can take passes the rest to
        // others with room, by what each passes with the losses in them.
        let (as_found, mut lossy, mut before, mut left, mut both_sides) = ((discovery.sites.clone(), f.to_vec(), scale.to_vec()), None, None, SHARINGS, false);
        let (units_info, settled) = loop {
            let units_info = self.build_friction_units(ctx, &geom, &eqs, &tensions, &discovery, lossy.as_ref(), both_sides, creep, in_bearing);
            let settled = match self.solve_losses_fixed_point(
                &basis,
                &read,
                &eqs,
                &name,
                &components_of_coupling,
                &mut refused_component,
                joint_errors,
                &mut discovery.sites,
                &discovery.reads,
                &discovery.acts,
                written.clone(),
                &units_info,
                f,
                scale,
                nominal_only,
            ) {
                Ok(s) => Some(s),
                Err(_) if lossy.is_some() || !both_sides => None,
                Err(why) => return (tensions, Some(why), discovery.lossless, discovery.sites),
            };
            left -= 1;
            match settled {
                Some(s) if left == 0 || s.lossy.is_none() => break (units_info, s),
                Some(s) => before = std::mem::replace(&mut lossy, s.lossy),
                // Which span takes a lift can turn on the sharing: where it does by the tighter side's pull, by both sides'.
                None if lossy.is_none() => both_sides = true,
                // Shared again so they do not settle: as shared before, which did.
                None => (lossy, left) = (before.take(), 1),
            }
            discovery.sites.clone_from(&as_found.0);
            f.copy_from_slice(&as_found.1);
            scale.copy_from_slice(&as_found.2);
        };
        for ((s, x), more) in discovery.sites.iter_mut().zip(&settled.x).zip(&units_info.with_arm) {
            for (k, w) in more.iter().enumerate().filter(|w| *w.1 != 0.0) {
                f[k] -= x * w;
                scale[k] += (x * w).abs();
                s.weights[k] += w;
            }
        }
        unplaced.clone_from(&settled.unplaced);
        *unsplit = std::mem::take(&mut discovery.unsplit);
        let rounding: Vec<f64> = tension_noise.iter().zip(tension_scale.iter()).map(|(n, s)| n + ROUNDING * s).collect();
        unsplit.extend(self.not_split(&discovery, &units_info, &settled, &eqs, &rounding));

        for j in (0..discovery.acts.len()).filter(|&j| settled.x[j] != 0.0) {
            let scaled = |v: V3| v.map(|c| settled.x[j] * c);
            frictions.extend(units_info.unit[j].iter().map(|fr| Friction { force: scaled(fr.force), moment: scaled(fr.moment), ..fr.clone() }));
        }
        for fr in frictions.iter() {
            for (r, w) in reactions.iter_mut().enumerate() {
                if self.bears(fr, r) {
                    for k in 0..3 {
                        w.force[k] -= fr.force[k];
                        w.moment[k] -= fr.moment[k];
                    }
                    w.noise.0 += size_of(fr.force);
                    w.noise.1 += size_of(fr.moment);
                }
            }
        }
        let (lossless_t, lossless_noise) = (tensions.clone(), tension_noise.clone());
        let mut rounding: Vec<f64> = eqs.iter().map(|q| q.noise).collect();
        let needs: Vec<f64> = eqs.iter().map(|q| q.need).collect();
        let mut loaded = needs.clone();
        let tensions = if frictions.is_empty() {
            tensions
        } else {
            self.resolve_with_friction(
                &basis,
                &eqs,
                &read,
                &geom,
                reactions,
                &name,
                &components_of_coupling,
                &tensions,
                &mut modes,
                tension_noise,
                tension_scale,
                &mut rounding,
                &mut loaded,
                &mut refused_component,
                &mut shared_component,
                joint_errors,
            )
        };

        // Apply final line tensions onto reactions.
        let known: Vec<f64> = tensions.iter().zip(tension_scale.iter()).map(|(t, s)| t.abs().max(*s)).collect();
        for c in self.couplings.iter().filter(|c| c.pretension.is_some()) {
            for l in c.line_range() {
                let ((p, u, h, _, f_fac), t) = (geom.lines[l], tensions[l]);
                let force = u.map(|x| t * x);
                let moment: V3 = std::array::from_fn(|k| f_fac * cross(p, force)[k] + h * force[k]);
                let force = force.map(|x| f_fac * x);
                let unit_m: V3 = std::array::from_fn(|k| f_fac * cross(p, u)[k] + h * u[k]);
                for (r, w) in reactions.iter_mut().enumerate() {
                    let s = f64::from(c.side[r]);
                    if s != 0.0 {
                        for k in 0..3 {
                            w.force[k] -= s * force[k];
                            w.moment[k] -= s * moment[k];
                        }
                        w.noise.0 += times(known[l], size_of(u.map(|x| f_fac * x)));
                        w.noise.1 += times(known[l], size_of(unit_m));
                    }
                }
            }
        }
        if nominal_only {
            if all_components_refused(&basis, &refused_component) {
                snap.restore_nominal(f, reactions);
            }
            return (tensions, None, Vec::new(), Vec::new());
        }

        let mut lossless = std::mem::take(&mut discovery.lossless);
        self.propagate_uncertainty_bounds(
            &basis,
            move_plan.as_ref().unwrap(),
            &geom,
            &eqs,
            &read,
            reactions,
            &tensions,
            &modes,
            &lossless_t,
            &lossless_noise,
            &lossless_mass_t,
            tension_noise,
            &needs,
            &loaded,
            &rounding,
            &inf_balances,
            &mass_moves,
            &mass_needs,
            &discovery,
            &units_info,
            &settled,
            line_wrenches,
            changes,
            rounded,
            mass_f,
            mass_t,
            reach,
            rounding_reach,
            fixed,
            tension_modes,
            idle,
            pushed,
            &mut lossless,
        );
        let mut sites = discovery.sites;
        for (s, l) in sites.iter_mut().zip(settled.lins) {
            s.lin = l;
        }

        for ci in (0..self.couplings.len()).filter(|&ci| owned_by[ci].iter().any(|&b| refused_component[b].is_some())) {
            for l in self.couplings[ci].line_range() {
                if l < mass_t.len() {
                    mass_t[l] = f64::INFINITY;
                }
            }
        }
        *coupling_refusals = (0..self.couplings.len()).map(|ci| owned_by[ci].iter().find_map(|&b| refused_component[b].clone())).collect();
        let all_refused = all_components_refused(&basis, &refused_component);
        let unowned_coupling: Option<String> = (0..basis.components()).find_map(|b| refused_component[b].clone().filter(|_| !owned_by.iter().any(|c| c.contains(&b))));
        *shared = shared_couplings(&refused_component, &shared_component, &owned_by, all_refused || unowned_coupling.is_some());
        let global_coupling = refused_component.into_iter().find_map(|r| r);
        if all_refused {
            snap.restore_core(f, scale, rounded, mass_f, reactions, changes);
            line_wrenches.clear();
            frictions.clear();
            tension_noise.clear();
            tension_scale.clear();
            mass_t.clear();
            reach.clear();
            *rounding_reach = Default::default();
            fixed.clear();
            tension_modes.clear();
            idle.clear();
            pushed.clear();
            *closure = Default::default();
            coupling_refusals.clear();
            *joint_errors = snap.joint_errors;
            return (Vec::new(), global_coupling, Vec::new(), Vec::new());
        }
        (tensions, unowned_coupling, lossless, sites)
    }

    fn propagate_mass_moves(
        &self,
        basis: &Blocks,
        move_plan: &MovePlan,
        geom: &CouplingGeom,
        line_owner: &[usize],
        nr: usize,
        changes: &mut Vec<Vec<Push>>,
        line_wrenches: &mut Vec<(V3, V3)>,
        mass_t: &mut Vec<f64>,
    ) -> (Vec<Moved>, Vec<f64>, Vec<bool>) {
        let nb = self.balances.len();
        let mut inf_balances = vec![false; nb];
        *line_wrenches = (0..geom.lines.len()).map(|l| geom.line_wrench(l)).collect();
        let line_finite: Vec<bool> = line_wrenches.iter().map(|(u, m)| u.iter().chain(m).all(|x| x.is_finite())).collect();
        let all_lines_finite = line_finite.iter().all(|&f| f);
        let mut balances_at_reaction: Vec<Vec<usize>> = vec![Vec::new(); nr];
        for (bi, b) in self.balances.iter().enumerate() {
            balances_at_reaction[b.reaction].push(bi);
        }
        let coupling_sides: Vec<Vec<(usize, f64)>> = self.couplings.iter().map(|c| (0..nr).filter(|&r| c.side[r] != 0).map(|r| (r, f64::from(c.side[r]))).collect()).collect();
        let mut finite_idx = Vec::new();
        let mut needs = vec![0.0f64; nb];
        let mut moves = Vec::new();
        let mut dn = vec![0.0f64; nb];
        for (i, ch) in changes.iter().enumerate() {
            dn.fill(0.0);
            let mut touched = false;
            for &(r, df, dm, _) in ch {
                let bs = &balances_at_reaction[r];
                if bs.is_empty() {
                    continue;
                }
                touched = true;
                let finite = df.iter().chain(&dm).all(|x| x.is_finite());
                for &bi in bs {
                    if !finite {
                        dn[bi] = f64::INFINITY;
                    } else if dn[bi].is_finite() {
                        dn[bi] += along_joint(geom.balance_joints[bi], df, dm);
                    }
                }
            }
            let all_zero = !touched || dn.iter().all(|&x| x == 0.0);
            if all_zero && move_plan.all_zero_safe && all_lines_finite {
                continue;
            }
            let moved = dn.iter().all(|x| x.is_finite()).then(|| move_plan.tension_move(basis, &dn)).filter(|m| basis.carries(&dn, m));
            match moved {
                Some(m) => {
                    finite_idx.push(i);
                    for (b, &v) in dn.iter().enumerate() {
                        needs[b] = add_up(needs[b], v.abs());
                    }
                    moves.push(m);
                }
                None => dn.iter().enumerate().filter(|(_, v)| !(**v == 0.0)).for_each(|(b, _)| inf_balances[b] = true),
            }
        }
        *mass_t = vec![0.0; geom.lines.len()];
        let mut lifted: Vec<Vec<Push>> = Vec::new();
        let mut off = vec![0.0; geom.lines.len()];
        for (&i, moved) in finite_idx.iter().zip(&moves) {
            let ch = &mut changes[i];
            let (dx, lifts) = (&moved.dx, &moved.lifts);
            for (ci, c) in self.couplings.iter().enumerate() {
                let sides = &coupling_sides[ci];
                for l in c.line_range() {
                    let dxl = dx[l];
                    let offl = moved.off[l];
                    if dxl != 0.0 || offl != 0.0 {
                        mass_t[l] = add_up(mass_t[l], moved.most(l));
                        off[l] = add_up(off[l], offl);
                    }
                    if dxl != 0.0 || !line_finite[l] {
                        let (u, m) = line_wrenches[l];
                        for &(r, side) in sides {
                            let s = side * dxl;
                            ch.push((r, u.map(|x| -s * x), m.map(|x| -s * x), Some((l as u32, s))));
                        }
                    }
                }
            }
            for (lift, ls) in lifts.iter().filter(|x| x.0 > 0.0) {
                let mut moved_l = Vec::new();
                for &(l, c) in ls {
                    mass_t[l] = add_up(mass_t[l], times_up(*lift, c.abs()));
                    let sides = &coupling_sides[line_owner[l]];
                    let (u, m) = line_wrenches[l];
                    for &(r, side) in sides {
                        let s = side * lift * c;
                        moved_l.push((r, u.map(|x| -s * x), m.map(|x| -s * x), Some((l as u32, s))));
                    }
                }
                lifted.push(moved_l);
            }
        }
        for (ci, c) in self.couplings.iter().enumerate() {
            let sides = &coupling_sides[ci];
            for l in c.line_range().filter(|&l| off[l] != 0.0) {
                let (u, m) = line_wrenches[l];
                lifted.push(sides.iter().map(|&(r, _)| (r, u.map(|x| off[l] * x), m.map(|x| off[l] * x), Some((l as u32, -off[l])))).collect());
            }
        }
        changes.extend(lifted);
        (moves, needs, inf_balances)
    }

    fn resolve_with_friction(
        &self,
        basis: &Blocks,
        eqs: &[Balance],
        read: &[CoupleLine],
        geom: &CouplingGeom,
        reactions: &[Wrench],
        name: &dyn Fn(usize) -> String,
        components_of_coupling: &[Vec<usize>],
        tensions: &[f64],
        modes: &mut [Option<usize>],
        tension_noise: &mut Vec<f64>,
        tension_scale: &mut [f64],
        rounding: &mut [f64],
        loaded: &mut Vec<f64>,
        refused_component: &mut [Option<String>],
        shared_component: &mut [bool],
        joint_errors: &mut Vec<(usize, String)>,
    ) -> Vec<f64> {
        let with_friction: Vec<Balance> = eqs
            .iter()
            .zip(&self.balances)
            .zip(&geom.balance_joints)
            .map(|((eq, b), &joint)| {
                let (need, noise) = read_wrench(joint, &reactions[b.reaction]);
                Balance { need, noise, ..eq.clone() }
            })
            .collect();
        *tension_noise = solve_noise(basis, &with_friction, read);
        *loaded = with_friction.iter().map(|q| q.need).collect();
        rounding.iter_mut().zip(&with_friction).for_each(|(r, q)| *r = r.max(q.noise));
        let bt2 = crate::couple::tensions_blocks(basis, &with_friction, read, name);
        let mut out = tensions.to_vec();
        for (b, outcome) in bt2.outcomes.iter().enumerate() {
            match &outcome.refused {
                None => {
                    if refused_component[b].is_none() {
                        for &gl in &outcome.lines {
                            out[gl] = bt2.x[gl];
                        }
                    }
                }
                Some(why) => {
                    let is_zero_line = outcome.lines.is_empty();
                    let was_unrefused = refused_component[b].is_none();
                    if was_unrefused {
                        refused_component[b] = Some(why.clone());
                    }
                    shared_component[b] = outcome.shared && (was_unrefused || shared_component[b]);
                    if was_unrefused {
                        for &gl in &outcome.lines {
                            out[gl] = 0.0;
                            tension_scale[gl] = f64::INFINITY;
                            modes[gl] = None;
                        }
                    }
                    if is_zero_line {
                        for &bi in &basis.components[b].balances {
                            let reaction = self.balances[bi].reaction;
                            for (ci, c) in self.couplings.iter().enumerate() {
                                if c.side[reaction] != 0 && c.joint() {
                                    push_joint_error(joint_errors, ci, why);
                                }
                            }
                        }
                    } else {
                        attach_component_error(components_of_coupling, b, why, joint_errors);
                    }
                }
            }
        }
        tension_scale.iter_mut().zip(bt2.scale).for_each(|(s, x)| *s = s.max(x));
        out
    }
}
