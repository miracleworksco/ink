use super::{EPS, Face, PARTS, Part, Region, Round};
use ink_core::V3;
use ink_core::graph::UnOp;
use ink_core::interval::{I, add_dir, add_o, add_up, div_o, mag, mul_dir, mul_o, mul_up, sub_o, un};

impl Region {
    /// An outer DNF cover of `root`: a list of face-bitmask conjunctions whose union covers every point in `root`.
    /// Falls back to `[needed[p]]` whenever expanding an `And`/`Or` would exceed `MAX_CLAUSES`, preserving soundness.
    pub(super) fn clauses(&self, root: u32) -> ([u32; 16], usize) {
        const MAX_CLAUSES: usize = 16;
        let mut needed = [0u32; PARTS];
        let mut dnf = [[0u32; MAX_CLAUSES]; PARTS];
        let mut len = [0usize; PARTS];
        // NEVER covers nothing; ALWAYS and MAYBE cover the whole box (empty conjunction 0).
        len[super::ALWAYS as usize] = 1;
        len[super::MAYBE as usize] = 1;
        let push_clause = |out: &mut [u32; MAX_CLAUSES], n: &mut usize, mask: u32| -> bool {
            // If an existing clause is a subset of `mask`, its region already contains `mask`'s.
            if out[..*n].iter().any(|&c| (c & !mask) == 0) {
                return true;
            }
            let mut w = 0;
            for r in 0..*n {
                if (mask & !out[r]) != 0 {
                    out[w] = out[r];
                    w += 1;
                }
            }
            *n = w;
            if *n >= MAX_CLAUSES {
                return false;
            }
            out[*n] = mask;
            *n += 1;
            true
        };
        for (p, &part) in self.parts.iter().enumerate().skip(3) {
            needed[p] = match part {
                Part::Fixed => unreachable!("the first three"),
                Part::Face(i) => 1 << i,
                Part::And(a, b) | Part::Known(a, b) => needed[a as usize] | needed[b as usize],
                Part::Or(a, b) => needed[a as usize] & needed[b as usize],
            };
            let mut out = [0u32; MAX_CLAUSES];
            let mut n = 0usize;
            match part {
                Part::Fixed => unreachable!("the first three"),
                Part::Face(i) => {
                    out[0] = 1 << i;
                    n = 1;
                }
                Part::Or(a, b) => {
                    let (a, b) = (a as usize, b as usize);
                    let mut overflow = false;
                    for &c in dnf[a][..len[a]].iter().chain(&dnf[b][..len[b]]) {
                        if !push_clause(&mut out, &mut n, c) {
                            overflow = true;
                            break;
                        }
                    }
                    if overflow {
                        out[0] = needed[p];
                        n = 1;
                    }
                }
                Part::And(a, b) | Part::Known(a, b) => {
                    let (a, b) = (a as usize, b as usize);
                    let (la, lb) = (len[a], len[b]);
                    if la == 0 || lb == 0 {
                        // One side is empty: the conjunction is empty.
                    } else if la * lb <= MAX_CLAUSES * 2 {
                        let mut overflow = false;
                        'outer: for &x in &dnf[a][..la] {
                            for &y in &dnf[b][..lb] {
                                if !push_clause(&mut out, &mut n, x | y) {
                                    overflow = true;
                                    break 'outer;
                                }
                            }
                        }
                        if overflow {
                            out[0] = needed[p];
                            n = 1;
                        }
                    } else {
                        out[0] = needed[p];
                        n = 1;
                    }
                }
            }
            dnf[p] = out;
            len[p] = n;
        }
        (dnf[root as usize], len[root as usize])
    }

    /// At most this much of the box is in `root`, summed over an outer DNF cover of `root` by
    /// `opposed_conj` on each clause; at most `vol_hi`.
    pub(super) fn opposed(&self, root: u32, b: [I; 3], c: V3, vol_hi: f64) -> f64 {
        let (clauses, n) = self.clauses(root);
        if n == 0 {
            return 0.0;
        }
        if n == 1 && clauses[0].count_ones() < 2 {
            return f64::INFINITY;
        }
        let up = |hi: f64, lo: f64| sub_o(I::point(hi), I::point(lo)).hi;
        let reach: V3 = std::array::from_fn(|k| up(b[k].hi, c[k]).max(up(c[k], b[k].lo)));
        let side: V3 = std::array::from_fn(|k| up(b[k].hi, b[k].lo));
        let mut total = 0.0;
        for &mask in &clauses[..n] {
            let cap = self.opposed_conj(mask, reach, side).min(vol_hi);
            total = add_dir(total, cap, true);
            if !(total < vol_hi) {
                return f64::INFINITY;
            }
        }
        total
    }

    /// At most this much of the box lies in every face of `needed`; infinite where neither a single
    /// face's centred lower bound nor any pair of opposing faces bounds it.
    ///
    /// Material is where every term in `needed` is at most 0. Where two terms' sum is at least -gap over the box,
    /// each is then at least -gap there: under 0 the sum, there is none. Along an axis a term's own slope is at least
    /// `rate` along (or at most -rate), each line of the box is in that band over a length of at most gap / rate, so
    /// the box holds at most that times its section across the axis.
    fn opposed_conj(&self, needed: u32, reach: V3, side: V3) -> f64 {
        if needed == 0 {
            return f64::INFINITY;
        }
        // Single-face centred exclusion: if any required face is strictly > 0 everywhere in the box,
        // this conjunction holds zero volume.
        let mut check = needed;
        while check != 0 {
            let i = check.trailing_zeros() as usize;
            check &= check - 1;
            let f = &self.faces[i];
            let mut lo = f.fc.lo;
            for k in 0..3 {
                lo = add_dir(lo, -mul_up(mag(f.d[k]), reach[k]), false);
            }
            if lo > 0.0 {
                return 0.0;
            }
        }
        if needed.count_ones() < 2 {
            return f64::INFINITY;
        }
        let mut most = f64::INFINITY;
        let mut tighten = |lo: f64, p: &Face, wp: f64, q: &Face, wq: f64| -> bool {
            let gap = -lo;
            if gap < 0.0 {
                most = 0.0;
                return true;
            }
            if !gap.is_finite() {
                return false;
            }
            // -0 as 0: a band of no width holds no volume, of either sign.
            let gap = gap + 0.0;
            for (f, w) in [(p, wp), (q, wq)] {
                if !f.own {
                    continue;
                }
                let f_gap = if w == 1.0 { gap } else { div_o(I::point(gap), I::point(w)).hi };
                if !f_gap.is_finite() {
                    continue;
                }
                for k in 0..3 {
                    let rate = if f.d[k].lo > 0.0 { f.d[k].lo } else { -f.d[k].hi };
                    if rate > 0.0 {
                        let across = div_o(I::point(f_gap), I::point(rate)).hi;
                        most = most.min(mul_up(across, mul_up(side[(k + 1) % 3], side[(k + 2) % 3])));
                    }
                }
            }
            false
        };
        let mut left = needed;
        while left != 0 {
            let i = left.trailing_zeros() as usize;
            left &= left - 1;
            let mut others = left;
            while others != 0 {
                let j = others.trailing_zeros() as usize;
                others &= others - 1;
                let (p, q) = (&self.faces[i], &self.faces[j]);
                if tighten(self.sum_at_least(p, q, reach), p, 1.0, q, 1.0) {
                    return 0.0;
                }
                if let Some(a) = p.round
                    && self.rounds[a as usize].s > 0.0
                {
                    for (lo, lam) in Self::round_flat_at_least(&self.rounds[a as usize], q, reach) {
                        if tighten(lo, p, 1.0, q, lam) {
                            return 0.0;
                        }
                    }
                }
                if let Some(e) = q.round
                    && self.rounds[e as usize].s > 0.0
                {
                    for (lo, lam) in Self::round_flat_at_least(&self.rounds[e as usize], p, reach) {
                        if tighten(lo, q, 1.0, p, lam) {
                            return 0.0;
                        }
                    }
                }
            }
        }
        most
    }

    /// Lower bounds of `r(x) + lambda * f(x)` over the box for a convex round term `r` (`r.s > 0`)
    /// paired with any face `f`, using a verified Cauchy-Schwarz supporting vector `u` (`|u|^2 <= 1`):
    /// `|L(x)| >= u . L(x)` everywhere in R^3. Returns up to two valid `(lo, lambda)` pairs with
    /// `lambda > 0` (unscaled `lambda = 1` and slope-matched `lambda = 1 / |u|` when `r.q == 0`).
    fn round_flat_at_least(r: &Round, f: &Face, reach: V3) -> impl Iterator<Item = (f64, f64)> {
        let mut out = [(f64::NEG_INFINITY, 1.0); 2];
        let mut count = 0usize;
        let n = r.n;
        if !(r.s > 0.0 && r.s.is_finite()) || !(n == 0 || n == 2 || n == 3) {
            return out.into_iter().take(0);
        }
        // Lower-only linear plane `q . (x - c) + k.lo <= r(x)` (produced by nonlinear elimination under `|.|`).
        if n == 0 {
            let eval_plane = |lambda: f64| -> Option<f64> {
                if !(lambda > 0.0 && lambda.is_finite()) {
                    return None;
                }
                let lam_iv = I::point(lambda);
                let c_iv = add_o(r.k, mul_o(lam_iv, f.fc));
                let mut lo = c_iv.lo;
                for k in 0..3 {
                    let d = add_o(I::point(r.q[k]), mul_o(lam_iv, f.d[k]));
                    lo = add_dir(lo, -mul_up(mag(d), reach[k]), false);
                }
                lo.is_finite().then_some(lo)
            };
            if let Some(lo) = eval_plane(1.0) {
                out[count] = (lo, 1.0);
                count += 1;
            }
            let nr = (r.q[0] * r.q[0] + r.q[1] * r.q[1] + r.q[2] * r.q[2]).sqrt();
            let df = [f.d[0].mid(), f.d[1].mid(), f.d[2].mid()];
            let nf = (df[0] * df[0] + df[1] * df[1] + df[2] * df[2]).sqrt();
            if nr > 1e-12 && nf > 1e-12 && nr.is_finite() && nf.is_finite() {
                let lam = nr / nf;
                if (lam - 1.0).abs() > 1e-9
                    && let Some(lo) = eval_plane(lam)
                {
                    out[count] = (lo, lam);
                    count += 1;
                }
            }
            return out.into_iter().take(count);
        }
        let rows = &r.rows[..n];
        let target: [f64; 3] = std::array::from_fn(|k| -(r.q[k] + f.d[k].mid()) / r.s);
        let dot3 = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let row_d = |i: usize| [rows[i][1], rows[i][2], rows[i][3]];
        let mut g = [[0.0; 3]; 3];
        let mut rhs = [0.0; 3];
        for i in 0..n {
            let ri = row_d(i);
            rhs[i] = dot3(ri, target);
            for j in 0..n {
                g[i][j] = dot3(ri, row_d(j));
            }
        }
        let mut u = if n == 2 {
            let det = g[0][0] * g[1][1] - g[0][1] * g[1][0];
            let scale = (g[0][0] * g[1][1]).abs();
            if det.is_finite() && det.abs() > 1e-24 * scale.max(1e-300) {
                [(g[1][1] * rhs[0] - g[0][1] * rhs[1]) / det, (-g[1][0] * rhs[0] + g[0][0] * rhs[1]) / det, 0.0]
            } else {
                rhs
            }
        } else {
            let c00 = g[1][1] * g[2][2] - g[1][2] * g[2][1];
            let c01 = -(g[1][0] * g[2][2] - g[1][2] * g[2][0]);
            let c02 = g[1][0] * g[2][1] - g[1][1] * g[2][0];
            let det = g[0][0] * c00 + g[0][1] * c01 + g[0][2] * c02;
            let scale = (g[0][0] * g[1][1] * g[2][2]).abs();
            if det.is_finite() && det.abs() > 1e-24 * scale.max(1e-300) {
                let c10 = -(g[0][1] * g[2][2] - g[0][2] * g[2][1]);
                let c11 = g[0][0] * g[2][2] - g[0][2] * g[2][0];
                let c12 = -(g[0][0] * g[2][1] - g[0][1] * g[2][0]);
                let c20 = g[0][1] * g[1][2] - g[0][2] * g[1][1];
                let c21 = -(g[0][0] * g[1][2] - g[0][2] * g[1][0]);
                let c22 = g[0][0] * g[1][1] - g[0][1] * g[1][0];
                [(c00 * rhs[0] + c10 * rhs[1] + c20 * rhs[2]) / det, (c01 * rhs[0] + c11 * rhs[1] + c21 * rhs[2]) / det, (c02 * rhs[0] + c12 * rhs[1] + c22 * rhs[2]) / det]
            } else {
                rhs
            }
        };
        if !u[..n].iter().all(|v| v.is_finite()) || u[..n].iter().all(|&v| v == 0.0) {
            u = std::array::from_fn(|i| if i < n { rows[i][0] } else { 0.0 });
        }
        let norm2_hi = |v: [f64; 3]| (0..n).fold(I::point(0.0), |acc, i| add_o(acc, un(UnOp::Square, I::point(v[i])))).hi;
        let eval_candidate = |mut v: [f64; 3], lambda: f64| -> Option<f64> {
            if !(lambda > 0.0 && lambda.is_finite() && v[..n].iter().all(|x| x.is_finite())) {
                return None;
            }
            for x in &mut v[n..] {
                *x = 0.0;
            }
            for i in 0..n {
                if r.nonneg_u[i] && v[i] < 0.0 {
                    v[i] = 0.0;
                }
            }
            let n2 = norm2_hi(v);
            if !(n2 <= 1.0) {
                let s = n2.sqrt();
                if !(s > 0.0 && s.is_finite()) {
                    return None;
                }
                for x in &mut v[..n] {
                    *x = (*x / s) * (1.0 - 8.0 * EPS);
                }
                if !(norm2_hi(v) <= 1.0) {
                    return None;
                }
            }
            let s_iv = I::point(r.s);
            let lam_iv = I::point(lambda);
            let mut c_iv = add_o(r.k, mul_o(lam_iv, f.fc));
            let mut d_iv: [I; 3] = std::array::from_fn(|k| add_o(I::point(r.q[k]), mul_o(lam_iv, f.d[k])));
            for i in 0..n {
                let su = mul_o(s_iv, I::point(v[i]));
                c_iv = add_o(c_iv, mul_o(su, I::point(rows[i][0])));
                for k in 0..3 {
                    d_iv[k] = add_o(d_iv[k], mul_o(su, I::point(rows[i][1 + k])));
                }
            }
            let mut lo = c_iv.lo;
            for k in 0..3 {
                lo = add_dir(lo, -mul_up(mag(d_iv[k]), reach[k]), false);
            }
            lo.is_finite().then_some(lo)
        };
        if let Some(lo) = eval_candidate(u, 1.0) {
            out[count] = (lo, 1.0);
            count += 1;
        }
        if r.q == [0.0; 3] {
            let norm = (0..n).map(|i| u[i] * u[i]).sum::<f64>().sqrt();
            if norm > 1e-12 && norm.is_finite() && (norm - 1.0).abs() > 1e-9 {
                let lam = 1.0 / norm;
                let unit: [f64; 3] = std::array::from_fn(|i| if i < n { u[i] / norm } else { 0.0 });
                if let Some(lo) = eval_candidate(unit, lam) {
                    out[count] = (lo, lam);
                    count += 1;
                }
            }
        }
        out.into_iter().take(count)
    }

    /// A lower bound of two faces' terms' sum over the box, where both are at most 0.
    fn sum_at_least(&self, p: &Face, q: &Face, reach: V3) -> f64 {
        // Each term is at least its value at the centre and its slopes' least from there.
        let mut flat = add_dir(p.fc.lo, q.fc.lo, false);
        for k in 0..3 {
            flat = add_dir(flat, -mul_up(mag(add_o(p.d[k], q.d[k])), reach[k]), false);
        }
        match (p.round, q.round) {
            (Some(a), Some(e)) if self.rounds[a as usize].is_exact() && self.rounds[e as usize].is_exact() => {
                flat.max(Self::rounds_at_least(&self.rounds[a as usize], &self.rounds[e as usize], reach))
            }
            _ => flat,
        }
    }

    /// A lower bound of the sum of two round terms of opposite signs over the box, where the one below 0 (a bore's)
    /// is at most 0: `-inf` where they are not such a pair.
    ///
    /// Each term is at least `s |L| + q . (x - c) + k.lo`. Where the bore's is at most 0, |s| |L| of it is at
    /// least `m`, its k.lo less all its q can take off, so with m over 0 the lengths' difference
    /// s |L| - |s'| |L'| = (s^2 |L|^2 - s'^2 |L'|^2) / (s |L| + |s'| |L'|) is at least -n / m, n the most the
    /// squares' difference comes to over the box: a polynomial in x - c, each coefficient taken with its rounding.
    fn rounds_at_least(a: &Round, e: &Round, reach: V3) -> f64 {
        let (solid, bore) = match (a.s > 0.0, e.s > 0.0) {
            (true, false) if e.s < 0.0 => (a, e),
            (false, true) if a.s < 0.0 => (e, a),
            _ => return f64::NEG_INFINITY,
        };
        let m_bound = (0..3).fold(bore.k.lo, |m, k| add_dir(m, -mul_up(bore.q[k].abs(), reach[k]), false));
        // Unconditional reverse-triangle-inequality lower bound `|r.s| * |L(x)| >= m(r)` over the box:
        // `|L(x)| >= |L(c)| - sum_k ||L'(:, k)|| * reach[k]`.
        let len_lo = |r: &Round| {
            if !r.s.is_finite() {
                return 0.0;
            }
            let c_sq = r.rows[..r.n].iter().fold(I::point(0.0), |t, row| add_o(t, un(UnOp::Square, I::point(row[0])))).lo;
            if !c_sq.is_finite() {
                return 0.0;
            }
            let mut l = un(UnOp::Sqrt, I::point(c_sq.max(0.0))).lo;
            for k in 0..3 {
                let col_sq = r.rows[..r.n].iter().fold(I::point(0.0), |t, row| add_o(t, un(UnOp::Square, I::point(row[1 + k])))).hi;
                if !col_sq.is_finite() {
                    return 0.0;
                }
                let col_hi = un(UnOp::Sqrt, I::point(col_sq.max(0.0))).hi;
                l = add_dir(l, -mul_up(col_hi, reach[k]), false);
            }
            if l > 0.0 && l.is_finite() { mul_dir(r.s.abs(), l, false).max(0.0) } else { 0.0 }
        };
        let bore_lo = if m_bound.is_finite() { m_bound.max(len_lo(bore)) } else { len_lo(bore) };
        let denom_lo = add_dir(bore_lo, len_lo(solid), false);
        if !(denom_lo > 0.0 && denom_lo.is_finite()) {
            return f64::NEG_INFINITY;
        }
        // s^2 times the sum over a term's rows of the products of two of each row's four numbers.
        let squared = |r: &Round, u: usize, v: usize| {
            let rows = r.rows[..r.n].iter().fold(I::point(0.0), |t, row| add_o(t, mul_o(I::point(row[u]), I::point(row[v]))));
            mul_o(un(UnOp::Square, I::point(r.s)), rows)
        };
        let d00 = sub_o(squared(solid, 0, 0), squared(bore, 0, 0));
        let off = |u: usize, v: usize| mag(sub_o(squared(solid, u, v), squared(bore, u, v)));
        let mut var = 0.0;
        for k in 0..3 {
            var = add_up(var, mul_up(2.0 * off(0, 1 + k), reach[k]));
            for l in 0..3 {
                var = add_up(var, mul_up(mul_up(off(1 + k, 1 + l), reach[k]), reach[l]));
            }
        }
        let diff_lo = add_dir(d00.lo, -var, false);
        if !diff_lo.is_finite() {
            return f64::NEG_INFINITY;
        }
        let ratio_lo = if diff_lo > 0.0 {
            let len_hi = |r: &Round| {
                let mut sq = 0.0;
                for row in &r.rows[..r.n] {
                    let mut rm = row[0].abs();
                    for k in 0..3 {
                        rm = add_up(rm, mul_up(row[1 + k].abs(), reach[k]));
                    }
                    sq = add_up(sq, mul_up(rm, rm));
                }
                mul_up(r.s.abs(), un(UnOp::Sqrt, I::point(sq)).hi)
            };
            let denom_hi = add_up(len_hi(solid), len_hi(bore));
            if denom_hi > 0.0 && denom_hi.is_finite() { div_o(I::point(diff_lo), I::point(denom_hi)).lo } else { 0.0 }
        } else {
            -div_o(I::point(-diff_lo), I::point(denom_lo)).hi
        };
        let mut lo = add_dir(ratio_lo, add_dir(solid.k.lo, bore.k.lo, false), false);
        for k in 0..3 {
            lo = add_dir(lo, -mul_up(mag(add_o(I::point(solid.q[k]), I::point(bore.q[k]))), reach[k]), false);
        }
        lo
    }
}
