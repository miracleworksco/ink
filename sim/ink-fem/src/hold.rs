//! A fix's hold by Nitsche's method: the held value imposed weakly and consistently on the held boundary.

use crate::element::{shape_n, signs};
use crate::numerics::max_nonfinite;
use ink_core::interval::{add_dir, mul_dir};
use ink_core::{V3, v3};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Trace {
    pub hold: usize,
    pub xi: V3,
    pub w: f64,
    pub wt: f64,
    pub n: V3,
    pub v: [f64; 3],
    pub p: [[f64; 3]; 3],
}

/// One hold's terms in a cell: energy u^T kh u / 2 + u^T kuw w + w^T kww w / 2, w the held value at the nodes.
pub(crate) struct Terms {
    pub kh: Vec<f64>,
    kuw: Vec<f64>,
    kww: Vec<f64>,
    pub gu: Vec<f64>,
    /// Upper-rounded sum of `|term|` for every additive contribution into `gu`.
    pub gu_abs: Vec<f64>,
    pub gw: Vec<f64>,
    /// Upper-rounded sum of `|term|` for every additive contribution into `gw`.
    pub gw_abs: Vec<f64>,
    pub mass: [f64; 64],
    pub lift: Vec<f64>,
    /// Upper-rounded sum of `|term|` for every additive contribution into `lift`.
    pub lift_abs: Vec<f64>,
}

impl Terms {
    /// Identical after tying, including the sign of zero and the rounding bounds.
    pub(crate) fn identical(&self, other: &Self) -> bool {
        fn fields(t: &Terms) -> [&[f64]; 10] {
            let Terms { kh, kuw, kww, gu, gu_abs, gw, gw_abs, mass, lift, lift_abs } = t;
            [kh.as_slice(), kuw, kww, gu, gu_abs, gw, gw_abs, mass, lift, lift_abs]
        }
        fields(self).into_iter().zip(fields(other)).all(|(a, b)| a.iter().map(|v| v.to_bits()).eq(b.iter().map(|v| v.to_bits())))
    }

    pub fn zero(ndof: usize) -> Terms {
        let ne = 8 * ndof;
        Terms {
            kh: vec![0.0; ne * ne],
            kuw: vec![0.0; ne * ne],
            kww: vec![0.0; ne * ne],
            gu: vec![0.0; ne],
            gu_abs: vec![0.0; ne],
            gw: vec![0.0; ne],
            gw_abs: vec![0.0; ne],
            mass: [0.0; 64],
            lift: vec![0.0; ne],
            lift_abs: vec![0.0; ne],
        }
    }

    pub fn held_value_alone(self) -> Terms {
        let ne = self.kh.len().isqrt();
        let (kww, gw, gw_abs, mass) = (self.kww().to_vec(), self.gw, self.gw_abs, self.mass);
        Terms { kh: vec![0.0; ne * ne], kuw: vec![0.0; ne * ne], kww, gu: vec![0.0; ne], gu_abs: vec![0.0; ne], gw, gw_abs, mass, lift: vec![0.0; ne], lift_abs: vec![0.0; ne] }
    }

    pub fn kuw(&self) -> std::borrow::Cow<'_, [f64]> {
        if self.kuw.is_empty() { self.kh.iter().map(|v| 0.0 - v).collect() } else { std::borrow::Cow::Borrowed(&self.kuw) }
    }

    pub fn kww(&self) -> &[f64] {
        if self.kww.is_empty() { &self.kh } else { &self.kww }
    }

    pub fn kuw_mut(&mut self) -> &mut [f64] {
        self.untie();
        &mut self.kuw
    }

    pub fn kww_mut(&mut self) -> &mut [f64] {
        self.untie();
        &mut self.kww
    }

    /// Drops kuw and kww where they are exactly -kh and kh to the bit (penalties).
    pub fn tie(mut self) -> Terms {
        let tied = self.kh.iter().zip(&self.kuw).zip(&self.kww).all(|((h, u), w)| u.to_bits() == (0.0 - h).to_bits() && w.to_bits() == h.to_bits());
        if tied && !self.kuw.is_empty() {
            (self.kuw, self.kww) = (Vec::new(), Vec::new());
        }
        self
    }

    fn untie(&mut self) {
        if self.kuw.is_empty() {
            self.kuw = self.kuw().into_owned();
            self.kww = self.kh.clone();
        }
    }

    pub fn add(&mut self, o: &Terms) {
        self.untie();
        let (ouw, oww) = (o.kuw(), o.kww());
        for (a, b) in
            [(&mut self.kh, &o.kh[..]), (&mut self.kuw, &ouw[..]), (&mut self.kww, oww), (&mut self.gu, &o.gu[..]), (&mut self.gw, &o.gw[..]), (&mut self.lift, &o.lift[..])]
        {
            a.iter_mut().zip(b).for_each(|(a, b)| *a += b);
        }
        self.gu_abs.iter_mut().zip(&o.gu_abs).for_each(|(a, &b)| *a = add_dir(*a, b, true));
        self.gw_abs.iter_mut().zip(&o.gw_abs).for_each(|(a, &b)| *a = add_dir(*a, b, true));
        self.lift_abs.iter_mut().zip(&o.lift_abs).for_each(|(a, &b)| *a = add_dir(*a, b, true));
        self.mass.iter_mut().zip(&o.mass).for_each(|(a, b)| *a += b);
    }

    pub fn at(mut self, gamma: f64) -> Terms {
        self.untie();
        let more = gamma - 1.0;
        for ((h, u), w) in self.kh.iter_mut().zip(self.kuw.iter_mut()).zip(self.kww.iter_mut()) {
            (*h, *u, *w) = (*h + more * *w, *u - more * *w, gamma * *w);
        }
        for i in 0..self.gu.len() {
            let add_term = more * self.lift[i];
            let next_g = self.gu[i] + add_term;
            let add_abs = max_nonfinite(mul_dir(more.abs(), self.lift_abs[i], true), add_term.abs());
            self.gu_abs[i] = max_nonfinite(add_dir(self.gu_abs[i], add_abs, true), next_g.abs());
            self.gu[i] = next_g;
            let next_w = gamma * self.gw[i];
            self.gw_abs[i] = max_nonfinite(mul_dir(gamma.abs(), self.gw_abs[i], true), next_w.abs());
            self.gw[i] = next_w;
            let next_l = gamma * self.lift[i];
            self.lift_abs[i] = max_nonfinite(mul_dir(gamma.abs(), self.lift_abs[i], true), next_l.abs());
            self.lift[i] = next_l;
        }
        self.mass.iter_mut().for_each(|m| *m *= gamma);
        self
    }
}

pub(crate) fn penalty(ndof: usize, dofs: &[bool], m: &[f64; 64], g: &[f64], beta: f64) -> Terms {
    penalty_with_abs(ndof, dofs, m, g, None, beta)
}

pub(crate) fn penalty_with_abs(ndof: usize, dofs: &[bool], m: &[f64; 64], g: &[f64], g_abs: Option<&[f64]>, beta: f64) -> Terms {
    let ne = 8 * ndof;
    let mut t = Terms::zero(ndof);
    for ij in 0..64 {
        for d in (0..ndof).filter(|&d| dofs[d]) {
            let (r, c, v) = ((ij / 8) * ndof + d, (ij % 8) * ndof + d, beta * m[ij]);
            (t.kh[r * ne + c], t.kuw[r * ne + c], t.kww[r * ne + c]) = (v, -v, v);
        }
    }
    for (i, &v) in g.iter().enumerate() {
        let bv = beta * v;
        let va = g_abs.map_or_else(|| v.abs(), |ga| max_nonfinite(ga[i], v.abs()));
        let bva = max_nonfinite(mul_dir(beta.abs(), va, true), bv.abs());
        (t.gu[i], t.gu_abs[i], t.gw[i], t.gw_abs[i], t.lift[i], t.lift_abs[i]) = (bv, bva, bv, bva, bv, bva);
    }
    t.mass = m.map(|v| beta * v);
    t
}

/// Of two cubes sharing a face, exactly one owns a plane on it (`owns`), from a number both compute
/// alike: each cube's own offset of the plane rounds differently.
pub(crate) fn plane_piece(g: &[f64; 4], s: f64, clips: &[[f64; 4]], owns: &dyn Fn(usize, f64) -> bool) -> Vec<V3> {
    let Some((n, d)) = crate::occupancy::unit_plane(g) else {
        return Vec::new();
    };
    let g0 = -d;
    let (half, tie) = (0.5 * s, 1e-9 * s);
    let a = (0..3).max_by(|&x, &y| n[x].abs().total_cmp(&n[y].abs())).unwrap_or(0);
    let across: f64 = (0..3).filter(|&b| b != a).map(|b| half * n[b].abs()).sum();
    if across <= tie && (g0.abs() - half * n[a].abs()).abs() <= tie {
        let side = if (g0 < 0.0) != (n[a] < 0.0) { 1.0 } else { -1.0 };
        if !owns(a, side) {
            return Vec::new();
        }
        return clipped(face(a, side, half), clips, tie);
    }
    let span = half * (n[0].abs() + n[1].abs() + n[2].abs());
    if !(g0 > -span && g0 <= span) {
        return Vec::new();
    }
    let p0 = v3::scale(n, d);
    let a = if n[0].abs() <= n[1].abs() && n[0].abs() <= n[2].abs() {
        [1.0, 0.0, 0.0]
    } else if n[1].abs() <= n[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let e1 = v3::direction(v3::cross(n, a)).unwrap_or([0.0; 3]);
    let e2 = v3::direction(v3::cross(n, e1)).unwrap_or([0.0; 3]);
    let r = 2.0 * s;
    let mut poly: Vec<V3> = [(-r, -r), (r, -r), (r, r), (-r, r)].iter().map(|&(x, y)| v3::add(p0, v3::add(v3::scale(e1, x), v3::scale(e2, y)))).collect();
    for k in 0..3 {
        for way in [1.0, -1.0] {
            let mut c = [-half, 0.0, 0.0, 0.0];
            c[1 + k] = way;
            poly = clip(&poly, &c, tie);
        }
    }
    clipped(poly, clips, tie)
}

fn clipped(mut poly: Vec<V3>, clips: &[[f64; 4]], tie: f64) -> Vec<V3> {
    for c in clips {
        poly = match crate::occupancy::unit_plane(c) {
            Some((n, d)) => clip(&poly, &[-d, n[0], n[1], n[2]], tie),
            None => clip(&poly, c, 0.0),
        };
    }
    poly
}

fn face(a: usize, side: f64, half: f64) -> Vec<V3> {
    let (u, v) = ((a + 1) % 3, (a + 2) % 3);
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .iter()
        .map(|&(x, y)| {
            let mut p = [0.0; 3];
            (p[a], p[u], p[v]) = (side * half, x * half, y * half);
            p
        })
        .collect()
}

pub(crate) const PAIRS: [(usize, usize); 6] = [(0, 0), (1, 1), (2, 2), (0, 1), (1, 2), (0, 2)];

pub(crate) fn add_tetra(sums: &mut (f64, V3, [f64; 6]), a: V3, b: V3, c: V3, v: f64) {
    sums.0 += v;
    let sum = v3::add(a, v3::add(b, c));
    (0..3).for_each(|i| sums.1[i] += v * sum[i] / 4.0);
    for (q, (i, j)) in PAIRS.into_iter().enumerate() {
        sums.2[q] += v / 20.0 * (a[i] * a[j] + b[i] * b[j] + c[i] * c[j] + sum[i] * sum[j]);
    }
}

pub(crate) fn clip(poly: &[V3], c: &[f64; 4], tie: f64) -> Vec<V3> {
    let f = |p: V3| c[0] + c[1] * p[0] + c[2] * p[1] + c[3] * p[2];
    let mut out = Vec::with_capacity(poly.len() + 1);
    for (k, &p) in poly.iter().enumerate() {
        let q = poly[(k + 1) % poly.len()];
        let (fp, fq) = (f(p), f(q));
        if fp <= tie {
            out.push(p);
        }
        if (fp <= tie) != (fq <= tie) {
            let t = (fp / (fp - fq)).clamp(0.0, 1.0);
            out.push(std::array::from_fn(|a| p[a] + t * (q[a] - p[a])));
        }
    }
    out
}

/// The volume of a cube of side `s` about the origin inside every plane, with its first and second moments, by
/// the divergence theorem over its surface. The cube is cut by a plane at a time and what each face lost goes to
/// the plane's own, point for point, so the surface closes to the bit however near a plane lies to a face or to
/// another plane. Faces and planes clipped each on their own did not close: a plane a ten-millionth of a turn off
/// a face left a hole a hundredth of the cube wide, and its thin part a middle many cubes away.
pub(crate) fn within(planes: &[[f64; 4]], s: f64) -> (f64, V3, [f64; 6]) {
    const NOTHING: (f64, V3, [f64; 6]) = (0.0, [0.0; 3], [0.0; 6]);
    let (half, tie) = (0.5 * s, 1e-9 * s);
    // Each face's corners, the way round that faces out.
    let mut faces: Vec<Vec<V3>> = (0..3)
        .flat_map(|a| {
            let mut far = face(a, -1.0, half);
            far.reverse();
            [face(a, 1.0, half), far]
        })
        .collect();
    let mut cut: Vec<(V3, V3)> = Vec::new();
    for g in planes {
        let Some((n, d)) = crate::occupancy::unit_plane(g) else {
            if !(g[0] < 0.0) {
                return NOTHING;
            }
            continue;
        };
        let past = |p: &V3| v3::dot(n, *p) - d;
        let reach = half * (n[0].abs() + n[1].abs() + n[2].abs());
        if -reach - d >= -tie {
            return NOTHING;
        }
        if reach - d <= tie {
            continue;
        }
        cut.clear();
        for poly in &mut faces {
            if poly.iter().all(|p| past(p) <= 0.0) {
                continue;
            }
            let mut kept = Vec::with_capacity(poly.len() + 1);
            // Where the face is left and where it is entered again, a pair for each stretch past the plane.
            let (mut left, mut entered) = (Vec::new(), Vec::new());
            for (k, &p) in poly.iter().enumerate() {
                let q = poly[(k + 1) % poly.len()];
                let (fp, fq) = (past(&p), past(&q));
                if fp <= 0.0 {
                    kept.push(p);
                }
                if (fp <= 0.0) != (fq <= 0.0) {
                    // From the end inside, whichever face asks: both take the same point.
                    let (inner, outer, t) = if fp <= 0.0 { (p, q, fp / (fp - fq)) } else { (q, p, fq / (fq - fp)) };
                    let at: V3 = std::array::from_fn(|a| inner[a] + t * (outer[a] - inner[a]));
                    kept.push(at);
                    if fp <= 0.0 { left.push(at) } else { entered.push(at) }
                }
            }
            if !entered.is_empty() {
                // A face entered before it is left begins past the plane: its first way in ends its last way out.
                let begins_past = past(&poly[0]) > 0.0;
                let n = entered.len();
                cut.extend(left.iter().enumerate().map(|(i, &l)| (entered[(i + usize::from(begins_past)) % n], l)).filter(|(a, b)| a != b));
            }
            *poly = kept;
        }
        // The plane's own face, along what each face lost, the other way.
        while let Some((from, mut to)) = cut.pop() {
            let mut own = vec![from];
            while to != from {
                own.push(to);
                let Some(k) = cut.iter().position(|c| c.0 == to) else { break };
                to = cut.swap_remove(k).1;
            }
            faces.push(own);
        }
    }
    let mut sums = NOTHING;
    for poly in &faces {
        for k in 1..poly.len().saturating_sub(1) {
            let (a, b, c) = (poly[0], poly[k], poly[k + 1]);
            add_tetra(&mut sums, a, b, c, v3::dot(a, v3::cross(b, c)) / 6.0);
        }
    }
    (sums.0.max(0.0), sums.1, sums.2)
}

/// A fan of triangles, each by its edges' midpoints (exact for quadratics).
pub(crate) fn polygon_points(poly: &[V3]) -> Vec<(V3, f64)> {
    let mut out = Vec::new();
    for k in 1..poly.len().saturating_sub(1) {
        let (a, b, c) = (poly[0], poly[k], poly[k + 1]);
        let area = 0.5 * v3::norm(v3::cross(v3::sub(b, a), v3::sub(c, a)));
        if area > 0.0 {
            let mid = |p: V3, q: V3| v3::scale(v3::add(p, q), 0.5);
            for p in [mid(a, b), mid(b, c), mid(c, a)] {
                out.push((p, area / 3.0));
            }
        }
    }
    out
}

/// A cell borrowing traction needs the bound first, then the terms with the
/// lenders' constants. Independent cells can compute both in a single pass.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Nitsche {
    Bound,
    Terms,
    Both,
}

/// Each hold's Nitsche terms, and the traces' traction Gram matrix: a cell's gamma is twice its `largest`,
/// so the system stays positive definite however the hold's edge cuts the cell.
pub(crate) fn nitsche(ndof: usize, traces: &[Trace], flux: &dyn Fn(&Trace) -> Vec<f64>, holds: usize, gammas: &[f64], pass: Nitsche) -> (Vec<Option<Terms>>, Vec<f64>) {
    match ndof {
        1 => nitsche_of::<1>(traces, flux, holds, gammas, pass),
        3 => nitsche_of::<3>(traces, flux, holds, gammas, pass),
        _ => unreachable!("a field of 1 or 3 dofs"),
    }
}

/// `nitsche` with the dofs known when compiled, so its loops unroll: the same operations in the same order.
fn nitsche_of<const NDOF: usize>(traces: &[Trace], flux: &dyn Fn(&Trace) -> Vec<f64>, holds: usize, gammas: &[f64], pass: Nitsche) -> (Vec<Option<Terms>>, Vec<f64>) {
    let ndof = NDOF;
    let ne = 8 * ndof;
    let holds = if pass == Nitsche::Bound { 0 } else { holds };
    let mut s = if pass == Nitsche::Terms { Vec::new() } else { vec![0.0; ne * ne] };
    let mut c = vec![vec![0.0; ne * ne]; holds];
    let mut m = vec![vec![0.0; ne * ne]; holds];
    let mut mv = vec![vec![0.0; ne]; holds];
    let mut mv_abs = vec![vec![0.0; ne]; holds];
    let mut fv = vec![vec![0.0; ne]; holds];
    let mut fv_abs = vec![vec![0.0; ne]; holds];
    let mut mass = vec![[0.0; 64]; holds];
    let mut seen = vec![false; holds];
    for (t, gamma) in traces.iter().zip(gammas) {
        let f = flux(t);
        let pf: Vec<f64> = (0..ndof * ne).map(|r| (0..ndof).map(|b| t.p[r / ne][b] * f[b * ne + r % ne]).sum()).collect();
        if pass != Nitsche::Terms {
            // Upper triangle only: each entry's products and sum are its mirror's, to the bit (mirrored below).
            for i in 0..ne {
                for j in i..ne {
                    s[i * ne + j] += t.wt * (0..ndof).map(|a| pf[a * ne + i] * pf[a * ne + j]).sum::<f64>();
                }
            }
        }
        if pass == Nitsche::Bound {
            continue;
        }
        let k = t.hold;
        seen[k] = true;
        let nn: [f64; 8] = std::array::from_fn(|i| shape_n(i, t.xi));
        let pv: Vec<f64> = (0..ndof).map(|a| (0..ndof).map(|b| t.p[a][b] * t.v[b]).sum()).collect();
        let pv_abs: Vec<f64> = (0..ndof)
            .map(|a| {
                let sum_abs = (0..ndof).fold(0.0_f64, |acc, b| {
                    let prod = t.p[a][b] * t.v[b];
                    let prod_abs = max_nonfinite(mul_dir(t.p[a][b].abs(), t.v[b].abs(), true), prod.abs());
                    add_dir(acc, prod_abs, true)
                });
                max_nonfinite(sum_abs, pv[a].abs())
            })
            .collect();
        // gamma w N_i N_j, multiplied in the order each term below always was.
        let gnn: [[f64; 8]; 8] = std::array::from_fn(|i| std::array::from_fn(|j| gamma * t.w * nn[i] * nn[j]));
        for i in 0..8 {
            for a in 0..ndof {
                let row = i * ndof + a;
                for col in 0..ne {
                    c[k][row * ne + col] += t.wt * nn[i] * pf[a * ne + col];
                }
                for j in 0..8 {
                    for b in 0..ndof {
                        m[k][row * ne + j * ndof + b] += gnn[i][j] * t.p[a][b];
                    }
                }
                let mv_term = gamma * t.w * nn[i] * pv[a];
                let gw_scale = mul_dir(mul_dir(gamma.abs(), t.w.abs(), true), nn[i].abs(), true);
                let mv_abs_term = max_nonfinite(mul_dir(gw_scale, pv_abs[a], true), mv_term.abs());
                mv[k][row] += mv_term;
                mv_abs[k][row] = max_nonfinite(add_dir(mv_abs[k][row], mv_abs_term, true), mv[k][row].abs());
            }
            for j in 0..8 {
                mass[k][i * 8 + j] += gnn[i][j];
            }
        }
        for col in 0..ne {
            // Evaluate `fv_abs` in the same multiplication order as `fv_term` so any
            // intermediate overflow in `f * pv` before scaling by `t.wt` sets `gu_abs = +inf`.
            let mut fv_inner = 0.0;
            let mut fv_inner_abs = 0.0;
            for a in 0..ndof {
                let prod = f[a * ne + col] * pv[a];
                fv_inner += prod;
                let prod_abs = max_nonfinite(mul_dir(f[a * ne + col].abs(), pv_abs[a], true), prod.abs());
                fv_inner_abs = max_nonfinite(add_dir(fv_inner_abs, prod_abs, true), fv_inner.abs());
            }
            let fv_term = t.wt * fv_inner;
            let fv_abs_term = max_nonfinite(mul_dir(t.wt.abs(), fv_inner_abs, true), fv_term.abs());
            fv[k][col] += fv_term;
            fv_abs[k][col] = max_nonfinite(add_dir(fv_abs[k][col], fv_abs_term, true), fv[k][col].abs());
        }
    }
    if pass != Nitsche::Terms {
        for i in 0..ne {
            for j in 0..i {
                s[i * ne + j] = s[j * ne + i];
            }
        }
    }
    let terms = (0..holds)
        .map(|k| {
            if !seen[k] {
                return None;
            }
            let (ck, mk) = (&c[k], &m[k]);
            let kh = (0..ne * ne).map(|ij| mk[ij] - ck[ij] - ck[(ij % ne) * ne + ij / ne]).collect();
            let kuw = (0..ne * ne).map(|ij| ck[(ij % ne) * ne + ij / ne] - mk[ij]).collect();
            let gu: Vec<f64> = (0..ne).map(|i| mv[k][i] - fv[k][i]).collect();
            let gu_abs = (0..ne).map(|i| max_nonfinite(add_dir(mv_abs[k][i], fv_abs[k][i], true), gu[i].abs())).collect();
            Some(Terms { kh, kuw, kww: mk.clone(), gu, gu_abs, lift: mv[k].clone(), lift_abs: mv_abs[k].clone(), gw: mv[k].clone(), gw_abs: mv_abs[k].clone(), mass: mass[k] })
        })
        .collect();
    (terms, s)
}

/// The largest lambda of S v = lambda K v off K's rigid-motion null space (K plus a multiple of its projector).
pub(crate) fn largest(ndof: usize, k: &[f64], s: &[f64]) -> f64 {
    let ne = 8 * ndof;
    let modes: Vec<Vec<f64>> = if ndof == 1 {
        vec![vec![1.0; 8]]
    } else {
        (0..6)
            .map(|r| {
                (0..24)
                    .map(|q| {
                        let (i, d) = (q / 3, q % 3);
                        if r < 3 {
                            (d == r) as u8 as f64
                        } else {
                            let x = signs(i);
                            v3::cross(std::array::from_fn(|a| (a == r - 3) as u8 as f64), x)[d]
                        }
                    })
                    .collect()
            })
            .collect()
    };
    let scale = (0..ne).map(|i| k[i * ne + i]).sum::<f64>() / ne as f64;
    let mut a: Vec<f64> = k.to_vec();
    for r in &modes {
        let rr: f64 = r.iter().map(|v| v * v).sum();
        for i in 0..ne {
            for j in 0..ne {
                a[i * ne + j] += scale * r[i] * r[j] / rr;
            }
        }
    }
    let Some(l) = cholesky(&a, ne) else { return f64::INFINITY };
    let mut z = vec![0.0; ne * ne];
    for col in 0..ne {
        let b: Vec<f64> = (0..ne).map(|r| s[r * ne + col]).collect();
        for (r, v) in forward(&l, ne, &b).into_iter().enumerate() {
            z[r * ne + col] = v;
        }
    }
    let mut w = vec![0.0; ne * ne];
    for col in 0..ne {
        let b: Vec<f64> = (0..ne).map(|r| z[col * ne + r]).collect();
        for (r, v) in forward(&l, ne, &b).into_iter().enumerate() {
            w[r * ne + col] = v;
        }
    }
    for i in 0..ne {
        for j in 0..i {
            let v = 0.5 * (w[i * ne + j] + w[j * ne + i]);
            w[i * ne + j] = v;
            w[j * ne + i] = v;
        }
    }
    crate::eigen::dense_sym_eigenvalues(&w, ne).last().copied().unwrap_or(0.0).max(0.0)
}

fn forward(l: &[f64], n: usize, b: &[f64]) -> Vec<f64> {
    let mut y = vec![0.0; n];
    for i in 0..n {
        y[i] = (b[i] - (0..i).map(|j| l[i * n + j] * y[j]).sum::<f64>()) / l[i * n + i];
    }
    y
}

pub(crate) fn solve(l: &[f64], n: usize, b: &[f64]) -> Vec<f64> {
    let mut y = forward(l, n, b);
    for i in (0..n).rev() {
        y[i] = (y[i] - (i + 1..n).map(|j| l[j * n + i] * y[j]).sum::<f64>()) / l[i * n + i];
    }
    y
}

pub(crate) fn cholesky(a: &[f64], n: usize) -> Option<Vec<f64>> {
    let mut l = vec![0.0; n * n];
    for j in 0..n {
        let v = a[j * n + j] - (0..j).map(|q| l[j * n + q] * l[j * n + q]).sum::<f64>();
        if !(v > 0.0) {
            return None;
        }
        l[j * n + j] = v.sqrt();
        for i in j + 1..n {
            l[i * n + j] = (a[i * n + j] - (0..j).map(|q| l[i * n + q] * l[j * n + q]).sum::<f64>()) / l[j * n + j];
        }
    }
    Some(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plane_through_a_cube_and_on_its_face() {
        let area = |p: &[V3]| polygon_points(p).iter().map(|q| q.1).sum::<f64>();
        let free_side = |g: [f64; 4]| move |_: usize, _: f64| g[0] > 0.0;
        let piece = |g: [f64; 4], clips: &[[f64; 4]]| plane_piece(&g, 1.0, clips, &free_side(g));
        let p = piece([-0.1, 1.0, 0.0, 0.0], &[]);
        assert!((area(&p) - 1.0).abs() < 1e-12, "{}", area(&p));
        assert!(piece([-0.5, 1.0, 0.0, 0.0], &[]).len() < 3);
        let p = piece([0.5, 1.0, 0.0, 0.0], &[]);
        assert!((area(&p) - 1.0).abs() < 1e-12, "{}", area(&p));
        assert!(piece([-0.6, 1.0, 0.0, 0.0], &[]).len() < 3);
        let p = piece([-0.1, 1.0, 0.0, 0.0], &[[-0.25, 0.0, 1.0, 0.0]]);
        assert!((area(&p) - 0.75).abs() < 1e-12, "{}", area(&p));
        // x + y + z = 0 through the centre: a regular hexagon of side sqrt(2)/2.
        let p = piece([0.0, 1.0, 1.0, 1.0], &[]);
        let want = 1.5 * 3f64.sqrt() * 0.5;
        assert!((area(&p) - want).abs() < 1e-12, "{} {want}", area(&p));
    }

    fn traced_on(x0: f64, ty: f64, tz: f64, w: usize, s: f64) -> f64 {
        let field = |p: V3| p[0] - x0 - ty * p[1] - tz * p[2];
        let mut a = 0.0;
        for i in -2i64..48 {
            for j in 0..w as i64 {
                for k in 0..8i64 {
                    let at = [2 * i + 1, 2 * j + 1, 2 * k + 1];
                    let c = at.map(|v| v as f64 * (0.5 * s));
                    let g = [field(c), 1.0, -ty, -tz];
                    let owns = |axis: usize, side: f64| {
                        let mut f = at;
                        f[axis] += side as i64;
                        let held_side = g[0] < 0.0;
                        (field(f.map(|v| v as f64 * (0.5 * s))) > 0.0) == held_side
                    };
                    a += polygon_points(&plane_piece(&g, s, &[], &owns)).iter().map(|q| q.1).sum::<f64>();
                }
            }
        }
        a / ((1.0 + ty * ty + tz * tz).sqrt() * w as f64 * 8.0 * s * s)
    }

    #[test]
    fn every_hold_edge_is_traced_once_at_any_tilt_or_offset() {
        let offsets = [0.0, 1e-15, 1e-12, 1e-9, 1e-6, 1e-3, 0.03, 0.03 + 1e-12, 0.25, 0.5, 0.75, 0.97, 1.0 - 1e-9, 1.0 - 1e-15];
        let tilts = [0.0, 1e-12, 1e-8, 1e-6, 1e-4, 1e-2, 0.1, 0.5, 1.0];
        for w in [16, 4, 1] {
            for &o in &offsets {
                for &t in &tilts {
                    for (ty, tz) in [(t, 0.0), (t, 0.5 * t)] {
                        let r = traced_on(20.0 + o, ty, tz, w, 1.0);
                        assert!((r - 1.0).abs() < 1e-8, "slab {w}, offset {o}, tilt ({ty}, {tz}): {r}");
                    }
                }
            }
        }
        for s in [0.05, 0.1, 0.2, 0.4] {
            for x0 in [0.05, 0.1, 0.15, 0.2, 0.25, 0.4, 0.45, 1.05, 1.2, 1.65] {
                for t in [0.0, 1e-12] {
                    let r = traced_on(x0, t, 0.0, 4, s);
                    assert!((r - 1.0).abs() < 1e-8, "samples {s}, plane {x0}, tilt {t}: {r}");
                }
            }
        }
        let (r0, mut a) = (5.3, 0.0);
        for i in -8..8 {
            for j in -8..8 {
                let c = [i as f64 + 0.5, j as f64 + 0.5];
                let rho = c[0].hypot(c[1]);
                let g = [rho - r0, c[0] / rho, c[1] / rho, 0.0];
                a += polygon_points(&plane_piece(&g, 1.0, &[], &|_, _| g[0] > 0.0)).iter().map(|q| q.1).sum::<f64>();
            }
        }
        let want = 2.0 * std::f64::consts::PI * r0;
        assert!((a / want - 1.0).abs() < 0.02, "{a} against {want}");
    }

    #[test]
    fn a_cubes_part_within_planes_is_its_parts_by_points() {
        let mut seed = crate::cells::xorshift(0x9E3779B97F4A7C15);
        let mut rnd = move || (seed() >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0;
        let (s, n) = (0.7, 48usize);
        let mut sets: Vec<Vec<[f64; 4]>> = (0..400).map(|k| (0..1 + k % 3).map(|_| [0.35 * s * rnd(), rnd(), rnd(), rnd()]).collect()).collect();
        sets.extend([
            vec![[-0.5 * s, 1.0, 0.0, 0.0]],
            vec![[0.5 * s, 1.0, 0.0, 0.0]],
            vec![[-0.5 * s, 1.0, 0.0, 0.0], [0.1, 0.0, 1.0, 0.0]],
            vec![[-1.5 * 0.5 * s, 1.0, 1.0, 1.0]],
            vec![[1.5 * 0.5 * s, 1.0, 1.0, 1.0]],
            vec![[-0.1, 1.0, 0.0, 0.0], [-0.05, -1.0, 0.0, 0.0]],
            vec![[-0.1, 1.0, 0.0, 0.0], [-0.1, 1.0, 0.0, 0.0]],
            vec![[0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]],
            vec![[0.0, 1.0, 0.0, 0.0], [0.0, -1.0, 0.0, 0.0]],
            vec![[1e-12, 1.0, 0.0, 0.0], [-1e-12, -1.0, 0.0, 0.0]],
            vec![[-0.3499, 1.0, 0.0, 0.0], [0.3399, -1.0, 0.0, 0.0]],
        ]);
        let (cube, w) = (s * s * s, (s / n as f64).powi(3));
        for planes in &sets {
            let (v, m1, m2) = within(planes, s);
            let (mut pv, mut p1, mut p2) = (0.0, [0.0; 3], [0.0; 6]);
            for i in 0..n * n * n {
                let d: V3 = std::array::from_fn(|a| ((([i % n, (i / n) % n, i / (n * n)][a]) as f64 + 0.5) / n as f64 - 0.5) * s);
                if planes.iter().all(|g| g[0] + g[1] * d[0] + g[2] * d[1] + g[3] * d[2] <= 0.0) {
                    pv += w;
                    (0..3).for_each(|a| p1[a] += w * d[a]);
                    for (q, (a, b)) in PAIRS.into_iter().enumerate() {
                        p2[q] += w * d[a] * d[b];
                    }
                }
            }
            let e1 = (0..3).map(|a| (m1[a] - p1[a]).abs()).fold(0.0, f64::max) / (cube * s);
            let e2 = (0..6).map(|a| (m2[a] - p2[a]).abs()).fold(0.0, f64::max) / (cube * s * s);
            assert!(
                (v - pv).abs() / cube < 0.02 && e1 < 0.01 && e2 < 0.005,
                "{planes:?}: volume {v} against {pv} by points; first moments {m1:?} against {p1:?}; second {m2:?} against {p2:?}"
            );
        }
    }

    #[test]
    fn a_held_face_is_positive_definite_and_reacts_with_its_traction() {
        let ne = 8;
        let mut k = vec![0.0; 64];
        let g = crate::element::shape_dn;
        let q = 1.0 / 3f64.sqrt();
        for gp in 0..8 {
            let xi = signs(gp).map(|v| v * q);
            for i in 0..8 {
                for j in 0..8 {
                    k[i * 8 + j] += v3::dot(g(i, xi), g(j, xi)) * 0.5;
                }
            }
        }
        let flux = |t: &Trace| -> Vec<f64> { (0..8).map(|i| v3::dot(g(i, t.xi), t.n) * 2.0).collect() };
        let mut traces = Vec::new();
        for (p, w) in polygon_points(&[[1.0, -1.0, -1.0], [1.0, 1.0, -1.0], [1.0, 1.0, 1.0], [1.0, -1.0, 1.0]]) {
            traces.push(Trace { hold: 0, xi: p, w: w / 4.0, wt: w / 4.0, n: [1.0, 0.0, 0.0], v: [1.0, 0.0, 0.0], p: [[1.0, 0.0, 0.0], [0.0; 3], [0.0; 3]] });
        }
        let gamma = 2.0 * largest(1, &k, &nitsche(1, &traces, &flux, 1, &vec![0.0; traces.len()], Nitsche::Both).1);
        let t = nitsche(1, &traces, &flux, 1, &vec![gamma; traces.len()], Nitsche::Both).0.pop().flatten().unwrap();
        let total: Vec<f64> = (0..64).map(|ij| k[ij] + t.kh[ij]).collect();
        assert!(cholesky(&total, ne).is_some());
        for i in 0..8 {
            let row: f64 = (0..8).map(|j| total[i * 8 + j]).sum();
            assert!((row - t.gu[i]).abs() < 1e-9 * t.gu[i].abs().max(1.0), "{row} {}", t.gu[i]);
        }
    }

    #[test]
    fn tied_terms_read_and_add_as_the_full_ones_to_the_bit() {
        let m: [f64; 64] = std::array::from_fn(|ij| 0.1 + ((ij * 37) % 11) as f64 / 7.0);
        let g: Vec<f64> = (0..24).map(|i| (i as f64 * 0.37).sin()).collect();
        let full = |beta: f64| {
            let mut t = Terms::zero(3);
            t.add(&penalty(3, &[true, false, true], &m, &g, beta));
            t.add(&penalty(3, &[true, true, true], &m, &g, 1.0 / 3.0));
            t
        };
        let (a, b) = (full(1e4), full(0.7).tie());
        assert!(b.kuw.is_empty() && b.kww.is_empty(), "a sum of penalties ties");
        let mut sum = full(1e4);
        sum.add(&full(0.7));
        let mut tied_sum = full(1e4).tie();
        tied_sum.add(&b);
        let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        for (x, y) in [(&sum, &tied_sum), (&a, &full(1e4).tie())] {
            assert_eq!(bits(&x.kh), bits(&y.kh));
            assert_eq!(bits(&x.kuw()), bits(&y.kuw()));
            assert_eq!(bits(x.kww()), bits(y.kww()));
        }
        let mut n = full(1.0);
        n.kuw_mut()[1] += 0.5;
        let n = n.tie();
        assert!(!n.kuw.is_empty() && n.kuw()[1] != 0.0 - n.kh[1]);
    }

    #[test]
    fn separate_bound_and_terms_match_one_pass_to_the_bit() {
        let t = Trace { hold: 0, xi: [0.1, -0.5, 0.75], w: 0.4, wt: 0.2, n: [1.0, 0.0, 0.0], v: [0.8, -0.6, 0.4], p: [[0.5, 0.5, 0.0], [0.5, 0.5, 0.0], [0.0, 0.0, 1.0]] };
        let traces = [t, Trace { wt: 0.0, hold: 1, ..t }, Trace { xi: [-0.2; 3], ..t }];
        let bits = |a: &[f64]| a.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
        for ndof in [1, 3] {
            let flux = |t: &Trace| (0..8 * ndof * ndof).map(|i| (i as f64 - 11.0) * t.xi[0]).collect();
            let run = |pass| nitsche(ndof, &traces, &flux, 2, &[2.1, 1.7, 0.3], pass);
            let (both, gram) = run(Nitsche::Both);
            let (empty, bound) = run(Nitsche::Bound);
            let (terms, skipped) = run(Nitsche::Terms);
            assert!(empty.is_empty() && skipped.is_empty());
            assert_eq!(bits(&gram), bits(&bound));
            for i in 0..2 {
                let fields = |t: &Terms| [&t.kh, &t.kuw, &t.kww, &t.gu, &t.gu_abs, &t.gw, &t.gw_abs, &t.lift, &t.lift_abs].map(|a| bits(a));
                let (a, b) = (both[i].as_ref().unwrap(), terms[i].as_ref().unwrap());
                assert_eq!(fields(a), fields(b));
                assert_eq!(bits(&a.mass), bits(&b.mass));
            }
        }
    }

    #[test]
    fn nitsche_tracks_intermediate_overflow_and_projection_cancellation_in_gu_abs() {
        // wt = 1/4, flux = 2^500, disp = 2^524: `f * pv` overflows to +inf before `* wt`,
        // so `gu_abs` must match with +inf rather than staying finite via left-to-right scaling.
        let trace = Trace { hold: 0, xi: [0.0; 3], w: 0.0, wt: 0.25, n: [1.0, 0.0, 0.0], v: [2.0f64.powi(524), 0.0, 0.0], p: [[1.0, 0.0, 0.0], [0.0; 3], [0.0; 3]] };
        let flux = |_: &Trace| -> Vec<f64> {
            let mut f = vec![0.0; 3 * 24];
            f[0] = 2.0f64.powi(500);
            f
        };
        let t = nitsche(3, &[trace], &flux, 1, &[1.0], Nitsche::Both).0.pop().flatten().unwrap();
        assert!(!t.gu[0].is_finite(), "expected overflow in gu[0], got {}", t.gu[0]);
        assert!(t.gu_abs[0].is_infinite(), "gu_abs[0] must record +inf on intermediate overflow, got {}", t.gu_abs[0]);

        // Cancelling displacement components inside `P v`: `p * v` sums +H and -H to 0,
        // yet `gu_abs` must still retain the uncancelled scale of the inner projection product.
        let h = 2.0f64.powi(54);
        let cancel_trace = Trace { hold: 0, xi: [0.0; 3], w: 1.0, wt: 1.0, n: [1.0, 0.0, 0.0], v: [h, -h, 0.0], p: [[0.5, 0.5, 0.0], [0.5, 0.5, 0.0], [0.0; 3]] };
        let unit_flux = |_: &Trace| -> Vec<f64> { vec![1.0; 3 * 24] };
        let tc = nitsche(3, &[cancel_trace], &unit_flux, 1, &[1.0], Nitsche::Both).0.pop().flatten().unwrap();
        assert_eq!(tc.gu[0], 0.0);
        assert!(tc.gu_abs[0] >= h, "gu_abs must catch cancellation inside P * v, got {}", tc.gu_abs[0]);
    }
}
