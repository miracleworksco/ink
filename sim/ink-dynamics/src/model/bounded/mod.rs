//! Efforts bounded over a step in outward-rounded intervals. Per body along coordinate k:
//!   f_k = 1e-6 Σ_l dR_k[l]·(J R''[l]) + (dR_k[l]·S) a_l + dp_k[l] (R''[l]·S) + m dp_k[l] a_l,  a_l = p''[l] - g[l]
//! (Kane's m(a - g)·J_v + (Iα + ω×Iω)·J_ω). A body spinning with a link is read again spin-at-rest, its disc's share
//!   μ (ν₁ w'₁ + ν₂ w'₂ + 2 ν_e (w'_e + θ'') + (2θ' + w_e) ν·(w×e)),  ν = a_k + θ_k e,
//! plus its departure from round at any angle (Turn::reach).

mod over;
mod plan;

pub(super) use self::over::smooth;
pub(crate) use self::plan::Plan;

use self::over::{
    AtRest, Moments, Over, Rigid, Ring, Spun, ZERO, carried, depart_bound, dot, gap, invert, micro, moments, point3, positive, read, read_all, rows, share, spun, vee, weighted,
};
use self::plan::{Block, Loss};
use super::{Model, Num, ROUNDING, Turn};
use crate::steps::MAX_STEPS;
use ink_core::eval::{Ctx, span_mid};
use ink_core::interval::{I, RAD, add_o, add_up, hull, mag, meet, mul_o, mul_up, sub_o};
use ink_lang::Steps;
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) struct Swept {
    f: Vec<Over>,
    mid: Vec<I>,
    mass: Vec<f64>,
    noise: Vec<f64>,
}

struct Shares {
    ratios: Vec<Vec<Over>>,
    splits: Vec<Split>,
}

struct Split {
    p: Vec<Vec<Over>>,
    first: Vec<Option<Over>>,
    middle: bool,
}

#[derive(Clone, Copy)]
enum Kind {
    Held(Over),
    Apart(Over),
    Crossed,
    Either(Over, Over),
}

/// Each drive whose limits may meet doubles the ways a split is read.
const MEETING: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Judged {
    Proven,
    Fails,
    /// Even the middle's bound straddles a limit: no halving settles it.
    Short,
    Open,
}

pub(crate) struct Bounded {
    pub steps: Steps,
    pub unsettled: Vec<(f64, f64)>,
    pub proven: usize,
    pub halved: usize,
    pub failed: bool,
}

impl Model {
    fn rigid_over(&self, over: &Ctx, at: &Ctx) -> Option<Vec<Rigid>> {
        self.joint_rows()
            .map(|(r, axis, turn)| {
                let f: [Over; 12] = read_all(&self.reactions[r].frame, over, at)?;
                Some(Rigid { a: [f[axis], f[3 + axis], f[6 + axis]], o: [f[9], f[10], f[11]], turn })
            })
            .collect()
    }

    /// The joints whose loads a sweep bounds, after its coordinates' needs: each balance's, then each motor's read at its own.
    fn joint_rows(&self) -> impl Iterator<Item = (usize, usize, bool)> + '_ {
        self.balances.iter().map(|b| (b.reaction, b.axis, b.turn)).chain(self.own_rows())
    }

    fn swept(&self, step: (f64, f64)) -> Option<Arc<Swept>> {
        let key = (step.0.to_bits(), step.1.to_bits());
        if let Some(s) = self.swept.lock().unwrap().get(&key) {
            return s.clone();
        }
        let s = self.sweep(step).map(Arc::new);
        self.swept.lock().unwrap().insert(key, s.clone());
        s
    }

    fn step_frames(&self, step: (f64, f64)) -> (f64, Ctx, Ctx) {
        let mid = span_mid(step);
        let radius = (mid - step.0).max(step.1 - mid).next_up();
        let over = Ctx { t: mid, params: self.params.clone(), t_span: Some(step), p_spans: Default::default() };
        let at = Ctx { t_span: Some((mid, mid)), ..over.clone() };
        (radius, over, at)
    }

    fn sweep(&self, step: (f64, f64)) -> Option<Swept> {
        let (radius, over, at) = self.step_frames(step);
        let nq = self.coords.len();
        let rigid = self.rigid_over(&over, &at)?;
        let n = nq + rigid.len();
        let (mut f, mut middle, mut mass, mut scale) = (vec![Over::ZERO; n], vec![ZERO; n], vec![0.0; n], vec![0.0; n]);
        let micro = micro();
        let base_ctx = Ctx::new(0.0, self.params.clone());
        let gv: [I; 3] = self.gravity.map(|g| mul_o(I::point(1000.0), I::point(g)));
        let smooth = |n: &Num| smooth(n, &over, &base_ctx, step);
        let on: Vec<usize> = self.joint_rows().map(|j| j.0).collect();
        let held = |of: &[usize]| -> Vec<usize> { (0..on.len()).filter(|&b| of.contains(&on[b])).collect() };
        let moves = |dq: bool, of: &[usize]| dq || !held(of).is_empty();
        let spinning = self
            .bodies
            .iter()
            .filter(|b| moves(!b.at.dq.is_empty(), &b.of))
            .filter_map(|b| Some(&b.rest.as_ref()?.0))
            .chain(self.loads.iter().filter(|l| moves(!l.dq.is_empty(), &l.of)).filter_map(|l| l.rest.as_ref()));
        let mut turns: HashMap<*const Turn, Option<AtRest>> = HashMap::new();
        for turn in spinning {
            turns.entry(Arc::as_ptr(turn)).or_insert_with(|| turn.at_rest(&over, &at, gv, self.gravity, nq, &rigid));
        }
        let at_rest = |turn: &Arc<Turn>| -> Option<&AtRest> { turns.get(&Arc::as_ptr(turn))?.as_ref() };
        for b in self.bodies.iter().filter(|b| moves(!b.at.dq.is_empty(), &b.of)) {
            let rest = b.rest.as_ref().and_then(|(turn, r, t)| Some((&**turn, at_rest(turn)?, r.map(point3), point3(*t))));
            // A placement or its rate jumping inside the step is an impulse dt2 drops.
            if !b.at.r.iter().chain(&b.at.p).chain(&b.at.dr).chain(&b.at.dp).all(smooth)
                && !rest.as_ref().is_some_and(|(turn, ..)| turn.frame.iter().chain(&turn.dt).chain([&turn.angle, &turn.rate]).all(smooth))
            {
                return None;
            }
            let dt2: [Over; 12] = read_all(&b.at.dt2, &over, &at)?;
            let rdd = rows(&dt2);
            let acc: [Over; 3] = std::array::from_fn(|l| dt2[9 + l].sub(Over::exact(gv[l])));
            let own = moments(I::point(b.mass), point3(b.center), b.inertia.map(point3));
            let changes: Vec<Moments> = b
                .measure
                .iter()
                .map(|(dm, dc, di)| {
                    let moved = moments(
                        add_o(I::point(b.mass), I::point(*dm)),
                        std::array::from_fn(|k| add_o(I::point(b.center[k]), I::point(dc[k]))),
                        std::array::from_fn(|r| std::array::from_fn(|c| add_o(I::point(b.inertia[r][c]), I::point(di[r][c])))),
                    );
                    (I::point(*dm), std::array::from_fn(|k| sub_o(moved.1[k], own.1[k])), std::array::from_fn(|r| std::array::from_fn(|c| sub_o(moved.2[r][c], own.2[r][c]))))
                })
                .collect();
            // Its imbalance is known only to its measure: anywhere within that, at any angle.
            let unknown = b.rest.as_ref().map_or((0.0, 0.0, 0.0), |(turn, r, t)| b.unknown_about(turn.axis, r, t));
            if b.unknown != [0.0; 2] && rest.is_none() {
                return None;
            }
            let rest = rest.map(|(turn, at_rest, r, t)| {
                let read = |m: &Moments| spun(&carried(m, &r, &t), turn.axis);
                (at_rest, read(&own), changes.iter().map(read).collect::<Vec<Spun>>())
            });
            let whole = (Over::exact(own.0), own.1.map(Over::exact), own.2.map(|row| row.map(Over::exact)));
            let mut partials: Vec<(usize, [Over; 12])> = b.at.dq.iter().map(|(k, d)| Some((*k, read_all(d, &over, &at)?))).collect::<Option<_>>()?;
            let holding = held(&b.of);
            if !holding.is_empty() {
                let (r, p): ([Over; 9], [Over; 3]) = (read_all(&b.at.r, &over, &at)?, read_all(&b.at.p, &over, &at)?);
                let r = rows(&r);
                partials.extend(holding.iter().map(|&h| (nq + h, rigid[h].partial(&r, &p))));
            }
            for (k, d) in &partials {
                let (dr, dp) = (rows(d), [d[9], d[10], d[11]]);
                let (direct, size) = share(&dr, &dp, &rdd, &acc, &whole);
                if let Some((at_rest, ..)) = &rest {
                    mass[*k] = add_up(mass[*k], mul_up(depart_bound(unknown, at_rest.reach[*k]), micro.hi));
                }
                let rest = rest.as_ref().and_then(|(at_rest, own, changes)| Some((at_rest.along(*k)?, at_rest.reach[*k], own, changes)));
                let (sum, at_middle) = match &rest {
                    None => (direct, direct.m),
                    Some((along, reach, own, _)) => {
                        let kept = (0..4).map(|q| along.kept[q].times(own.kept[q])).reduce(Ring::add).expect("four moments");
                        let spun = kept.within(depart_bound(own.departure, *reach));
                        // Both read the share at the middle: apart by more than rounding, leave to moments.
                        if gap(direct.m, spun.m) > mul_up(ROUNDING, size) {
                            return None;
                        }
                        let at_middle = meet(direct.m, spun.m);
                        let width = |x: I| x.hi - x.lo;
                        let from = if width(spun.centred(radius)) < width(direct.centred(radius)) { spun } else { Over { m: at_middle, ..direct } };
                        (Over { v: meet(direct.v, spun.v), ..from }, at_middle)
                    }
                };
                f[*k] = f[*k].add(sum.times(micro));
                middle[*k] = add_o(middle[*k], mul_o(at_middle, micro));
                scale[*k] = add_up(scale[*k], mul_up(size, micro.hi));
                let (dr, dp, rdd, acc) = (dr.map(|row| row.map(|x| x.v)), dp.map(|x| x.v), rdd.map(|row| row.map(|x| x.v)), acc.map(|x| x.v));
                for (j, change) in changes.iter().enumerate() {
                    let mut by = mag(share(&dr, &dp, &rdd, &acc, change).0);
                    if let Some((along, reach, _, changes)) = &rest {
                        let kept = (0..4).map(|q| mul_o(along.kept[q].v, changes[j].kept[q])).reduce(Ring::add).expect("four moments");
                        by = by.min(add_up(mag(kept), depart_bound(changes[j].departure, *reach)));
                    }
                    mass[*k] = add_up(mass[*k], mul_up(by, micro.hi));
                }
            }
        }
        for l in self.loads.iter().filter(|l| moves(!l.dq.is_empty(), &l.of)) {
            if !l.at.iter().chain(&l.on).all(smooth) {
                return None;
            }
            let (x, force, torque): ([Over; 3], [Over; 3], [Over; 3]) = (read_all(&l.at, &over, &at)?, read_all(&l.force, &over, &at)?, read_all(&l.torque, &over, &at)?);
            let on: [Over; 12] = read_all(&l.on, &over, &at)?;
            let (r, arm): ([[Over; 3]; 3], [Over; 3]) = (rows(&on), std::array::from_fn(|i| x[i].sub(on[9 + i])));
            let rest = l.rest.as_ref().and_then(at_rest);
            let work = |turns: &[[Over; 3]; 3], arm: [Over; 3], slides: [Over; 3]| -> [Over; 6] {
                let (jv, jw) = (std::array::from_fn::<Over, 3, _>(|i| dot(turns[i], arm).add(slides[i])), vee(turns));
                std::array::from_fn(|i| if i < 3 { jv[i].mul(force[i]) } else { jw[i - 3].mul(torque[i - 3]) })
            };
            let sum = |terms: [Over; 6]| terms.into_iter().reduce(Ring::add).expect("six terms");
            let mut partials: Vec<(usize, [[Over; 3]; 3], [Over; 3])> = Vec::new();
            for (k, d) in &l.dq {
                let d: [Over; 12] = read_all(d, &over, &at)?;
                let dr = rows(&d);
                partials.push((*k, std::array::from_fn(|i| std::array::from_fn(|j| dot(dr[i], r[j]))), [d[9], d[10], d[11]]));
            }
            for h in held(&l.of) {
                let (w, slides) = rigid[h].turns(&[on[9], on[10], on[11]]);
                partials.push((nq + h, w, slides));
            }
            for (k, w, slides) in &partials {
                let mut terms = work(w, arm, *slides);
                let size = terms.iter().fold(0.0, |s, x| add_up(s, mag(x.v)));
                if let Some((at_rest, along)) = rest.and_then(|at_rest| Some((at_rest, at_rest.along(*k)?))) {
                    let spun = work(&along.turns, std::array::from_fn(|i| x[i].sub(at_rest.origin[i])), along.slides);
                    if gap(sum(terms).m, sum(spun).m) > mul_up(ROUNDING, size) {
                        return None;
                    }
                    terms = std::array::from_fn(|i| terms[i].meet(spun[i]));
                }
                let share = sum(terms);
                f[*k] = f[*k].sub(share);
                middle[*k] = sub_o(middle[*k], share.m);
                scale[*k] = add_up(scale[*k], size);
            }
        }
        let noise = scale.iter().map(|s| mul_up(ROUNDING, *s)).collect();
        Some(Swept { f, mid: middle, mass, noise })
    }

    /// Which of `own_rows` bounds effort `a` over a step its drive stands still through: what the coordinates need, shared out,
    /// says nothing of it then. `Some(None)` where it moves all through it. No bound where it may stand still for a part of it,
    /// or where couplings load its joint.
    fn standing_over(&self, a: usize, over: &Ctx, at: &Ctx, r: f64) -> Option<Option<usize>> {
        if self.joints[a].is_none() {
            return Some(None);
        }
        let along: Vec<I> = self.actuators[a].along.iter().map(|n| Some(read(n, over, at)?.bound(r))).collect::<Option<_>>()?;
        if along.iter().any(|x| x.lo > 0.0 || x.hi < 0.0) {
            return Some(None);
        }
        let joint = self.joint(a).0;
        let still = along.iter().all(|x| x.lo == 0.0 && x.hi == 0.0) && !(0..self.couplings.len()).any(|c| self.reaches(c, joint));
        still.then(|| Some(self.own_place(a)))
    }

    pub(crate) fn effort_over(&self, plan: &Plan, step: (f64, f64)) -> Option<(I, I, f64)> {
        let sw = self.swept(step)?;
        let (r, over, at) = self.step_frames(step);
        let own = match plan.own {
            None => self.standing_over(plan.block.drives[plan.i], &over, &at, r)?,
            row => row,
        };
        if let Some(row) = own {
            let k = self.coords.len() + self.balances.len() + row;
            let wide = |x: I| add_o(x, I::new(-sw.noise[k], sw.noise[k]));
            return Some((wide(sw.f[k].bound(r)), wide(sw.mid[k]), sw.mass[k]));
        }
        if !plan.others.iter().all(|b| self.shares_over(b, &over, &at, r).is_some()) {
            return None;
        }
        let shares = self.shares_over(&plan.block, &over, &at, r)?;
        let (ways, by_mass) = match &plan.loss {
            Some(loss) => self.losses_over(loss, &sw, &over, &at, r)?,
            None => (vec![(vec![Over::ZERO; self.coords.len()], vec![0.0; self.coords.len()], true)], vec![0.0; self.coords.len()]),
        };
        let (mut bound, mut middle, mut mass): (Option<I>, Option<I>, f64) = (None, None, 0.0);
        let join = |a: Option<I>, b: I| Some(a.map_or(b, |a| hull(a, b)));
        for (split, (lost, lost_noise, lost_middle)) in shares.splits.iter().flat_map(|s| ways.iter().map(move |w| (s, w))) {
            let left: Vec<(Over, I, f64)> = plan
                .block
                .axes
                .iter()
                .enumerate()
                .map(|(j, &k)| {
                    let held = split.first.iter().zip(&shares.ratios).filter_map(|(e, row)| Some(row[j].mul((*e)?)));
                    let start = (sw.f[k].sub(lost[k]), sub_o(sw.mid[k], lost[k].m), add_up(sw.noise[k], lost_noise[k]));
                    held.fold(start, |(f, mid, noise), x| (f.sub(x), sub_o(mid, x.m), add_up(noise, mul_up(ROUNDING, mag(x.v)))))
                })
                .collect();
            let own = split.first[plan.i].unwrap_or(Over::ZERO);
            let row = &split.p[plan.i];
            let tau = row.iter().zip(&left).fold(own, |x, (p, (f, ..))| x.add(f.mul(*p)));
            let at = row.iter().zip(&left).fold(own.m, |x, (p, (_, mid, _))| add_o(x, mul_o(*mid, p.m)));
            let noise = row.iter().zip(&left).fold(mul_up(ROUNDING, mag(tau.v)), |x, (p, (_, _, n))| add_up(x, mul_up(mag(p.v), *n)));
            let moved = row.iter().zip(&plan.block.axes).fold(0.0, |x, (p, &k)| add_up(x, mul_up(mag(p.v), sw.mass[k])));
            let through = row.iter().zip(&plan.block.axes).fold(0.0, |x, (p, &k)| add_up(x, mul_up(mag(p.v), by_mass[k])));
            let wide = |x: I| add_o(x, I::new(-noise, noise));
            bound = join(bound, wide(tau.bound(r)));
            if split.middle && *lost_middle {
                middle = join(middle, wide(at));
            }
            mass = mass.max(add_up(moved, through));
        }
        let bound = bound?;
        Some((bound, middle.unwrap_or(bound), mass))
    }

    /// The effort at any moment of `step`, its bodies' masses anywhere in their proven bounds.
    pub(crate) fn effort_range(&self, plan: &Plan, step: (f64, f64)) -> Option<I> {
        self.effort_over(plan, step).map(|(e, _, mass)| add_o(e, I::new(-mass, mass)))
    }

    /// The rate of actuator `a`'s joint at any moment of `step`. None where its position is not shown to be continuous
    /// there: a step in it is a rate without bound, which the rate's formula, each side's own slope, drops.
    pub(crate) fn rate_range(&self, a: usize, step: (f64, f64)) -> Option<I> {
        let (radius, over, at) = self.step_frames(step);
        let act = &self.actuators[a];
        smooth(&act.drive, &over, &Ctx::new(0.0, self.params.clone()), step).then(|| read(&act.rate, &over, &at)).flatten().map(|x| x.bound(radius))
    }

    #[allow(clippy::type_complexity)]
    fn losses_over(&self, loss: &Loss, sw: &Swept, over: &Ctx, at: &Ctx, r: f64) -> Option<(Vec<(Vec<Over>, Vec<f64>, bool)>, Vec<f64>)> {
        let nq = self.coords.len();
        let n = loss.sites.len();
        let need = |b: usize| sw.f[nq + b];
        let held: Vec<Over> =
            loss.sites
                .iter()
                .map(|s| {
                    let lin = &s.lin;
                    let sum = lin.per_need.iter().enumerate().fold(Over::ZERO, |x, (b, &c)| x.add(need(b).times(I::point(c))));
                    let band = lin.per_need.iter().zip(&lin.lift1).enumerate().fold(lin.lift0, |x, (b, (&c, &l))| {
                        add_up(add_up(x, mul_up(l, mag(need(b).v))), mul_up(c.abs(), add_up(sw.noise[nq + b], mul_up(ROUNDING, mag(need(b).v)))))
                    });
                    if band.is_finite() { Some(sum.within(band).narrow(r)) } else { None }
                })
                .collect::<Option<_>>()?;
        let rates: Vec<Over> = loss.sites.iter().map(|s| Some(read(&s.lin.input.rate, over, at)?.times(s.unit))).collect::<Option<_>>()?;
        let weights: Vec<Vec<(usize, Over)>> =
            loss.sites.iter().map(|s| s.lin.input.along.iter().map(|(k, d)| Some((*k, read(d, over, at)?.times(s.unit)))).collect::<Option<_>>()).collect::<Option<_>>()?;
        let mut by_mass = vec![0.0; nq];
        for (j, w) in weights.iter().enumerate() {
            let x = loss.reach[j].iter().enumerate().fold(0.0, |x, (b, &y)| add_up(x, mul_up(y, sw.mass[nq + b])));
            for &(k, w) in w {
                by_mass[k] = add_up(by_mass[k], mul_up(x, mag(w.v)));
            }
        }
        let mut out = Vec::new();
        for (on, inverse) in loss.ways.iter().enumerate() {
            let enters = |j: usize| on >> j & 1 == 1;
            let fed: Vec<Over> = (0..n).map(|j| if enters(j) { held[j].times(loss.sites[j].share) } else { Over::ZERO }).collect();
            let Some(inverse) = inverse else {
                return None;
            };
            let x: Vec<Over> = inverse.iter().map(|row| row.iter().zip(&fed).fold(Over::ZERO, |x, (g, b)| x.add(g.mul(*b))).narrow(r)).collect();
            if x.iter().any(|v| !mag(v.v).is_finite()) {
                return None;
            }
            let total = |j: usize| loss.sites[j].gain.iter().fold(held[j], |t, &(k, g)| t.add(x[k].times(g)));
            let may = |j: usize, read: &dyn Fn(Over) -> I| {
                if loss.sites[j].holding {
                    return enters(j);
                }
                let p = mul_o(read(total(j)), read(rates[j]));
                if enters(j) { p.lo < 0.0 } else { p.hi >= 0.0 }
            };
            if !(0..n).all(|j| may(j, &|v: Over| v.bound(r))) {
                continue;
            }
            let middle = (0..n).all(|j| may(j, &|v: Over| v.m));
            let (mut lost, mut noise) = (vec![Over::ZERO; nq], vec![0.0; nq]);
            for j in 0..n {
                for &(k, w) in &weights[j] {
                    let by = x[j].mul(w);
                    lost[k] = lost[k].add(by);
                    noise[k] = add_up(noise[k], mul_up(ROUNDING * (n + 1) as f64, mag(by.v)));
                }
            }
            out.push((lost.into_iter().map(|x| x.narrow(r)).collect(), noise, middle));
        }
        (!out.is_empty()).then_some((out, by_mass))
    }

    fn shares_over(&self, b: &Block, over: &Ctx, at: &Ctx, r: f64) -> Option<Shares> {
        let ratios: Vec<Vec<Over>> = b
            .drives
            .iter()
            .map(|&d| {
                let x = &self.actuators[d];
                let scale = if x.turn { RAD } else { I::point(1.0) };
                b.axes.iter().map(|&k| Some(read(&x.along[k], over, at)?.times(scale))).collect::<Option<Vec<Over>>>()
            })
            .collect::<Option<_>>()?;
        let n = b.axes.len();
        if b.drives.len() == n {
            let p = invert((0..n).map(|k| ratios.iter().map(|row| row[k]).collect()).collect(), r)?;
            return Some(Shares { splits: vec![Split { p, first: vec![None; n], middle: true }], ratios });
        }
        let kinds: Vec<Kind> = b
            .drives
            .iter()
            .map(|&d| {
                let x = &self.actuators[d];
                let lo = read(&x.lo, over, at)?;
                if x.held() {
                    return Some(Kind::Held(lo));
                }
                let w = read(&x.hi, over, at)?.sub(lo).times(I::point(0.5)).narrow(r);
                Some(if w.v.lo > 0.0 {
                    Kind::Apart(w)
                } else if w.v.hi < 0.0 {
                    Kind::Crossed
                } else {
                    Kind::Either(w, lo)
                })
            })
            .collect::<Option<_>>()?;
        let either: Vec<usize> = (0..kinds.len()).filter(|&i| matches!(kinds[i], Kind::Either(..))).collect();
        if either.len() > MEETING {
            return None;
        }
        let splits = (0..1usize << either.len())
            .map(|met| {
                let (mut first, mut weights, mut middle) = (vec![None; kinds.len()], vec![Over::ZERO; kinds.len()], true);
                for (i, kind) in kinds.iter().enumerate() {
                    match *kind {
                        Kind::Apart(w) => weights[i] = w,
                        Kind::Crossed => {}
                        Kind::Held(lo) => first[i] = Some(lo),
                        Kind::Either(w, lo) if met >> either.iter().position(|&j| j == i).expect("one that may meet") & 1 == 1 => {
                            first[i] = Some(lo);
                            middle &= w.m.lo <= 0.0 && 0.0 <= w.m.hi;
                        }
                        Kind::Either(w, _) => weights[i] = positive(w),
                    }
                }
                Some(Split { p: weighted(&ratios, &weights, r)?, first, middle })
            })
            .collect::<Option<_>>()?;
        Some(Shares { ratios, splits })
    }

    fn inside(&self, a: usize, plan: &Plan, e: I, tol: f64, c: &Ctx) -> bool {
        let act = &self.actuators[a];
        let within = |over: &dyn Fn(&Num) -> I| {
            let apart = plan.limits.iter().map(|&b| &self.actuators[b]).all(|b| b.held() || over(&b.lo).hi <= over(&b.hi).lo);
            apart && e.lo > super::eased(over(&act.lo), tol).0 && e.hi < super::eased(over(&act.hi), tol).1
        };
        within(&|n| n.over(c)) || within(&|n| n.over_sides(c))
    }

    fn judge(&self, a: usize, tol: f64, plan: &Plan, step: (f64, f64)) -> Judged {
        let mid = span_mid(step);
        let fails = || self.point_effort(a, mid, tol).is_ok_and(|read| !read.holds);
        let Some((over, at, mass)) = self.effort_over(plan, step) else {
            return if fails() { Judged::Fails } else { Judged::Short };
        };
        // Only the modelled loads have interval bounds. Leave a step
        // unsettled if even the midpoint wire allowance consumes its margin.
        let mut uncertainty = I::new(-mass, mass);
        if self.wires_off.get(a).is_some_and(Option::is_some)
            && let Some([less, more]) = self.wire_effect(a, &self.read(mid))
        {
            uncertainty = add_o(uncertainty, I::new(-less, more));
        }
        let band = |x: I| add_o(x, uncertainty);
        let (_, over_ctx, at_ctx) = self.step_frames(step);
        if self.inside(a, plan, band(over), tol, &over_ctx) {
            return Judged::Proven;
        }
        if fails() {
            return Judged::Fails;
        }
        if !self.inside(a, plan, band(at), tol, &at_ctx) {
            return Judged::Short;
        }
        Judged::Open
    }

    pub(crate) fn bound_steps(&self, a: usize, tol: f64, plan: &Plan, steps: &Steps) -> Bounded {
        use rayon::prelude::*;
        let roots: Vec<(f64, f64)> = steps.ends.windows(2).map(|w| (w[0], w[1])).filter(|s| !steps.unchecked.contains(s)).collect();
        let mut leaves: Vec<Vec<((f64, f64), Judged)>> = vec![Vec::new(); roots.len()];
        let mut todo: Vec<((f64, f64), usize)> = roots.iter().copied().zip(0..).collect();
        let (mut room, mut failed, mut halved) = (MAX_STEPS, false, 0);
        // Keep halving past a crossing: a claim with accuracy may still hold there (MAX_STEPS caps work).
        while !todo.is_empty() && !ink_kernel::stop::reached() {
            let judged: Vec<Judged> = todo.par_iter().map(|&(s, _)| self.judge(a, tol, plan, s)).collect();
            let mut next = Vec::new();
            for ((s, i), j) in todo.drain(..).zip(judged) {
                let m = span_mid(s);
                if j == Judged::Open && room > 0 && s.0 < m && m < s.1 {
                    next.extend([((s.0, m), i), ((m, s.1), i)]);
                    (room, halved) = (room - 1, halved + 1);
                } else {
                    failed |= j == Judged::Fails;
                    leaves[i].push((s, j));
                }
            }
            todo = next;
        }
        for (s, i) in todo {
            leaves[i].push((s, Judged::Open));
        }
        let mut ends = steps.ends.clone();
        let (mut unsettled, mut proven) = (Vec::new(), 0);
        for (&root, pieces) in roots.iter().zip(&leaves) {
            if pieces.iter().all(|p| p.1 == Judged::Proven) {
                ends.extend(pieces.iter().flat_map(|p| [p.0.0, p.0.1]));
                proven += pieces.len();
            } else if pieces.iter().any(|p| p.1 == Judged::Fails) {
                ends.extend(pieces.iter().flat_map(|p| [p.0.0, p.0.1]));
                for &(s, j) in pieces {
                    if j == Judged::Proven {
                        proven += 1;
                    } else if j != Judged::Fails {
                        unsettled.push(s);
                    }
                }
            } else {
                unsettled.push(root);
            }
        }
        ends.sort_by(f64::total_cmp);
        ends.dedup();
        // Only unsettled pieces inside a loose root, so `loose` matches windows of `ends`.
        let loose = unsettled.iter().copied().filter(|u| steps.loose.iter().any(|s| u.0 >= s.0 && u.1 <= s.1)).collect();
        Bounded { steps: Steps { ends, unchecked: steps.unchecked.clone(), loose, strays: steps.strays.clone(), basis: steps.basis.clone() }, unsettled, proven, halved, failed }
    }

    #[cfg(test)]
    pub(crate) fn effort_bound(&self, a: usize, step: (f64, f64)) -> Result<(I, f64), String> {
        let plan = self.bounded(a)?;
        let (over, _, mass) = self.effort_over(&plan, step).ok_or("no bound over the step")?;
        Ok((over, mass))
    }
}
