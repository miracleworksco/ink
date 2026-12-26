use super::{SHARE, Serve, worst};
use crate::model::{Model, Moment};
use crate::steps::MAX_STEPS;
use ink_core::eval::{Ctx, span_mid};
use ink_core::v3::norm;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

impl Model {
    pub(super) fn turns(
        &self,
        mut steps: Vec<(f64, f64)>,
        (a, b): (f64, f64),
        rest: &[bool],
        loose: &mut Vec<(f64, f64)>,
        unchecked: &[(f64, f64)],
        serving: Option<&Serve>,
    ) -> Vec<(f64, f64)> {
        let ts: Vec<f64> = std::iter::once(a).chain(steps.iter().filter(|s| !unchecked.contains(s)).map(|&s| span_mid(s))).chain([b]).collect();
        let at: Vec<Arc<Moment>> = ts.par_iter().map(|&t| self.moment(t, rest)).collect();
        if at.iter().any(|m| m.unsolved.is_some()) {
            return steps;
        }
        #[derive(Clone, Copy)]
        enum Series {
            Effort(usize),
            Lower(usize),
            Upper(usize),
            Reaction,
        }
        let series: Vec<_> = match serving {
            Some(_) => vec![Series::Reaction; 6],
            None => (0..self.actuators.len())
                .filter(|&k| !self.actuators[k].coupled.is_empty() && !self.commanded(k))
                .flat_map(|k| [Series::Effort(k), Series::Lower(k), Series::Upper(k)])
                .collect(),
        };
        let read = |series, m: &Moment| match series {
            Series::Effort(k) => m.effort[k],
            Series::Lower(k) => m.effort[k] - m.lo[k],
            Series::Upper(k) => m.hi[k] - m.effort[k],
            Series::Reaction => unreachable!("reactions read once per moment via read_all"),
        };
        let read_all = |m: &Moment| -> Arc<[f64]> {
            if let Some(s) = serving {
                let (f, mo) = s.wrench(m);
                Arc::from([f[0], f[1], f[2], mo[0], mo[1], mo[2]])
            } else {
                series.iter().map(|&f| read(f, m)).collect()
            }
        };
        let at_vals: Vec<Arc<[f64]>> = at.iter().map(|m| read_all(m)).collect();
        let mut brackets = Vec::new();
        for (j, &field) in series.iter().enumerate() {
            let v: Vec<f64> = at_vals.iter().map(|vals| vals[j]).collect();
            if v.iter().any(|x| !x.is_finite()) {
                continue;
            }
            let (hi, lo) = (v.iter().copied().fold(f64::NEG_INFINITY, f64::max), v.iter().copied().fold(f64::INFINITY, f64::min));
            let margin = matches!(field, Series::Lower(_) | Series::Upper(_));
            let peak = match field {
                Series::Lower(k) | Series::Upper(k) => at.iter().map(|m| m.effort[k].abs()).fold(0.0, f64::max),
                _ => hi.abs().max(lo.abs()),
            };
            let near = 8.0 * SHARE * peak;
            for i in 1..v.len() - 1 {
                let up = !margin && v[i] > v[i - 1] && v[i] >= v[i + 1] && v[i] >= hi - near;
                let down = v[i] < v[i - 1] && v[i] <= v[i + 1] && v[i] <= lo + near;
                if up || down {
                    brackets.push((j, ts[i - 1], ts[i + 1], down));
                }
            }
        }
        // Each probe's every series at once: one actuator's series, and those of actuators on one train, turn
        // back together, so their searches probe the same moments. Their values are kept, not the moments
        // (a full robot model, every part weighed: 34,000 of the 42,000 moments its choice held). Per-moment OnceLock
        // ensures parallel searches on the same timestamp evaluate Serve::frame at most once.
        let read_probe = |t: f64, p: &crate::model::inverse::ProbeValues| -> Arc<[f64]> {
            if let Some(s) = serving {
                let w = &p.reactions[s.reaction];
                let (f, mo) = match s.frame {
                    Some(frame) => w.in_frame(&frame(t)),
                    None => w.local(),
                };
                Arc::from([f[0], f[1], f[2], mo[0], mo[1], mo[2]])
            } else {
                series
                    .iter()
                    .map(|&f| match f {
                        Series::Effort(k) => p.effort[k],
                        Series::Lower(k) => p.effort[k] - p.lo[k],
                        Series::Upper(k) => p.hi[k] - p.effort[k],
                        Series::Reaction => unreachable!("reactions read once per moment via read_probe"),
                    })
                    .collect()
            }
        };
        let probed: std::sync::Mutex<HashMap<u64, Arc<std::sync::OnceLock<Option<Arc<[f64]>>>>>> = Default::default();
        let found: Vec<(f64, f64)> = brackets
            .par_iter()
            .filter_map(|&(j, t0, t2, falling)| {
                let h = 1e-6 * (t2 - t0);
                let value = |t: f64| {
                    let cell = probed.lock().unwrap().entry(t.to_bits()).or_insert_with(|| Arc::new(std::sync::OnceLock::new())).clone();
                    let all = cell.get_or_init(|| self.probe_nominal(t, rest).map(|p| read_probe(t, &p))).clone();
                    all.map(|v| v[j])
                };
                // The two probes of a rate are apart, so found at once: each search is otherwise a chain of moments one after
                // another, and a few searches leave the other threads idle. They are `h` to each side, so where the rate
                // turns is looked for no nearer than a thousandth of that.
                let rate = |t: f64| match rayon::join(|| value((t + h).max(t.next_up()).min(b)), || value((t - h).min(t.next_down()).max(a))) {
                    (Some(p), Some(q)) => p - q,
                    _ => f64::NAN,
                };
                let t = crate::steps::turn_back_near(t0, t2, falling, rate);
                (t > t0 && t < t2 && value(t).is_some()).then_some((t, crate::steps::NEAR * (t2 - t0)))
            })
            .collect();
        // An effort and its margins to its limits turn back together: turns no further apart than each is told to are one.
        let mut kept: Vec<f64> = Vec::new();
        for (t, near) in found {
            if kept.iter().any(|k| (k - t).abs() <= 2.0 * near) {
                continue;
            }
            kept.push(t);
            let (lo, hi) = (t.next_down().max(a), t.next_up().min(b));
            let first = steps.partition_point(|s| s.1 <= lo);
            let last = steps.partition_point(|s| s.0 < hi);
            let across = &steps[first..last];
            if across.is_empty() || across.iter().any(|s| span_mid(*s) == t || loose.contains(s) || unchecked.contains(s)) {
                continue;
            }
            // A reaction's refinement may already fill the grid; its isolated extremes never split further.
            if serving.is_none() && steps.len() + 3 - across.len() > MAX_STEPS {
                loose.extend_from_slice(across);
                continue;
            }
            let (left, right) = (across[0].0, across[across.len() - 1].1);
            steps.splice(first..last, [(left, lo), (lo, hi), (hi, right)].into_iter().filter(|s| s.0 < s.1));
        }
        steps
    }

    pub(super) fn round_enough(&self, steps: &[(f64, f64)], (a, b): (f64, f64), serve: Option<usize>, room: f64) -> (Vec<bool>, Vec<String>) {
        let n = self.groups.len();
        let per = self.bounds(steps, &vec![true; n]);
        let moments: Vec<(f64, usize)> = [(a, 0), (b, steps.len() - 1)].into_iter().chain(steps.iter().enumerate().map(|(j, &s)| (span_mid(s), j))).collect();
        let at: Vec<Arc<Moment>> = moments.par_iter().map(|&(t, _)| self.moment(t, &vec![true; n])).collect();
        #[cfg(test)]
        self.note_peak_moments();

        let deps: Vec<(f64, f64, f64)> = (0..n).map(|g| self.departure(&self.groups[g])).collect();
        let carried: Vec<bool> = (0..n).map(|g| deps[g] != (0.0, 0.0, 0.0) && self.balances.iter().any(|b| self.carries(b.reaction, g))).collect();
        let any_carried = carried.iter().any(|&c| c);

        let found: Vec<usize> = (0..self.actuators.len()).filter(|&k| !self.actuators[k].coupled.is_empty()).collect();
        let claimed = !found.is_empty();
        let names: Vec<String> = match claimed {
            false => self.coords.iter().map(|c| c.name.clone()).collect(),
            true => found.iter().map(|&a| self.actuators[a].path.clone()).collect(),
        };
        let ns = names.len();
        let lines = at.iter().map(|m| m.tensions.len()).max().unwrap_or(0);
        let allowed_t: Vec<f64> = (0..lines)
            .map(|l| at.iter().fold(0.0f64, |p, m| p.max(SHARE * m.tensions.get(l).map_or(0.0, |x| x.abs())).max(m.tension_noise.get(l).copied().unwrap_or(0.0))))
            .collect();
        let allowed: Vec<f64> = match claimed {
            false => (0..ns).map(|k| at.iter().fold(0.0f64, |p, m| p.max(SHARE * m.f[k].abs()).max(m.noise_f[k]))).collect(),
            true => found.iter().map(|&a| at.iter().fold(0.0f64, |p, m| p.max(SHARE * m.effort[a].abs()).max(m.noise[a]))).collect(),
        };

        // Group g's departure on what joint r carries, over step j.
        let at_joint = |r: usize, g: usize, j: usize| match self.carries(r, g) && deps[g] != (0.0, 0.0, 0.0) {
            false => Vec::new(),
            true => {
                let (gr, at) = (&self.groups[g], Ctx::new(span_mid(steps[j]), self.params.clone()));
                let (f, mo, _) = gr.shakes(deps[g], &self.step_ctx(steps[j]), self.gravity);
                vec![(f, mo, std::array::from_fn(|k| gr.turn.frame[9 + k].at(&at)))]
            }
        };
        let series_move = |m: &Moment, base: &[f64], reach: Option<&crate::model::Reach>, s: usize, (g, j): (usize, usize)| -> f64 {
            let rf = reach.map(|r| r.f.as_slice());
            match claimed {
                false => base[s] + rf.and_then(|r| r.get(s).copied()).unwrap_or(0.0),
                true => {
                    let along: f64 = match rf {
                        Some(rf) => m.pm[found[s]].iter().zip(base).zip(rf).map(|((p, &b), &r)| p.abs() * (b + r)).sum(),
                        None => m.pm[found[s]].iter().zip(base).map(|(p, &b)| p.abs() * (b + 0.0)).sum(),
                    };
                    match m.joints[found[s]].is_empty() {
                        true => along,
                        false => along + self.shaken_joints(m, found[s], |r| at_joint(r, g, j), reach.map_or(&[], |r| r.r.as_slice())),
                    }
                }
            }
        };

        // Stream coupled reaches per moment into the per-group worst bounds instead of materializing
        // `moments × groups` Reach allocations (~1 GB on a full robot model with every part weighed).
        struct Acc {
            most: Vec<f64>,
            most_t: Vec<f64>,
            through: Vec<(f64, f64)>,
            reaches: Vec<bool>,
        }
        let empty = || Acc {
            most: vec![0.0; n * ns],
            most_t: vec![0.0; n * lines],
            through: vec![(0.0, 0.0); if serve.is_some() { n } else { 0 }],
            reaches: vec![false; if serve.is_some() { n } else { 0 }],
        };
        let acc = at
            .par_iter()
            .zip(&moments)
            .fold(empty, |mut acc, (m, &(_, j))| {
                let over = any_carried.then(|| self.step_ctx(steps[j]));
                for g in 0..n {
                    let reach = carried[g].then(|| {
                        let over = over.as_ref().unwrap();
                        self.spread(m, &[(g, self.groups[g].shakes(deps[g], over, self.gravity))])
                    });
                    let base = &per[j][g];
                    let row = &mut acc.most[g * ns..(g + 1) * ns];
                    for s in 0..ns {
                        row[s] = worst(row[s], series_move(m, base, reach.as_ref(), s, (g, j)));
                    }
                    if let Some(reach) = &reach {
                        let trow = &mut acc.most_t[g * lines..(g + 1) * lines];
                        for (dst, &val) in trow.iter_mut().zip(&reach.t) {
                            *dst = worst(*dst, val);
                        }
                        if let Some(r) = serve {
                            let rr = reach.r[r];
                            acc.through[g] = (worst(acc.through[g].0, rr.0), worst(acc.through[g].1, rr.1));
                            acc.reaches[g] |= rr != (0.0, 0.0);
                        }
                    }
                }
                acc
            })
            .reduce(empty, |mut a, b| {
                for (x, y) in a.most.iter_mut().zip(&b.most) {
                    *x = worst(*x, *y);
                }
                for (x, y) in a.most_t.iter_mut().zip(&b.most_t) {
                    *x = worst(*x, *y);
                }
                for (x, y) in a.through.iter_mut().zip(&b.through) {
                    *x = (worst(x.0, y.0), worst(x.1, y.1));
                }
                for (x, y) in a.reaches.iter_mut().zip(&b.reaches) {
                    *x |= *y;
                }
                a
            });

        let most_t = |g: usize, l: usize| acc.most_t[g * lines + l];
        let mut used_t = vec![0.0; lines];
        let most = |g: usize, s: usize| acc.most[g * ns + s];
        // (Of the efforts that are found: one in a belt loop of unknown pretension says nothing of how much a spin moves.)
        let is_found: Vec<bool> = (0..ns).map(|s| !claimed || at.iter().any(|m| m.effort[found[s]].is_finite())).collect();
        let share = |g: usize| (0..ns).filter(|&s| is_found[s]).map(|s| most(g, s) / allowed[s]).fold(0.0, worst);
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&x, &y| share(x).total_cmp(&share(y)));
        let candidates: Vec<usize> = order.into_iter().filter(|&g| self.groups[g].effort && !self.groups[g].turn.solved()).collect();
        // Steps keeping a rotation within 1% (|R''| <= w^2 + |alpha|) are at most
        // sqrt(8 * 1% / (w^2 + |alpha|)) long; halving lands each between that and half of it: how many each step is cut
        // into for group g and for what has `taken` them already.
        let cut = |g: usize, taken: &[f64]| -> Vec<f64> {
            let turn = &self.groups[g].turn;
            let of = |(&s, &taken): (&(f64, f64), &f64)| {
                let over = self.step_ctx(s);
                let [w, al] = [&turn.rate, &turn.acc].map(|n| ink_core::interval::mag(n.over(&over)));
                worst(taken, 2.0 * (s.1 - s.0) * ((w * w + al) / (8.0 * SHARE)).sqrt())
            };
            steps.iter().zip(taken).map(of).collect()
        };
        let fits = |cut: &[f64]| cut.iter().sum::<f64>() <= room;
        // The steps to be had go to the spins that move an effort most, and one they do not reach is past them.
        let mut taken = vec![1.0; steps.len()];
        let mut is_past = vec![false; candidates.len()];
        for (&g, past) in candidates.iter().zip(&mut is_past).rev() {
            let with = cut(g, &taken);
            *past = !fits(&with);
            if !*past {
                taken = with;
            }
        }
        let need_sum = claimed && is_past.iter().any(|&p| p);
        let mut used: Vec<f64> = vec![0.0; ns];
        let mut sum: Vec<Vec<f64>> = if need_sum { vec![vec![0.0; at.len()]; ns] } else { Vec::new() };
        let margin_abs: Vec<Vec<f64>> = if need_sum { found.iter().map(|&a| at.iter().map(|m| m.margin(a).abs()).collect()).collect() } else { Vec::new() };
        let group_moves = |g: usize| -> Vec<Vec<f64>> {
            let rows: Vec<Vec<f64>> = at
                .par_iter()
                .zip(&moments)
                .map(|(m, &(_, j))| {
                    let reach = carried[g].then(|| self.spread(m, &[(g, self.groups[g].shakes(deps[g], &self.step_ctx(steps[j]), self.gravity))]));
                    let base = &per[j][g];
                    (0..ns).map(|s| series_move(m, base, reach.as_ref(), s, (g, j))).collect()
                })
                .collect();
            (0..ns).map(|s| rows.iter().map(|r| r[s]).collect()).collect()
        };
        let mut resolved: Vec<bool> = self.groups.iter().map(|g| g.effort).collect();
        let mut said = Vec::new();
        for (g, past_g) in candidates.into_iter().zip(is_past) {
            let small = (0..ns).all(|s| used[s] + most(g, s) <= allowed[s]) && (0..lines).all(|l| used_t[l] + most_t(g, l) <= allowed_t[l]);
            let mut moves_g: Option<Vec<Vec<f64>>> = None;
            let ok = if small {
                true
            } else if claimed && past_g {
                let mv = group_moves(g);
                // One effort not found, as in a belt loop of unknown pretension, has no margin, and says nothing of the others.
                let ok = (0..ns).all(|s| sum[s].iter().zip(&mv[s]).zip(&margin_abs[s]).all(|((&u, &x), &m)| u + x < if m.is_nan() { f64::INFINITY } else { m }));
                moves_g = Some(mv);
                ok
            } else {
                false
            };
            if !ok {
                continue;
            }
            resolved[g] = false;
            (0..lines).for_each(|l| used_t[l] += most_t(g, l));
            for s in 0..ns {
                used[s] += most(g, s);
            }
            if need_sum {
                let mv = moves_g.unwrap_or_else(|| group_moves(g));
                for s in 0..ns {
                    for (u, &x) in sum[s].iter_mut().zip(&mv[s]) {
                        *u += x;
                    }
                }
            }
            let gr = &self.groups[g];
            let (h, d2, d1) = deps[g];
            let others: Vec<&str> = gr.members.iter().map(|m| m.0.as_str()).filter(|m| *m != gr.turn.link).collect();
            let with = if others.is_empty() { String::new() } else { format!(" with {}", others.join(", ")) };
            let by: Vec<String> = (0..ns).map(|s| most(g, s)).map(|m| if m == 0.0 { "0".into() } else { format!("{m:.2e}") }).collect();
            said.push(format!("{}{with} ({h:.3}, {:.3}): {}", gr.turn.link, d2.hypot(d1), by.join(", ")));
        }
        if !said.is_empty() {
            said[0] = format!(
                "read with the spin at rest and their mass round about its axis, the bodies spinning with each link, by their departure from round (g mm \
                 of mass off its axis, g mm2 of inertia not round about it) and the most it moves each effort ({}, in its units) over the span: {}",
                names.join(", "),
                said[0]
            );
        }
        if let Some(r) = serve {
            let allowed = at.iter().fold((0.0f64, 0.0f64), |p, m| {
                let w = &m.reactions[r];
                let (f, mo) = w.local();
                (p.0.max(SHARE * norm(f)).max(w.noise.0), p.1.max(SHARE * norm(mo)).max(w.noise.1))
            });
            let most = |g: usize| {
                let gr = &self.groups[g];
                let dep = deps[g];
                let own = match self.carries(r, g) {
                    false => (0.0, 0.0),
                    true => steps.iter().fold((0.0f64, 0.0f64), |p, &s| {
                        let (f, mo, _) = gr.shakes(dep, &self.step_ctx(s), self.gravity);
                        let at = Ctx::new(span_mid(s), self.params.clone());
                        let arm = norm(std::array::from_fn(|k| gr.turn.frame[9 + k].at(&at) - self.reactions[r].frame[9 + k].at(&at)));
                        (worst(p.0, f), worst(p.1, mo + arm * f))
                    }),
                };
                let through = acc.through[g];
                (own.0 + through.0, own.1 + through.1)
            };
            let reaches = |g: usize| self.carries(r, g) || acc.reaches[g];
            let mut carried: Vec<(usize, (f64, f64))> = (0..n).filter(|&g| reaches(g) && !self.groups[g].turn.solved()).map(|g| (g, most(g))).collect();
            carried.sort_by(|x, y| (x.1.0 / allowed.0).max(x.1.1 / allowed.1).total_cmp(&(y.1.0 / allowed.0).max(y.1.1 / allowed.1)));
            let mut used = (0.0, 0.0);
            let mut held = Vec::new();
            for (g, (f, mo)) in carried {
                let small = used.0 + f <= allowed.0 && used.1 + mo <= allowed.1;
                resolved[g] = !small && fits(&cut(g, &vec![0.0; steps.len()]));
                if !resolved[g] {
                    used = (used.0 + f, used.1 + mo);
                    held.push(format!("{} ({f:.4} N, {mo:.4} N mm)", self.groups[g].turn.link));
                }
            }
            if !held.is_empty() {
                said.push(format!(
                    "for this reaction, the groups it carries read at rest, round, each with the most its departure from round moves the reaction's force and its \
                     moment about the reaction's frame's origin over the span: {}; its claims hold where they hold for every value within that band and fail \
                     at a moment's real value",
                    held.join(", ")
                ));
            }
        }
        (resolved, said)
    }
}
