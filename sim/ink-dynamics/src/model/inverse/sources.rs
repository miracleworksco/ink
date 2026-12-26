use super::super::springs::Give;
use super::super::{Coupled, M3, Model, Num, ROUNDING, Rides, Strip, V3, Wrench};
use super::sums::{Posed, Sums, by, known_err};
use ink_core::eval::Ctx;
use ink_core::v3::{cross, dot, norm};

// Gauss-Legendre on -1..1: 2 nodes integrate a line's quadratic exactly; 4 an arc's degree-2 trig terms
// over a quarter turn to 5e-6.
const GAUSS2: [(f64, f64); 2] = [(-0.5773502691896257, 1.0), (0.5773502691896257, 1.0)];
const GAUSS4: [(f64, f64); 4] =
    [(-0.8611363115940526, 0.3478548451374538), (-0.3399810435848563, 0.6521451548625461), (0.3399810435848563, 0.6521451548625461), (0.8611363115940526, 0.3478548451374538)];

/// What one mass source, alone at the far side of its bounds, changes.
pub(crate) struct Source {
    /// Of what each coordinate, then each released joint, needs.
    pub(crate) needs: Vec<f64>,
    /// Whether of its body's own force or moment: what the body asks of whatever carries it, though it ask nothing
    /// more of any coordinate (a payload two screws move by equal and opposite travel loads both).
    pub(crate) loads: bool,
    /// Whether its bounds are known. One with none (a mass not measured) changes whatever it does without bound:
    /// what it asks of the coordinates it moves with (`needs`, infinite there), and what its body asks of whatever
    /// carries it, though it move with none.
    pub(crate) known: bool,
}

pub(super) struct Placed {
    pub(super) r: [f64; 9],
    pub(super) p: V3,
    pub(super) dq: Vec<(usize, [f64; 12])>,
    pub(super) dr: [f64; 9],
    pub(super) dt2: [f64; 12],
}

fn add_alone_wrench(awr: &mut [Wrench], rs: &[usize], x: V3, force: V3) {
    if rs.is_empty() {
        return;
    }
    let moment = cross(x, force);
    for &r in rs {
        let rw = &mut awr[r];
        for k in 0..3 {
            rw.force[k] += force[k];
            rw.moment[k] += moment[k];
        }
    }
}

impl super::super::Body {
    /// The body with each of its mass sources alone at the far side of its bounds (mass, centre, inertia about it): its
    /// measured moments, then what its spin leaves unknown of them. `Model::mass_sources` numbers them in this order.
    pub(in crate::model) fn moved(&self) -> Vec<(f64, V3, M3)> {
        let b = self;
        let plus = |d: M3| -> M3 { std::array::from_fn(|i| std::array::from_fn(|j| b.inertia[i][j] + d[i][j])) };
        let mut out: Vec<(f64, V3, M3)> = b.measure.iter().map(|(dm, dc, di)| (b.mass + dm, std::array::from_fn(|k| b.center[k] + dc[k]), plus(*di))).collect();
        if let Some((_, (_, u))) = b.spin.filter(|_| b.unknown != [0.0; 2] && b.mass > 0.0) {
            let u = u.map(|x| x / norm(u));
            let least = (0..3).min_by(|&i, &j| u[i].abs().total_cmp(&u[j].abs())).expect("an axis");
            let a = cross(u, std::array::from_fn(|k| f64::from(u8::from(k == least))));
            let a = a.map(|x| x / norm(a));
            let w = cross(u, a);
            let [first, second] = b.unknown;
            let pair = |x: V3, y: V3| -> M3 { std::array::from_fn(|i| std::array::from_fn(|j| second * (x[i] * y[j] + y[i] * x[j]))) };
            let off = |e: V3| -> V3 { std::array::from_fn(|k| b.center[k] + first / b.mass * e[k]) };
            let flat: M3 = std::array::from_fn(|i| std::array::from_fn(|j| second * (a[i] * a[j] - w[i] * w[j])));
            out.extend([off(a), off(w)].map(|c| (b.mass, c, b.inertia)));
            out.extend([pair(a, u), pair(w, u), flat, pair(a, w)].map(|d| (b.mass, b.center, plus(d))));
        }
        out
    }
}

impl Model {
    pub(super) fn placed(&self, b: &super::super::Body, ctx: &Ctx, frames: &[(V3, V3, bool)]) -> Placed {
        let at = &b.at;
        // A pose and its derivatives share the entire transform chain. Run each
        // operation once per pose. Keep constants out of the tape altogether.
        let tape = at.pose.get_or_init(|| {
            let fields = at.r.iter().chain(&at.p).chain(at.dq.iter().flat_map(|(_, d)| d)).chain(&at.dr).chain(&at.dt2);
            let tapes: Vec<_> = fields
                .filter_map(|n| match n {
                    Num::C(_) => None,
                    Num::T(t) | Num::S(t, _) => Some(t.as_ref()),
                })
                .collect();
            (!tapes.is_empty()).then(|| ink_core::tape::Tape::many(&tapes))
        });
        let mut values = Vec::new();
        if let Some(tape) = tape {
            ink_core::eval::eval_points_many(tape, ctx, &[[0.0; 3]], &mut values);
        }
        let mut values = values.into_iter();
        let mut at_ctx = |e: &Num| match e {
            Num::C(c) => *c,
            _ => values.next().expect("one value per pose field"),
        };
        let (r, p) = (at.r.each_ref().map(&mut at_ctx), at.p.each_ref().map(&mut at_ctx));
        let dq = at
            .dq
            .iter()
            .map(|(k, d)| (*k, d.each_ref().map(&mut at_ctx)))
            .chain(b.released.iter().map(|&i| (self.coords.len() + i, self.unit_motion(frames, i, &r, &p))))
            .collect();
        Placed { r, p, dq, dr: at.dr.each_ref().map(&mut at_ctx), dt2: at.dt2.each_ref().map(at_ctx) }
    }

    /// What each mass source alone, at the far side of its bounds, changes of what the coordinates and the released
    /// joints need (the joints at the gives `released`, each with its speed and acceleration), and whether it changes
    /// what its body asks of whatever carries it (`Source::loads`).
    pub(crate) fn mass_sources(&self, t: f64, q: &[[f64; 3]], released: &[[f64; 3]]) -> Result<Vec<Source>, String> {
        let ctx = self.near_ctx(t, q)?;
        let nq = self.coords.len();
        let n = nq + released.len();
        let gv = self.gravity.map(|x| 1000.0 * x);
        let frames = self.spring_frames(&ctx);
        let row = |f: &[f64], scale: &[f64], gm: &[Vec<f64>], k: usize| -> (f64, f64) {
            let terms = released.iter().enumerate().map(|(j, [_, _, a])| 1e-6 * gm[k][nq + j] * a);
            (f[k] + terms.clone().sum::<f64>(), ROUNDING * (scale[k] + terms.map(f64::abs).sum::<f64>()))
        };
        let swings = self.swings(&ctx, &frames);
        let mut out = Vec::new();
        for b in self.bodies.iter().filter(|b| !b.measure.is_empty() || b.unknown != [0.0; 2]) {
            let Placed { r, p, dq, dr, dt2 } = self.placed(b, &ctx, &frames);
            let posed = Posed::new(&r, &dr, &p, &dt2, &dq);
            // A change within 16 roundings is none, as simulate::forces holds the accelerations' residual.
            let alone = |mass: f64, c: V3, inertia: &M3| -> (Vec<(f64, f64)>, (V3, V3)) {
                let (mut f, mut scale, mut gm) = (vec![0.0; n], vec![0.0; n], vec![vec![0.0; n]; n]);
                let mut wr = [Wrench { force: [0.0; 3], moment: [0.0; 3], frame: [0.0; 12], noise: (0.0, 0.0) }];
                Sums { f: &mut f, scale: &mut scale, gm: &mut gm, heft: None, wr: &mut wr, gv }.rigid(&posed, mass, c, inertia, &[0]);
                let mut rows: Vec<(f64, f64)> = (0..n).map(|k| row(&f, &scale, &gm, k)).collect();
                if !b.released.is_empty() && !released.is_empty() {
                    let mut give = Give::none(n, released.len());
                    posed.give(b.at.dp.each_ref().map(|e| e.at(&ctx)), gv, mass, c, inertia, &b.released, &swings, &mut give);
                    for (k, row) in rows.iter_mut().enumerate() {
                        let (need, size) = give.needs(k, released.iter().enumerate().map(|(i, [d, v, _])| (i, *d, *v)));
                        *row = (row.0 + need, row.1 + ROUNDING * size);
                    }
                }
                (rows, (wr[0].force, wr[0].moment))
            };
            let (base, wrench) = alone(b.mass, b.center, &b.inertia);
            let change =
                |moved: Vec<(f64, f64)>| -> Vec<f64> { moved.iter().zip(&base).map(|(x, y)| if (x.0 - y.0).abs() <= 16.0 * x.1.max(y.1) { 0.0 } else { x.0 - y.0 }).collect() };
            for (mass, center, inertia) in b.moved() {
                if !mass.is_finite() {
                    // Not measured: unknown along whatever it moves with, which says it, and in what its body asks
                    // of whatever carries it, wherever it asks anything (its weight, or the force that accelerates
                    // it): a body kept still by motions that cancel still loads the couplings that carry it.
                    let needs = (0..n).map(|k| if dq.iter().any(|d| d.0 == k) { f64::INFINITY } else { 0.0 }).collect();
                    out.push(Source { needs, loads: wrench != ([0.0; 3], [0.0; 3]), known: false });
                    continue;
                }
                let (moved, far) = alone(mass, center, &inertia);
                out.push(Source { needs: change(moved), loads: far != wrench, known: true });
            }
        }
        for s in self.strips.iter().filter(|s| s.err != 0.0) {
            let err = known_err(s);
            let (f, scale, gm, wr) = self.carried_alone(s, &ctx, n, gv);
            let needs = (0..n)
                .map(|k| {
                    let (x, rounding) = row(&f, &scale, &gm, k);
                    if x.abs() <= 16.0 * rounding { 0.0 } else { by(err, x) }
                })
                .collect();
            out.push(Source { needs, loads: wr.iter().any(|w| w.force != [0.0; 3] || w.moment != [0.0; 3]), known: err.is_finite() });
        }
        Ok(out)
    }

    /// Whether the mass source `j` (as `mass_sources` numbers them) may change, through what its body asks of whatever
    /// carries it, a coupling that moves a simulated coordinate. The couplings' tensions are what the balances of the
    /// joints that carry their parts give: a body's load reaches the couplings acting on the balanced joints that carry
    /// it, those every coupling acting on a balanced joint they act on, and so on; and a coupling's load, and so its
    /// loss, is of its tensions. A body none of whose couplings so reached moves a simulated coordinate changes no
    /// load or loss along them, whatever it weighs, and is not moved to ask (a payload held down by a
    /// one-way line on a mechanism beside a lift, made heavy enough that the line would push, left no tension found,
    /// the lift's with the rest, before it was asked whether it reached the lift). A strip's mass, and a body on a
    /// sprung joint (whose springs carry what it weighs), may.
    pub(crate) fn source_couples(&self, j: usize) -> bool {
        let (mut k, mut body) = (j, None);
        for b in &self.bodies {
            let own = b.moved().len();
            if k < own {
                body = Some(b);
                break;
            }
            k -= own;
        }
        let Some(b) = body.filter(|b| b.released.is_empty()) else { return true };
        let sims: Vec<usize> = self.simulated.iter().map(|s| s.0).collect();
        let mut loaded: Vec<bool> = (0..self.reactions.len()).map(|r| b.of.contains(&r)).collect();
        let mut reached = vec![false; self.couplings.len()];
        loop {
            let mut more = false;
            for (c, coupled) in self.couplings.iter().enumerate() {
                if reached[c] || !self.balances.iter().any(|x| loaded[x.reaction] && coupled.side[x.reaction] != 0) {
                    continue;
                }
                if coupled.moves(&sims) {
                    return true;
                }
                (reached[c], more) = (true, true);
                self.balances.iter().filter(|x| coupled.side[x.reaction] != 0).for_each(|x| loaded[x.reaction] = true);
            }
            if !more {
                return false;
            }
        }
    }

    pub(super) fn carry(&self, s: &Strip, ctx: &Ctx, mass: f64, sums: &mut Sums, mut alone: Option<(&mut [f64], &mut [Wrench])>) {
        let v3 = |n: &[Num; 3]| -> V3 { n.each_ref().map(|e| e.at(ctx)) };
        let (shift, length, total) = (s.shift.at(ctx), s.length.at(ctx), s.total.at(ctx));
        let n = s.pieces.len();
        let turns = if s.closed && total > 0.0 { (shift / total).floor() as i64..=((shift + length) / total).floor() as i64 } else { 0..=0 };
        let mut col = Vec::new();
        let mut dq_j: Vec<(usize, V3)> = Vec::new();
        let mut pts: Vec<[f64; 3]> = Vec::new();
        let mut ws: Vec<f64> = Vec::new();
        let mut pos: Vec<V3> = Vec::new();
        let mut acc: Vec<V3> = Vec::new();
        let mut on_buf: Vec<(usize, f64)> = Vec::new();
        let gv = sums.gv;
        let nr = sums.wr.len();
        for i in 0..n {
            let len = s.lengths[i].at(ctx);
            if len <= 0.0 {
                continue;
            }
            pts.clear();
            ws.clear();
            for turn in turns.clone() {
                let start = s.starts[i].at(ctx) + turn as f64 * total;
                let lo = if !s.closed && i == 0 { f64::NEG_INFINITY } else { start };
                let hi = if !s.closed && i + 1 == n { f64::INFINITY } else { start + len };
                let (a, b) = (lo.max(shift), hi.min(shift + length));
                if !(b > a) {
                    continue;
                }
                let (rule, parts): (&[(f64, f64)], usize) = match &s.sweeps[i] {
                    None => (&GAUSS2, 1),
                    Some(sw) => (&GAUSS4, ((b - a) * sw.at(ctx).abs() / len / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize),
                };
                let h = (b - a) / parts as f64;
                for part in 0..parts {
                    let mid = a + h * (part as f64 + 0.5);
                    for &(node, weight) in rule {
                        pts.push([mid + 0.5 * h * node - start, 0.0, 0.0]);
                        ws.push(0.5 * h * weight);
                    }
                }
            }
            if pts.is_empty() {
                continue;
            }
            let p = &s.pieces[i];
            let mut at_into = |n: &[Num; 3], out: &mut Vec<V3>| {
                out.clear();
                out.resize(pts.len(), [0.0; 3]);
                for (k, e) in n.iter().enumerate() {
                    e.at_points(ctx, &pts, &mut col);
                    for (o, v) in out.iter_mut().zip(&col) {
                        o[k] = *v;
                    }
                }
            };
            at_into(&p.pos, &mut pos);
            at_into(&p.acc, &mut acc);
            let dq: Vec<(usize, Vec<V3>)> =
                p.dq.iter()
                    .map(|(k, d)| {
                        let mut out = Vec::new();
                        at_into(d, &mut out);
                        (*k, out)
                    })
                    .collect();
            for (j, &w) in ws.iter().enumerate() {
                dq_j.clear();
                for (k, d) in &dq {
                    dq_j.push((*k, d[j]));
                }
                sums.point(w * mass, pos[j], acc[j], &dq_j, &s.of);
                if let Some((ref mut af, ref mut awr)) = alone {
                    let force: V3 = std::array::from_fn(|k| 1e-6 * w * (acc[j][k] - gv[k]));
                    for &(k, jv) in &dq_j {
                        af[k] += dot(jv, force);
                    }
                    add_alone_wrench(awr, &s.of, pos[j], force);
                }
            }
            if let Some(&rides) = s.on.get(i) {
                let on_rs = |c: &Coupled, e: usize| -> Vec<usize> { (0..nr).filter(|&r| c.carries[r][e] && !s.of.contains(&r)).collect() };
                match rides {
                    Rides::Span(ci, l) => {
                        let c = &self.couplings[ci];
                        let (q, u, _, len_n) = &c.lines[l];
                        let (q, u, line_len) = (v3(q), v3(u), len_n.at(ctx));
                        let nrm = norm(u);
                        let a_end: V3 = std::array::from_fn(|k| q[k] + u[k] / nrm * line_len);
                        let rs0 = on_rs(c, 0);
                        let rs1 = on_rs(c, 1);
                        for (j, &w) in ws.iter().enumerate() {
                            let along = (0..3).map(|k| (pos[j][k] - q[k]) * u[k] / nrm).sum::<f64>() / line_len;
                            if (0.0..=1.0).contains(&along) {
                                on_buf.clear();
                                on_buf.extend(rs0.iter().map(|&r| (r, along)));
                                sums.held(w * mass, a_end, acc[j], &on_buf);
                                on_buf.clear();
                                on_buf.extend(rs1.iter().map(|&r| (r, 1.0 - along)));
                                sums.held(w * mass, q, acc[j], &on_buf);
                                if let Some((_, ref mut awr)) = alone {
                                    let force: V3 = std::array::from_fn(|k| 1e-6 * w * (acc[j][k] - gv[k]));
                                    add_alone_wrench(awr, &rs0, a_end, force.map(|v| along * v));
                                    add_alone_wrench(awr, &rs1, q, force.map(|v| (1.0 - along) * v));
                                }
                            } else {
                                let rs = if along < 0.0 { &rs1 } else { &rs0 };
                                on_buf.clear();
                                on_buf.extend(rs.iter().map(|&r| (r, 1.0)));
                                sums.held(w * mass, pos[j], acc[j], &on_buf);
                                if let Some((_, ref mut awr)) = alone {
                                    let force: V3 = std::array::from_fn(|k| 1e-6 * w * (acc[j][k] - gv[k]));
                                    add_alone_wrench(awr, rs, pos[j], force.map(|v| 1.0 * v));
                                }
                            }
                        }
                    }
                    Rides::Wrap(ci, _, e) => {
                        let rs = on_rs(&self.couplings[ci], e);
                        on_buf.clear();
                        on_buf.extend(rs.iter().map(|&r| (r, 1.0)));
                        for (j, &w) in ws.iter().enumerate() {
                            sums.held(w * mass, pos[j], acc[j], &on_buf);
                            if let Some((_, ref mut awr)) = alone {
                                let force: V3 = std::array::from_fn(|k| 1e-6 * w * (acc[j][k] - gv[k]));
                                add_alone_wrench(awr, &rs, pos[j], force.map(|v| 1.0 * v));
                            }
                        }
                    }
                }
            }
        }
    }

    fn carried_alone(&self, s: &Strip, ctx: &Ctx, n: usize, gv: V3) -> (Vec<f64>, Vec<f64>, Vec<Vec<f64>>, Vec<Wrench>) {
        let (mut f, mut scale, mut gm) = (vec![0.0; n], vec![0.0; n], vec![vec![0.0; n]; n]);
        let mut wr: Vec<Wrench> = self.reactions.iter().map(|_| Wrench { force: [0.0; 3], moment: [0.0; 3], frame: [0.0; 12], noise: (0.0, 0.0) }).collect();
        self.carry(s, ctx, 1.0, &mut Sums { f: &mut f, scale: &mut scale, gm: &mut gm, heft: None, wr: &mut wr, gv }, None);
        (f, scale, gm, wr)
    }
}

#[test]
fn a_shared_pose_matches_individual_derivatives_bit_for_bit() {
    use crate::tests::REGISTRY;
    let d = ink_lang::Doc::load_str_in(&REGISTRY, crate::tests::ARM, "arm.ink", std::path::Path::new("."), &[]).unwrap();
    let model = crate::mechanism::build(&d.reloader().unwrap(), "root", [0.0, 0.0, -9.81], 0.0, &[], true).unwrap();
    let b = &model.bodies[0];
    let a = &b.at;
    assert!(!a.dq.is_empty());
    for t in [0.0, 0.37, 1.45] {
        let ctx = Ctx::new(t, model.params.clone());
        let pose = model.placed(b, &ctx, &[]);
        let fields = a.r.iter().chain(&a.p).chain(a.dq.iter().flat_map(|(_, d)| d)).chain(&a.dr).chain(&a.dt2);
        let actual = pose.r.iter().chain(&pose.p).chain(pose.dq.iter().flat_map(|(_, d)| d)).chain(&pose.dr).chain(&pose.dt2);
        assert_eq!(actual.map(|n| n.to_bits()).collect::<Vec<_>>(), fields.map(|n| n.at(&ctx).to_bits()).collect::<Vec<_>>());
    }
}
