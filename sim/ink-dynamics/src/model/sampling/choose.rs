#[cfg(test)]
use super::CHOSEN;
use super::{Chosen, OFF_LINE, REACTION_STEPS, SHARE, STEPS, Serve, Taylor, Tracked};
use crate::model::{Coordinate, Model, Moment, Num, V3};
use crate::steps::{MAX_STEPS, START_STEPS};
use ink_core::eval::{Ctx, span_mid};
use ink_core::v3::norm;
use ink_lang::Steps;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

impl Model {
    pub(super) fn choose(&self, (a, b): (f64, f64), serving: Option<&Serve>, eased: Option<(usize, f64)>) -> Chosen {
        #[cfg(test)]
        CHOSEN.set(CHOSEN.get() + 1);
        // A missing installation cannot be resolved by sampling its loads more finely.
        let serving = serving.filter(|s| self.missing_reaction_pretension(s.reaction).is_none());
        let serve = serving.map(|s| s.reaction);
        let available: Vec<usize> = (0..self.actuators.len()).filter(|&k| self.missing_effort_pretension(k).is_none()).collect();
        let found: Vec<usize> = available.iter().copied().filter(|&k| !self.actuators[k].coupled.is_empty()).collect();
        let tol = |k: usize| eased.filter(|e| e.0 == k).map_or(0.0, |e| e.1);
        let mut ends: Vec<f64> = (0..=START_STEPS).map(|k| if k == START_STEPS { b } else { a + (b - a) * (k as f64 / START_STEPS as f64) }).collect();
        let limits: Vec<&Num> = self.actuators.iter().flat_map(|x| [&x.lo, &x.hi]).collect();
        ends.extend(self.jumps(&limits, (a, b)).into_iter().flat_map(|s| [s.0, s.1]));
        ends.sort_by(f64::total_cmp);
        ends.dedup();
        let mut steps: Vec<(f64, f64)> = ends.windows(2).map(|w| (w[0], w[1])).collect();
        let shortest = (b - a) / MAX_STEPS as f64;
        let (mut unchecked, mut loose) = (Vec::new(), Vec::new());
        // Midpoint error bound: max|f''| h^2 / 8.
        let miss = |f2: f64, s: (f64, f64)| f2 * (s.1 - s.0) * (s.1 - s.0) / 8.0;
        let finest = |s: (f64, f64)| s.1 - s.0 <= shortest;
        let (mut resolved, mut decided, mut at_rest) = (vec![false; self.groups.len()], self.groups.is_empty(), Vec::new());
        let mut rest = vec![false; self.groups.len()];
        // Each step's Taylor bounds, kept while the step is: one a round leaves whole is bounded by the same tapes over the
        // same span the next round, to the same numbers, and those are most of a round's work once few steps still split.
        // Each tracked entry's orders over the step, then over its two halves.
        let taylor_at: Vec<usize> = self.tracked.iter().scan(0, |at, q| Some(std::mem::replace(at, *at + 3 * q.curvature.len()))).collect();
        let orders = taylor_at.last().zip(self.tracked.last()).map_or(0, |(at, q)| at + 3 * q.curvature.len());
        let mut taylors: HashMap<(u64, u64), Box<[Taylor]>> = HashMap::new();
        // Sound parent-step rate bounds inherited across splits: `parent_rates[child_key]` holds
        // the `kept[slot].1` values from `child`'s parent step (or `None` if not yet computed).
        let mut parent_rates: HashMap<(u64, u64), Arc<[Option<f64>]>> = HashMap::new();
        // Cache interval rates per unchanged step across Phase 1 rounds: `(coord rates, tracked rates)`.
        // Also propagate finite parent bounds across splits for inclusion-monotonic (non-`Num::S`) slots.
        let n_coord_rates = 4 * self.coords.len();
        let n_track_rates = self.tracked.len();
        let n_step_rates = n_coord_rates + n_track_rates;
        let mut slot_monotonic = Vec::with_capacity(n_step_rates);
        for c in &self.coords {
            slot_monotonic.push(!matches!(c.q, Num::S(..)));
            slot_monotonic.push(!matches!(c.dq, Num::S(..)));
            slot_monotonic.push(!matches!(c.ddq, Num::S(..)));
            slot_monotonic.push(!matches!(c.dddq, Num::S(..)));
        }
        for q in &self.tracked {
            slot_monotonic.push(q.rates.iter().all(|n| !matches!(n, Num::S(..))));
        }
        let mut step_rates: HashMap<(u64, u64), Box<[std::sync::OnceLock<Option<f64>>]>> = HashMap::new();
        let mut parent_step_rates: HashMap<(u64, u64), Arc<[Option<f64>]>> = HashMap::new();
        loop {
            let tracked: Vec<(usize, &Tracked)> = self
                .tracked
                .iter()
                .enumerate()
                .filter(|(_, q)| q.group.is_none_or(|g| resolved[g]) && (q.serves.is_empty() || serve.is_some_and(|r| q.serves.contains(&r))))
                .collect();
            let wanted: HashSet<(u64, u64)> = steps.iter().map(|s| (s.0.to_bits(), s.1.to_bits())).collect();
            taylors.retain(|k, _| wanted.contains(k));
            parent_rates.retain(|k, _| wanted.contains(k));
            step_rates.retain(|k, _| wanted.contains(k));
            parent_step_rates.retain(|k, _| wanted.contains(k));
            for k in wanted {
                taylors.entry(k).or_insert_with(|| (0..orders).map(|_| Default::default()).collect());
                step_rates.entry(k).or_insert_with(|| (0..n_step_rates).map(|_| Default::default()).collect());
            }
            let middles: Vec<Option<Ctx>> = steps.par_iter().map(|&s| self.ctx(span_mid(s)).ok()).collect();
            let at = |c: &Coordinate, x: &Ctx| (c.dq.at(x).abs(), c.ddq.at(x).abs());
            let peaks: Vec<(f64, f64)> =
                self.coords.iter().map(|c| middles.iter().flatten().map(|x| at(c, x)).fold((0.0f64, 0.0f64), |p, v| (p.0.max(v.0), p.1.max(v.1)))).collect();
            let moments: Vec<Ctx> = [a, b].into_iter().filter_map(|t| self.ctx(t).ok()).chain(middles.iter().flatten().cloned()).collect();
            let scales: Vec<f64> =
                tracked.par_iter().map(|(_, q)| q.unit.unwrap_or_else(|| moments.iter().flat_map(|m| q.values.iter().map(move |n| n.at(m).abs())).fold(0.0, f64::max))).collect();
            // Check cheap tracked entries (no Taylor curvature tapes) before expensive curvature entries:
            // once `want` is true, returning `(jump, true, unbounded)` early is bit-identical and skips
            // evaluating huge derivative tapes on steps already splitting.
            let check_order: Vec<usize> =
                (0..tracked.len()).filter(|&idx| tracked[idx].1.curvature.is_empty()).chain((0..tracked.len()).filter(|&idx| !tracked[idx].1.curvature.is_empty())).collect();
            let state = |(s, middle): ((f64, f64), &Option<Ctx>)| -> (bool, bool, bool) {
                // Halve toward where the solves solve, unless neither end does (then unchecked whole).
                if middle.is_none() {
                    return (false, self.ctx(s.0).is_ok() || self.ctx(s.1).is_ok(), false);
                }
                let (mut jump, mut want, mut unbounded) = (false, false, false);
                let key = (s.0.to_bits(), s.1.to_bits());
                let kept = &taylors[&key];
                let p_rates = parent_rates.get(&key);
                let cached = &step_rates[&key];
                let p_step = parent_step_rates.get(&key);
                let over_step = std::cell::OnceCell::new();
                let get_over = || over_step.get_or_init(|| self.step_ctx(s));
                let short = |bound: Option<f64>, scale: f64| bound.map(|b| miss(b, s) > SHARE * scale);
                let mut over = |r: Option<bool>| match r {
                    None => unbounded = true,
                    Some(w) => want |= w,
                };
                for (ci, (c, &(v, acc))) in self.coords.iter().zip(&peaks).enumerate() {
                    let base = 4 * ci;
                    let r_q =
                        if slot_monotonic[base] && p_step.and_then(|p| p[base]).is_some() { Some(0.0) } else { *cached[base].get_or_init(|| self.rate_in(&c.q, get_over(), s)) };
                    let r_dq = if slot_monotonic[base + 1] && p_step.and_then(|p| p[base + 1]).is_some() {
                        Some(0.0)
                    } else {
                        *cached[base + 1].get_or_init(|| self.rate_in(&c.dq, get_over(), s))
                    };
                    jump |= r_q.is_none() || r_dq.is_none();
                    let r_ddq = if slot_monotonic[base + 2] && p_step.and_then(|p| p[base + 2]).is_some_and(|pb| miss(pb, s) <= SHARE * v) {
                        Some(0.0)
                    } else {
                        *cached[base + 2].get_or_init(|| self.rate_in(&c.ddq, get_over(), s))
                    };
                    let r_dddq = if slot_monotonic[base + 3] && p_step.and_then(|p| p[base + 3]).is_some_and(|pb| miss(pb, s) <= SHARE * acc) {
                        Some(0.0)
                    } else {
                        *cached[base + 3].get_or_init(|| self.rate_in(&c.dddq, get_over(), s))
                    };
                    over(short(r_ddq, v));
                    over(short(r_dddq, acc));
                }
                if want {
                    return (jump, true, unbounded);
                }
                for &idx in &check_order {
                    let (i, q) = tracked[idx];
                    let scale = scales[idx];
                    let slot = n_coord_rates + i;
                    if slot_monotonic[slot] && p_step.and_then(|p| p[slot]).is_some_and(|pb| miss(pb, s) <= SHARE * scale) {
                        continue;
                    }
                    let bound = *cached[slot].get_or_init(|| {
                        let ov = get_over();
                        q.rates.iter().try_fold(0.0f64, |m, n| Some(m.max(self.rate_in(n, ov, s)?)))
                    });
                    match short(bound, scale) {
                        None => unbounded = true,
                        Some(true) => {
                            if q.curvature.is_empty() {
                                return (jump, true, unbounded);
                            }
                            use ink_core::interval::mul_up;
                            let width = (s.1 - s.0).next_up();
                            let factor = mul_up(mul_up(width, 0.125), width);
                            // The step whole, then its two halves: each piece's orders in a slot of their own.
                            let orders = q.curvature.len();
                            let whole_lo = taylor_at[i];
                            let fits = |piece, at: usize| {
                                let lo = whole_lo + at * orders;
                                let kept_slice = &kept[lo..lo + orders];
                                // For `at == 0`, inherit parent's whole-step rates; for the finest halves
                                // (`at == 1, 2`), inherit this step's whole-step rates (`at == 0`) or parent's.
                                if at == 0 {
                                    let p_slice = p_rates.map(|pr| &pr[whole_lo..whole_lo + orders]);
                                    q.curvature_fits(piece, &self.params, kept_slice, p_slice, |bound| mul_up(bound, factor) <= SHARE * scale)
                                } else {
                                    let mut half_p = [None; 8];
                                    let mut any = false;
                                    for k in 0..orders.min(8) {
                                        let v = kept[whole_lo + k].1.get().copied().flatten().or_else(|| p_rates.and_then(|pr| pr[whole_lo + k]));
                                        if v.is_some() {
                                            half_p[k] = v;
                                            any = true;
                                        }
                                    }
                                    let p_slice = (any && orders <= 8).then_some(&half_p[..orders]);
                                    q.curvature_fits(piece, &self.params, kept_slice, p_slice, |bound| mul_up(bound, factor) <= SHARE * scale)
                                }
                            };
                            let half = span_mid(s);
                            if !(fits(s, 0) || finest(s) && fits((s.0, half), 1) && fits((half, s.1), 2)) {
                                return (jump, true, unbounded);
                            }
                        }
                        Some(false) => {}
                    }
                }
                (jump, want, unbounded)
            };
            let states: Vec<(bool, bool, bool)> = steps.par_iter().copied().zip(&middles).map(state).collect();
            let (next, _, split) = self.split(&steps, shortest, |i| {
                let (jump, want, unbounded) = states[i];
                jump || want || unbounded
            });
            if split {
                // Propagate finite parent rate bounds to newly split halves (sharing one Arc per split parent).
                let mut prev_i = 0usize;
                let mut last_pk: Option<(u64, u64)> = None;
                let mut last_curv: Option<Arc<[Option<f64>]>> = None;
                let mut last_sr: Option<Arc<[Option<f64>]>> = None;
                for &ns in &next {
                    while prev_i < steps.len() && steps[prev_i].1 <= ns.0 {
                        prev_i += 1;
                    }
                    if prev_i < steps.len() && steps[prev_i] != ns {
                        let pk = (steps[prev_i].0.to_bits(), steps[prev_i].1.to_bits());
                        let ck = (ns.0.to_bits(), ns.1.to_bits());
                        if last_pk != Some(pk) {
                            last_pk = Some(pk);
                            last_curv = if orders > 0 {
                                let parent_k = &taylors[&pk];
                                let gp = parent_rates.get(&pk);
                                let mut inherited = vec![None; orders];
                                let mut any = false;
                                for slot in 0..orders {
                                    let v = parent_k[slot].1.get().copied().flatten().or_else(|| gp.and_then(|g| g[slot]));
                                    if v.is_some() {
                                        inherited[slot] = v;
                                        any = true;
                                    }
                                }
                                any.then(|| Arc::from(inherited))
                            } else {
                                None
                            };
                            last_sr = if n_step_rates > 0 {
                                let parent_s = &step_rates[&pk];
                                let gp = parent_step_rates.get(&pk);
                                let mut inherited = vec![None; n_step_rates];
                                let mut any = false;
                                for slot in 0..n_step_rates {
                                    if !slot_monotonic[slot] {
                                        continue;
                                    }
                                    let v = parent_s[slot].get().copied().flatten().or_else(|| gp.and_then(|g| g[slot]));
                                    if v.is_some() {
                                        inherited[slot] = v;
                                        any = true;
                                    }
                                }
                                any.then(|| Arc::from(inherited))
                            } else {
                                None
                            };
                        }
                        if let Some(ref arc) = last_curv {
                            parent_rates.insert(ck, arc.clone());
                        }
                        if let Some(ref arc) = last_sr {
                            parent_step_rates.insert(ck, arc.clone());
                        }
                    }
                }
            }
            if !split {
                if !decided {
                    decided = true;
                    (resolved, at_rest) = self.round_enough(&steps, (a, b), serve);
                    rest = resolved.iter().map(|r| !r).collect();
                    if resolved.contains(&true) {
                        self.drop_unused_moments([a, b].into_iter().chain(steps.iter().map(|&s| span_mid(s))).map(f64::to_bits), &vec![true; self.groups.len()]);
                        continue;
                    }
                }
                for (&s, &(jump, want, _)) in steps.iter().zip(&states) {
                    if jump && self.coords.iter().any(|c| self.may_jump(&c.q, s) || self.may_jump(&c.dq, s)) {
                        unchecked.push(s);
                    } else if s.0.next_up() < s.1 && (want || jump && !finest(s)) {
                        loose.push(s);
                    }
                }
                if !unchecked.is_empty() && !self.groups.is_empty() {
                    let drop_ts = unchecked.iter().filter(|s| s.0 < s.1).map(|&s| span_mid(s).to_bits()).filter(|&t| t != a.to_bits() && t != b.to_bits());
                    self.drop_unused_moments(drop_ts, &rest);
                }
                break;
            }
            steps = next;
        }
        drop(taylors);
        loop {
            let live: Vec<usize> = (0..steps.len()).filter(|&j| !unchecked.contains(&steps[j])).collect();
            let moments: Vec<(f64, usize)> = std::iter::once((a, 0)).chain(live.iter().map(|&j| (span_mid(steps[j]), j))).chain([(b, steps.len() - 1)]).collect();
            let at: Vec<Arc<Moment>> = moments.par_iter().map(|&(t, _)| self.moment(t, &rest)).collect();
            #[cfg(test)]
            self.note_peak_moments();
            let (moments, at): (Vec<(f64, usize)>, Vec<Arc<Moment>>) = moments.into_iter().zip(at).filter(|(_, m)| m.unsolved.is_none()).unzip();
            let mut series: Vec<(Vec<f64>, Vec<f64>)> = match found.is_empty() {
                false => found.iter().map(|&k| at.iter().map(|m| (m.effort[k], m.noise[k])).unzip()).collect(),
                true => (0..self.coords.len()).filter(|&k| self.missing_pretension(&[k]).is_none()).map(|k| at.iter().map(|m| (m.f[k], m.noise_f[k])).unzip()).collect(),
            };
            if let Some(s) = serving {
                let read: Vec<(V3, V3, (f64, f64))> = at
                    .iter()
                    .map(|m| {
                        let (f, mo) = s.wrench(m);
                        (f, mo, m.reactions[s.reaction].noise)
                    })
                    .collect();
                for c in 0..6 {
                    series.push(read.iter().map(|x| if c < 3 { (x.0[c], x.2.0) } else { (x.1[c - 3], x.2.1) }).unzip());
                }
            }
            let mut bent: HashSet<usize> = HashSet::new();
            for (v, noise) in &series {
                let peak = v.iter().fold(0.0f64, |p, x| p.max(x.abs()));
                for i in 1..v.len().saturating_sub(1) {
                    let (t0, t1, t2) = (moments[i - 1].0, moments[i].0, moments[i + 1].0);
                    let line = v[i - 1] + (v[i + 1] - v[i - 1]) * (t1 - t0) / (t2 - t0);
                    let floor = (OFF_LINE * peak).max(noise[i - 1]).max(noise[i]).max(noise[i + 1]);
                    if !((v[i] - line).abs() <= floor) {
                        bent.extend([moments[i - 1].1, moments[i].1, moments[i + 1].1]);
                    }
                }
            }
            for (&(t, j), m) in moments.iter().zip(&at) {
                let s = steps[j];
                if t == span_mid(s) && found.iter().any(|&k| m.eased_margin(k, tol(k)) >= 0.0 && self.rating_dip(k, s, m.effort[k], tol(k))) {
                    bent.insert(j);
                }
            }
            if let Some(serve) = serving {
                let peak = at.iter().map(|m| norm(serve.wrench(m).0)).fold(0.0f64, f64::max);
                let floor = at.iter().map(|m| m.reactions[serve.reaction].noise.0).fold(OFF_LINE * peak, f64::max);
                let wide: Vec<usize> = live
                    .par_iter()
                    .copied()
                    .filter(|&j| {
                        let s = steps[j];
                        let band: f64 = self.unknown_shakes(serve.reaction, &self.step_ctx(s), &Ctx::new(span_mid(s), self.params.clone())).iter().map(|x| x.0).sum();
                        !(band <= floor)
                    })
                    .collect();
                bent.extend(wide);
            }
            drop(at);
            let (next, superseded, split) = self.split(&steps, shortest, |i| bent.contains(&i));
            if !split {
                for (_, &s) in steps.iter().enumerate().filter(|(i, s)| bent.contains(i) && !finest(**s)) {
                    if !loose.contains(&s) {
                        loose.push(s);
                    }
                }
                break;
            }
            self.drop_unused_moments(superseded, &rest);
            steps = next;
        }
        for &s in &steps {
            if loose.contains(&s) || unchecked.contains(&s) || s.0.next_up() >= s.1 {
                continue;
            }
            let m = self.moment(span_mid(s), &rest);
            if m.unsolved.is_none() && available.iter().any(|&k| self.limit_undecided(k, s, m.effort[k], tol(k))) {
                loose.push(s);
            }
        }
        steps = self.turns(steps, (a, b), &rest, &mut loose, &unchecked, serving);
        for s in steps.iter().map(|&s| (s, span_mid(s))).chain([((a, a), a), ((b, b), b)]) {
            if !unchecked.contains(&s.0) && self.ctx(s.1).is_err() {
                loose.retain(|&l| l != s.0);
                unchecked.push(s.0);
            }
        }
        // ink reads no time under 1e-100 but 0: such an end is merged with the next step.
        let unread = |t: f64| t != 0.0 && t.abs() < 1e-100;
        let mut merged: Vec<(f64, f64)> = Vec::with_capacity(steps.len());
        for &s in &steps {
            match merged.last_mut() {
                Some(last) if unread(last.1) => {
                    let whole = (last.0, s.1);
                    for list in [&mut unchecked, &mut loose] {
                        if list.contains(last) || list.contains(&s) {
                            list.retain(|x| *x != *last && *x != s);
                            list.push(whole);
                        }
                    }
                    *last = whole;
                }
                _ => merged.push(s),
            }
        }
        let steps = merged;
        let mut ends = vec![a];
        ends.extend(steps.iter().map(|s| s.1));
        let mut basis = match at_rest.is_empty() {
            true => STEPS.to_string(),
            false => format!("{STEPS}; {}", at_rest.join("; ")),
        };
        if serving.is_some() {
            basis = format!("{basis}; {REACTION_STEPS}");
        }
        if !self.made_round.is_empty() {
            let each: Vec<String> = self.made_round.iter().map(|m| format!("{} ({:.3e} g mm, {:.3e} g mm2)", m.body, m.first, m.second)).collect();
            basis = format!(
                "{basis}; spinning bodies whose departure from round lies within what their measure is known to (twice what its last refinement moved \
                 its first moments, its second): read round there, the measure's error being no imbalance, and an imbalance under that is unknown, so a \
                 reaction that carries one is known only to what such an imbalance would add at its spin: {}",
                each.join(", ")
            );
        }
        let nq = self.coords.len();
        let bounds: Vec<Vec<f64>> = match rest.contains(&true) {
            false => vec![vec![0.0; nq]; steps.len()],
            true => self.bounds(&steps, &rest).into_iter().map(|per| per.iter().fold(vec![0.0; nq], |s, d| s.iter().zip(d).map(|(x, y)| x + y).collect())).collect(),
        };
        let bounds = bounds.into_iter().zip(&steps).map(|(b, &st)| b.iter().zip(self.unknown_moves(&self.step_ctx(st))).map(|(x, y)| x + y).collect()).collect();
        Chosen { steps: Steps { ends, unchecked, loose, basis }, rest, bounds }
    }
}
