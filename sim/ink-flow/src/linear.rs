//! The heat's linear algebra: block-wise reductions, independent of the
//! thread pool, and BiCGStab with its DILU smoother.

use super::*;

/// Fewest cells a thread takes in the grid sweeps: a coarse multigrid level
/// or a small grid is cheaper swept by one thread than handed to many.
pub(crate) const GRAIN: usize = 4096;

/// Per block, `add` folded over `value(i)` for its rows (`block[i]`;
/// u32::MAX, a row in none), from `zero`: in fixed 8192-row chunks, each a
/// list of its runs of one block, folded in index order, so the grouping
/// is independent of the thread pool (as `dot`'s), and the work is O(rows +
/// blocks).
pub(crate) fn seg_fold(len: usize, block: &[u32], blocks: usize, value: impl Fn(usize) -> f64 + Sync, add: impl Fn(f64, f64) -> f64 + Sync, zero: f64) -> Vec<f64> {
    let runs: Vec<Vec<(u32, f64)>> = (0..len.div_ceil(8192))
        .into_par_iter()
        .map(|c| {
            let mut out: Vec<(u32, f64)> = vec![];
            for i in c * 8192..((c + 1) * 8192).min(len) {
                let k = block[i];
                if k == u32::MAX {
                    continue;
                }
                match out.last_mut() {
                    Some((j, s)) if *j == k => *s = add(*s, value(i)),
                    _ => out.push((k, add(zero, value(i)))),
                }
            }
            out
        })
        .collect();
    let mut acc = vec![zero; blocks];
    for (k, s) in runs.iter().flatten() {
        acc[*k as usize] = add(acc[*k as usize], *s);
    }
    acc
}

/// Ordered dot product: summed in fixed 8192-value chunks, then their
/// totals in index order, so the result is independent of the thread pool.
pub(crate) fn dot(a: &[f64], b: &[f64]) -> f64 {
    let parts: Vec<f64> = a.par_iter().zip(b).map(|(p, q)| p * q).fold_chunks(8192, || -0.0, |sum, x| sum + x).collect();
    parts.iter().sum()
}

/// Per block, the sum of a[i] b[i] over its rows.
fn seg_dot(a: &[f64], b: &[f64], block: &[u32], blocks: usize) -> Vec<f64> {
    seg_fold(a.len(), block, blocks, |i| a[i] * b[i], |s, v| s + v, 0.0)
}

/// The larger of two values, NaN if either is (f64::max drops a NaN).
pub(crate) fn max_nan(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) }
}

/// Per block, the 2-norm of r over its rows, scaled by its largest |r| so
/// that no square overflows or underflows (as LAPACK's dnrm2); not finite
/// where an r is not.
pub(crate) fn seg_norm(r: &[f64], block: &[u32], blocks: usize) -> Vec<f64> {
    let scale = seg_fold(r.len(), block, blocks, |i| r[i].abs(), max_nan, 0.0);
    let sum = seg_fold(
        r.len(),
        block,
        blocks,
        |i| {
            let s = scale[block[i] as usize];
            if s > 0.0 && s.is_finite() { (r[i] / s) * (r[i] / s) } else { 0.0 }
        },
        |s, v| s + v,
        0.0,
    );
    scale.iter().zip(&sum).map(|(s, q)| if *s > 0.0 && s.is_finite() { s * q.sqrt() } else { *s }).collect()
}

/// Right-preconditioned BiCGSTAB, for the nonsymmetric energy equation, on a
/// block-diagonal system whose blocks (`block[i]`; u32::MAX: a row held,
/// never changed) are each solved as their own: each its own scalars
/// (segmented sums), stopping test and restarts, all in one sweep of the
/// rows per step, so the work is O(rows + blocks) whatever their number.
/// `apply` and `precond` must be block-diagonal too, and pass no value
/// across a block's edge, a non-finite one included. Block k stops once the
/// 2-norm of its true residual b - A x is within `target[k]` (a norm not
/// finite is never within). Each step's scalars are checked before
/// anything uses them. A block whose alpha half-step meets its target takes
/// it and stops there (the standard early exit). One that breaks down (rho
/// or omega 0, or a scalar not finite) keeps what of the step is sound (the
/// half-step, if alpha is). A block is checked on its true residual when
/// its recursion claims its target, or breaks down (the recursion's may
/// drift from it: on a system with no solution it falls below any
/// tolerance while x diverges): within, it stops; short, it restarts from
/// it. A block whose true residual has not fallen since its last check
/// restarts once more (BiCGSTAB's residual can plateau, then fall), and
/// stops where it is only after a whole restart cycle with no fall
/// (stagnation: round-off, or a breakdown with no step since). A block
/// whose true residual ends above the one it began from returns where it
/// began: BiCGSTAB's iterate can run away from the answer (on upwind
/// advection down a chain, unpreconditioned, to 1e17 times its start in 20
/// iterations). Returns (iterations, each block's true residual norm).
pub(crate) fn bicgstab(
    apply: &(dyn Fn(&[f64], &mut [f64]) + Sync),
    precond: &dyn Fn(&[f64]) -> Vec<f64>,
    b: &[f64],
    x: &mut [f64],
    block: &[u32],
    target: &[f64],
    max_iter: usize,
) -> (usize, Vec<f64>) {
    let (n, nb) = (b.len(), target.len());
    let norms = |r: &[f64]| seg_norm(r, block, nb);
    let truth = |x: &[f64]| {
        let mut r = vec![0.0; n];
        apply(x, &mut r);
        r.par_iter_mut().with_min_len(GRAIN).zip(b).zip(block).for_each(|((r, b), k)| *r = if *k == u32::MAX { 0.0 } else { b - *r });
        r
    };
    // per row, its block's value of a per-block scalar, and whether it steps
    let per = |s: &[f64], i: usize| if block[i] == u32::MAX { 0.0 } else { s[block[i] as usize] };
    let steps = |go: &[bool], i: usize| block[i] != u32::MAX && go[block[i] as usize];
    let within = |r: f64, k: usize| r <= target[k];
    let mut r = truth(x);
    let mut r0 = r.clone();
    // each block's least true residual at a check, and whether its last
    // restart cycle made no progress; and where it began
    let mut best = norms(&r);
    let (start, began) = (x.to_vec(), best.clone());
    let mut stalled = vec![false; nb];
    let mut active: Vec<bool> = best.iter().enumerate().map(|(k, r)| !within(*r, k)).collect();
    let (mut rho, mut alpha, mut omega) = (vec![1.0; nb], vec![1.0; nb], vec![1.0; nb]);
    let (mut v, mut p) = (vec![0.0; n], vec![0.0; n]);
    let mut tt = vec![0.0; n];
    let ok = |v: f64| v.is_finite() && v.abs() >= 1e-300;
    let mut iterations = max_iter;
    for it in 0..max_iter {
        if !active.contains(&true) {
            iterations = it;
            break;
        }
        let rho1 = seg_dot(&r0, &r, block, nb);
        let (mut beta, mut a) = (vec![0.0; nb], vec![0.0; nb]);
        // go: rho, beta and alpha sound, so the alpha half-step is taken
        let mut go = active.clone();
        for k in 0..nb {
            if go[k] {
                beta[k] = (rho1[k] / rho[k]) * (alpha[k] / omega[k]);
                go[k] = ok(rho1[k]) && beta[k].is_finite();
            }
        }
        p.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(|(i, p)| *p = if steps(&go, i) { r[i] + per(&beta, i) * (*p - per(&omega, i) * v[i]) } else { 0.0 });
        let y = precond(&p);
        apply(&y, &mut v);
        let rv = seg_dot(&r0, &v, block, nb);
        for k in 0..nb {
            if go[k] {
                a[k] = rho1[k] / rv[k];
                go[k] = a[k].is_finite();
            }
        }
        let sv: Vec<f64> = (0..n).into_par_iter().with_min_len(GRAIN).map(|i| if steps(&go, i) { r[i] - per(&a, i) * v[i] } else { 0.0 }).collect();
        let sn = norms(&sv);
        // full: the rest of the step (omega) for a block the half-step leaves
        // short of its target
        let full: Vec<bool> = (0..nb).map(|k| go[k] && !within(sn[k], k)).collect();
        let mut w = vec![0.0; nb];
        let mut zt = vec![0.0; n];
        if full.contains(&true) {
            let sin: Vec<f64> = (0..n).into_par_iter().with_min_len(GRAIN).map(|i| if steps(&full, i) { sv[i] } else { 0.0 }).collect();
            zt = precond(&sin);
            apply(&zt, &mut tt);
            let (ts, t2) = (seg_dot(&tt, &sin, block, nb), seg_dot(&tt, &tt, block, nb));
            for k in (0..nb).filter(|&k| full[k]) {
                w[k] = ts[k] / t2[k];
                if !ok(w[k]) {
                    w[k] = 0.0;
                }
            }
        }
        let whole: Vec<bool> = (0..nb).map(|k| full[k] && w[k] != 0.0).collect();
        x.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(|(i, x)| {
            if steps(&go, i) {
                *x += per(&a, i) * y[i];
                if steps(&whole, i) {
                    *x += per(&w, i) * zt[i];
                }
            }
        });
        r.par_iter_mut().with_min_len(GRAIN).enumerate().for_each(|(i, r)| {
            if steps(&go, i) {
                *r = if steps(&whole, i) { sv[i] - per(&w, i) * tt[i] } else { sv[i] };
            }
        });
        for k in 0..nb {
            if whole[k] {
                (rho[k], alpha[k], omega[k]) = (rho1[k], a[k], w[k]);
            }
        }
        let rn = norms(&r);
        // checked on the true residual: a block whose recursion claims its
        // target, and one that did not take a whole step (broke down, or
        // stopped at its half-step)
        let check: Vec<bool> = (0..nb).map(|k| active[k] && (!whole[k] || within(rn[k], k) || !rn[k].is_finite())).collect();
        if check.contains(&true) {
            let tr = truth(x);
            let tn = norms(&tr);
            let mut restart = vec![false; nb];
            for k in (0..nb).filter(|&k| check[k]) {
                let progress = tn[k] < best[k];
                if within(tn[k], k) || !tn[k].is_finite() || (!progress && stalled[k]) {
                    active[k] = false;
                } else {
                    (restart[k], stalled[k]) = (true, !progress);
                    best[k] = best[k].min(tn[k]);
                    (rho[k], alpha[k], omega[k]) = (1.0, 1.0, 1.0);
                }
            }
            for i in (0..n).filter(|&i| steps(&restart, i)) {
                (r[i], r0[i], p[i], v[i]) = (tr[i], tr[i], 0.0, 0.0);
            }
        }
    }
    let mut end = norms(&truth(x));
    let worse: Vec<bool> = (0..nb).map(|k| end[k] > began[k] || end[k].is_nan() && !began[k].is_nan()).collect();
    if worse.contains(&true) {
        x.par_iter_mut().with_min_len(GRAIN).zip(&start).enumerate().for_each(|(i, (x, s))| {
            if steps(&worse, i) {
                *x = *s;
            }
        });
        for k in (0..nb).filter(|&k| worse[k]) {
            end[k] = began[k];
        }
    }
    (iterations, end)
}

/// The conjugate heat's sweep: an incomplete LU factorisation of its
/// operator in the cells' order with no fill, in its diagonal form (DILU):
/// L and U are the operator's own couplings below and above the diagonal,
/// and D is chosen so that (D + L) D^-1 (D + U) has the operator's
/// diagonal. Upwind advection along an axis is triangular in that order
/// (lower where the flow runs up the axis, upper where it runs down), and
/// the sweeps solve a triangular operator exactly: a passage's temperature
/// is carried down it, however long, in one application. A held row, and a
/// coupling of 0, take no part, so it is block-diagonal as the system is
/// and no value, a non-finite one included, crosses from one block to
/// another. Swept in order on one thread: the same at any thread count.
pub(crate) struct Dilu {
    /// Row i's couplings (column, coefficient): below the diagonal
    /// `lu[start[i]..mid[i]]`, above it `lu[mid[i]..start[i + 1]]`.
    start: Vec<usize>,
    mid: Vec<usize>,
    lu: Vec<(u32, f64)>,
    d: Vec<f64>,
}

impl Dilu {
    pub(crate) fn new(rows: &[(f64, [(usize, f64); 6], f64)], held: &[bool]) -> Dilu {
        let n = rows.len();
        let (mut start, mut mid, mut lu) = (vec![0], vec![], vec![]);
        for (i, row) in rows.iter().enumerate() {
            let take = |below: bool| row.1.iter().filter(move |(j, c)| *c != 0.0 && !held[i] && !held[*j] && *j != i && (*j < i) == below).map(|(j, c)| (*j as u32, *c));
            lu.extend(take(true));
            mid.push(lu.len());
            lu.extend(take(false));
            start.push(lu.len());
        }
        // (a cell its own neighbour, across a periodic axis one cell long,
        // is the diagonal's)
        let mut d: Vec<f64> = rows.iter().enumerate().map(|(i, r)| r.0 + r.1.iter().filter(|(j, _)| *j == i).map(|(_, c)| c).sum::<f64>()).collect();
        for i in 0..n {
            let mut fill = 0.0;
            for &(j, c) in &lu[start[i]..mid[i]] {
                let j = j as usize;
                let back: f64 = lu[mid[j]..start[j + 1]].iter().filter(|(k, _)| *k as usize == i).map(|(_, c)| c).sum();
                fill += c * back / d[j];
            }
            // (positive where the operator is an M-matrix, as upwinding
            // makes it; otherwise the row keeps its own diagonal)
            let p = d[i] - fill;
            if p > 0.0 && p.is_finite() {
                d[i] = p;
            }
        }
        Dilu { start, mid, lu, d }
    }

    /// (D + U)^-1 D (D + L)^-1 r: a sweep forward, then one back.
    pub(crate) fn solve(&self, r: &[f64]) -> Vec<f64> {
        let mut z = vec![0.0; r.len()];
        for i in 0..r.len() {
            let below: f64 = self.lu[self.start[i]..self.mid[i]].iter().map(|(j, c)| c * z[*j as usize]).sum();
            z[i] = (r[i] - below) / self.d[i];
        }
        for i in (0..r.len()).rev() {
            let above: f64 = self.lu[self.mid[i]..self.start[i + 1]].iter().map(|(j, c)| c * z[*j as usize]).sum();
            z[i] -= above / self.d[i];
        }
        z
    }
}
