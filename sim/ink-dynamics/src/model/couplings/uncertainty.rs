use super::bounds::{add_into, along_move, enters, kinked_slip, leaves, loss_moves, passes_bound, settle_kinks, shared_move, shares_move, times, times_up};
use super::losses::{FrictionUnits, LossDiscovery, SettledLosses, ahead, reaching};
use super::validate::CouplingGeom;
use super::{Friction, HELD_ROUNDING, Reach};
use crate::couple::{Balance, Blocks, Line as CoupleLine, MovePlan, Moved};
use crate::model::inverse::size_of;
use crate::model::{Model, ROUNDING, V3, Wrench, moves::Push};
use ink_core::interval::{I, add_o, add_up, div_o, mag, mul_o, mul_up, sub_o, sum_up};
use ink_core::v3::{add, cross, norm, sub};

fn line_moves(moved: &Moved) -> Vec<f64> {
    let mut t: Vec<f64> = (0..moved.dx.len()).map(|l| moved.most(l)).collect();
    for (lift, ls) in &moved.lifts {
        ls.iter().for_each(|&(l, c)| t[l] = add_up(t[l], times_up(*lift, c.abs())));
    }
    t
}

fn push_scaled(changes: &mut Vec<Vec<Push>>, by: f64, w: &[(V3, V3)]) {
    if by == 0.0 {
        return;
    }
    let ch: Vec<Push> = w
        .iter()
        .enumerate()
        .filter(|(_, (f, m))| f.iter().chain(m).any(|v| *v != 0.0))
        .map(|(r, (f, m))| (r, f.map(|v| times_up(by, v.abs()).copysign(v)), m.map(|v| times_up(by, v.abs()).copysign(v)), None))
        .collect();
    if !ch.is_empty() {
        changes.push(ch);
    }
}

/// What `held` moves in all, each by its column of `by`; what moves by nothing carries nothing on, however much it is.
fn moved_by(by: &[Vec<f64>], held: &[f64]) -> Vec<f64> {
    by.iter().map(|row| row.iter().zip(held).fold(0.0, |m, (y, h)| add_up(m, times_up(*y, *h)))).collect()
}

impl Model {
    /// Stage F of `Model::couple`: Lipschitz bounds on friction/effort/reaction reach, mass & rounding uncertainty
    /// propagation through lift-kink settling, one-way push detection, and idle-coupling verification.
    pub(super) fn propagate_uncertainty_bounds(
        &self,
        basis: &Blocks,
        move_plan: &MovePlan,
        geom: &CouplingGeom,
        eqs: &[Balance],
        read: &[CoupleLine],
        reactions: &[Wrench],
        tensions: &[f64],
        modes: &[Option<usize>],
        lossless_t: &[f64],
        lossless_noise: &[f64],
        lossless_mass_t: &[f64],
        tension_noise: &[f64],
        needs: &[f64],
        loaded: &[f64],
        rounding: &[f64],
        inf_balances: &[bool],
        mass_moves: &[Moved],
        mass_needs: &[f64],
        discovery: &LossDiscovery,
        units_info: &FrictionUnits,
        settled: &SettledLosses,
        line_wrenches: &[(V3, V3)],
        changes: &mut Vec<Vec<Push>>,
        rounded: &mut [f64],
        mass_f: &mut [f64],
        mass_t: &mut [f64],
        reach: &mut Vec<Reach>,
        rounding_reach: &mut Reach,
        fixed: &mut Vec<bool>,
        tension_modes: &mut Vec<Option<usize>>,
        idle: &[(usize, Vec<(usize, f64)>, f64)],
        pushed: &mut Vec<usize>,
        lossless: &mut Vec<usize>,
    ) {
        let (sites, reads) = (&discovery.sites, &discovery.reads);
        let (n, nl, nr) = (sites.len(), geom.lines.len(), reactions.len());
        *fixed = modes.iter().zip(read).map(|(m, l)| m.is_none() && !l.link).collect();
        tension_modes.extend_from_slice(modes);
        let site_moves = |moved: &Moved| {
            let held: Vec<_> = reads.iter().map(|(coef, ..)| along_move(coef, moved)).collect();
            let pull: Vec<_> = (0..n).map(|j| units_info.pulls[j].iter().map(|coef| along_move(coef, moved)).fold(0.0, add_up)).collect();
            (held, pull)
        };
        let sets = settled.slopes.lifts.len();
        let slip_of = |kinks: &[bool]| -> Vec<Vec<(usize, f64)>> { settled.slip.iter().enumerate().map(|(j, each)| kinked_slip(each, &kinks[j * sets..(j + 1) * sets])).collect() };
        let own = |j: usize| sites[j].gain.iter().find(|g| g.0 == j).map_or(0.0, |g| g.1);
        let bounds_of = |kinks: &[bool]| -> (Vec<f64>, Vec<Vec<(usize, f64)>>) {
            let slip = slip_of(kinks);
            let slope = (0..n)
                .map(|j| {
                    if sites[j].rate == 0.0 {
                        return if sites[j].holding { 1.0 } else { 0.0 };
                    }
                    let (e, g) = (sites[j].eff, own(j));
                    let lost = sub_o(I::point(1.0), I::point(e));
                    let switched = settled.own_moves[j].iter().zip(&kinks[j * sets..(j + 1) * sets]).filter(|x| *x.1);
                    // Padded by 1e-9 for the plain sums above.
                    let (lo, hi) = switched.fold((0.0, 0.0), |(lo, hi), (m, _)| (lo + m.0 * (1.0 + 1e-9), hi + m.1 * (1.0 + 1e-9)));
                    let settled_here = lo == 0.0 && hi == 0.0;
                    let gi = if settled_here { I::point(g) } else { I::new(add_o(I::point(g), I::point(lo)).lo, add_o(I::point(g), I::point(hi)).hi) };
                    let den = sub_o(I::point(e), mul_o(lost, gi));
                    if settled_here && e - (1.0 - e) * g <= 0.0 || den.hi <= 0.0 {
                        mag(lost)
                    } else if den.lo > 0.0 {
                        mag(div_o(lost, den))
                    } else {
                        f64::INFINITY
                    }
                })
                .collect();
            let gains = (0..n)
                .map(|j| {
                    let mut g_out: Vec<(usize, f64)> = sites[j].gain.iter().map(|&(k, g)| (k, g.abs())).collect();
                    slip[j].iter().for_each(|&x| add_into(&mut g_out, x));
                    g_out
                })
                .collect();
            (slope, gains)
        };
        let (slope, gains) = bounds_of(&vec![true; n * sets]);
        let friction = |held: &[f64]| passes_bound(&slope, held, &gains);
        let origin = |r: usize| -> V3 { std::array::from_fn(|k| reactions[r].frame[9 + k]) };
        let borne_on = |r, fr: &[Friction], start| fr.iter().filter(|x| self.bears(x, r)).fold(start, |(f, m), x| (add(f, x.force), add(m, x.moment)));
        let zero = ([0.0; 3], [0.0; 3]);
        let on_reactions = |fr: &[Friction]| (0..nr).map(|r| borne_on(r, fr, zero)).collect::<Vec<_>>();
        let borne_by = |fr: &[Friction]| -> Vec<(f64, f64)> {
            (0..nr)
                .map(|r| {
                    let o = origin(r);
                    let (mut force, mut moment) = ([0.0; 3], [0.0; 3]);
                    for x in fr.iter().filter(|x| self.bears(x, r)) {
                        let about = cross(o, x.force);
                        for k in 0..3 {
                            force[k] += x.force[k];
                            moment[k] += x.moment[k] - about[k];
                        }
                    }
                    (norm(force), norm(moment))
                })
                .collect()
        };
        let lines_moved = |needs: &[f64]| line_moves(&move_plan.tension_move(basis, needs));
        let mut through = Vec::new();
        let mut borne = Vec::new();
        for (j, fr) in units_info.unit.iter().enumerate() {
            if units_info.pulls[j].is_empty() {
                through.push((lines_moved(&units_info.unit_needs[j]), vec![0.0; nl]));
                borne.push((borne_by(fr), vec![(0.0, 0.0); nr]));
                continue;
            }
            let shared_now = on_reactions(fr);
            let (mut whole_t, mut off_t) = (vec![0.0f64; nl], vec![0.0f64; nl]);
            let (mut whole_r, mut off_r) = (vec![(0.0f64, 0.0f64); nr], vec![(0.0f64, 0.0f64); nr]);
            for (part, needs) in units_info.parts_unit[j].iter().zip(&units_info.parts_needs[j]) {
                let off: Vec<_> = needs.iter().zip(&units_info.unit_needs[j]).map(|(a, b)| a - b).collect();
                for (big, by) in whole_t.iter_mut().zip(lines_moved(needs)) {
                    *big = big.max(by);
                }
                for (big, by) in off_t.iter_mut().zip(lines_moved(&off)) {
                    *big = big.max(by);
                }
                for (r, (f, m)) in borne_by(part).into_iter().enumerate() {
                    let (f0, m0) = shared_now[r];
                    let (force, moment) = borne_on(r, part, (f0.map(|v| -v), m0.map(|v| -v)));
                    whole_r[r] = (whole_r[r].0.max(f), whole_r[r].1.max(m));
                    off_r[r] = (off_r[r].0.max(norm(force)), off_r[r].1.max(norm(sub(moment, cross(origin(r), force)))));
                }
            }
            through.push((whole_t, off_t));
            borne.push((whole_r, off_r));
        }
        let unbounded: Vec<bool> = (0..n)
            .map(|j| {
                let moves: Vec<usize> = (0..eqs.len()).filter(|&b| units_info.parts_needs[j].iter().any(|p| p[b] != 0.0)).collect();
                !units_info.pulls[j].is_empty() && units_info.wheels[j].is_none() && reads[j].1.is_none() && !moves.is_empty()
            })
            .collect();
        let total = &units_info.pulled;
        let unit_moved: Vec<_> = settled
            .unit_moves
            .iter()
            .map(|moved| {
                let (held, pull) = site_moves(moved);
                (line_moves(moved), held, pull)
            })
            .collect();
        let reach_through = |mut t: Vec<f64>, held: &[f64], pull: &[f64], friction: &dyn Fn(&[f64]) -> Vec<f64>| -> Reach {
            let dx = friction(held);
            if (0..n).any(|j| unbounded[j] && (dx[j] != 0.0 || pull[j] != 0.0)) {
                return Reach { t: vec![f64::INFINITY; nl], f: vec![f64::INFINITY; self.coords.len()], r: vec![(f64::INFINITY, f64::INFINITY); nr] };
            }
            for (j, (most, off)) in through.iter().enumerate() {
                t.iter_mut().zip(most).zip(off).for_each(|((t, y), z)| *t += shared_move(dx[j], *y, settled.x[j], pull[j], total[j], *z));
            }
            let f = (0..self.coords.len()).map(|k| (0..n).map(|j| times(dx[j], sites[j].weights[k].abs())).sum()).collect();
            let r = (0..nr)
                .map(|r| {
                    let o = origin(r);
                    let mut acc = (0..n).fold((0.0, 0.0), |p, j| {
                        let ((most, off), (most_m, off_m)) = ((borne[j].0[r].0, borne[j].1[r].0), (borne[j].0[r].1, borne[j].1[r].1));
                        (p.0 + shared_move(dx[j], most, settled.x[j], pull[j], total[j], off), p.1 + shared_move(dx[j], most_m, settled.x[j], pull[j], total[j], off_m))
                    });
                    for c in self.couplings.iter().filter(|c| c.side[r] != 0) {
                        for l in c.line_range() {
                            let (p, u, h, _, f_fac) = geom.lines[l];
                            let arm = cross(std::array::from_fn(|k| p[k] - o[k]), u).map(|x| f_fac * x);
                            acc.0 += f_fac * t[l];
                            acc.1 += times(t[l], size_of(std::array::from_fn(|k| arm[k] + h * u[k])));
                        }
                    }
                    acc
                })
                .collect();
            Reach { t, f, r }
        };
        *reach = unit_moved.iter().cloned().map(|(t, held, pull)| reach_through(t, &held, &pull, &friction)).collect();

        let (mut held, mut pull) = (vec![0.0; n], vec![0.0; n]);
        for moved in mass_moves {
            for (j, (coef, ..)) in reads.iter().enumerate() {
                let h = along_move(coef, moved);
                if h != 0.0 {
                    held[j] = add_up(held[j], h);
                }
                if !units_info.pulls[j].is_empty() {
                    let p = units_info.pulls[j].iter().map(|coef| along_move(coef, moved)).fold(0.0, add_up);
                    if p != 0.0 {
                        pull[j] = add_up(pull[j], p);
                    }
                }
            }
        }
        for (j, (coef, ..)) in reads.iter().enumerate() {
            let by = coef.iter().fold(0.0, |m, &(l, c)| add_up(m, times_up(c.abs(), mass_t[l])));
            let there = add_up(sites[j].held_roundoff, times_up(f64::EPSILON * coef.len() as f64, by));
            held[j] = add_up(held[j], times_up(HELD_ROUNDING, add_up(sites[j].held_roundoff, there)));
        }
        let (mut held_all, mut pull_all) = (held.clone(), pull.clone());
        for ((_, h, p), r) in unit_moved.iter().zip(rounding) {
            for j in 0..n {
                held_all[j] = add_up(held_all[j], times_up(*r, h[j]));
                pull_all[j] = add_up(pull_all[j], times_up(*r, p[j]));
            }
        }
        let read_to = |coef: &[(usize, f64)]| [needs, loaded].iter().map(|need| basis.sum_rounding(need, coef)).fold(0.0, f64::max);
        let held_read: Vec<f64> = reads.iter().map(|(coef, ..)| read_to(coef)).collect();
        let pull_read: Vec<f64> = (0..n).map(|j| units_info.pulls[j].iter().fold(0.0, |m, coef| add_up(m, read_to(coef)))).collect();
        for j in 0..n {
            held_all[j] = add_up(held_all[j], held_read[j]);
            pull_all[j] = add_up(pull_all[j], pull_read[j]);
        }
        let unknown: Vec<usize> = (0..self.balances.len()).filter(|&b| inf_balances[b]).collect();
        let off = |v: f64, by: f64| v.abs() > add_up(by, times_up(ROUNDING, add_up(1.0, v.abs())));
        let on = |j: usize| sites[j].holding || enters(sites[j].total, sites[j].rate);
        let band = |kinks: &[bool], held: &[f64]| -> Vec<f64> {
            let (slope, gains) = bounds_of(kinks);
            let slip = slip_of(kinks);
            let keeps = |dx: &[f64], j: usize| off(sites[j].total, gains[j].iter().filter(|g| g.0 != j).fold(held[j], |m, &(k, g)| add_up(m, times_up(g, dx[k]))));
            let mut dx = passes_bound(&slope, held, &gains);
            if unknown.is_empty() {
                let settled_dx = passes_bound(&(0..n).map(|j| if on(j) { slope[j] } else { 0.0 }).collect::<Vec<_>>(), held, &gains);
                if (0..n).all(|j| {
                    sites[j].rate == 0.0 || slip[j].is_empty() && enters(settled.start[j], sites[j].rate) == on(j) && off(settled.start[j], held[j]) && keeps(&settled_dx, j)
                }) {
                    dx = settled_dx;
                } else if dx.iter().all(|v| v.is_finite()) {
                    dx = passes_bound(&(0..n).map(|j| if leaves(sites[j].total, sites[j].rate) && keeps(&dx, j) { 0.0 } else { slope[j] }).collect::<Vec<_>>(), held, &gains);
                }
            }
            dx
        };
        let kinks_at = |dx: &[f64]| -> Vec<bool> {
            (0..n)
                .flat_map(|j| {
                    let reach_b: Vec<f64> = (0..eqs.len())
                        .map(|b| {
                            reaching(reads, j).fold(add_up(mass_needs[b], eqs[b].noise), |m, k| {
                                let moved = if dx[k].is_nan() { f64::INFINITY } else { dx[k] };
                                add_up(m, times_up(moved, units_info.dirs[k][b].abs()))
                            })
                        })
                        .collect();
                    let (taken, way) = (&settled.taken[j], &settled.ways[j]);
                    settled
                        .slopes
                        .lifts
                        .iter()
                        .zip(taken)
                        .map(|(lift, &t)| !unknown.is_empty() || (0..lift.candidates.len()).any(|c| c != t && !ahead(lift, t, c, way, &reach_b)))
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        // As the losses' own equations have it, where no site changes sides and no pretension its span within all that `held_all`
        // moves them.
        let signed = || -> Option<Vec<Vec<f64>>> {
            let slip = slip_of(&vec![true; n * sets]);
            if !unknown.is_empty() {
                return None;
            }
            let slopes: Vec<f64> = (0..n).map(|j| if on(j) { slope[j] } else { 0.0 }).collect();
            let gains: Vec<Vec<(usize, f64)>> = sites.iter().map(|s| s.gain.clone()).collect();
            let by = loss_moves(&slopes, &gains, &slip)?;
            let dx = moved_by(&by, &held_all);
            let keeps = |j: usize| off(sites[j].total, gains[j].iter().filter(|g| g.0 != j).chain(&slip[j]).fold(held_all[j], |m, &(k, g)| add_up(m, times_up(g.abs(), dx[k]))));
            (0..n).all(|j| sites[j].rate == 0.0 || keeps(j)).then_some(by)
        };
        let signed = if friction(&vec![1.0; n]).iter().all(|v| v.is_finite()) { None } else { signed() };
        let moves = |held: &[f64]| -> Vec<f64> {
            let dx: Vec<f64> = settle_kinks(n * sets, |kinks| band(kinks, held), kinks_at).into_iter().map(|v| if v.is_nan() { f64::INFINITY } else { v }).collect();
            match &signed {
                Some(by) if dx.iter().any(|v| v.is_infinite()) => moved_by(by, held),
                _ => dx,
            }
        };
        let (dx, dx_all) = (moves(&held), moves(&held_all));
        let rounded_unbounded = (0..n).any(|j| unbounded[j] && (dx_all[j] != 0.0 || pull_all[j] != 0.0));
        let effort_move = |k: usize, dx: &[f64]| sum_up((0..n).map(|j| times_up(dx[j], sites[j].weights[k].abs())));
        for (k, s) in rounded.iter_mut().enumerate() {
            let (all, own) = (effort_move(k, &dx_all), effort_move(k, &dx));
            let more = if rounded_unbounded && (0..n).any(|j| sites[j].weights[k] != 0.0) {
                f64::INFINITY
            } else if all > own {
                sub_o(I::point(all), I::point(own)).hi
            } else {
                0.0
            };
            *s = add_up(*s, mul_up(more, 1.0 + 1e-9));
        }
        let is_unbounded = (0..n).any(|j| unbounded[j] && (dx[j] != 0.0 || pull[j] != 0.0));
        if is_unbounded {
            mass_f.fill(f64::INFINITY);
            mass_t.fill(f64::INFINITY);
        }
        for (k, mf) in mass_f.iter_mut().enumerate() {
            let by = effort_move(k, &dx);
            *mf = if unknown.iter().any(|&b| reach[b].f[k] != 0.0) { f64::INFINITY } else { add_up(*mf, mul_up(by, 1.0 + 1e-9)) };
        }
        let moved_t: Vec<f64> =
            (0..nl).map(|l| through.iter().enumerate().fold(0.0, |m, (j, (most, off))| add_up(m, shared_move(dx[j], most[l], settled.x[j], pull[j], total[j], off[l])))).collect();
        for j in 0..n {
            if units_info.pulls[j].is_empty() {
                if dx[j] != 0.0 {
                    push_scaled(changes, dx[j], &on_reactions(&units_info.unit[j]));
                }
                continue;
            }
            let share_by = times_up(settled.x[j].abs(), shares_move(pull[j], total[j]));
            if dx[j] == 0.0 && share_by == 0.0 {
                continue;
            }
            let now = on_reactions(&units_info.unit[j]);
            for part in &units_info.parts_unit[j] {
                let whole = on_reactions(part);
                if dx[j] != 0.0 {
                    push_scaled(changes, dx[j], &whole);
                }
                if share_by != 0.0 {
                    let off: Vec<_> = whole.iter().zip(&now).map(|(&(f, m), &(f0, m0))| (sub(f, f0), sub(m, m0))).collect();
                    push_scaled(changes, share_by, &off);
                }
            }
        }
        for c in &self.couplings {
            for l in c.line_range() {
                let by = moved_t[l];
                if by == 0.0 {
                    continue;
                }
                let (u, m) = line_wrenches[l];
                let ch: Vec<Push> = (0..nr)
                    .filter(|&r| c.side[r] != 0)
                    .filter_map(|r| {
                        let s = f64::from(c.side[r]);
                        let f = u.map(|v| s * v);
                        let mo = m.map(|v| s * v);
                        f.iter().chain(&mo).any(|v| *v != 0.0).then(|| (r, f.map(|v| times_up(by, v.abs()).copysign(v)), mo.map(|v| times_up(by, v.abs()).copysign(v)), None))
                    })
                    .collect();
                if !ch.is_empty() {
                    changes.push(ch);
                }
            }
        }
        let reached_by = |r: usize| (is_unbounded && (0..self.couplings.len()).any(|c| self.reaches(c, r))) || unknown.iter().any(|&b| reach[b].r[r] != (0.0, 0.0));
        let lost: Vec<Push> = (0..nr).filter(|&r| reached_by(r)).map(|r| (r, [f64::INFINITY; 3], [f64::INFINITY; 3], None)).collect();
        if !lost.is_empty() {
            changes.push(lost);
        }
        for &b in &unknown {
            for (t, r) in mass_t.iter_mut().zip(&reach[b].t) {
                if *r != 0.0 {
                    *t = f64::INFINITY;
                }
            }
        }
        for (t, f) in mass_t.iter_mut().zip(&moved_t) {
            *t = add_up(*t, *f);
        }
        let passed = |held: &[f64]| match &signed {
            Some(by) => moved_by(by, held),
            None => friction(held),
        };
        let within: Option<Vec<Reach>> = signed.is_some().then(|| unit_moved.iter().map(|(t, held, pull)| reach_through(t.clone(), held, pull, &passed)).collect());
        let each = within.as_ref().unwrap_or(reach);
        let sum = |of: &dyn Fn(&Reach) -> f64| rounding.iter().zip(each.iter()).fold(0.0, |m, (r, re)| add_up(m, times_up(*r, of(re))));
        *rounding_reach = Reach {
            t: (0..nl).map(|l| sum(&|re| re.t[l])).collect(),
            f: (0..self.coords.len()).map(|k| sum(&|re| re.f[k])).collect(),
            r: (0..nr).map(|r| (sum(&|re| re.r[r].0), sum(&|re| re.r[r].1))).collect(),
        };
        let solved = reach_through(vec![0.0; nl], &held_read, &pull_read, &passed);
        for (x, y) in rounding_reach.t.iter_mut().zip(&solved.t).chain(rounding_reach.f.iter_mut().zip(&solved.f)) {
            *x = add_up(*x, *y);
        }
        for (x, y) in rounding_reach.r.iter_mut().zip(&solved.r) {
            *x = (add_up(x.0, y.0), add_up(x.1, y.1));
        }
        let reached = &rounding_reach.t;
        let pushes = |t: f64, by: f64, noise: f64| by != 0.0 && !(t > add_up(by, add_up(noise, times_up(ROUNDING, t.abs()))));
        let may_push = |l: usize| {
            modes[l].is_none()
                && !read[l].link
                && (pushes(lossless_t[l], add_up(lossless_mass_t[l], reached[l]), lossless_noise[l]) || pushes(tensions[l], add_up(mass_t[l], reached[l]), tension_noise[l]))
        };
        *pushed = (0..self.couplings.len()).filter(|&c| self.couplings[c].line_range().any(may_push)).map(|c| self.trains[c]).collect();
        pushed.sort_unstable();
        pushed.dedup();
        for (c, k) in self.couplings.iter().enumerate() {
            if pushed.contains(&self.trains[c]) {
                mass_t[k.line_range()].fill(f64::INFINITY);
            }
        }
        for (c, coef, _) in idle.iter() {
            let terms = coef.iter().filter(|x| x.1 != 0.0).fold(0.0, |m, &(l, x)| {
                let each = [lossless_t[l].abs(), tensions[l].abs(), lossless_noise[l], tension_noise[l], mass_t[l], reached[l]];
                each.iter().fold(m, |m, v| add_up(m, times_up(x.abs(), *v)))
            });
            if !(terms == 0.0) && !lossless.contains(c) {
                lossless.push(*c);
            }
        }
    }
}
