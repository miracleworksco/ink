use super::exact_ties::TiedMemo;
use super::{Balance, KEPT, LOOSE, SPILL, Scratch, TERM};
#[cfg(test)]
use super::{
    Line,
    closure::{Closure, ComponentClosure},
};
use crate::exact::{sum_of_products, two_under};
use crate::model::{FLOAT, times_up};
use ink_core::interval::{I, add_o, add_up, div_o, mag, mul_o, sqrt_up, sub_o};

pub(crate) struct Basis {
    /// The balances' coefficients as written.
    pub(super) rows: Vec<Vec<f64>>,
    /// (Balance, line, row scale, least-norm force per unit of scaled need) for balances sharing no lines with another.
    pub(super) independent: Vec<(usize, usize, I, I)>,
    scale: Vec<(f64, f64)>,
    pub(super) a: Vec<Vec<f64>>,
    /// The balances' singular values, each with its direction over the lines (`vecs[l][k]`) and over the balances (`u[e][k]`).
    pub(super) sigma: Vec<f64>,
    pub(super) vecs: Vec<Vec<f64>>,
    u: Vec<Vec<f64>>,
    pub(super) small: f64,
    pub(super) free: usize,
    pub(super) modes: Vec<Vec<(usize, f64)>>,
    /// What the balances leave free, each direction over the lines, as the balances themselves give it (`Basis::freed`).
    pub(super) null: Vec<Vec<f64>>,
    /// Each line's share of what the balances leave free, whole: `modes` drops a share under a millionth.
    pub(super) loose: Vec<f64>,
    /// The balances as whole numbers (`Exact::together`), and the ways they are tied (`Basis::tied`) by the order they are
    /// taken in and whether within rounding: what `carries` asks of every change of the needs at one moment, which turns
    /// on the balances alone and not on the change, found once for each.
    pub(super) tied_memo: std::sync::Mutex<TiedMemo>,
    /// Each set's free direction on the lines of the other sets, where it reaches them by a share under a millionth of
    /// theirs (`modes` leaves it out): a mesh's two flanks a ten-millionth apart in arm pass a share of its preload on to
    /// the shaft coupling beside it. Empty where some share is larger, which a set's lift cannot carry.
    pub(super) spill: Vec<Vec<(usize, f64)>>,
    /// Kept singular-value indices (`sigma[k] > small`), the outward-rounded interval matrix `W = A V_K` (`m x r`),
    /// certified Gershgorin lower bound `underline_lambda <= lambda_min(W^T W)`, certified residual factor
    /// `cert_factor = sqrt_up(overline_mu) / underline_lambda` bounding `||x_K - V_K c||_2 <= cert_factor * ||W^T (b - W c)||_2`,
    /// and certified span-angle factor `span_factor` bounding `||P_{ker(A)} x_K||_2 <= span_factor * ||c_K||_2` when `free > 0`.
    kept_idx: Vec<usize>,
    w_iv: Vec<Vec<I>>,
    underline_lambda: f64,
    cert_factor: f64,
    span_factor: f64,
    /// Certified that the rows are linearly independent far past `2^-46` (no proportional pair and no tie in any order).
    pub(super) no_ties: bool,
}

/// A least-norm solve: each line's tension, what its terms' rounding may move it by, and TERM of its terms' sizes (`pull`),
/// each summed before the terms cancel.
pub(crate) struct Least {
    pub(crate) x: Vec<f64>,
    pub(crate) rounding: Vec<f64>,
    pub(super) pull: Vec<f64>,
}

/// A = U S V^T by one-sided Jacobi (Hestenes): A's columns turned in pairs until they stand square to each other, so each
/// singular value and its two directions are found from A itself, to A's own rounding over that value. Through A^T A they
/// were found to that rounding squared, which read balances that barely tell two lines apart five orders worse than they
/// are. Each direction's singular value, over the lines (`v[l][k]`) and over the rows (`u[e][k]`, none where the value is 0).
///
/// The pairs most alike turn first, and two alike to rounding (a mesh's two flanks, a belt's two spans on one pulley) turn
/// by half a right angle exactly: what they leave free is then theirs alone and in shares alike to the last bit, so
/// tensions the needs leave alike stay alike. A column left as the others' rounding is none, and turns no more.
pub(crate) fn svd(a: &[Vec<f64>], n: usize) -> (Vec<f64>, Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let m = a.len();
    let dot = |p: &[f64], q: &[f64]| p.iter().zip(q).map(|(x, y)| x * y).sum::<f64>();
    let mut w: Vec<Vec<f64>> = (0..n).map(|j| a.iter().map(|r| r[j]).collect()).collect();
    let mut v: Vec<Vec<f64>> = (0..n).map(|j| (0..n).map(|i| f64::from(u8::from(i == j))).collect()).collect();
    let none = (8.0 * f64::EPSILON).powi(2) * w.iter().map(|c| dot(c, c)).fold(0.0, f64::max);
    let alike = |w: &[Vec<f64>], p: usize, q: usize| -> Option<(f64, f64, f64)> {
        let (alpha, beta, gamma) = (dot(&w[p], &w[p]), dot(&w[q], &w[q]), dot(&w[p], &w[q]));
        (alpha > none && beta > none && gamma.abs() > f64::EPSILON * (alpha * beta).sqrt()).then_some((alpha, beta, gamma))
    };
    for _ in 0..60 {
        let mut pairs: Vec<(f64, usize, usize)> =
            (0..n).flat_map(|p| (p + 1..n).map(move |q| (p, q))).filter_map(|(p, q)| alike(&w, p, q).map(|(a, b, g)| (g.abs() / (a * b).sqrt(), p, q))).collect();
        if pairs.is_empty() {
            break;
        }
        pairs.sort_by(|x, y| y.0.total_cmp(&x.0));
        for (_, p, q) in pairs {
            let Some((alpha, beta, gamma)) = alike(&w, p, q) else { continue };
            let zeta = (beta - alpha) / (2.0 * gamma);
            let (c, s) = if zeta.abs() <= 8.0 * f64::EPSILON {
                (std::f64::consts::FRAC_1_SQRT_2, std::f64::consts::FRAC_1_SQRT_2.copysign(zeta))
            } else {
                let t = zeta.signum() / (zeta.abs() + (1.0 + zeta * zeta).sqrt());
                let c = 1.0 / (1.0 + t * t).sqrt();
                (c, c * t)
            };
            for cols in [&mut w, &mut v] {
                let (head, tail) = cols.split_at_mut(q);
                for (x, y) in head[p].iter_mut().zip(tail[0].iter_mut()) {
                    (*x, *y) = (c * *x - s * *y, s * *x + c * *y);
                }
            }
        }
    }
    let sigma: Vec<f64> = w.iter().map(|c| dot(c, c).sqrt()).collect();
    let u = (0..m).map(|e| (0..n).map(|k| if sigma[k] > 0.0 { w[k][e] / sigma[k] } else { 0.0 }).collect()).collect();
    let vecs = (0..n).map(|l| (0..n).map(|k| v[k][l]).collect()).collect();
    (sigma, vecs, u)
}

/// A balance's size, the length of its coefficients, as two floats it is the product of: the length and 1, or the largest
/// coefficient and the length over it, where the coefficients' squares are lost under the least float or past the largest.
fn size(row: &[f64]) -> (f64, f64) {
    let squares = row.iter().map(|x| x * x).sum::<f64>();
    if squares.is_finite() && squares >= f64::MIN_POSITIVE / f64::EPSILON {
        return (squares.sqrt(), 1.0);
    }
    let big = row.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    (big, if big > 0.0 { row.iter().map(|x| (x / big) * (x / big)).sum::<f64>().sqrt() } else { 0.0 })
}

pub(super) fn length(row: &[f64]) -> f64 {
    let (big, len) = size(row);
    big * len
}

/// A balance over its size, as a moment reads it (`Basis::of`): one of no coefficients is left as none.
pub(super) fn unit(row: &[f64]) -> Vec<f64> {
    let (big, len) = size(row);
    row.iter().map(|x| if big > 0.0 { x / big / len } else { 0.0 }).collect()
}

#[inline]
fn sq_nonneg(x: I) -> I {
    if x.lo.is_finite() && x.hi.is_finite() {
        let s = mul_o(x, x);
        I::new(s.lo.max(0.0), s.hi)
    } else {
        I::ENTIRE
    }
}

/// Gershgorin lower and upper eigenvalue bounds `(min_lo, max_hi)` of `V_cols^T V_cols`.
fn vecs_gershgorin(vecs: &[Vec<f64>], cols: &[usize], n: usize) -> (f64, f64) {
    let mut min_lo = f64::INFINITY;
    let mut max_hi = 0.0f64;
    for (j, &kj) in cols.iter().enumerate() {
        let diag = (0..n).fold(I::point(0.0), |d, l| add_o(d, sq_nonneg(I::point(vecs[l][kj]))));
        let mut off = 0.0f64;
        for (p, &kp) in cols.iter().enumerate() {
            if p == j {
                continue;
            }
            let dot = (0..n).fold(I::point(0.0), |s, l| add_o(s, mul_o(I::point(vecs[l][kj]), I::point(vecs[l][kp]))));
            off = add_up(off, mag(dot));
        }
        let lo = sub_o(I::point(diag.lo), I::point(off)).lo;
        let hi = add_up(diag.hi, off);
        min_lo = if lo.is_nan() { f64::NEG_INFINITY } else { min_lo.min(lo) };
        max_hi = if hi.is_nan() { f64::INFINITY } else { max_hi.max(hi) };
    }
    (min_lo, max_hi)
}

impl Basis {
    pub(crate) fn of(eqs: &[Balance], n: usize) -> Basis {
        let scale: Vec<(f64, f64)> = eqs.iter().map(|e| size(&e.row)).collect();
        let a: Vec<Vec<f64>> = eqs.iter().map(|e| unit(&e.row)).collect();
        let (sigma, vecs, u) = svd(&a, n);
        let small = KEPT * sigma.iter().fold(1.0f64, |m, v| m.max(*v));
        let free: Vec<_> = (0..n).filter(|&k| !(sigma[k] > small)).collect();
        let (dirs, modes): (Vec<Vec<f64>>, Vec<Vec<(usize, f64)>>) = Self::sets(&vecs, &free).into_iter().unzip();
        // Each balance over the power of two under its largest coefficient, which rounds nothing, and that power over the
        // balance's size (1 for a balance of no coefficients).
        let whole: Vec<(Vec<f64>, f64)> = (eqs.iter().zip(&scale))
            .map(|(e, &(big, len))| {
                let two = if big > 0.0 { two_under(e.row.iter().fold(0.0f64, |m, x| m.max(x.abs()))) } else { 1.0 };
                (e.row.iter().map(|x| x / two).collect(), if big > 0.0 { two / big / len } else { 1.0 })
            })
            .collect();
        let null = Self::freed(&whole, &sigma, &vecs, &u, small, &free);
        let loose = (0..n).map(|l| null.iter().map(|v| v[l] * v[l]).sum::<f64>().sqrt()).collect();
        let spill = Self::spilled(&dirs, &modes, &null, n);
        let independent = Self::independent_responses(eqs, n);
        let rows = eqs.iter().map(|e| e.row.clone()).collect();
        let (kept_idx, w_iv, underline_lambda, cert_factor, span_factor, no_ties) = Self::certify(eqs, &scale, &sigma, &vecs, small, n);
        Basis {
            rows,
            independent,
            scale,
            a,
            sigma,
            vecs,
            u,
            small,
            free: free.len(),
            modes,
            null,
            loose,
            spill,
            tied_memo: Default::default(),
            kept_idx,
            w_iv,
            underline_lambda,
            cert_factor,
            span_factor,
            no_ties,
        }
    }

    /// Outward-rounded enclosure of `W = A V_K`, certified Gershgorin lower bound `underline_lambda`,
    /// residual factor `sqrt(overline_mu) / underline_lambda` bounding `||x_K - V_K c||_2 <= cert_factor * ||W^T (b - W c)||_2`,
    /// and span-angle factor `span_factor` bounding `||A^+ b - x_K||_2 = ||P_{ker(A)} x_K||_2 <= span_factor * ||c_K||_2`.
    fn certify(eqs: &[Balance], scale: &[(f64, f64)], sigma: &[f64], vecs: &[Vec<f64>], small: f64, n: usize) -> (Vec<usize>, Vec<Vec<I>>, f64, f64, f64, bool) {
        let kept_idx: Vec<usize> = (0..n).filter(|&k| sigma[k] > small).collect();
        let free_idx: Vec<usize> = (0..n).filter(|&k| !(sigma[k] > small)).collect();
        let r = kept_idx.len();
        let f = free_idx.len();
        let m = eqs.len();
        if r == 0 {
            let any_nonzero_row = eqs.iter().any(|e| e.row.iter().any(|&x| x != 0.0));
            let inf = if any_nonzero_row { f64::INFINITY } else { 0.0 };
            return (kept_idx, vec![Vec::new(); m], 0.0, inf, inf, m == 0);
        }
        let rows_iv: Vec<Vec<I>> = eqs
            .iter()
            .zip(scale)
            .map(|(eq, &(big, len))| eq.row.iter().map(|&a| if big > 0.0 { div_o(div_o(I::point(a), I::point(big)), I::point(len)) } else { I::point(a) }).collect())
            .collect();
        let project_cols = |cols: &[usize]| -> Vec<Vec<I>> {
            rows_iv
                .iter()
                .map(|row_iv| {
                    cols.iter()
                        .map(|&k| {
                            row_iv.iter().enumerate().fold(I::point(0.0), |s, (l, &a)| {
                                let v = vecs[l][k];
                                if v == 0.0 || (a.lo == 0.0 && a.hi == 0.0) { s } else { add_o(s, mul_o(a, I::point(v))) }
                            })
                        })
                        .collect()
                })
                .collect()
        };
        let w_iv = project_cols(&kept_idx);
        let mut g = vec![vec![I::point(0.0); r]; r];
        for j in 0..r {
            g[j][j] = w_iv.iter().fold(I::point(0.0), |d, row| add_o(d, sq_nonneg(row[j])));
            for p in j + 1..r {
                let dot = w_iv.iter().fold(I::point(0.0), |s, row| add_o(s, mul_o(row[j], row[p])));
                g[j][p] = dot;
                g[p][j] = dot;
            }
        }
        let mut underline_lambda = f64::INFINITY;
        for j in 0..r {
            let off = (0..r).filter(|&p| p != j).fold(0.0f64, |s, p| add_up(s, mag(g[j][p])));
            let low = sub_o(I::point(g[j][j].lo), I::point(off)).lo;
            underline_lambda = if low.is_nan() { f64::NEG_INFINITY } else { underline_lambda.min(low) };
        }
        let (_, overline_mu) = vecs_gershgorin(vecs, &kept_idx, n);
        let cert_factor = if underline_lambda > 0.0 && underline_lambda.is_finite() && overline_mu.is_finite() {
            div_o(I::point(sqrt_up(overline_mu)), I::point(underline_lambda)).hi
        } else {
            f64::INFINITY
        };
        let span_factor = if f == 0 {
            0.0
        } else if !cert_factor.is_finite() || (r < m && Self::exact_rank(eqs, n) != Some(r)) {
            f64::INFINITY
        } else {
            let w_f_iv = project_cols(&free_idx);
            let mut b_num = 0.0f64;
            for j in 0..r {
                for q in 0..f {
                    let dot = (0..m).fold(I::point(0.0), |s, e| add_o(s, mul_o(w_iv[e][j], w_f_iv[e][q])));
                    b_num = add_up(b_num, mag(dot));
                }
            }
            let b_bound = div_o(I::point(b_num), I::point(underline_lambda)).hi;
            let mut vf_vk = 0.0f64;
            for &kq in &free_idx {
                for &kj in &kept_idx {
                    let dot = (0..n).fold(I::point(0.0), |s, l| add_o(s, mul_o(I::point(vecs[l][kq]), I::point(vecs[l][kj]))));
                    vf_vk = add_up(vf_vk, mag(dot));
                }
            }
            let (underline_mu_f, _) = vecs_gershgorin(vecs, &free_idx, n);
            let sqrt_down = |x: f64| -> f64 {
                if !(x > 0.0) {
                    return 0.0;
                }
                let s = x.sqrt();
                if mul_o(I::point(s), I::point(s)).hi > x { s.next_down() } else { s }
            };
            let denom = sub_o(I::point(sqrt_down(underline_mu_f)), I::point(times_up(sqrt_up(overline_mu), b_bound))).lo;
            if denom > 0.0 && denom.is_finite() && b_bound.is_finite() && vf_vk.is_finite() {
                div_o(I::point(add_up(vf_vk, times_up(b_bound, overline_mu))), I::point(denom)).hi
            } else {
                f64::INFINITY
            }
        };
        let no_ties = r == m
            && underline_lambda > 0.0
            && underline_lambda.is_finite()
            && overline_mu > 0.0
            && overline_mu.is_finite()
            && scale.iter().all(|&(big, len)| big > 0.0 && big.is_finite() && len > 0.0 && len.is_finite())
            && eqs.iter().all(|e| e.row.iter().all(|x| x.is_finite()))
            && div_o(I::point(underline_lambda), I::point(overline_mu)).lo > 1e-18 * (m.max(1) as f64);
        (kept_idx, w_iv, underline_lambda, cert_factor, span_factor, no_ties)
    }

    /// Whether any set has sub-millionth shares on other sets' lines to install with it (`Basis::spill`).
    /// This depends on the balance matrix alone, never on the current loads.
    pub(crate) fn has_spill(&self) -> bool {
        self.spill.iter().any(|s| !s.is_empty())
    }

    /// Each set's free direction (`dirs`, over the free directions) on the lines of the other sets, read from what the
    /// balances leave free as they are written (`freed`); a share within `FLOAT` of that line's own set's share is
    /// balance-matrix floating-point rounding (e.g. world-frame coordinate cancellation on a translated assembly), not
    /// a physical cross-set spill. Empty if any share, over that line's own set's share of it, passes SPILL, or if the
    /// summed incoming shares on any line reach half its own share (`rho >= 0.5`).
    fn spilled(dirs: &[Vec<f64>], modes: &[Vec<(usize, f64)>], null: &[Vec<f64>], n: usize) -> Vec<Vec<(usize, f64)>> {
        if modes.len() != null.len() {
            return vec![Vec::new(); modes.len()];
        }
        let mut own: Vec<Option<(usize, f64)>> = vec![None; n];
        for (k, ls) in modes.iter().enumerate() {
            for &(l, c) in ls {
                own[l] = Some((k, c));
            }
        }
        let spill: Vec<Vec<(usize, f64)>> = dirs
            .iter()
            .enumerate()
            .map(|(k, d)| {
                (0..n)
                    .filter_map(|l| {
                        let (_, own_c) = own[l].filter(|&(j, _)| j != k)?;
                        let share: f64 = d.iter().zip(null).map(|(d, v)| d * v[l]).sum();
                        (share.abs() > FLOAT * own_c.abs()).then_some((l, share))
                    })
                    .collect()
            })
            .collect();
        let reached = |l: usize| spill.iter().flatten().filter(|x| x.0 == l).fold(0.0, |z, x| add_up(z, x.1.abs()));
        let carried = spill.iter().flatten().all(|&(l, s)| own[l].is_some_and(|(_, c)| s.abs() <= SPILL * c.abs()))
            && modes.iter().all(|ls| ls.iter().all(|&(l, c)| div_o(I::point(reached(l)), I::point(c.abs())).hi < 0.5));
        if carried { spill } else { vec![Vec::new(); modes.len()] }
    }

    /// For one independent balance a · x = b, the least-norm response is b a / (a · a).
    /// Enclose its slope directly so a change of mass is read to the arithmetic that finds it.
    fn independent_responses(eqs: &[Balance], n: usize) -> Vec<(usize, usize, I, I)> {
        let uses: Vec<_> = (0..n).map(|l| eqs.iter().filter(|q| q.row[l] != 0.0).count()).collect();
        let mut slopes = Vec::new();
        for (e, q) in eqs.iter().enumerate() {
            if q.row.iter().zip(&uses).any(|(&a, &count)| a != 0.0 && count > 1) {
                continue;
            }
            // Scale both sides by the same power of two before squaring, or a nonzero row's squared norm can be zero or infinite.
            let largest = q.row.iter().fold(0.0f64, |m, a| m.max(a.abs()));
            let scale = I::point(two_under(largest));
            let row: Vec<_> = q.row.iter().enumerate().filter(|&(_, &a)| a != 0.0).map(|(l, &a)| (l, div_o(I::point(a), scale))).collect();
            let squared = row.iter().map(|&(_, a)| mul_o(a, a)).fold(I::point(0.0), add_o);
            slopes.extend(row.into_iter().map(|(l, a)| (e, l, scale, div_o(a, squared))));
        }
        slopes
    }

    /// The directions the balances leave free, each as the balances themselves give it. The rotations find one from the
    /// balances over their sizes, which rounds each coefficient, and to their own rounding over the least value the
    /// balances keep: beside balances that fix a direction through 2^-12 of what they fix best, a line they fix outright
    /// came out with 2.9e-13 of the free direction, and read as left free. So each is taken back to the balances as they
    /// are written: what of it they still read (each balance's coefficients times it, over a power of two alone and summed
    /// without rounding a term) is what of it lies along the kept directions, and is taken out, three times (each leaves the
    /// rounding of the last, over that least value again). What is left is free of the balances as formed, to the last bits
    /// of its own parts: a line's share of it is none or not by those, however loosely the balances fix the rest.
    fn freed(whole: &[(Vec<f64>, f64)], sigma: &[f64], vecs: &[Vec<f64>], u: &[Vec<f64>], small: f64, free: &[usize]) -> Vec<Vec<f64>> {
        let n = sigma.len();
        let kept: Vec<usize> = (0..n).filter(|&k| sigma[k] > small).collect();
        let mut null: Vec<Vec<f64>> = free.iter().map(|&k| (0..n).map(|l| vecs[l][k]).collect()).collect();
        for v in &mut null {
            for _ in 0..3 {
                let read: Vec<f64> = whole.iter().map(|(row, left)| left * sum_of_products(&row.iter().copied().zip(v.iter().copied()).collect::<Vec<_>>())).collect();
                for &k in &kept {
                    let along = u.iter().zip(&read).map(|(u, r)| u[k] * r).sum::<f64>() / sigma[k];
                    (0..n).for_each(|l| v[l] -= along * vecs[l][k]);
                }
            }
        }
        null
    }

    /// How many directions of the lines' forces the balances fix.
    pub(crate) fn kept(&self) -> usize {
        self.sigma.len() - self.free
    }

    /// The loop's closure at this evaluation (`Closure`), at t. For a single-component basis; `Blocks::closure`
    /// composes across components (block-diagonal).
    #[cfg(test)]
    pub(crate) fn closure(&self, eqs: &[Balance], lines: &[Line], t: f64) -> Closure {
        let rates = eqs.iter().map(|e| if e.rate.len() == e.row.len() { e.rate.clone() } else { vec![0.0; e.row.len()] }).collect();
        let links: Vec<bool> = lines.iter().map(|l| l.link).collect();
        let fixed = (0..links.len()).all(|l| !(links[l] && self.is_loose(l)));
        Closure::from_single(
            t,
            ComponentClosure {
                balances: (0..eqs.len()).collect(),
                lines: (0..lines.len()).collect(),
                rows: eqs.iter().map(|e| e.row.clone()).collect(),
                rates,
                reach: eqs.iter().map(|e| e.reach).collect(),
                kept: self.kept(),
                links,
                linked: eqs.iter().map(|e| e.linked).collect(),
                free: self.null.clone(),
                fixed,
            },
        )
    }

    /// A kept direction's own rounding: the largest singular value's, epsilon of it, over its own.
    fn rounded(&self, k: usize) -> f64 {
        64.0 * f64::EPSILON * self.sigma.iter().fold(0.0f64, |m, v| m.max(*v)) / self.sigma[k]
    }

    pub(super) fn scaled(&self, need: &[f64]) -> Vec<f64> {
        need.iter().enumerate().map(|(e, y)| self.over(e, *y)).collect()
    }

    pub(super) fn over(&self, e: usize, y: f64) -> f64 {
        match self.scale[e] {
            (big, len) if big > 0.0 => y / big / len,
            _ => y,
        }
    }

    /// A kept direction's part of a solve: how much of it the needs `b` ask for, and the rounding of finding that (the
    /// direction's own, and the needs' terms along it, each rounded before they cancel: needs that nearly miss a direction
    /// leave it their rounding).
    fn along(&self, k: usize, b: &[f64]) -> (f64, f64) {
        let (along, cancelled) = self.u.iter().zip(b).fold((0.0, 0.0), |(s, z), (u, y)| (s + u[k] * y, add_up(z, times_up(64.0 * f64::EPSILON, (u[k] * y).abs()))));
        let c = along / self.sigma[k];
        (c, add_up(times_up(self.rounded(k), c.abs()), cancelled / self.sigma[k]))
    }

    /// Each kept direction's term is rounded before the terms cancel: a tension they leave small (one a balance barely moves) is
    /// known to their sizes' rounding, summed, not to a share of what is left of them. Terms that cancel to within the rounding
    /// of summing them (16 epsilon of their sizes) leave no tension: what is left of them is that rounding, which is no pull.
    /// Terms past the largest float cancel to nothing known: a tension that is not finite stays so (inf <= inf holds, and
    /// read a slope through a coefficient of 1e-310 as none).
    pub(super) fn least(&self, b: &[f64]) -> Least {
        let n = self.sigma.len();
        let (mut x, mut rounding, mut pull, mut summed) = (vec![0.0; n], vec![0.0; n], vec![0.0; n], vec![0.0; n]);
        for k in (0..n).filter(|&k| self.sigma[k] > self.small) {
            let (c, found) = self.along(k, b);
            let read = add_up(times_up(TERM, c.abs()), found);
            for i in 0..n {
                let term = c * self.vecs[i][k];
                x[i] += term;
                summed[i] += 16.0 * f64::EPSILON * term.abs();
                rounding[i] = add_up(rounding[i], times_up(read, self.vecs[i][k].abs()));
                pull[i] = add_up(pull[i], times_up(TERM, term.abs()));
            }
        }
        for (x, summed) in x.iter_mut().zip(summed) {
            if x.is_finite() && summed.is_finite() && x.abs() <= summed {
                *x = 0.0;
            }
        }
        Least { x, rounding, pull }
    }

    /// Least-norm tension move `dx` for a balance-need change `dneed`, with a certified outward-rounded error bound
    /// `off` covering both arithmetic rounding (including subnormal underflow in `dneed / scale`) and any SVD
    /// approximation error via the a-posteriori normal-equation residual `W^T (b - W c)` and Gershgorin bound.
    pub(super) fn least_move_into(&self, dneed: &[f64], dx: &mut [f64], off: &mut [f64]) {
        let n = self.sigma.len();
        let m = dneed.len();
        let r = self.kept_idx.len();
        dx[..n].fill(0.0);
        let mut summed_s = Scratch::<f64, 16>::new(0.0);
        let summed = summed_s.slice(n, 0.0);
        let mut b_s = Scratch::<f64, 16>::new(0.0);
        let b_slice = b_s.slice(m, 0.0);
        for (e, &y) in dneed.iter().enumerate() {
            b_slice[e] = if y == 0.0 { 0.0 } else { self.over(e, y) };
        }
        for &k in &self.kept_idx {
            let along = self.u.iter().zip(b_slice.iter()).fold(0.0, |s, (u, &y)| s + u[k] * y);
            let c = along / self.sigma[k];
            if c != 0.0 {
                for i in 0..n {
                    let term = c * self.vecs[i][k];
                    dx[i] += term;
                    summed[i] += 16.0 * f64::EPSILON * term.abs();
                }
            }
        }
        for (x, &s) in dx[..n].iter_mut().zip(summed.iter()) {
            if x.is_finite() && s.is_finite() && x.abs() <= s {
                *x = 0.0;
            }
        }
        let mut b_iv_s = Scratch::<I, 16>::new(I::point(0.0));
        let b_iv = b_iv_s.slice(m, I::point(0.0));
        for (e, &y) in dneed.iter().enumerate() {
            b_iv[e] = if y == 0.0 {
                I::point(0.0)
            } else {
                match self.scale[e] {
                    (big, len) if big > 0.0 => div_o(div_o(I::point(y), I::point(big)), I::point(len)),
                    _ => I::point(y),
                }
            };
        }
        let mut c_f_s = Scratch::<f64, 16>::new(0.0);
        let c_f = c_f_s.slice(r, 0.0);
        let mut z_iv_s = Scratch::<I, 16>::new(I::point(0.0));
        let z_iv = z_iv_s.slice(n, I::point(0.0));
        let mut svd_err_s = Scratch::<f64, 16>::new(0.0);
        let svd_err = svd_err_s.slice(n, 0.0);
        for (j, &k) in self.kept_idx.iter().enumerate() {
            let mut along_iv = I::point(0.0);
            let mut cancelled = 0.0f64;
            for (u, &y) in self.u.iter().zip(b_iv.iter()) {
                if u[k] == 0.0 || (y.lo == 0.0 && y.hi == 0.0) {
                    continue;
                }
                let term = mul_o(I::point(u[k]), y);
                along_iv = add_o(along_iv, term);
                cancelled = add_up(cancelled, times_up(64.0 * f64::EPSILON, mag(term)));
            }
            if along_iv.lo == 0.0 && along_iv.hi == 0.0 && cancelled == 0.0 {
                c_f[j] = 0.0;
                continue;
            }
            let c_iv = div_o(along_iv, I::point(self.sigma[k]));
            let c_mid = if c_iv.lo.is_finite() && c_iv.hi.is_finite() { 0.5 * c_iv.lo + 0.5 * c_iv.hi } else { 0.0 };
            c_f[j] = c_mid;
            let cancelled_k = div_o(I::point(cancelled), I::point(self.sigma[k])).hi;
            let scale_err = add_up(times_up(TERM, mag(c_iv)), cancelled_k);
            for i in 0..n {
                let v = self.vecs[i][k];
                if v != 0.0 {
                    if c_mid != 0.0 {
                        z_iv[i] = add_o(z_iv[i], mul_o(I::point(c_mid), I::point(v)));
                    }
                    svd_err[i] = add_up(svd_err[i], times_up(scale_err, v.abs()));
                }
            }
        }
        // A-posteriori certified bound on ||x_K - V_K c_f||_inf via the normal-equation residual q = W^T (b - W c_f).
        let mut q_iv_s = Scratch::<I, 16>::new(I::point(0.0));
        let q_iv = q_iv_s.slice(r, I::point(0.0));
        for (&be, w_row) in b_iv.iter().zip(&self.w_iv) {
            let az = w_row.iter().zip(c_f.iter()).fold(I::point(0.0), |s, (&w, &c)| if c == 0.0 || (w.lo == 0.0 && w.hi == 0.0) { s } else { add_o(s, mul_o(w, I::point(c))) });
            let re = sub_o(be, az);
            if re.lo == 0.0 && re.hi == 0.0 {
                continue;
            }
            for (q, &w) in q_iv.iter_mut().zip(w_row) {
                if w.lo != 0.0 || w.hi != 0.0 {
                    *q = add_o(*q, mul_o(w, re));
                }
            }
        }
        let q_norm = q_iv.iter().fold(0.0f64, |s, &q| add_up(s, mag(q)));
        let any_nonzero = dneed.iter().any(|&y| y != 0.0);
        let cert_err = if !self.cert_factor.is_finite() && any_nonzero {
            f64::INFINITY
        } else if q_norm == 0.0 {
            0.0
        } else {
            times_up(self.cert_factor, q_norm)
        };
        let c_f_norm = c_f.iter().fold(0.0f64, |s, &c| add_up(s, c.abs()));
        let dc_bound = if !(self.underline_lambda > 0.0 && self.underline_lambda.is_finite()) && any_nonzero {
            f64::INFINITY
        } else if q_norm == 0.0 {
            0.0
        } else {
            div_o(I::point(q_norm), I::point(self.underline_lambda)).hi
        };
        let c_k_bound = add_up(c_f_norm, dc_bound);
        let span_err = if !self.span_factor.is_finite() && any_nonzero {
            f64::INFINITY
        } else if self.span_factor == 0.0 || c_k_bound == 0.0 {
            0.0
        } else {
            times_up(self.span_factor, c_k_bound)
        };
        let total_cert = add_up(cert_err, span_err);
        for i in 0..n {
            if !dx[i].is_finite() {
                dx[i] = 0.0;
                off[i] = f64::INFINITY;
            } else {
                off[i] = add_up(add_up(svd_err[i], total_cert), mag(sub_o(z_iv[i], I::point(dx[i]))));
            }
        }
    }

    /// The rounding of finding a sum of the lines' least-norm tensions, each times its `coef`: the solve's own, which
    /// balances that barely fix a direction grow. Each direction's term rounds as one over all its lines, so lines whose
    /// shares of a direction cancel in the sum (a belt's two spans about its pulley) cancel its rounding too.
    pub(crate) fn sum_rounding(&self, need: &[f64], coef: &[(usize, f64)]) -> f64 {
        let b = self.scaled(need);
        let kept = (0..self.sigma.len()).filter(|&k| self.sigma[k] > self.small);
        kept.fold(0.0, |sum, k| add_up(sum, times_up(self.along(k, &b).1, coef.iter().map(|&(l, c)| c * self.vecs[l][k]).sum::<f64>().abs())))
    }

    /// What each balance's rounding moves each line's least-norm tension by: each balance's `noise` times what a unit of it
    /// moves the line by, that response read no nearer than its own terms' rounding. So balances that barely fix a direction
    /// between them (a loop near a dead point) pass their rounding on as large as they make it, and a response its terms
    /// cancel to almost nothing is not taken for nothing.
    pub(crate) fn noise(&self, eqs: &[Balance]) -> Vec<f64> {
        let mut out = vec![0.0; self.sigma.len()];
        for (e, q) in eqs.iter().enumerate() {
            let scaled = self.over(e, q.noise);
            if scaled == 0.0 {
                continue;
            }
            let unit: Vec<f64> = (0..eqs.len()).map(|b| f64::from(u8::from(b == e))).collect();
            let per = self.least(&unit);
            for (l, o) in out.iter_mut().enumerate() {
                *o = add_up(*o, times_up(scaled, add_up(per.x[l].abs(), per.rounding[l])));
            }
        }
        out
    }

    /// Which balance tensions `x` leave unmet, the one furthest past what it is read to (`slack`, and TERM of its terms), and
    /// by how much (its own unit). `need` and `slack` are over each balance's coefficients' size, as `scaled` gives them.
    /// No solve meets a balance nearer than the rounding of forming it (`formed`): a line the needs leave at 0 N beside
    /// others at 1e308 N is solved to their rounding, not to 0.
    pub(super) fn unmet(&self, need: &[f64], slack: &dyn Fn(usize) -> f64, x: &[f64]) -> Option<(usize, f64)> {
        let mut floor_s = Scratch::<f64, 16>::new(0.0);
        let floor = floor_s.slice(self.u.len(), 0.0);
        self.formed_into(need, floor);
        let worst = (0..self.a.len())
            .map(|e| {
                let got: f64 = self.a[e].iter().zip(x).map(|(a, x)| a * x).sum();
                let tol = slack(e) + floor[e] + TERM * need[e].abs() + self.a[e].iter().zip(x).map(|(a, x)| TERM * (a * x).abs()).sum::<f64>();
                let (big, len) = self.scale[e];
                let by = if big > 0.0 { (got - need[e]) * len * big } else { got - need[e] };
                let over = (got - need[e]).abs() - tol;
                (if got.is_finite() && tol.is_finite() && over.is_finite() { over } else { f64::INFINITY }, e, by)
            })
            .max_by(|p, q| p.0.total_cmp(&q.0));
        worst.filter(|w| !(w.0 <= 0.0)).map(|(_, e, by)| (e, by))
    }

    /// What forming each balance from a solve of the needs `b` rounds at: FLOAT of the needs' terms along each direction
    /// the balance reads, so of the needs of the balances it shares lines with, and of none of a train apart from its own.
    pub(super) fn formed_into(&self, b: &[f64], out: &mut [f64]) {
        let r = self.kept_idx.len();
        let mut sizes_s = Scratch::<f64, 16>::new(0.0);
        let sizes = sizes_s.slice(r, 0.0);
        for (j, &k) in self.kept_idx.iter().enumerate() {
            sizes[j] = self.u.iter().zip(b).fold(0.0, |z, (u, &y)| if y == 0.0 { z } else { add_up(z, times_up(FLOAT, (u[k] * y).abs())) });
        }
        for (dst, u) in out.iter_mut().zip(&self.u) {
            *dst = self.kept_idx.iter().zip(sizes.iter()).fold(0.0, |z, (&k, &size)| if size == 0.0 { z } else { add_up(z, times_up(u[k].abs(), size)) });
        }
    }

    /// A line the balances leave free in any share: its part of each free direction is none only where it is none to the
    /// last bits of the direction's own parts (64 epsilon), the direction read back from the balances themselves
    /// (`freed`). How loosely the kept directions are fixed widens nothing here, and narrows nothing: a share that cannot
    /// be told from none is no proof the line is fixed, and a line the balances fix outright has none.
    pub(super) fn is_loose(&self, l: usize) -> bool {
        !(self.loose[l] <= LOOSE)
    }

    /// The lines whose shares of what is free lie along one direction, each set with that direction (over the free
    /// directions) and each line's share along it.
    fn sets(vecs: &[Vec<f64>], free: &[usize]) -> Vec<(Vec<f64>, Vec<(usize, f64)>)> {
        let rows = vecs.iter().map(|v| free.iter().map(|&k| v[k]).collect::<Vec<_>>());
        let len = |r: &[f64]| r.iter().map(|x| x * x).sum::<f64>().sqrt();
        let mut sets: Vec<(Vec<f64>, Vec<(usize, f64)>)> = Vec::new();
        for (l, row) in rows.enumerate() {
            let size = len(&row);
            if size < 1e-6 {
                continue;
            }
            let dot = |d: &[f64]| d.iter().zip(&row).map(|(p, q)| p * q).sum::<f64>();
            match sets.iter_mut().find(|(d, _)| dot(d).abs() >= (1.0 - 1e-6) * size) {
                Some((d, ls)) => {
                    let c = dot(d);
                    ls.push((l, c));
                }
                None => sets.push((row.iter().map(|x| x / size).collect(), vec![(l, size)])),
            }
        }
        sets
    }
}
