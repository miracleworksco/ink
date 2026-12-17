use super::validate::{on_span, on_wrap};
use super::{Friction, Reach, times};
use crate::model::line::Line;
use crate::model::{Model, Moment, Rides, V3};
#[cfg(test)]
use crate::model::{Num, mul, mv, split, tr, vee};
use ink_core::eval::Ctx;
use ink_core::interval::add_up;
use ink_core::v3::{add, cross, dot, norm, scale};

impl Model {
    pub(in crate::model) fn spread(&self, m: &Moment, deps: &[(usize, (f64, f64, f64))]) -> Reach {
        let (nl, nq, nr) = (m.tensions.len(), self.coords.len(), self.reactions.len());
        let mut out = Reach { t: vec![0.0; nl], f: vec![0.0; nq], r: vec![(0.0, 0.0); nr] };
        let ctx = Ctx::new(m.t, self.params.clone());
        for &(g, (force, moment, axial)) in deps {
            let turn = &self.groups[g].turn;
            let spin: V3 = std::array::from_fn(|k| turn.frame[3 * k + turn.axis].at(&ctx));
            let at: V3 = std::array::from_fn(|k| turn.frame[9 + k].at(&ctx));
            for (b, bal) in self.balances.iter().enumerate().filter(|(_, b)| self.carries(b.reaction, g)) {
                let w = &m.reactions[bal.reaction];
                let a: V3 = [w.frame[bal.axis], w.frame[3 + bal.axis], w.frame[6 + bal.axis]];
                let need = match bal.turn {
                    true => {
                        let arm = norm(cross(a, std::array::from_fn(|k| at[k] - w.frame[9 + k])));
                        times(dot(a, spin).abs(), axial) + times(norm(cross(a, spin)), moment) + times(arm, force)
                    }
                    false => force,
                };
                if need == 0.0 {
                    continue;
                }
                let Some(reach) = m.reach.get(b).filter(|_| need.is_finite()) else {
                    out.t.fill(f64::INFINITY);
                    out.f.fill(f64::INFINITY);
                    out.r.fill((f64::INFINITY, f64::INFINITY));
                    return out;
                };
                out.t.iter_mut().zip(&reach.t).for_each(|(x, y)| *x += times(need, *y));
                out.f.iter_mut().zip(&reach.f).for_each(|(x, y)| *x += times(need, *y));
                out.r.iter_mut().zip(&reach.r).for_each(|(x, y)| *x = (x.0 + times(need, y.0), x.1 + times(need, y.1)));
            }
        }
        out
    }

    fn pull_bands(&self, c: usize, m: &Moment, span: Option<(f64, f64)>) -> impl Iterator<Item = (f64, f64, f64)> {
        let spun = self.tension_band(c, m.t, span);
        self.couplings[c].line_range().zip(self.line_bands(m, c)).enumerate().map(move |(i, (l, band))| {
            let t = m.tensions.get(l).copied().unwrap_or(f64::NAN);
            let spin = spun.as_ref().map_or(0.0, |(w, centre)| {
                let x = centre.get(i).copied().unwrap_or(f64::NAN);
                let apart = if t >= x { add_up(t, -x) } else { add_up(x, -t) };
                add_up(w.get(i).copied().unwrap_or(f64::INFINITY), apart)
            });
            (t, band, spin)
        })
    }

    fn couplings_pulling<'a>(&'a self, on: &'a str) -> impl Iterator<Item = usize> + 'a {
        let within = move |end: &str| on == end || on.strip_prefix(end).is_some_and(|rest| rest.starts_with(['/', ' ']));
        // A torque-only coupling pulls nothing: its lines' tensions are moments, not a part's pull.
        self.couplings.iter().enumerate().filter_map(move |(c, cp)| (!cp.torque && cp.ends.iter().any(|e| within(&e.path))).then_some(c))
    }

    pub fn missing_pull_pretension(&self, on: &str) -> Option<ink_lang::Refused> {
        self.missing_installation(|train| self.couplings_pulling(on).any(|c| self.trains[c] == train))
    }

    pub(crate) fn missing_line_pretension(&self, c: usize) -> Option<ink_lang::Refused> {
        self.missing_installation(|train| self.trains[c] == train)
    }

    pub fn pull_band(&self, on: &str, m: &Moment, span: Option<(f64, f64)>) -> (f64, f64) {
        let (mut lo, mut hi) = (0.0f64, 0.0f64);
        for c in self.couplings_pulling(on) {
            if self.tension_refusal(m, c).is_some() {
                return (0.0, f64::INFINITY);
            }
            if self.couplings[c].link {
                // The force its lines pass together moves by at most what its lines' tensions move by in all.
                let (t, b) = (self.tightest(c, m), self.pull_bands(c, m, span).fold(0.0, |b, (_, band, spin)| add_up(b, add_up(band, spin))));
                let (down, up) = (-add_up(-t, b), add_up(t, b));
                (lo, hi) = (lo.max(down), if up.is_nan() { f64::INFINITY } else { hi.max(up) });
                continue;
            }
            for (t, band, spin) in self.pull_bands(c, m, span) {
                let b = add_up(band, spin);
                let (down, up) = (-add_up(-t, b), add_up(t, b));
                (lo, hi) = (lo.max(down), if up.is_nan() { f64::INFINITY } else { hi.max(up) });
            }
        }
        (lo, hi)
    }

    pub fn pull(&self, on: &str, m: &Moment) -> Option<Result<(f64, &str), String>> {
        let ours: Vec<usize> = self.couplings_pulling(on).collect();
        if ours.is_empty() {
            return None;
        }
        if let Some(why) = ours.iter().find_map(|&c| self.tension_refusal(m, c)) {
            return Some(Err(why));
        }
        let c = ours.into_iter().max_by(|&a, &b| self.tightest(a, m).total_cmp(&self.tightest(b, m))).expect("a coupling");
        Some(Ok((self.tightest(c, m), self.couplings[c].name.as_str())))
    }

    /// The largest of coupling `c`'s lines' tensions; of a loop's closure, whose lines push as they pull, the size of the
    /// force they pass together (a pin's two lines are one force's components).
    pub fn tightest(&self, c: usize, m: &Moment) -> f64 {
        if self.tension_refusal(m, c).is_some() {
            return f64::NAN;
        }
        let (cp, t) = (&self.couplings[c], &m.tensions[self.couplings[c].line_range()]);
        if !cp.link {
            return t.iter().fold(0.0f64, |p, x| p.max(*x));
        }
        let Ok(ctx) = self.ctx(m.t) else { return f64::NAN };
        norm(cp.lines.iter().zip(t).fold([0.0; 3], |sum, ((_, u, _, _), t)| {
            let u = u.each_ref().map(|e| e.at(&ctx));
            add(sum, scale(u, t / norm(u)))
        }))
    }

    /// Coupling `name` closes a loop: its lines push as they pull.
    pub fn closes_loop(&self, name: &str) -> bool {
        self.couplings.iter().any(|c| c.name == name && c.link)
    }

    /// Coupling `k` passes torque alone (a shaft coupling): its lines' tensions are torques, N mm.
    pub fn passes_torque(&self, k: usize) -> bool {
        self.couplings[k].torque
    }

    pub fn couplings(&self) -> Vec<(&str, std::ops::Range<usize>)> {
        self.couplings.iter().map(|c| (c.name.as_str(), c.line_range())).collect()
    }

    pub fn coupling_pull(&self, r: usize, m: &Moment) -> Option<V3> {
        let mut pull = [0.0; 3];
        if self.couplings.iter().all(|c| c.side[r] == 0) && !m.frictions.iter().any(|fr| self.bears(fr, r)) {
            return Some(pull);
        }
        if self.reaction_tensions_refused(r, m) {
            return None;
        }
        let ctx = self.ctx(m.t).ok()?;
        for c in self.couplings.iter().filter(|c| c.side[r] != 0 && !c.torque) {
            for (i, (_, u, _, _)) in c.lines.iter().enumerate() {
                let u = u.each_ref().map(|e| e.at(&ctx));
                let t = m.tensions[c.first + i] / norm(u);
                (0..3).for_each(|k| pull[k] += f64::from(c.side[r]) * t * u[k]);
            }
        }
        for fr in m.frictions.iter().filter(|fr| self.bears(fr, r)) {
            (0..3).for_each(|k| pull[k] += fr.force[k]);
        }
        Some(pull)
    }

    pub(in crate::model) fn bears(&self, fr: &Friction, r: usize) -> bool {
        let has = |&(c, e): &(usize, usize)| self.couplings[c].carries[r][e];
        fr.on.iter().all(has) && !fr.all.iter().all(has)
    }

    pub fn bears_unpaired(&self, r: usize) -> bool {
        self.couplings.iter().any(|c| {
            c.efficiency.is_some()
                && (0..2).any(|e| {
                    c.carries[r][e]
                        && self.couplings.iter().any(|d| !std::ptr::eq(c, d) && d.ends.iter().any(|x| x.path == c.ends[e].path))
                        && !self.couplings.iter().filter(|d| d.ends.iter().any(|x| x.path == c.ends[e].path)).all(|d| d.carries[r] == [true, true])
                })
        })
    }

    pub fn lossy(&self) -> bool {
        self.couplings.iter().any(|c| c.efficiency.is_some())
    }

    pub fn unknown_losses(&self, a: usize, m: &Moment) -> Vec<&str> {
        let act = &self.actuators[a];
        m.lossless.iter().map(|&c| &self.couplings[c]).filter(|c| c.moves(&act.coupled)).map(|c| c.name.as_str()).collect()
    }

    pub fn loss_leaves_out(&self, a: usize) -> bool {
        let act = &self.actuators[a];
        !self.unseparated.is_empty() && self.couplings.iter().any(|c| c.efficiency.is_some() && c.moves(&act.coupled))
    }

    pub fn coupled(&self, r: usize) -> bool {
        self.couplings.iter().any(|c| c.side[r] != 0)
    }

    pub fn coupling_index(&self, a: &str, b: &str) -> Option<usize> {
        self.couplings.iter().position(|c| (c.ends[0].path == a && c.ends[1].path == b) || (c.ends[0].path == b && c.ends[1].path == a))
    }

    pub(crate) fn coupled_on(&self, path: &str, m: &Moment) -> Option<(V3, V3)> {
        if m.tensions.is_empty() {
            return None;
        }
        let ctx = self.ctx(m.t).ok()?;
        let (mut force, mut moment, mut any) = ([0.0; 3], [0.0; 3], false);
        for (ci, c) in self.couplings.iter().enumerate() {
            let s = f64::from(i8::from(c.ends[1].path == path) - i8::from(c.ends[0].path == path));
            if s == 0.0 {
                continue;
            }
            if self.tension_refusal(m, ci).is_some() {
                return None;
            }
            any = true;
            for (i, (_, _, h, _)) in c.lines.iter().enumerate() {
                let Line { p, u, .. } = c.line_at(i, &ctx);
                let f = u.map(|x| s * m.tensions[c.first + i] * x);
                if c.torque {
                    (0..3).for_each(|k| moment[k] += h.at(&ctx) * f[k]);
                    continue;
                }
                let mo = cross(p, f);
                for k in 0..3 {
                    force[k] += f[k];
                    moment[k] += mo[k] + h.at(&ctx) * f[k];
                }
            }
        }
        for fr in m.frictions.iter().filter(|fr| fr.on.iter().all(|&(c, e)| self.couplings[c].ends[e].path == path)) {
            any = true;
            for k in 0..3 {
                force[k] += fr.force[k];
                moment[k] += fr.moment[k];
            }
        }
        any.then_some((force, moment))
    }

    pub(crate) fn coupled_band(&self, path: &str, m: &Moment, span: Option<(f64, f64)>) -> (f64, f64) {
        let bands = (0..self.couplings.len()).filter(|&c| self.couplings[c].ends.iter().any(|e| e.path == path)).flat_map(|c| self.pull_bands(c, m, span));
        let (rounding, spun) = bands.fold((0.0, 0.0), |(rounding, spun), (_, band, spin)| (add_up(rounding, band), add_up(spun, spin)));
        let pulled = m.frictions.iter().any(|fr| fr.on.iter().all(|&(c, e)| self.couplings[c].ends[e].path == path) && fr.force != [0.0; 3]);
        if pulled && (rounding != 0.0 || spun != 0.0) {
            return (f64::INFINITY, f64::INFINITY);
        }
        let bound = |x: f64| if x.is_nan() { f64::INFINITY } else { x };
        (bound(rounding), bound(spun))
    }

    pub(in crate::model) fn belts_off(&self, ctx: &Ctx) -> Option<String> {
        for s in self.strips.iter().filter(|s| !s.on.is_empty()) {
            for (i, rides) in s.on.iter().enumerate() {
                let piece = s.ends[i].each_ref().map(|p| p.each_ref().map(|n| n.at(ctx)));
                let (c, l) = match *rides {
                    Rides::Span(c, l) | Rides::Wrap(c, l, _) => (c, l),
                };
                let cp = &self.couplings[c];
                let (q, u, _, len) = &cp.lines[l];
                let (q, u, len) = (q.each_ref().map(|n| n.at(ctx)), u.each_ref().map(|n| n.at(ctx)), len.at(ctx));
                let n = norm(u);
                let e: [V3; 2] = [std::array::from_fn(|k| q[k] + u[k] / n * len), q];
                let on = match *rides {
                    Rides::Span(..) => on_span(piece, e),
                    Rides::Wrap(_, _, k) => on_wrap(piece, e[k]),
                };
                if !on {
                    return Some(format!(
                        "piece {} of the carried belt {} lies off {} here, which it lies on where the model is built: its material's push on the parts \
                         is not separated",
                        i + 1,
                        s.label,
                        cp.name
                    ));
                }
            }
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn without_losses(&mut self) {
        for c in &mut self.couplings {
            c.efficiency = Some((Num::C(1.0), Num::C(1.0)));
        }
        self.moments.lock().unwrap().clear();
        self.chosen.lock().unwrap().clear();
    }

    #[cfg(test)]
    pub(crate) fn friction_work(&self, m: &Moment) -> Vec<(f64, f64)> {
        let ctx = self.ctx(m.t).expect("a moment that solves");
        let vals = |n: &[Num]| -> Vec<f64> { n.iter().map(|e| e.at(&ctx)).collect() };
        let along = |fr: &Friction, k: usize| -> f64 {
            let end = &self.couplings[fr.on[0].0].ends[fr.on[0].1];
            let Some((_, d)) = end.dq.iter().find(|x| x.0 == k) else { return 0.0 };
            let ((r, o), (dr, dp)) = (split(&vals(&end.on)), split(&vals(d)));
            let w = mul(&dr, &tr(&r));
            let at_origin = mv(&w, &o.map(|x| -x));
            dot(fr.force, std::array::from_fn(|i| at_origin[i] + dp[i])) + dot(fr.moment, vee(&w))
        };
        (0..self.coords.len()).map(|k| (m.frictions.iter().map(|fr| along(fr, k)).sum(), m.f_ideal[k] - m.f[k])).collect()
    }

    #[cfg(test)]
    pub(crate) fn balancing(&self) -> Vec<(usize, bool)> {
        self.balances.iter().map(|b| (b.reaction, b.turn)).collect()
    }

    pub(in crate::model) fn loss_on_a_carrier(&self, c: usize) -> String {
        format!(
            "{} passes power between parts no one carrier's frame holds to one joint each (a part on each of two carriers, or on two its partner does not ride, or a fixed pulley belted to one on a \
             carriage, turning across the carriage's slide): its loss, on its parts' motion in their carrier's frame, is not found here",
            self.couplings[c].name
        )
    }

    pub fn gives_efficiency(&self, name: &str) -> bool {
        self.couplings.iter().any(|c| c.name == name && c.efficiency.is_some())
    }

    pub(in crate::model) fn idle_apart(&self, idle: &[(usize, Vec<(usize, f64)>, f64)], apart: &[&[f64]]) -> Vec<usize> {
        let loaded = |k: usize| apart.iter().any(|v| v.get(k).is_some_and(|x| !(*x == 0.0)));
        let mut out: Vec<usize> = Vec::new();
        for &(c, ..) in idle {
            let train = (0..self.couplings.len()).filter(|&d| self.trains[d] == self.trains[c]);
            let mut along = train.flat_map(|d| self.couplings[d].ends.iter().flat_map(|e| e.chain())).flat_map(|i| i.along.iter().map(|x| x.0));
            if !out.contains(&c) && along.any(loaded) {
                out.push(c);
            }
        }
        out
    }

    pub(in crate::model) fn reaches(&self, c: usize, r: usize) -> bool {
        self.couplings[c].carries[r].iter().any(|&x| x) && self.couplings.iter().zip(&self.trains).any(|(cp, &train)| train == self.trains[c] && cp.carries[r] != [true; 2])
    }
}
