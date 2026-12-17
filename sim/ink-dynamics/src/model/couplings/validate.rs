use super::{CLOSES, frame_axes, joint_of, push_joint_error, read_wrench};
use crate::couple::{Balance, DEAD, Line as CoupleLine};
use crate::model::line::Line;
use crate::model::{Balancing, Coupled, M3, Model, Num, Rides, V3, Wrench, mul, mv, split, tr, vee};
use ink_core::eval::Ctx;
use ink_core::v3::{add, cross, dot, norm, scale, sub};

pub(in crate::model) enum Refusal<'a> {
    InvalidLine { name: &'a str, line: usize },
    IncompatibleMotion { name: &'a str, line: usize, rate: f64, acceleration: bool },
    NonFiniteMotion { name: &'a str, line: usize, acceleration: bool },
    Singularity { name: String, joint: &'a str, size: f64, reach: f64 },
}

impl<'a> Refusal<'a> {
    fn motion(name: &'a str, line: usize, rate: f64, acceleration: bool) -> Self {
        if rate.is_finite() { Self::IncompatibleMotion { name, line, rate, acceleration } } else { Self::NonFiniteMotion { name, line, acceleration } }
    }

    fn stops_loop(&self) -> bool {
        matches!(self, Self::NonFiniteMotion { .. } | Self::Singularity { .. })
    }
}

impl std::fmt::Display for Refusal<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidLine { name, line } => {
                return write!(
                    f,
                    "line {line} of {name} has a zero or non-finite direction U, or a point P that is not finite: a link's line is a point on it and the direction it pushes and pulls along"
                );
            }
            Self::Singularity { name, joint, size, reach } => {
                return write!(
                    f,
                    "{name} is at a dead point here: its lines turn or push {joint} through {size:.3e} of a reach of {reach:.3e} (its links in line with the joint, where a force along them moves nothing and the motion's rates are not defined)"
                );
            }
            Self::IncompatibleMotion { name, line, rate, acceleration: false } => write!(f, "line {line} of {name} separates its parts at {rate:.6} mm/s over t")?,
            Self::IncompatibleMotion { name, line, rate, acceleration: true } => write!(
                f,
                "line {line} of {name} moves its parts as one along it at this moment alone: they gather {rate:.6} mm/s2 apart along it over t (their accelerations are not one mechanism's)"
            )?,
            Self::NonFiniteMotion { name, line, acceleration } => {
                write!(f, "line {line} of {name} moves its parts at no finite {} here", if *acceleration { "acceleration" } else { "speed" })?
            }
        }
        f.write_str(
            ": the loop does not close as its parts are placed (a link's two ends, and a pin's two parts where it joins them, \
             move as one along its line at every moment: the placements' formulas must be the loop's closed form; where they are and a speed is \
             not finite, the loop is at a dead point), so it would do work the motion does not",
        )
    }
}

impl Coupled {
    /// Why a torque-only line (P, U) does not join two joints turning about its axis, if it does not: each end rides a turn of its own on
    /// that line (within 1e-9 of its direction, and 1e-6 mm, as far as P is from the joint's origin, off it).
    pub(crate) fn off_axis(&self, p: V3, u: V3, ctx: &Ctx) -> Option<String> {
        if !p.iter().chain(&u).all(|x| x.is_finite()) || !(norm(u) > 0.0) {
            return Some(format!("{} has a zero or non-finite torque axis: give a nonzero axis vector U", self.name));
        }
        for end in &self.ends {
            let path = &end.path;
            let Some(inp) = &end.input else {
                return Some(format!(
                    "{} passes torque alone, between two parts each turning on a joint of its own, and {path} rides no joint: a shaft coupling joins two \
                     turning shafts (a part held still is a load's or a support's, not a coupling's)",
                    self.name
                ));
            };
            if !inp.turn {
                return Some(format!(
                    "{} passes torque alone, and {path} rides {}, a slide: a shaft coupling joins two joints turning about its axis (a screw turns a slide: \
                     lead-screw)",
                    self.name, inp.joint
                ));
            }
            let a = frame_axes(inp.axis).map(|k| inp.frame[k].at(ctx));
            let o = [9, 10, 11].map(|k| inp.frame[k].at(ctx));
            let off = sub(o, p);
            let across = norm(sub(off, scale(u, dot(off, u))));
            let tilt = norm(cross(a, u));
            if !(tilt <= 1e-9 && across.is_finite() && across <= 1e-6 * (1.0 + norm(off))) {
                return Some(format!(
                    "{} passes torque alone about its axis, and {path} turns on {} about an axis {:.6} deg from it and {across:.6} mm off it: a shaft \
                     coupling holds its two shafts on one axis, and a misaligned pair pushes on their bearings, which it does not give (relate each end \
                     at a frame on its joint's axis, (PATH FRAME), or put the joints on one axis)",
                    self.name,
                    inp.joint,
                    tilt.min(1.0).asin().to_degrees()
                ));
            }
        }
        None
    }

    /// Checks relative angular velocity of a torque-only coupling along `u` from total/explicit time derivatives (`End::dt`),
    /// catching explicit time-dependent spin differences (e.g. `a + 180*(t/1s)`) missed by coordinate-only partials.
    pub(crate) fn torque_dt_error(&self, line_index: usize, u: V3, h: f64, ctx: &Ctx) -> Option<String> {
        let vals = |n: &[Num; 12]| -> [f64; 12] { n.each_ref().map(|e| e.at(ctx)) };
        let omega = |e: usize| -> V3 {
            let (r, _) = split(&vals(&self.ends[e].on));
            let (dr, _) = split(&vals(&self.ends[e].dt));
            vee(&mul(&dr, &tr(&r)))
        };
        let (wa, wb) = (omega(0), omega(1));
        let work = h * dot(u, sub(wb, wa));
        let size = h.abs() * (norm(wa) + norm(wb));
        (!(work.abs() <= 1e-9 * size)).then(|| {
            format!(
                "line {} of {} turns its parts apart at {:.6} rad/s over t: a shaft coupling's two parts turn as one: their joints' motions must read the \
                 same angle, each about the coupling's axis (a turn written the other way about an axis turned over is the same turning), so it would do \
                 work the motion does not",
                line_index + 1,
                self.name,
                work / h
            )
        })
    }

    /// Why a link's line (P, U) does not close over t, if it does not. Its two parts, where it joins them, move apart along it:
    /// the same check as each coordinate's, on the whole motion (`End::dt`), so a part placed by a formula of t beside its
    /// coordinate is seen too. Or they move as one along it at this moment and gather speed apart: that check's own rate over
    /// t, since a motion closed at one moment alone (two parts whose speeds along the line cross) has the accelerations, and so
    /// the forces, of no mechanism the link is part of.
    pub(in crate::model) fn link_dt_error(&self, line_index: usize, ctx: &Ctx) -> Option<Refusal<'_>> {
        let vals = |n: &[Num; 12]| -> [f64; 12] { n.each_ref().map(|e| e.at(ctx)) };
        let line = self.line_at(line_index, ctx);
        if !line.read() {
            return Some(Refusal::InvalidLine { name: &self.name, line: line_index + 1 });
        }
        let Line { u, du, .. } = line;
        let plus = |a: &M3, b: &M3| -> M3 { std::array::from_fn(|i| std::array::from_fn(|j| a[i][j] + b[i][j])) };
        // Along U at X: the speed and its terms' size, then its rate over t and its terms' size, X carried with the line.
        let moving = |e: usize| -> [(f64, f64); 2] {
            let end = &self.ends[e];
            let ((r, o), (dr, dp)) = (split(&vals(&end.on)), split(&vals(&end.dt)));
            let (ddr, ddp) = end.dt2.as_ref().map_or(([[0.0; 3]; 3], [0.0; 3]), |d| split(&vals(d)));
            let (arm, darm) = (line.arm(o), line.arm_rate(o, dp));
            let (w, dw) = (mul(&dr, &tr(&r)), plus(&mul(&ddr, &tr(&r)), &mul(&dr, &tr(&dr))));
            let turn = mv(&w, &arm);
            let (vel, size) = (add(turn, dp), norm(turn) + norm(dp));
            let terms = [mv(&dw, &arm), mv(&w, &darm), ddp];
            let gathers = dot(du, vel) + terms.iter().map(|x| dot(u, *x)).sum::<f64>();
            [(dot(u, vel), size), (gathers, norm(du) * size + terms.iter().map(|x| norm(*x)).sum::<f64>())]
        };
        let ([va, aa], [vb, ab]) = (moving(0), moving(1));
        let apart = |a: (f64, f64), b: (f64, f64)| Some(b.0 - a.0).filter(|x| !(x.abs() <= CLOSES * (a.1 + b.1)));
        apart(va, vb).map(|v| Refusal::motion(&self.name, line_index + 1, v, false)).or_else(|| apart(aa, ab).map(|a| Refusal::motion(&self.name, line_index + 1, a, true)))
    }
}

/// How far from a turning joint's axis (through `o` along `a`) a link's line runs: the farthest
/// from it of where the line passes nearest the axis and nearest each frame it joins.
fn link_reach(line: &Line, o: V3, a: V3, frames: [V3; 2]) -> f64 {
    let off = |from_o: V3| norm(cross(from_o, a));
    let foot = |from: V3| add(sub(from, o), line.arm(from));
    let (w, along) = (line.arm(o), dot(line.u, a));
    let across = 1.0 - along * along;
    let near_axis = if across > 1e-12 { add(w, scale(line.u, dot(w, a) * along / across)) } else { w };
    frames.iter().map(|f| off(foot(*f))).fold(off(near_axis), f64::max)
}

fn same_point(a: V3, b: V3) -> bool {
    norm(sub(a, b)) <= 1e-6 * (1.0 + norm(a))
}

pub(super) fn on_span([p, q]: [V3; 2], [a, b]: [V3; 2]) -> bool {
    (same_point(p, a) && same_point(q, b)) || (same_point(p, b) && same_point(q, a))
}

pub(super) fn on_wrap([p, q]: [V3; 2], at: V3) -> bool {
    same_point(p, at) || same_point(q, at)
}

pub(in crate::model) fn belt_pieces(pieces: &[[V3; 2]], arcs: &[bool], spans: &[(usize, usize, [V3; 2])]) -> Option<Vec<Rides>> {
    pieces
        .iter()
        .zip(arcs)
        .map(|(&piece, &arc)| {
            if arc {
                spans.iter().find_map(|&(c, l, e)| (0..2).find(|&k| on_wrap(piece, e[k])).map(|k| Rides::Wrap(c, l, k)))
            } else {
                spans.iter().find(|&&(_, _, ends)| on_span(piece, ends)).map(|&(c, l, _)| Rides::Span(c, l))
            }
        })
        .collect()
}

/// Evaluated coupling-line geometry and balance joint axes at one moment.
pub(super) struct CouplingGeom {
    pub(super) placed: Vec<Line>,
    /// `(p, u, h, len, force_factor)` per line (`force_factor` is 0 for torque-only lines, 1 otherwise).
    pub(super) lines: Vec<(V3, V3, f64, f64, f64)>,
    pub(super) balance_joints: Vec<(bool, V3, V3)>,
}

impl CouplingGeom {
    pub(super) fn eval(model: &Model, ctx: &Ctx, reactions: &[Wrench]) -> Self {
        let placed: Vec<Line> = model.couplings.iter().flat_map(|c| (0..c.lines.len()).map(move |i| c.line_at(i, ctx))).collect();
        let lines: Vec<(V3, V3, f64, f64, f64)> = model
            .couplings
            .iter()
            .flat_map(|c| c.lines.iter().map(move |l| (l, if c.torque { 0.0 } else { 1.0 })))
            .zip(&placed)
            .map(|(((_, _, h, l), k), at)| (at.p, at.u, h.at(ctx), l.at(ctx), k))
            .collect();
        let balance_joints = model
            .balances
            .iter()
            .map(|b| {
                let r = &reactions[b.reaction];
                (b.turn, frame_axes(b.axis).map(|k| r.frame[k]), [r.frame[9], r.frame[10], r.frame[11]])
            })
            .collect();
        Self { placed, lines, balance_joints }
    }

    /// What a unit of line `l`'s force turns or pushes a joint by.
    #[inline]
    pub(super) fn along(&self, l: usize, o: V3, a: V3, turn: bool) -> f64 {
        let (_, u, h, _, f) = self.lines[l];
        if turn { f * dot(self.placed[l].moment(o), a) + h * dot(u, a) } else { f * dot(u, a) }
    }

    #[inline]
    pub(super) fn line_wrench(&self, l: usize) -> (V3, V3) {
        let (p, u, h, _, f) = self.lines[l];
        (u.map(|x| f * x), add(cross(p, u).map(|x| f * x), u.map(|x| h * x)))
    }
}

impl Model {
    /// A balance a link acts on that reads its lines through under DEAD of their reach is at a dead point: the links it
    /// reads and why.
    pub(super) fn dead_at<'a>(&self, b: &Balancing, eq: &'a Balance, name: &dyn Fn(usize) -> String) -> Option<(Vec<usize>, Refusal<'a>)> {
        let of = |c: &Coupled| c.side[b.reaction] != 0;
        let most = eq.reach;
        let size = eq.row.iter().fold(0.0f64, |m, x| m.max(x.abs()));
        let links: Vec<usize> = self.couplings.iter().filter(|c| c.link && of(c)).flat_map(Coupled::line_range).collect();
        (!links.is_empty() && size < DEAD * most).then(|| {
            let why = Refusal::Singularity { name: name(links[0]).split_once(" of ").map_or("a loop", |x| x.1).to_owned(), joint: &eq.joint, size, reach: most };
            (links, why)
        })
    }

    /// Stage A of `Model::couple`: validate virtual work / closure / torque alignment / share weights / static refusals,
    /// and assemble the balance equations `eqs` and line specs `read`.
    pub(super) fn validate_and_build_balances(
        &self,
        ctx: &Ctx,
        geom: &CouplingGeom,
        reactions: &[Wrench],
        joint_errors: &mut Vec<(usize, String)>,
    ) -> (Vec<Balance>, Vec<CoupleLine>, Option<String>, Option<String>) {
        let vals = |n: &[Num]| -> Vec<f64> { n.iter().map(|e| e.at(ctx)).collect() };
        let mut why = None;
        // A link's line read at no finite rate is a dead point (its links in line), whatever later check overwrites `why`.
        let mut dead_seen: Option<String> = None;
        for c in &self.couplings {
            if let Some(w) = c.unsound(ctx) {
                why = Some(w);
            }
        }
        // No line may do work along a coordinate: to 1e-3 of the terms each end's motion is made of for force lines
        // (a catalog-rounded radius is off by 1e-4, a crossed belt by its whole speed), and to 1e-9 (roundoff) plus
        // explicit time rate for coaxial torque-only shaft couplings.
        for (ci, c) in self.couplings.iter().enumerate() {
            let ends = c.ends.each_ref().map(|e| {
                let (r, o) = split(&vals(&e.on));
                let dq: Vec<_> = e.dq.iter().map(|(k, d)| (*k, split(&vals(d)))).collect();
                (r, o, dq)
            });
            let mut coords: Vec<usize> = ends.iter().flat_map(|e| e.2.iter().map(|x| x.0)).collect();
            coords.sort_unstable();
            coords.dedup();
            let tol = if c.joint() { CLOSES } else { 1e-3 };
            for (i, l) in geom.lines[c.line_range()].iter().enumerate() {
                let (p, u, h, _, f) = *l;
                if c.link
                    && let Some(reason) = c.link_dt_error(i, ctx)
                {
                    let msg = reason.to_string();
                    push_joint_error(joint_errors, ci, &msg);
                    if reason.stops_loop() {
                        dead_seen.get_or_insert_with(|| msg.clone());
                    }
                    why = Some(msg);
                    if !p.iter().chain(&u).all(|x| x.is_finite()) {
                        continue;
                    }
                }
                if c.torque
                    && let Some(off) = c.off_axis(p, u, ctx)
                {
                    push_joint_error(joint_errors, ci, &off);
                    why = Some(off);
                    continue;
                }
                if c.torque
                    && let Some(msg) = c.torque_dt_error(i, u, h, ctx)
                {
                    push_joint_error(joint_errors, ci, &msg);
                    why = Some(msg);
                }
                for &k in &coords {
                    let moving = |e: usize| -> (V3, V3, f64) {
                        let (r, o, dq) = &ends[e];
                        let Some((_, (dr, dp))) = dq.iter().find(|x| x.0 == k) else { return ([0.0; 3], [0.0; 3], 0.0) };
                        let w = mul(dr, &tr(r));
                        let arm = |o: V3| geom.placed[c.first + i].arm(o);
                        let turn = mv(&w, &arm(*o));
                        let joints: f64 = c.ends[e]
                            .chain()
                            .filter_map(|inp| inp.along.iter().find(|x| x.0 == k).map(|(_, d)| (inp, d.at(ctx))))
                            .map(|(inp, d)| {
                                let (turn, a, o) = joint_of(inp, ctx);
                                match turn {
                                    true => (d * std::f64::consts::PI / 180.0).abs() * (f * norm(cross(a, arm(o))) + h.abs()),
                                    false => f * d.abs(),
                                }
                            })
                            .sum();
                        let vw = vee(&w);
                        (std::array::from_fn(|j| turn[j] + dp[j]), vw, (f * (norm(turn) + norm(*dp)) + h.abs() * norm(vw)).max(joints))
                    };
                    let ((va, wa, sa), (vb, wb, sb)) = (moving(0), moving(1));
                    let work = f * dot(u, std::array::from_fn(|j| vb[j] - va[j])) + h * dot(u, std::array::from_fn(|j| wb[j] - wa[j]));
                    let size = sa + sb;
                    if work.abs() > tol * size || (c.link && !work.is_finite()) {
                        let moves = |e: usize| ends[e].2.iter().any(|x| x.0 == k);
                        let cause = if !(moves(0) && moves(1)) {
                            "only one of its two parts moves with that coordinate. A coupling's parts move together by one coordinate: write the driven \
                             part's motion as a function of the driver's (a nut on a screw turned by `angle`: (slide z (* (/ angle 360) lead))), not \
                             as a coordinate of its own passed in step"
                        } else if c.torque {
                            "a shaft coupling's two parts turn as one: their joints' motions must read the same angle, each about the coupling's axis \
                             (a turn written the other way about an axis turned over is the same turning)"
                        } else if c.link {
                            "the loop does not close as its parts are placed: a link's two ends, and a pin's two parts where it joins them, move as one \
                             along its line, so the placements' formulas must be the loop's closed form (its other branch, or a rounded length, is \
                             another mechanism; at a dead point, its links in line, the closed form's rates are not defined, and it reads so too)"
                        } else {
                            "the coupling does not match the joints' motion (a crossed belt written as an open one, a ratio's, a turn's or a lead's sign)"
                        };
                        let rate = match c.torque {
                            true => format!("turns its parts apart at {:.6} rad", work / h),
                            false if !work.is_finite() => "moves its parts by no finite number".to_string(),
                            false => format!("separates its parts at {work:.6} mm"),
                        };
                        let msg = format!("line {} of {} {rate} per unit of {}: {cause}, so it would do work the motion does not", i + 1, c.name, self.coords[k].name);
                        if c.joint() {
                            push_joint_error(joint_errors, ci, &msg);
                        }
                        if c.link && !work.is_finite() {
                            dead_seen.get_or_insert_with(|| msg.clone());
                        }
                        why = Some(msg);
                    }
                }
            }
        }
        // Each line's rate over t where the model closes a loop: (dP/dt, the unit U's, dH/dt).
        let loops = self.couplings.iter().any(|c| c.link);
        let line_rates: Vec<(V3, V3, f64)> = (self.couplings.iter().filter(|_| loops))
            .flat_map(|c| (0..c.lines.len()).map(move |i| (c, i)))
            .map(|(c, i)| {
                let Some((_, _, dh)) = c.line_rates.get(i) else { return ([0.0; 3], [0.0; 3], 0.0) };
                (geom.placed[c.first + i].dp, geom.placed[c.first + i].du, dh.at(ctx))
            })
            .collect();
        let reach_of = |c: &Coupled, l: usize, (turn, a, o): (bool, V3, V3)| -> f64 {
            let (p, _, h, _, f) = geom.lines[l];
            let frames = || c.ends.each_ref().map(|e| -> V3 { std::array::from_fn(|k| e.on[9 + k].at(ctx)) });
            match (turn, c.link) {
                (true, true) => f * link_reach(&geom.placed[l], o, a, frames()) + h.abs(),
                (true, false) => f * norm(sub(p, o)) + h.abs(),
                (false, _) => f,
            }
        };
        let eqs: Vec<Balance> = self
            .balances
            .iter()
            .zip(&geom.balance_joints)
            .map(|(b, &joint)| {
                let (turn, a, o) = joint;
                let on = || self.couplings.iter().filter(|c| c.side[b.reaction] != 0);
                let row = self.couplings.iter().flat_map(|c| c.line_range().map(move |l| f64::from(c.side[b.reaction]) * geom.along(l, o, a, turn))).collect();
                let reach = on().flat_map(|c| c.line_range().map(move |l| (c, l))).map(|(c, l)| reach_of(c, l, joint)).fold(0.0f64, f64::max);
                let rate = match &b.rate {
                    Some(frame) if loops => {
                        let (da, dorigin): (V3, V3) = (frame_axes(b.axis).map(|k| frame[k].at(ctx)), [9, 10, 11].map(|k| frame[k].at(ctx)));
                        let over_t = |c: &Coupled, l: usize| -> f64 {
                            let ((_, u, h, _, f), (_, du, dh), at) = (geom.lines[l], line_rates[l], &geom.placed[l]);
                            let turning = || f * (dot(at.moment_rate(o, dorigin), a) + dot(at.moment(o), da)) + dh * dot(u, a) + h * (dot(du, a) + dot(u, da));
                            f64::from(c.side[b.reaction]) * if turn { turning() } else { f * (dot(du, a) + dot(u, da)) }
                        };
                        self.couplings.iter().flat_map(|c| c.line_range().map(move |l| (c, l))).map(|(c, l)| over_t(c, l)).collect()
                    }
                    _ => Vec::new(),
                };
                let (need, noise) = read_wrench(joint, &reactions[b.reaction]);
                Balance { joint: self.reactions[b.reaction].path.clone(), row, need, noise, reach, rate, linked: on().any(|c| c.link) }
            })
            .collect();
        for c in &self.couplings {
            if let Some(w) = &c.share {
                let v = w.at(ctx);
                if !(v > 0.0 && v.is_finite()) {
                    why = Some(format!("the load share weight of {} is {v}: it must be positive and finite", c.name));
                }
            }
        }
        let read: Vec<CoupleLine> = self
            .couplings
            .iter()
            .flat_map(|c| {
                let t0 = c.pretension.as_ref().map(|n| n.at(ctx));
                geom.lines[c.line_range()].iter().map(move |l| CoupleLine { t0, length: l.3, held: c.held, link: c.link })
            })
            .collect();
        (eqs, read, why, dead_seen)
    }
}

#[test]
fn a_finite_velocity_mismatch_is_not_a_dead_point() {
    let mismatch = Refusal::motion("test link", 1, 0.75, false);
    assert!(mismatch.to_string().contains("dead point"));
    assert!(matches!(mismatch, Refusal::IncompatibleMotion { .. }));
    assert!(!mismatch.stops_loop());
    assert!(Refusal::motion("test link", 1, f64::NAN, false).stops_loop());
}
