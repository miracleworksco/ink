use super::validate::{CouplingGeom, on_span, on_wrap};
use super::{Felt, Friction, Reach, times, times_up};
use crate::model::line::Line;
use crate::model::{Model, Moment, Rides, StaticScrew, Thread, V3};
#[cfg(test)]
use crate::model::{Num, mul, mv, split, tr, vee};
use ink_core::eval::Ctx;
use ink_core::interval::add_up;
use ink_core::v3::{add, cross, dot, norm, scale};

impl Model {
    /// A fixed nut load allows a continuum of transmitted torques, regardless of which
    /// balance we use to check that a motor can hold it. Relative to that balance the
    /// whole change is an axial moment, equal and opposite on screw and guide.
    pub(in crate::model) fn thread_shift(&self, a: usize, m: &Moment) -> ink_core::interval::I {
        let Some(StaticScrew::Direct(thread)) = self.actuators[a].holding_screw else { return ink_core::interval::I::ENTIRE };
        self.static_shift(thread, m, self.actuators[a].locked_screw().is_some())
    }

    pub(in crate::model) fn static_shift(&self, thread: Thread, m: &Moment, locked: bool) -> ink_core::interval::I {
        use ink_core::interval::{I, add_o, div_o, mul_o, sub_o};
        let Thread { coupling: k, pitch, e, eb, .. } = thread;
        let c = &self.couplings[k];
        // Only validated efficiencies reach here. A failed balance at this
        // moment provides no thrust from which to compute the endpoints.
        let Some(tensions) = m.tensions.get(c.line_range()) else { return I::ENTIRE };
        if self.tension_refusal(m, k).is_some() {
            return I::ENTIRE;
        }
        let bands = self.line_bands(m, k);
        let pull = |i: usize| add_o(I::point(tensions[i]), I::new(-bands[i], bands[i]));
        let w = mul_o(sub_o(pull(0), pull(1)), I::point(pitch));
        let range = I::new(eb, div_o(I::point(1.0), I::point(e)).hi);
        let chosen = if locked { 0.0 } else { 1.0 };
        mul_o(w, sub_o(range, I::point(chosen)))
    }

    pub(crate) fn screws_on(&self, r: usize) -> impl Iterator<Item = usize> {
        let reaches = move |k: usize| self.couplings[k].side[r] != 0;
        (0..self.actuators.len()).filter(move |&a| match &self.actuators[a].holding_screw {
            Some(StaticScrew::Direct(thread)) => reaches(thread.coupling),
            Some(StaticScrew::Unresolved(cs)) => cs.iter().any(|&k| self.trains.iter().enumerate().any(|(d, &train)| train == self.trains[k] && reaches(d))),
            None => false,
        })
    }

    /// A screw's own axial thrust can be known at rest even when the torque
    /// at an intervening shaft, or the pull in a belt or gear, is unknown.
    pub(in crate::model) fn thread_changes_line(&self, d: usize) -> bool {
        self.actuators.iter().any(|a| {
            let Some(StaticScrew::Unresolved(cs)) = &a.holding_screw else { return false };
            cs.iter().any(|&k| k != d && self.trains[k] == self.trains[d])
        })
    }

    pub(in crate::model) fn thread_changes_force(&self, r: usize) -> bool {
        self.couplings.iter().enumerate().any(|(d, c)| !c.torque && c.side[r] != 0 && self.thread_changes_line(d))
    }

    /// The lines whose tensions are not found, each with whether it pushes as it pulls.
    fn open_lines(&self, m: &Moment) -> Vec<(usize, bool)> {
        // The chosen frictionless balance has tensions even if other static
        // balances can put different torques on the same lines.
        let refused = |c: usize| m.tensions.is_empty() || self.tension_refusal_in(m, &[self.trains[c]]).is_some();
        self.couplings.iter().enumerate().filter(|(c, _)| refused(*c)).flat_map(|(_, c)| c.line_range().map(move |l| (l, c.link))).collect()
    }

    /// What each of `open` puts along a joint (its reaction, axis and whether it turns) per unit of its tension.
    fn open_row(&self, m: &Moment, geom: &CouplingGeom, open: &[(usize, bool)], (r, axis, turn): (usize, usize, bool)) -> Vec<f64> {
        let at = |k: usize| m.reactions[r].frame[k];
        let (a, o) = ([axis, 3 + axis, 6 + axis].map(at), [9, 10, 11].map(at));
        let of = |l: usize| self.couplings.iter().rfind(|c| c.first <= l).expect("a line's coupling");
        open.iter().map(|&(l, _)| f64::from(of(l).side[r]) * geom.along(l, o, a, turn)).collect()
    }

    /// How far each of the tensions `m`'s statics leave open loads each joint (`(reaction, axis, turn)`) along its motion, a
    /// column each, over what its lines do: 0 where none of it. Open: of the lines whose tensions are not found, what leaves
    /// every passive joint's balance as it is.
    pub(in crate::model) fn open_shares(&self, m: &Moment, joints: &[(usize, usize, bool)]) -> Vec<Vec<f64>> {
        let open = self.open_lines(m);
        if open.is_empty() {
            return vec![Vec::new(); joints.len()];
        }
        let geom = CouplingGeom::eval(self, &Ctx::new(m.t, self.params.clone()), &m.reactions);
        let row = |joint| {
            let along = self.open_row(m, &geom, &open, joint);
            let size = along.iter().copied().fold(0.0, f64::hypot);
            along.into_iter().map(|x| if size > 0.0 { x / size } else { 0.0 }).collect::<Vec<f64>>()
        };
        let balances: Vec<Vec<f64>> = self.balances.iter().map(|b| row((b.reaction, b.axis, b.turn))).collect();
        let (sigma, vecs, _) = crate::couple::svd(&balances, open.len());
        let least = 1e-9 * sigma.iter().fold(0.0f64, |m, x| m.max(*x));
        let free: Vec<usize> = (0..open.len()).filter(|&k| sigma[k] <= least).collect();
        let loads = |row: Vec<f64>| free.iter().map(|&k| row.iter().zip(&vecs).map(|(x, v)| x * v[k]).sum::<f64>()).map(|x| if x.abs() > 1e-9 { x } else { 0.0 }).collect();
        joints.iter().map(|&j| loads(row(j))).collect()
    }

    /// The first of `joints` (its reaction, axis and whether it turns, and what drives it gives) that no tensions of the
    /// open lines leave carrying its load, those lines pulling alone unless links and every joint of their trains that no
    /// motor drives balanced; with how far the nearest leaves it off.
    pub(in crate::model) fn unmet_joint(&self, m: &Moment, joints: &[((usize, usize, bool), f64)]) -> Option<(usize, f64)> {
        let open = self.open_lines(m);
        let geom = CouplingGeom::eval(self, &Ctx::new(m.t, self.params.clone()), &m.reactions);
        let load = |(r, axis, turn): (usize, usize, bool)| {
            let w = &m.reactions[r];
            let ((force, moment), (nf, nm)) = (w.local(), w.rounding());
            let about = add_up(nm, times_up(nf, norm([9, 10, 11].map(|k| w.frame[k]))));
            if turn { (moment[axis], about) } else { (force[axis], nf) }
        };
        // By joint: what each line puts on it, what is asked of them, and how far that is read.
        type Row = (Vec<f64>, f64, f64);
        let row = |joint: (usize, usize, bool), gives: f64| -> Row {
            let ((load, noise), along) = (load(joint), self.open_row(m, &geom, &open, joint));
            (along, load - gives, add_up(noise, 1e-6 * (load.abs() + gives.abs())))
        };
        let mut rows: Vec<Row> = joints.iter().map(|&(j, gives)| row(j, gives)).collect();
        let mut rest: Vec<Row> = self.balances.iter().map(|b| row((b.reaction, b.axis, b.turn), 0.0)).collect();
        // The joints their lines reach, and those that theirs do.
        let mut reached = vec![false; open.len()];
        let mut from = 0;
        while from < rows.len() {
            rows[from..].iter().for_each(|r| reached.iter_mut().zip(&r.0).for_each(|(on, x)| *on |= *x != 0.0));
            from = rows.len();
            let (more, others) = rest.into_iter().partition(|r: &Row| r.0.iter().zip(&reached).any(|(x, on)| *on && *x != 0.0));
            rows.extend::<Vec<Row>>(more);
            rest = others;
        }
        let size: Vec<f64> = rows.iter().map(|r| r.0.iter().copied().fold(0.0, f64::hypot)).map(|s| if s > 0.0 { s } else { 1.0 }).collect();
        let ways: Vec<(usize, f64)> = open.iter().enumerate().filter(|x| reached[x.0]).flat_map(|(l, &(_, link))| [Some((l, 1.0)), link.then_some((l, -1.0))]).flatten().collect();
        let columns: Vec<Vec<f64>> = ways.iter().map(|&(l, by)| rows.iter().zip(&size).map(|(r, s)| by * r.0[l] / s).collect()).collect();
        let asked: Vec<f64> = rows.iter().zip(&size).map(|(r, s)| r.1 / s).collect();
        let off = crate::couple::unmet_by_pulls(&columns, &asked);
        let most = asked.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        let over = |(i, (off, s)): (usize, (&f64, &f64))| {
            let reaches = rows[i].0.iter().any(|x| *x != 0.0);
            let band = add_up(rows[i].2, if reaches { 1e-6 * most * s } else { 0.0 });
            (!((off * s).abs() <= band)).then_some((i.min(joints.len()), off * s))
        };
        off.iter().zip(&size).enumerate().filter_map(over).next()
    }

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

    /// The separate lines behind a joint's resultant, with their force uncertainty.
    /// Two wheels can pull against one another across a section of the shaft.
    pub(crate) fn shaft_pulls(&self, r: usize, m: &Moment) -> Option<Vec<(V3, V3, f64)>> {
        let ctx = self.ctx(m.t).ok()?;
        let mut pulls = vec![];
        for (k, c) in self.couplings.iter().enumerate().filter(|(_, c)| c.side[r] != 0 && !c.torque) {
            for (i, (t, band, spin)) in self.pull_bands(k, m, None).enumerate() {
                let Line { p, u, .. } = c.line_at(i, &ctx);
                // A span's point is at B, with direction from B to A. A cable
                // can leave a drum at an angle, so take the end on this shaft.
                let here = if c.side[r] < 0 { add(p, scale(u, c.lines[i].3.at(&ctx))) } else { p };
                pulls.push((here, scale(u, f64::from(c.side[r]) * t), band + spin));
            }
        }
        Some(pulls)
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
        let own = |&(c, e): &(usize, usize)| self.couplings[c].ends[e].input.as_ref().is_some_and(|i| i.joint == self.reactions[r].path);
        let holds = |i: usize| fr.on.iter().all(|&(c, e)| self.couplings[c].holds[r][e][i]);
        let felt = match fr.felt {
            Felt::All => true,
            Felt::Bearing => fr.on.iter().all(own),
            Felt::Arm(i) => holds(i),
            Felt::PastArm(i) => !holds(i),
        };
        felt && fr.on.iter().all(has) && !fr.all.iter().all(has)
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

    /// Whether what a wheel off a turning part loses may be in reaction `r` or not (`Friction::open`), at some moment.
    pub fn bearing_open(&self, r: usize) -> bool {
        self.past_hubs().any(|(c, e, i, hub)| hub.joint != self.reactions[r].path && c.holds[r][e][i] != c.carries[r][1 - e])
    }

    /// And in the effort of actuator `a`: what turns the part it turns past.
    pub(crate) fn effort_bearing_open(&self, a: usize) -> bool {
        self.past_hubs().any(|(c, e, i, hub)| {
            let arm = c.ends[e].chain().nth(i).expect("of its chain");
            hub.joint != self.actuators[a].path && self.own_coords(a).any(|k| arm.along.iter().any(|x| x.0 == k))
        })
    }

    /// Each coupling that may lose, the end of it that a turning part carries, that part's place in the end's `chain`, and the
    /// joint of the wheel off that part.
    fn past_hubs(&self) -> impl Iterator<Item = (&crate::model::Coupled, usize, usize, &crate::model::Input)> {
        let each = self.couplings.iter().filter(|c| c.efficiency.is_some()).flat_map(|c| [(c, 0), (c, 1)]);
        each.filter(|(c, e)| c.ends[*e].meets.is_some()).flat_map(|(c, e)| {
            let hub = &c.ends[1 - e];
            let past = move |i: &crate::model::Input| i.turn && !i.along.is_empty() && !hub.chain().any(|o| o.joint == i.joint);
            let turned = hub.input.as_ref().filter(|i| i.turn);
            turned.into_iter().flat_map(move |h| c.ends[e].carriers.iter().filter(move |i| past(i)).filter_map(move |i| Some((c, e, c.ends[e].at(&i.joint)?, h))))
        })
    }

    pub fn lossy(&self) -> bool {
        self.couplings.iter().any(|c| c.efficiency.is_some())
    }

    pub fn unknown_losses(&self, a: usize, m: &Moment) -> Vec<&str> {
        let act = &self.actuators[a];
        m.lossless.iter().map(|&c| &self.couplings[c]).filter(|c| c.moves(&act.coupled)).map(|c| c.name.as_str()).collect()
    }

    /// A load on an intermediate shaft can hide power returning through a
    /// screw even while the motor supplies power. Follow the train outward
    /// from the motor and check what each unstated stage gives its drive.
    pub fn backdriven(&self, a: usize, m: &Moment) -> bool {
        if m.rate[a] == 0. || m.lossless.is_empty() || m.tensions.is_empty() {
            return false;
        }
        if super::enters(m.effort[a], m.rate[a]) {
            return true;
        }
        let act = &self.actuators[a];
        let Ok(ctx) = self.ctx(m.t) else {
            return false;
        };
        // Match discover_loss_sites: one belt's spans pull against each
        // other, but two screws on one shaft lose power independently.
        let mut stages = std::collections::BTreeMap::new();
        for (ci, c) in self.couplings.iter().enumerate() {
            for l in c.line_range() {
                let key = m.tension_modes[l].map_or((false, ci), |mode| (true, mode));
                stages.entry(key).or_insert_with(Vec::new).push((ci, l));
            }
        }
        let mut geom = None;
        let mut joints = vec![act.path.as_str()];
        let mut next = 0;
        while let Some(&joint) = joints.get(next) {
            next += 1;
            let mut back = false;
            stages.retain(|_, lines| {
                let mut reached = false;
                let mut delivered = 0.;
                let mut rate = 0.;
                for &(ci, l) in lines.iter() {
                    let c = &self.couplings[ci];
                    for (end, e) in c.ends.iter().enumerate() {
                        let Some(input) = e.input.as_ref().filter(|i| i.joint == joint) else {
                            continue;
                        };
                        reached = true;
                        if !m.lossless.contains(&ci) {
                            continue;
                        }
                        let (turn, axis, origin) = super::joint_of(input, &ctx);
                        let g = geom.get_or_insert_with(|| CouplingGeom::eval(self, &ctx, &m.reactions));
                        let effort = m.tensions[l] * g.along(l, origin, axis, turn);
                        delivered += if end == 0 { -effort } else { effort };
                        rate = super::rate_of(input, &ctx, &[]);
                    }
                }
                if reached {
                    back |= super::bounds::leaves(delivered, rate);
                    for &(ci, _) in lines.iter() {
                        for input in self.couplings[ci].ends.iter().filter_map(|e| e.input.as_ref()) {
                            if !joints.contains(&input.joint.as_str()) {
                                joints.push(&input.joint);
                            }
                        }
                    }
                }
                !reached
            });
            if back {
                return true;
            }
        }
        false
    }

    pub fn loss_leaves_out(&self, a: usize) -> bool {
        let act = &self.actuators[a];
        !self.unseparated.is_empty() && self.couplings.iter().any(|c| c.efficiency.is_some() && c.moves(&act.coupled))
    }

    pub fn coupled(&self, r: usize) -> bool {
        self.couplings.iter().any(|c| c.side[r] != 0)
    }

    /// The couplings that relate `a` and `b` (a belt's two runs, each its own): those written from `a` to `b` first.
    pub fn couplings_between(&self, a: &str, b: &str) -> Vec<usize> {
        let from = |a: &str, b: &str| -> Vec<usize> { (0..self.couplings.len()).filter(|&c| self.couplings[c].ends[0].path == a && self.couplings[c].ends[1].path == b).collect() };
        [from(a, b), from(b, a)].concat()
    }

    pub fn coupling_index(&self, a: &str, b: &str) -> Option<usize> {
        self.couplings_between(a, b).first().copied()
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
            // Of what is lost between a wheel and the turning parts that carry it, what turns: they, or the wheel past them.
            let arms = || -> f64 {
                let each = end
                    .carriers
                    .iter()
                    .filter(|i| i.turn)
                    .flat_map(|i| i.along.iter().filter(|x| x.0 == k).map(|(_, d)| dot(fr.moment, super::joint_of(i, &ctx).1) * super::unit_of(true) * d.at(&ctx)));
                each.sum()
            };
            if matches!(fr.felt, Felt::Arm(_)) {
                return arms();
            }
            let carried = if fr.felt == Felt::Bearing { arms() } else { 0.0 };
            let Some((_, d)) = end.dq.iter().find(|x| x.0 == k) else { return -carried };
            let ((r, o), (dr, dp)) = (split(&vals(&end.on)), split(&vals(d)));
            let w = mul(&dr, &tr(&r));
            let at_origin = mv(&w, &o.map(|x| -x));
            dot(fr.force, std::array::from_fn(|i| at_origin[i] + dp[i])) + dot(fr.moment, vee(&w)) - carried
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
