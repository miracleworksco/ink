#[cfg(test)]
mod tests;

use super::*;

pub(crate) struct Sprung {
    pub path: String,
    pub turn: bool,
    axis: usize,
    frame: [Num; 12],
    drive: [Num; 3],
    solved: [bool; 3],
    along: Vec<(usize, Num)>,
    stiffness: Option<(Num, String)>,
}

pub(crate) struct Line {
    pub name: String,
    pair: (String, String),
    p: [Num; 3],
    u: [Num; 3],
    h: Num,
    k: Num,
    t0: Num,
    pub site: String,
    ends: [Vec<usize>; 2],
}

pub(crate) struct Springs {
    pub joints: Vec<Sprung>,
    pub lines: Vec<Line>,
    kept: Vec<String>,
}

pub struct At {
    pub g: Vec<Vec<f64>>,
    pub kl: Vec<f64>,
    pub t0: Vec<f64>,
    pub kj: Vec<f64>,
    pub drive: Vec<[f64; 3]>,
    pub mass: Vec<f64>,
}

pub(crate) const HELD: f64 = 1e-6;

pub(crate) fn stretches(h: &[f64], z: &[f64]) -> bool {
    let size = h.iter().map(|x| x * x).sum::<f64>().sqrt() * z.iter().map(|x| x * x).sum::<f64>().sqrt();
    dot_n(h, z).abs() > HELD * size
}

// At zero tension, opposing lines give a two-sided tangent; unmatched lines use the tensile side and are flagged so modal analysis declines.
pub(super) fn line_tangents(g: &[Vec<f64>], lines: impl Iterator<Item = (f64, f64)>) -> (Vec<f64>, Option<usize>) {
    let same = |a: f64, b: f64| (a - b).abs() <= 64.0 * f64::EPSILON * a.abs().max(b.abs());
    let mut tangent = Vec::new();
    let mut unmatched: Vec<usize> = Vec::new();
    for (i, (k, tension)) in lines.enumerate() {
        let mut active = tension >= 0.0;
        if tension == 0.0 && k > 0.0 && g[i].iter().any(|&x| x != 0.0) {
            if let Some(j) = unmatched.iter().position(|&j| same(tangent[j], k) && g[j].iter().zip(&g[i]).all(|(a, b)| same(*a, -*b))) {
                unmatched.swap_remove(j);
                active = false;
            } else {
                unmatched.push(i);
            }
        }
        tangent.push(if active { k } else { 0.0 });
    }
    (tangent, unmatched.first().copied())
}

impl At {
    pub fn tensions(&self, d: &[f64]) -> Vec<f64> {
        (0..self.kl.len()).map(|l| (self.t0[l] + self.kl[l] * dot_n(&self.g[l], d)).max(0.0)).collect()
    }

    pub fn force(&self, d: &[f64]) -> Vec<f64> {
        let mut out: Vec<f64> = (0..d.len()).map(|j| -self.kj[j] * d[j]).collect();
        for (l, t) in self.tensions(d).into_iter().enumerate() {
            let pull = t - self.t0[l];
            for (o, g) in out.iter_mut().zip(&self.g[l]) {
                *o -= pull * g;
            }
        }
        out
    }

    pub fn stiffness(&self, d: &[f64]) -> Vec<Vec<f64>> {
        self.tangent(d).0
    }

    pub(crate) fn tangent(&self, d: &[f64]) -> (Vec<Vec<f64>>, bool) {
        let n = d.len();
        let (springs, two_sided) = self.springs(d);
        let mut k = vec![vec![0.0; n]; n];
        for (g, s) in &springs {
            (0..n).for_each(|i| (0..n).for_each(|j| k[i][j] += s * g[i] * g[j]));
        }
        (k, two_sided)
    }

    pub(crate) fn springs(&self, d: &[f64]) -> (Vec<(Vec<f64>, f64)>, bool) {
        let n = d.len();
        let mut out: Vec<(Vec<f64>, f64)> = (0..n).filter(|&j| self.kj[j] > 0.0).map(|j| ((0..n).map(|i| f64::from(u8::from(i == j))).collect(), self.kj[j])).collect();
        let (lines, unmatched) = line_tangents(&self.g, self.kl.iter().enumerate().map(|(l, &s)| (s, self.t0[l] + s * dot_n(&self.g[l], d))));
        out.extend(self.g.iter().zip(lines).filter(|(_, s)| *s > 0.0).map(|(g, s)| (g.clone(), s)));
        (out, unmatched.is_none())
    }
}

pub(crate) fn resting(items: &[ink_lang::Item], jointed: &HashSet<&str>, path: &str, target: &str) -> Vec<String> {
    let (own, supports) = rides(items, path, target);
    let mut out: Vec<String> = own.map(|(p, _)| p).into_iter().collect();
    let mut more: Vec<String> = supports.into_iter().filter(|p| jointed.contains(p.as_str()) && !out.contains(p)).collect();
    more.sort();
    out.extend(more);
    out
}

fn stiff(c: &crate::coupling::Couple) -> bool {
    c.lines.iter().any(|l| l.stiffness.is_some())
}

pub(crate) fn released(items: &[ink_lang::Item], relations: &[crate::coupling::Related], target: &str, commanded: &[String]) -> Result<Vec<String>, InkError> {
    let jointed: HashSet<&str> = items.iter().flat_map(|it| &it.links).filter(|l| l.joint.is_some()).map(|l| l.path.as_str()).collect();
    let held: Vec<String> = items
        .iter()
        .flat_map(|it| &it.links)
        .filter(|l| l.joint.as_ref().is_some_and(|j| crate::joint::effort(j).is_some() && crate::joint::stiffness(j).is_none()))
        .map(|l| l.path.clone())
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut add = |p: String| {
        if !out.contains(&p) && !commanded.contains(&p) && !held.contains(&p) {
            out.push(p);
        }
    };
    for r in relations {
        let Some(c) = &r.couple else { continue };
        if !stiff(c) {
            continue;
        }
        if c.lines.iter().any(|l| l.stiffness.is_none()) {
            return Err(InkError::msg(format!(
                "the coupling {}~{} states a stiffness on some of its lines and not others: in a simulation each of its lines is a spring or none is",
                r.a, r.b
            )));
        }
        for e in resting(items, &jointed, &r.a, target).into_iter().chain(resting(items, &jointed, &r.b, target)) {
            add(e);
        }
    }
    for l in items.iter().flat_map(|it| &it.links) {
        if l.joint.as_ref().is_some_and(|j| crate::joint::stiffness(j).is_some()) {
            add(l.path.clone());
        }
    }
    let (sets, _) = carried(items, &out);
    for r in relations {
        let Some(c) = &r.couple else { continue };
        if stiff(c) {
            continue;
        }
        if let Some(i) = (0..out.len()).find(|&i| sets[i].contains(&r.a) != sets[i].contains(&r.b)) {
            let kind = r.kind.as_ref().map_or("couple", |k| k.name.as_str());
            let hint = if c.torque() {
                "a shaft coupling is rigid (its torsional stiffness is not modelled): simulate without the springs, or place the driven part on its driver's frame"
            } else if c.link() {
                "a loop's closure is rigid (a link's stiffness is not modelled): simulate without the springs"
            } else {
                "state the coupling's stiffness ((tensile-stiffness EA) on a belt; (vec P U H L K) on a line), or simulate without the springs"
            };
            return Err(InkError {
                hint: Some(hint.into()),
                ..InkError::msg(format!(
                    "{}~{} ({kind}) ties {} rigidly to what the springs move apart: a simulation does not yet hold a rigid line between joints released \
                     for springs (the modes do)",
                    r.a, r.b, out[i]
                ))
            });
        }
    }
    Ok(out)
}

impl Model {
    pub(crate) fn compile_springs(v: &mut ModelView, target: &str, gravity: [f64; 3]) -> Result<Model, InkError> {
        let items = v.doc.items(target).map_err(InkError::msg)?;
        let relations: Vec<crate::coupling::Related> = crate::coupling::related(&mut v.doc, target).into_iter().filter(|r| r.couple.is_some()).collect();
        let commanded: Vec<String> = v.doc.forms::<crate::Command>().filter(|c| c.run).map(|c| c.path.clone()).collect();
        let released = released(&items, &relations, target, &commanded)?;
        let (mut model, (joints, mut sprung, drives)) = Model::compile_in(v, target, gravity, &released, false, super::build::Purpose::Springs, |v, eps, joints| {
            let mut sprung = Vec::new();
            let mut drives = Vec::new();
            for p in &released {
                let j = &joints.iter().find(|(q, _)| q == p).expect("a released joint").1;
                let frame = path_frame(v, &items, target, p).expect("a joint placed under the target");
                let d = &mut v.doc;
                let rate = d.derivative(j.drive, Var::T);
                let acc = d.derivative(rate, Var::T);
                let unit = if j.turn { std::f64::consts::PI / 180.0 } else { 1.0 };
                let along = (0..eps.len())
                    .filter_map(|k| {
                        let dk = d.derivative(j.drive, Var::Param(eps[k]));
                        let u = d.g.constant(unit);
                        let dk = d.g.mul(u, dk);
                        (d.g.constant_value(dk) != Some(0.0)).then(|| (k, Num::of(&d.g, dk)))
                    })
                    .collect();
                let stiffness = crate::joint::stiffness(j).map(|s| (Num::of(&d.g, s.k), s.site.clone()));
                sprung.push(Sprung {
                    path: p.clone(),
                    turn: j.turn,
                    axis: j.axis,
                    frame: nums(&d.g, &frame),
                    drive: [j.drive, rate, acc].map(|n| Num::of(&d.g, n)),
                    solved: [false; 3],
                    along,
                    stiffness,
                });
                drives.push([j.drive, rate, acc]);
            }
            (joints, sprung, drives)
        })?;
        let simulated: Vec<usize> = model.simulated.iter().flat_map(|(_, owns)| *owns).collect();
        let moving: Vec<usize> =
            (0..v.doc.solves.len()).filter(|&i| (model.solves.contains(&i) || v.doc.solves[i].on_t) && !v.doc.solves[i].owns.iter().any(|k| simulated.contains(k))).collect();
        for (j, nodes) in sprung.iter_mut().zip(&drives) {
            j.solved = nodes.map(|n| v.doc.solves_read(&[n]).iter().any(|i| moving.contains(i)));
        }
        if released.is_empty() {
            return Ok(model);
        }
        let (sets, _) = carried(&items, &released);
        let carriers = |path: &str| -> Vec<usize> { (0..released.len()).filter(|&i| sets[i].contains(path)).collect() };
        for b in &mut model.bodies {
            b.released = carriers(&b.label);
        }
        for l in &mut model.loads {
            l.released = carriers(&l.path);
        }
        let mut read: Vec<NodeId> = joints.iter().filter(|(p, _)| released.contains(p)).filter_map(|(_, j)| crate::joint::stiffness(j).map(|s| s.k)).collect();
        let mut lines = Vec::new();
        for r in relations.iter().filter(|r| stiff(r.couple.as_ref().unwrap())) {
            read.extend(r.couple.as_ref().unwrap().fields());
            let c = r.couple.as_ref().unwrap();
            let name = format!("{}~{} ({})", r.a, r.b, r.kind.as_ref().map_or("", |k| k.name.as_str()));
            let ends = [&r.a, &r.b].map(|path| carriers(path));
            for (i, l) in c.lines.iter().enumerate() {
                let g = &v.doc.g;
                lines.push(Line {
                    name: format!("line {} of {name}", i + 1),
                    pair: (r.a.clone(), r.b.clone()),
                    p: nums(g, &l.at),
                    u: nums(g, &l.dir),
                    h: Num::of(g, l.pitch),
                    k: Num::of(g, l.stiffness.expect("a stiff line")),
                    t0: Num::of(g, c.pretension.expect("a stiff line has a known pretension")),
                    site: c.site.clone(),
                    ends: ends.clone(),
                });
            }
        }
        let own: Vec<usize> = v.doc.coords.iter().map(|c| c.param).collect();
        for k in v.doc.params_read(&read) {
            let name = &v.doc.params[k].name;
            if !own.contains(&k) && !model.reads.contains(name) {
                model.reads.push(name.clone());
            }
        }
        let kept: Vec<String> = joints.iter().filter(|(p, j)| crate::joint::effort(j).is_some() && !released.contains(p)).map(|(p, _)| p.clone()).collect();
        let kept = carried(&items, &kept).0.into_iter().flatten().collect();
        let ctx = Ctx::new(0.0, model.params.clone());
        let wrong = |k: f64| !(k >= 0.0 && k.is_finite());
        let bad =
            lines.iter().map(|l| (l.name.clone(), l.k.at(&ctx))).chain(sprung.iter().filter_map(|j| j.stiffness.as_ref().map(|(k, _)| (format!("joint {}", j.path), k.at(&ctx)))));
        if let Some((name, k)) = bad.into_iter().find(|&(_, k)| wrong(k)) {
            return Err(InkError::msg(format!("the stiffness of {name} is {k}: a stiffness is at least 0 and finite")));
        }
        model.springs = Some(Springs { joints: sprung, lines, kept });
        Ok(model)
    }

    pub(crate) fn unit_motion(&self, frames: &[(V3, V3, bool)], i: usize, r: &[f64], p: &[f64]) -> [f64; 12] {
        let (axis, origin, turn) = frames[i];
        let (dr, dp) = joint_partial(&rot(r), p, axis, origin, turn);
        let mut out = [0.0; 12];
        out[..9].as_chunks_mut::<3>().0.copy_from_slice(&dr);
        out[9..].copy_from_slice(&dp);
        out
    }

    pub(crate) fn spring_frames(&self, ctx: &Ctx) -> Vec<(V3, V3, bool)> {
        let Some(s) = &self.springs else { return Vec::new() };
        s.joints
            .iter()
            .map(|j| {
                let f: Vec<f64> = j.frame.iter().map(|n| n.at(ctx)).collect();
                ([f[j.axis], f[3 + j.axis], f[6 + j.axis]], [f[9], f[10], f[11]], j.turn)
            })
            .collect()
    }

    pub(crate) fn drive_reach(&self, span: (f64, f64), start: &[[f64; 3]], end: &[[f64; 3]]) -> Vec<[[f64; 2]; 3]> {
        let Some(s) = &self.springs else { return Vec::new() };
        let none = vec![[[f64::NEG_INFINITY, f64::INFINITY]; 3]; s.joints.len()];
        let Ok(q) = self.beside(span.0, start) else { return none };
        let Ok(mut ctx) = self.ctx_with(span.0, self.state_params(span.0, &q)) else { return none };
        ctx.t_span = Some(span);
        let h = span.1 - span.0;
        let hull = |a: f64, b: f64, rate: f64| I { lo: (a.min(b) - h * rate).next_down(), hi: (a.max(b) + h * rate).next_up() };
        let boxes: Vec<[I; 3]> = (self.coords.iter().enumerate())
            .map(|(k, c)| match self.simulated.iter().position(|s| s.0 == k) {
                Some(i) => {
                    let ([x0, v0, a0], [x1, v1, a1]) = (start[i], end[i]);
                    let (v, a) = (v0.abs().max(v1.abs()), a0.abs().max(a1.abs()));
                    [hull(x0, x1, v + h * a), hull(v0, v1, a), hull(a0, a1, 0.0)]
                }
                None => [&c.q, &c.dq, &c.ddq].map(|n| n.over(&ctx)),
            })
            .collect();
        let whole = I::new(span.0, span.1);
        let mut spans: Vec<(u32, I)> = Vec::new();
        if let Some(st) = &self.states {
            spans.push((st.t0 as u32, whole));
            for (&(k, jet), b) in st.of.iter().zip(&boxes) {
                if let Some((r, a)) = jet {
                    spans.extend([(k, b[0]), (r, b[1]), (a, b[2])].map(|(p, x)| (p as u32, x)));
                }
            }
        }
        for &(k, [_, v, a, _, _, t0]) in &self.simulated {
            spans.extend([(v as u32, boxes[k][1]), (a as u32, boxes[k][2]), (t0 as u32, whole)]);
        }
        if spans.iter().any(|(_, x)| !(x.lo <= x.hi && x.lo.is_finite() && x.hi.is_finite())) {
            return none;
        }
        ctx.p_spans = ink_core::eval::ParamSpans::new(spans.into_iter().filter(|(_, x)| x.lo < x.hi).map(|(p, x)| (p, (x.lo, x.hi))));
        (s.joints.iter())
            .map(|j| {
                let unit = if j.turn { std::f64::consts::PI / 180.0 } else { 1.0 };
                std::array::from_fn(|o| {
                    if j.solved[o] {
                        return [f64::NEG_INFINITY, f64::INFINITY];
                    }
                    let b = j.drive[o].over(&ctx);
                    if b.lo.is_finite() && b.hi.is_finite() && b.lo <= b.hi { [(unit * b.lo).next_down(), (unit * b.hi).next_up()] } else { [f64::NEG_INFINITY, f64::INFINITY] }
                })
            })
            .collect()
    }

    pub(crate) fn springs_at(&self, ctx: &Ctx, frames: &[(V3, V3, bool)], mass: Vec<f64>) -> At {
        let s = self.springs.as_ref().expect("a model with springs");
        let nr = s.joints.len();
        let mut at = At { g: Vec::new(), kl: Vec::new(), t0: Vec::new(), kj: vec![0.0; nr], drive: Vec::new(), mass };
        for l in &s.lines {
            let p: V3 = l.p.each_ref().map(|e| e.at(ctx));
            let u: V3 = l.u.each_ref().map(|e| e.at(ctx));
            let len = norm(u);
            let u = u.map(|x| x / len);
            let h = l.h.at(ctx);
            let mut g = vec![0.0; nr];
            for (carriers, sign) in l.ends.iter().zip([1.0, -1.0]) {
                for &i in carriers {
                    let (a, o, turn) = frames[i];
                    let (vel, w) = if turn { (cross(a, std::array::from_fn(|k| p[k] - o[k])), a) } else { (a, [0.0; 3]) };
                    g[i] += sign * (dot(u, vel) + h * dot(u, w));
                }
            }
            at.g.push(g);
            at.kl.push(l.k.at(ctx));
            at.t0.push(l.t0.at(ctx));
        }
        for (i, j) in s.joints.iter().enumerate() {
            if let Some((k, _)) = &j.stiffness {
                at.kj[i] = k.at(ctx);
            }
            let unit = if j.turn { std::f64::consts::PI / 180.0 } else { 1.0 };
            at.drive.push(j.drive.each_ref().map(|n| unit * n.at(ctx)));
        }
        at
    }

    pub(crate) fn springs_cut(&self, t: f64, q: &[[f64; 3]]) -> Result<Vec<(String, String)>, String> {
        let Some(s) = &self.springs else { return Ok(Vec::new()) };
        let ctx = &self.ctx_with(t, self.state_params(t, q))?;
        let frames = self.spring_frames(ctx);
        let vals = |n: &[Num]| -> Vec<f64> { n.iter().map(|e| e.at(ctx)).collect() };
        let mut cut = Vec::new();
        for b in self.bodies.iter().filter(|b| !s.kept.contains(&b.label)) {
            let (r, p) = (vals(&b.at.r), vals(&b.at.p));
            for (k, d) in &b.at.dq {
                if !self.coords[*k].moves() || self.simulated.iter().any(|x| x.0 == *k) || !s.joints.iter().any(|j| j.along.iter().any(|(l, _)| l == k)) {
                    continue;
                }
                let mut e = vals(d);
                let mut size: f64 = e.iter().map(|x| x.abs()).sum();
                for &i in &b.released {
                    let Some((_, a)) = s.joints[i].along.iter().find(|(l, _)| l == k) else { continue };
                    let a = a.at(ctx);
                    let u = self.unit_motion(&frames, i, &r, &p);
                    for (x, y) in e.iter_mut().zip(u) {
                        *x -= a * y;
                    }
                    size += a.abs() * u.iter().map(|x| x.abs()).sum::<f64>();
                }
                if e.iter().map(|x| x.abs()).sum::<f64>() > 1e-9 * size {
                    cut.push((b.label.clone(), self.coords[*k].name.clone()));
                }
            }
        }
        Ok(cut)
    }

    pub fn released(&self) -> Vec<(&str, bool)> {
        self.springs.as_ref().map_or_else(Vec::new, |s| s.joints.iter().map(|j| (j.path.as_str(), j.turn)).collect())
    }

    pub fn spring_lines(&self) -> Vec<(&str, &str)> {
        self.springs.as_ref().map_or_else(Vec::new, |s| s.lines.iter().map(|l| (l.name.as_str(), l.site.as_str())).collect())
    }

    pub fn released_stiffness(&self, j: usize) -> f64 {
        let s = self.springs.as_ref().expect("a model with springs");
        s.joints[j].stiffness.as_ref().map_or(0.0, |(k, _)| k.at(&Ctx::new(0.0, self.params.clone())))
    }

    pub fn springs_behind(&self, path: &str) -> Vec<String> {
        let (Some(s), Some(a)) = (&self.springs, self.actuators.iter().find(|a| a.path == path)) else { return Vec::new() };
        let mut out: Vec<String> = Vec::new();
        for b in self.bodies.iter().filter(|b| b.at.dq.iter().any(|(k, _)| a.coupled.contains(k))) {
            for &j in &b.released {
                if !out.contains(&s.joints[j].path) {
                    out.push(s.joints[j].path.clone());
                }
            }
        }
        out
    }

    pub fn sprung(&self, a: &str, b: &str) -> bool {
        self.springs.as_ref().is_some_and(|s| s.lines.iter().any(|l| (l.pair.0 == a && l.pair.1 == b) || (l.pair.0 == b && l.pair.1 == a)))
    }

    pub fn sprung_bodies(&self) -> Vec<String> {
        self.bodies.iter().filter(|b| !b.released.is_empty()).map(|b| b.label.clone()).collect()
    }

    pub fn carried_by(&self, r: usize, labels: &[String]) -> Vec<String> {
        self.bodies.iter().filter(|b| b.of.contains(&r) && labels.contains(&b.label)).map(|b| b.label.clone()).collect()
    }
}
