//! Resolving a spin needs steps of at most sqrt(0.08 / (w^2 + |alpha|)): rotation held within
//! 1% of its unit entries, about 0.28 rad a step.

mod detect;
mod round;

pub(super) use self::detect::{Spin, spin, turning};
#[cfg(test)]
pub(super) use self::round::own_round;
pub(super) use self::round::{about_axis, core_error, own_round_in, spun};
pub(crate) use self::round::{known_round, project_measure, radial_shift_error};

use self::detect::entries;

use super::{Body, Group, M3, Model, Num, Turn, V3};
use ink_core::eval::Ctx;
use ink_core::graph::{NodeId, Var};
use ink_core::interval::{I, add_o, add_up, mag, mul_o, mul_up, sqrt_up, sub_o};
use ink_lang::Doc;

impl Turn {
    pub(super) fn of(d: &mut Doc, s: &Spin, eps: &[u32]) -> Turn {
        let frame = entries(&s.frame);
        let dt: Vec<NodeId> = frame.iter().map(|&e| d.derivative(e, Var::T)).collect();
        let dt2: Vec<NodeId> = dt.iter().map(|&e| d.derivative(e, Var::T)).collect();
        let timed = |d: &mut Doc, ns: &[NodeId]| -> [Num; 12] {
            let v: Vec<Num> = ns.iter().map(|&n| Num::timed(d, n)).collect();
            v.try_into().unwrap_or_else(|_| unreachable!("a placement's 12 numbers"))
        };
        let dq = (0..eps.len())
            .filter_map(|k| {
                let dk: Vec<NodeId> = frame.iter().map(|&e| d.derivative(e, Var::Param(eps[k]))).collect();
                dk.iter().any(|&x| d.g.constant_value(x) != Some(0.0)).then(|| (k, timed(d, &dk)))
            })
            .collect();
        let rad = d.g.constant(s.radians);
        let angle = d.g.mul(rad, s.angle);
        let rate = d.derivative(angle, Var::T);
        let acc = d.derivative(rate, Var::T);
        let along = (0..eps.len())
            .filter_map(|k| {
                let dk = d.derivative(angle, Var::Param(eps[k]));
                (d.g.constant_value(dk) != Some(0.0)).then(|| (k, Num::timed(d, dk)))
            })
            .collect();
        Turn {
            link: s.link.clone(),
            axis: s.turn_axis,
            frame: timed(d, &frame),
            dt: timed(d, &dt),
            dt2: timed(d, &dt2),
            dq,
            angle: Num::timed(d, angle),
            rate: Num::timed(d, rate),
            acc: Num::timed(d, acc),
            along,
        }
    }

    pub(super) fn solved(&self) -> bool {
        self.frame
            .iter()
            .chain(&self.dt)
            .chain(&self.dt2)
            .chain(self.dq.iter().flat_map(|(_, d)| d))
            .chain([&self.rate, &self.acc])
            .chain(self.along.iter().map(|(_, n)| n))
            .any(|n| matches!(n, Num::S(..)))
    }

    // In the frame's axes: w, w' = vee(R^T R'), vee(R^T R''); W = w + theta' e,
    // L = w' + theta'' e + theta' w x e.
    fn swung(&self, ctx: &Ctx, gravity: [f64; 3]) -> Swung {
        let r = m3(&self.frame, ctx);
        let w = ivee(itm(&r, &m3(&self.dt, ctx)));
        let wd = ivee(itm(&r, &m3(&self.dt2, ctx)));
        let lin = isub(itv(&r, &v3(&self.dt2, ctx)), itv(&r, &gravity.map(|x| mul_o(I::point(1000.0), I::point(x)))));
        let e: [I; 3] = std::array::from_fn(|k| I::point(f64::from(u8::from(k == self.axis))));
        let (rate, acc) = (self.rate.over(ctx), self.acc.over(ctx));
        let big = iadd(w, iscale(rate, e));
        let l = iadd(iadd(wd, iscale(acc, e)), iscale(rate, icross(w, e)));
        Swung { r, lin, e, big, l }
    }

    pub(super) fn reach(&self, ctx: &Ctx, gravity: [f64; 3], nq: usize) -> Vec<[f64; 3]> {
        let sw = self.swung(ctx, gravity);
        let zero = [I::point(0.0); 3];
        (0..nq)
            .map(|k| {
                let (ak, vk) = match self.dq.iter().find(|(l, _)| *l == k) {
                    Some((_, d)) => (ivee(itm(&sw.r, &m3(d, ctx))), itv(&sw.r, &v3(d, ctx))),
                    None => (zero, zero),
                };
                let tk = self.along.iter().find(|(l, _)| *l == k).map_or(I::point(0.0), |(_, n)| n.over(ctx));
                self.reach_of(&sw, ak, vk, tk)
            })
            .collect()
    }

    pub(super) fn reach_rigid(&self, ctx: &Ctx, gravity: [f64; 3], motions: &[([I; 3], [I; 3])]) -> Vec<[f64; 3]> {
        let sw = self.swung(ctx, gravity);
        motions.iter().map(|(w, v)| self.reach_of(&sw, itv(&sw.r, w), itv(&sw.r, v), I::point(0.0))).collect()
    }

    // Kane's effort's departure part: dh . c - nu^T dJ L - W^T dJ (nu x W), c = (a0 - g) x nu + v_k x L
    // + W x (W x v_k), nu = a_k + theta_k e; at any angle <= h|c_|_| + d2|x_|_||y_|_| + d1(|x_|_||y_e| + |y_|_||x_e|).
    fn reach_of(&self, sw: &Swung, ak: [I; 3], vk: [I; 3], tk: I) -> [f64; 3] {
        let Swung { lin, e, big, l, .. } = *sw;
        let (i, j, a) = ((self.axis + 1) % 3, (self.axis + 2) % 3, self.axis);
        let across = |x: [I; 3]| hypot_up(mag(x[i]), mag(x[j]));
        let nu = iadd(ak, iscale(tk, e));
        let c = iadd(iadd(icross(lin, nu), icross(vk, l)), icross(big, icross(big, vk)));
        let pairs = [(nu, l), (big, icross(nu, big))];
        let twice = pairs.iter().fold(0.0, |s, &(x, y)| add_up(s, mul_up(across(x), across(y))));
        let once = pairs.iter().fold(0.0, |s, &(x, y)| add_up(s, add_up(mul_up(across(x), mag(y[a])), mul_up(across(y), mag(x[a])))));
        [across(c), twice, once]
    }
}

#[derive(Clone, Copy)]
struct Swung {
    r: [[I; 3]; 3],
    lin: [I; 3],
    e: [I; 3],
    big: [I; 3],
    l: [I; 3],
}

// A part of 0 moves nothing even against an unbounded reach (0 * inf is NaN, not 0); NaN is unbounded.
pub(super) fn departs(dep: (f64, f64, f64), reach: [f64; 3]) -> f64 {
    let times = |d: f64, x: f64| if d == 0.0 { 0.0 } else { mul_up(d, x) };
    let b = add_up(add_up(times(dep.0, reach[0]), times(dep.1, reach[1])), times(dep.2, reach[2]));
    if b.is_nan() { f64::INFINITY } else { b }
}

pub(super) fn hypot_up(x: f64, y: f64) -> f64 {
    sqrt_up(add_up(mul_up(x, x), mul_up(y, y)))
}

fn m3(x: &[Num; 12], ctx: &Ctx) -> [[I; 3]; 3] {
    std::array::from_fn(|p| std::array::from_fn(|q| x[3 * p + q].over(ctx)))
}

fn v3(x: &[Num; 12], ctx: &Ctx) -> [I; 3] {
    std::array::from_fn(|p| x[9 + p].over(ctx))
}

impl Group {
    pub(super) fn moves(&self, dep: (f64, f64, f64), ctx: &Ctx, gravity: [f64; 3], nq: usize) -> Vec<f64> {
        if self.turn.solved() && ctx.t_span.is_some() {
            return vec![f64::INFINITY; nq];
        }
        self.turn.reach(ctx, gravity, nq).into_iter().map(|reach| mul_up(1e-6f64.next_up(), departs(dep, reach))).collect()
    }

    // Force <= h(|L| + |W|^2); moment <= h|a0 - g| + d2(|L_|_| + |W||W_|_|) + d1(|L| + |W|^2);
    // its axial part <= h|(a0 - g)_|_| + d1|L_|_| + |W_|_|(d2|W_|_| + d1|W_e|).
    pub(super) fn shakes(&self, (h, d2, d1): (f64, f64, f64), ctx: &Ctx, gravity: [f64; 3]) -> (f64, f64, f64) {
        if self.turn.solved() && ctx.t_span.is_some() {
            return (f64::INFINITY, f64::INFINITY, f64::INFINITY);
        }
        let Swung { lin, big, l, .. } = self.turn.swung(ctx, gravity);
        let size = |x: [I; 3]| x.iter().map(|c| mag(*c) * mag(*c)).sum::<f64>().sqrt();
        let (i, j) = ((self.turn.axis + 1) % 3, (self.turn.axis + 2) % 3);
        let across = |x: [I; 3]| mag(x[i]).hypot(mag(x[j]));
        let spin = size(l) + size(big) * size(big);
        // 0 * an unbounded motion is 0, not NaN.
        let times = |a: f64, b: f64| if a == 0.0 { 0.0 } else { a * b };
        let moment = times(h, size(lin)) + times(d2, across(l) + size(big) * across(big)) + times(d1, spin);
        let axial = times(h, across(lin)) + times(d1, across(l)) + across(big) * (times(d2, across(big)) + times(d1, mag(big[self.turn.axis])));
        let none = |b: f64| if b.is_nan() { f64::INFINITY } else { b };
        (none(1e-6 * times(h, spin)), none(1e-6 * moment), none(1e-6 * axial))
    }
}

fn iadd(a: [I; 3], b: [I; 3]) -> [I; 3] {
    std::array::from_fn(|k| add_o(a[k], b[k]))
}

fn isub(a: [I; 3], b: [I; 3]) -> [I; 3] {
    std::array::from_fn(|k| sub_o(a[k], b[k]))
}

fn iscale(s: I, a: [I; 3]) -> [I; 3] {
    a.map(|x| mul_o(s, x))
}

fn icross(a: [I; 3], b: [I; 3]) -> [I; 3] {
    std::array::from_fn(|k| {
        let (p, q) = ((k + 1) % 3, (k + 2) % 3);
        sub_o(mul_o(a[p], b[q]), mul_o(a[q], b[p]))
    })
}

fn itm(a: &[[I; 3]; 3], b: &[[I; 3]; 3]) -> [[I; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).fold(I::point(0.0), |s, k| add_o(s, mul_o(a[k][i], b[k][j])))))
}

fn itv(a: &[[I; 3]; 3], v: &[I; 3]) -> [I; 3] {
    std::array::from_fn(|i| (0..3).fold(I::point(0.0), |s, k| add_o(s, mul_o(a[k][i], v[k]))))
}

fn ivee(w: [[I; 3]; 3]) -> [I; 3] {
    let half = I::point(0.5);
    [mul_o(half, sub_o(w[2][1], w[1][2])), mul_o(half, sub_o(w[0][2], w[2][0])), mul_o(half, sub_o(w[1][0], w[0][1]))]
}

impl Body {
    /// What is not known of its departure from round about the axis of the link it spins with, `r` and `t` its place in that
    /// link's frame.
    pub(super) fn unknown_about(&self, axis: usize, r: &M3, t: &V3) -> (f64, f64, f64) {
        let u = self.unknown;
        if u == [0.0; 2] {
            return (0.0, 0.0, 0.0);
        }
        // Shift first-moment uncertainty from the body's center to the group frame's origin:
        // - axial offset `z` adds `|z| * u[0]` to mixed moment `d1` (`|z| * |h| * w^2`)
        // - radial offset `rad` (when center was not snapped to the axis) adds `rad * u[0]` to `d2` (`R * Δh_perp`).
        let coord = |k: usize| mag((0..3).fold(I::point(t[k]), |s, c| add_o(s, mul_o(I::point(r[k][c]), I::point(self.center[c])))));
        let (z, rad) = (coord(axis), hypot_up(coord((axis + 1) % 3), coord((axis + 2) % 3)));
        let shift = |by: f64| if u[0] == 0.0 { 0.0 } else { mul_up(by, u[0]) };
        (u[0], add_up(u[1], shift(rad)), add_up(u[1], shift(z)))
    }
}

impl Model {
    fn unknown(&self, g: &Group) -> (f64, f64, f64) {
        g.members.iter().fold((0.0, 0.0, 0.0), |(h, d2, d1), (_, b, r, t)| {
            let (bh, b2, b1) = self.bodies[*b].unknown_about(g.turn.axis, r, t);
            (add_up(h, bh), add_up(d2, b2), add_up(d1, b1))
        })
    }

    pub(super) fn unknown_shakes(&self, r: usize, ctx: &Ctx, at: &Ctx) -> Vec<(f64, f64, V3)> {
        (0..self.groups.len())
            .filter(|&g| self.carries(r, g))
            .filter_map(|g| {
                let gr = &self.groups[g];
                let dep = self.unknown(gr);
                (dep != (0.0, 0.0, 0.0)).then(|| {
                    let (f, mo, _) = self.shaken_by(g, dep, ctx, at);
                    (f, mo, std::array::from_fn(|k| gr.turn.frame[9 + k].at(at)))
                })
            })
            .collect()
    }

    pub(super) fn shaken_by(&self, g: usize, dep: (f64, f64, f64), ctx: &Ctx, at: &Ctx) -> (f64, f64, f64) {
        let gr = &self.groups[g];
        Some(gr.shakes(dep, ctx, self.gravity)).filter(|(f, mo, ax)| f.is_finite() && mo.is_finite() && ax.is_finite()).unwrap_or_else(|| gr.shakes(dep, at, self.gravity))
    }

    pub(super) fn departures(&self, rest: &[bool], ctx: &Ctx, at: &Ctx) -> Vec<(usize, (f64, f64, f64))> {
        let mut out = Vec::new();
        for (g, gr) in self.groups.iter().enumerate() {
            let dep = self.departure(gr);
            if rest.get(g) == Some(&true) && dep != (0.0, 0.0, 0.0) {
                out.push((g, gr.shakes(dep, ctx, self.gravity)));
            }
            let unknown = self.unknown(gr);
            if unknown != (0.0, 0.0, 0.0) {
                out.push((g, self.shaken_by(g, unknown, ctx, at)));
            }
        }
        out
    }

    pub fn unknown_at(&self, r: usize, t: f64) -> Vec<(f64, f64, V3)> {
        let ctx = Ctx::new(t, self.params.clone());
        let mut out = self.unknown_shakes(r, &ctx, &ctx);
        if !self.balances.is_empty() {
            let m = self.at(t);
            let (f, mo) = self.spread(&m, &self.departures(&[], &ctx, &ctx)).r[r];
            if (f, mo) != (0.0, 0.0) {
                out.push((f, mo, std::array::from_fn(|k| m.reactions[r].frame[9 + k])));
            }
        }
        out
    }

    pub(super) fn unknown_moves(&self, ctx: &Ctx) -> Vec<f64> {
        let nq = self.coords.len();
        let at = Ctx { t_span: None, ..ctx.clone() };
        self.groups.iter().fold(vec![0.0; nq], |sum, gr| {
            let dep = self.unknown(gr);
            if dep == (0.0, 0.0, 0.0) {
                return sum;
            }
            let over = Some(gr.moves(dep, ctx, self.gravity, nq)).filter(|b| b.iter().all(|x| x.is_finite())).unwrap_or_else(|| gr.moves(dep, &at, self.gravity, nq));
            sum.iter().zip(over).map(|(x, y)| x + y).collect()
        })
    }

    pub(super) fn carries(&self, r: usize, g: usize) -> bool {
        self.groups[g].members.iter().any(|m| self.bodies[m.1].of.contains(&r))
    }

    pub(super) fn bounds(&self, steps: &[(f64, f64)], which: &[bool]) -> Vec<Vec<Vec<f64>>> {
        use rayon::prelude::*;
        let ctx = Ctx::new(0.0, self.params.clone());
        let nq = self.coords.len();
        let dep: Vec<(f64, f64, f64)> = self.groups.iter().map(|g| self.departure(g)).collect();
        steps
            .par_iter()
            .map(|&s| {
                let over = Ctx { t: ink_core::eval::span_mid(s), t_span: Some(s), ..ctx.clone() };
                self.groups.iter().zip(&dep).zip(which).filter(|(_, w)| **w).map(|((g, d), _)| g.moves(*d, &over, self.gravity, nq)).collect()
            })
            .collect()
    }

    // Sums every member's non-round departure `(h, d2, d1)` in the group frame using outward-rounded
    // intervals (so opposite large terms cannot cancel a small real offset to zero), plus the direct
    // outward-rounded joint-frame departure induced by each member's `measure` perturbations (covering
    // eccentric `dm * r` on parallel axes as well as tilted-axis `dc` projections when read at rest).
    pub(super) fn departure(&self, g: &Group) -> (f64, f64, f64) {
        let (i, j, a) = ((g.turn.axis + 1) % 3, (g.turn.axis + 2) % 3, g.turn.axis);
        let half_i = I::point(0.5);
        let mv_o = |r: &M3, v: &V3| -> [I; 3] { std::array::from_fn(|row| (0..3).fold(I::point(0.0), |s, col| add_o(s, mul_o(I::point(r[row][col]), I::point(v[col]))))) };
        let rot_sym_o = |r: &M3, m: &M3| -> [[I; 3]; 3] {
            let half = mul_o(half_i, add_o(add_o(I::point(m[0][0]), I::point(m[1][1])), I::point(m[2][2])));
            let sc: [[I; 3]; 3] = std::array::from_fn(|p| std::array::from_fn(|q| sub_o(if p == q { half } else { I::point(0.0) }, I::point(m[p][q]))));
            let tmp: [[I; 3]; 3] = std::array::from_fn(|p| std::array::from_fn(|q| (0..3).fold(I::point(0.0), |s, c| add_o(s, mul_o(I::point(r[p][c]), sc[c][q])))));
            std::array::from_fn(|p| std::array::from_fn(|q| (0..3).fold(I::point(0.0), |s, c| add_o(s, mul_o(tmp[p][c], I::point(r[q][c]))))))
        };
        let mut sum = [[I::point(0.0); 2]; 3];
        let mut extra = [0.0f64; 3];
        for &(_, b, r, t) in &g.members {
            let b = &self.bodies[b];
            let c_rot = mv_o(&r, &b.center);
            let c: [I; 3] = std::array::from_fn(|k| add_o(c_rot[k], I::point(t[k])));
            let m_i = I::point(b.mass);
            let sw = rot_sym_o(&r, &b.inertia);
            let so = |p: usize, q: usize| add_o(sw[p][q], mul_o(m_i, mul_o(c[p], c[q])));
            let base = [[mul_o(m_i, c[i]), mul_o(m_i, c[j])], [mul_o(half_i, sub_o(so(i, i), so(j, j))), so(i, j)], [so(i, a), so(j, a)]];
            for k in 0..3 {
                sum[k][0] = add_o(sum[k][0], base[k][0]);
                sum[k][1] = add_o(sum[k][1], base[k][1]);
            }
            let Some(pivot) = b.measure_pivot else { continue };
            let p_rot = mv_o(&r, &pivot);
            let c_piv: [I; 3] = std::array::from_fn(|k| add_o(p_rot[k], I::point(t[k])));
            for &(dm, dc, di) in &b.measure {
                if !dm.is_finite() || !dc.iter().chain(di.iter().flatten()).all(|x| x.is_finite()) {
                    extra = [f64::INFINITY; 3];
                    continue;
                }
                let dm_i = I::point(dm);
                let m_new = add_o(m_i, dm_i);
                let r_dc = mv_o(&r, &dc);
                let dh_i = add_o(mul_o(dm_i, c_piv[i]), mul_o(m_new, r_dc[i]));
                let dh_j = add_o(mul_o(dm_i, c_piv[j]), mul_o(m_new, r_dc[j]));
                extra[0] = add_up(extra[0], hypot_up(mag(dh_i), mag(dh_j)));

                let d_sw = rot_sym_o(&r, &di);
                let d_so = |p: usize, q: usize| {
                    let dm_term = mul_o(dm_i, mul_o(c_piv[p], c_piv[q]));
                    let dc_term = mul_o(m_new, add_o(add_o(mul_o(c[p], r_dc[q]), mul_o(r_dc[p], c[q])), mul_o(r_dc[p], r_dc[q])));
                    add_o(d_sw[p][q], add_o(dm_term, dc_term))
                };
                let dd2_0 = mul_o(half_i, sub_o(d_so(i, i), d_so(j, j)));
                let dd2_1 = d_so(i, j);
                let dd1_0 = d_so(i, a);
                let dd1_1 = d_so(j, a);
                extra[1] = add_up(extra[1], hypot_up(mag(dd2_0), mag(dd2_1)));
                extra[2] = add_up(extra[2], hypot_up(mag(dd1_0), mag(dd1_1)));
            }
        }
        (
            add_up(hypot_up(mag(sum[0][0]), mag(sum[0][1])), extra[0]),
            add_up(hypot_up(mag(sum[1][0]), mag(sum[1][1])), extra[1]),
            add_up(hypot_up(mag(sum[2][0]), mag(sum[2][1])), extra[2]),
        )
    }
}
