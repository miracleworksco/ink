use crate::GRAIN;
use crate::numerics::{PAR_DOFS, dot, gram_pair};
use rayon::prelude::*;

/// Cyclic Jacobi: eigenvalues ascending, eigenvectors as columns (row-major n x n).
pub(crate) fn dense_sym_eigen(a: &[f64], n: usize) -> (Vec<f64>, Vec<f64>) {
    let mut v = vec![0.0; n * n];
    for i in 0..n {
        v[i * n + i] = 1.0;
    }
    let a = jacobi(a, n, Some(&mut v));
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| a[i * n + i].total_cmp(&a[j * n + j]));
    let vals = order.iter().map(|&i| a[i * n + i]).collect();
    let mut vecs = vec![0.0; n * n];
    for (c, &i) in order.iter().enumerate() {
        for r in 0..n {
            vecs[r * n + c] = v[r * n + i];
        }
    }
    (vals, vecs)
}

/// `dense_sym_eigen`'s eigenvalues alone, to the bit: the rotations never read the vectors.
pub(crate) fn dense_sym_eigenvalues(a: &[f64], n: usize) -> Vec<f64> {
    let a = jacobi(a, n, None);
    let mut vals: Vec<f64> = (0..n).map(|i| a[i * n + i]).collect();
    vals.sort_by(f64::total_cmp);
    vals
}

/// Cyclic Jacobi sweeps to diagonal, `v` (if any) turned with them.
fn jacobi(a: &[f64], n: usize, mut v: Option<&mut Vec<f64>>) -> Vec<f64> {
    let mut a = a.to_vec();
    for _sweep in 0..100 {
        let off: f64 = (0..n).flat_map(|i| (0..n).filter(move |&j| j != i).map(move |j| (i, j))).map(|(i, j)| a[i * n + j].powi(2)).sum();
        let diag: f64 = (0..n).map(|i| a[i * n + i].powi(2)).sum();
        if off <= 1e-30 * diag.max(1e-300) {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                if a[p * n + q].abs() < 1e-300 {
                    continue;
                }
                let theta = 0.5 * libm::atan2(2.0 * a[p * n + q], a[q * n + q] - a[p * n + p]);
                let turn = (libm::cos(theta), libm::sin(theta));
                rotate(&mut a, n, (p, q), turn, (n, 1));
                rotate(&mut a, n, (p, q), turn, (1, n));
                if let Some(v) = v.as_deref_mut() {
                    rotate(v, n, (p, q), turn, (n, 1));
                }
            }
        }
    }
    a
}

pub(crate) fn uniform(mut seed: u64, n: usize) -> Vec<f64> {
    (0..n)
        .map(|_| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5
        })
        .collect()
}

pub(crate) fn unit_peak(x: Vec<f64>, nodes: usize) -> Vec<f64> {
    let peak = (0..nodes).map(|n| (0..3).map(|d| x[n * 3 + d].powi(2)).sum::<f64>().sqrt()).fold(0.0, f64::max).max(1e-300);
    x.iter().map(|v| v / peak).collect()
}

fn rotate(m: &mut [f64], n: usize, (p, q): (usize, usize), (c, s): (f64, f64), (a, b): (usize, usize)) {
    for k in 0..n {
        let (x, y) = (m[k * a + p * b], m[k * a + q * b]);
        m[k * a + p * b] = c * x - s * y;
        m[k * a + q * b] = s * x + c * y;
    }
}

/// `(A x, B x)` for each x, or the preconditioner's `T r` for each r: each written over a vector of n taken
/// from `spare` (with whatever it holds) where one is left there, so the search's vectors are reused, not
/// made each step (`spare`'s comment in `lobpcg_extra`).
pub(crate) type Products<'a> = dyn FnMut(&[Vec<f64>], &mut Vec<Vec<f64>>) -> (Vec<Vec<f64>>, Vec<Vec<f64>>) + 'a;
pub(crate) type Precondition<'a> = dyn FnMut(&[Vec<f64>], &mut Vec<Vec<f64>>) -> Vec<Vec<f64>> + 'a;

/// A vector of n from `spare`, its contents left as they were (poisoned with NaN in debug builds), or a new one of zeros.
pub(crate) fn spare_of(spare: &mut Vec<Vec<f64>>, n: usize) -> Vec<f64> {
    match spare.pop() {
        Some(v) if v.len() == n => {
            #[cfg(debug_assertions)]
            let mut v = v;
            #[cfg(debug_assertions)]
            v.fill(f64::NAN);
            v
        }
        _ => vec![0.0; n],
    }
}

/// LOBPCG for the lowest `block` pairs of A x = nu B x (B SPD). Vectors are kept B-orthogonal to `away`,
/// projected out twice after every combination so rounding cannot bring it back.
pub(crate) fn lobpcg(
    n: usize,
    products: &mut Products<'_>,
    t: &mut Precondition<'_>,
    (block, want): (usize, usize),
    error: &dyn Fn(f64, &[f64], &[f64], &[f64]) -> f64,
    max_iter: usize,
    away: &[Vec<f64>],
    start_weights: Option<&[f64]>,
    warm_start: &[Vec<f64>],
) -> (Vec<f64>, Vec<Vec<f64>>, usize, bool) {
    let (lam, x, _, it, converged) = lobpcg_extra(n, products, t, (block, want), error, max_iter, away, start_weights, warm_start, false);
    (lam, x, it, converged)
}

/// Same as `lobpcg`, optionally returning extra B-orthonormal Ritz pairs from the final `(X, P)` subspace
/// with zero extra operator evaluations.
pub(crate) fn lobpcg_extra(
    n: usize,
    products: &mut Products<'_>,
    t: &mut Precondition<'_>,
    (block, want): (usize, usize),
    error: &dyn Fn(f64, &[f64], &[f64], &[f64]) -> f64,
    max_iter: usize,
    away: &[Vec<f64>],
    start_weights: Option<&[f64]>,
    warm_start: &[Vec<f64>],
    want_extra: bool,
) -> (Vec<f64>, Vec<Vec<f64>>, Vec<(f64, Vec<f64>)>, usize, bool) {
    // The step's own vectors of n (its residuals, the combinations it replaces, and its operator's and
    // preconditioner's products) are reused by the next: a fresh one is zeroed pages the kernel maps on
    // first touch, and where that touch is a read, maps again with a copy that flushes every thread's
    // TLB (a 0.4 mm solve's search spent a twentieth of its time faulting them in, and a 0.6 mm plate's
    // as much kernel time as its own). What it takes each step it gives back, so it holds no more.
    let mut spare: Vec<Vec<f64>> = Vec::new();
    let (away_a, away_b): (Vec<Vec<f64>>, Vec<Vec<f64>>) = if away.is_empty() { (Vec::new(), Vec::new()) } else { products(away, &mut spare) };
    let clear = |v: &mut [f64], av: Option<&mut [f64]>, bv: Option<&mut [f64]>| {
        if away.is_empty() {
            return;
        }
        let mut taken = vec![0.0; away.len()];
        for _ in 0..2 {
            for (k, (y, by)) in away.iter().zip(&away_b).enumerate() {
                let c = dot(by, v);
                taken[k] += c;
                if n >= PAR_DOFS {
                    v.par_iter_mut().with_min_len(GRAIN).zip(y.par_iter()).for_each(|(v, y)| *v -= c * y);
                } else {
                    for (v, &y) in v.iter_mut().zip(y) {
                        *v -= c * y;
                    }
                }
            }
        }
        for (prod, ys) in [(av, &away_a), (bv, &away_b)] {
            if let Some(p) = prod {
                for (y, &c) in ys.iter().zip(&taken) {
                    if n >= PAR_DOFS {
                        p.par_iter_mut().with_min_len(GRAIN).zip(y.par_iter()).for_each(|(p, y)| *p -= c * y);
                    } else {
                        for (p, &y) in p.iter_mut().zip(y) {
                            *p -= c * y;
                        }
                    }
                }
            }
        }
    };
    let mut apply_t = |r: &[Vec<f64>], spare: &mut Vec<Vec<f64>>| -> Vec<Vec<f64>> {
        let mut z = t(r, spare);
        z.iter_mut().for_each(|z| clear(z, None, None));
        z
    };
    let mut start: Vec<Vec<f64>> = Vec::with_capacity(block);
    for wv in warm_start.iter().take(block) {
        if wv.len() == n && wv.iter().all(|v| v.is_finite()) && dot(wv, wv) > 0.0 {
            let mut v = wv.clone();
            clear(&mut v, None, None);
            if dot(&v, &v) > 0.0 {
                start.push(v);
            }
        }
    }
    let random: Vec<Vec<f64>> = if start.len() < block {
        let stream = uniform(0x2545_F491_4F6C_DD1D, block * n);
        let r: Vec<Vec<f64>> =
            (start.len()..block).map(|b| stream[b * n..(b + 1) * n].iter().enumerate().map(|(i, v)| v * start_weights.map_or(1.0, |w| w[i])).collect()).collect();
        start.extend(apply_t(&r, &mut spare));
        r
    } else {
        Vec::new()
    };
    let (sa, sb) = products(&start, &mut spare);
    let ritz_all = |s: &[&Vec<f64>], sa: &[&Vec<f64>], sb: &[&Vec<f64>]| -> (Vec<f64>, Vec<Vec<f64>>) {
        let m = s.len();
        let (ga, gb) = gram_pair(s, sa, sb);
        // Scale the Gram matrix to unit diagonal and drop directions below 1e-10 of top eigenvalue for B-orthonormal conditioning.
        let d: Vec<f64> = (0..m).map(|i| 1.0 / gb[i * m + i].max(1e-300).sqrt()).collect();
        let scaled: Vec<f64> = (0..m * m).map(|ij| gb[ij] * d[ij / m] * d[ij % m]).collect();
        let (ev, evec) = dense_sym_eigen(&scaled, m);
        let top = ev.iter().copied().fold(0.0, f64::max);
        let keep: Vec<usize> = (0..m).filter(|&k| ev[k] > 1e-10 * top).collect();
        let r = keep.len();
        let z: Vec<f64> = (0..m * r).map(|ik| d[ik / r] * evec[(ik / r) * m + keep[ik % r]] / ev[keep[ik % r]].sqrt()).collect();
        let az: Vec<f64> = (0..m * r).map(|ik| (0..m).map(|j| ga[(ik / r) * m + j] * z[j * r + ik % r]).sum()).collect();
        let h: Vec<f64> = (0..r * r).map(|kl| (0..m).map(|i| z[i * r + kl / r] * az[i * r + kl % r]).sum()).collect();
        let (vals, y) = dense_sym_eigen(&h, r);
        let coefs = (0..r).map(|c| (0..m).map(|i| (0..r).map(|l| z[i * r + l] * y[l * r + c]).sum()).collect()).collect();
        (vals, coefs)
    };
    let ritz = |s: &[&Vec<f64>], sa: &[&Vec<f64>], sb: &[&Vec<f64>]| -> (Vec<f64>, Vec<Vec<f64>>) {
        let (mut vals, mut coefs) = ritz_all(s, sa, sb);
        let k = block.min(vals.len());
        vals.truncate(k);
        coefs.truncate(k);
        (vals, coefs)
    };
    let take = |spare: &mut Vec<Vec<f64>>| spare_of(spare, n);
    let combine = |cols: &[&Vec<f64>], coef: &[f64], out: &mut [f64]| {
        let active: Vec<(&[f64], f64)> = cols.iter().zip(coef).filter_map(|(c, &w)| (w != 0.0).then_some((c.as_slice(), w))).collect();
        if n >= PAR_DOFS {
            out.par_chunks_mut(GRAIN).enumerate().for_each(|(ci, chunk)| {
                let lo = ci * GRAIN;
                let len = chunk.len();
                chunk.fill(0.0);
                for &(c, w) in &active {
                    let src = &c[lo..lo + len];
                    for (o, &v) in chunk.iter_mut().zip(src) {
                        *o += w * v;
                    }
                }
            });
        } else {
            out.fill(0.0);
            for &(c, w) in &active {
                for (o, &v) in out.iter_mut().zip(c) {
                    *o += w * v;
                }
            }
        }
    };
    let combined = |spare: &mut Vec<Vec<f64>>, cols: &[&Vec<f64>], coef: &[f64]| -> Vec<f64> {
        let mut out = take(spare);
        combine(cols, coef, &mut out);
        out
    };
    let (s0, sa0, sb0): (Vec<&Vec<f64>>, Vec<&Vec<f64>>, Vec<&Vec<f64>>) = (start.iter().collect(), sa.iter().collect(), sb.iter().collect());
    let (mut lam, coefs) = ritz(&s0, &sa0, &sb0);
    let mut x: Vec<Vec<f64>> = coefs.iter().map(|c| combined(&mut spare, &s0, c)).collect();
    let mut ax: Vec<Vec<f64>> = coefs.iter().map(|c| combined(&mut spare, &sa0, c)).collect();
    let mut bx: Vec<Vec<f64>> = coefs.iter().map(|c| combined(&mut spare, &sb0, c)).collect();
    spare.extend([start, sa, sb, random].into_iter().flatten());
    let (mut p, mut ap, mut bp): (Vec<Vec<f64>>, Vec<Vec<f64>>, Vec<Vec<f64>>) = (Vec::new(), Vec::new(), Vec::new());
    let (mut lw, mut law, mut lbw): (Vec<Vec<f64>>, Vec<Vec<f64>>, Vec<Vec<f64>>) = (Vec::new(), Vec::new(), Vec::new());
    let mut it = 0;
    let mut converged = false;
    let (mut checkpoint, mut checkpoint_err) = (0, f64::INFINITY);
    while it < max_iter {
        // The call's time limit: unconverged, and the caller's `halt` makes that a stop.
        if ink_kernel::stop::reached() {
            break;
        }
        it += 1;
        if x.len() < want {
            break;
        }
        let r: Vec<Vec<f64>> = (0..x.len())
            .map(|j| {
                let lj = lam[j];
                let mut r = take(&mut spare);
                if n >= PAR_DOFS {
                    r.par_iter_mut().with_min_len(GRAIN).zip(&ax[j]).zip(&bx[j]).for_each(|((r, a), b)| *r = a - lj * b);
                } else {
                    r.iter_mut().zip(&ax[j]).zip(&bx[j]).for_each(|((r, a), b)| *r = a - lj * b);
                }
                r
            })
            .collect();
        let w = apply_t(&r, &mut spare);
        let err = (0..want).map(|j| error(lam[j], &r[j], &w[j], &ax[j])).fold(0.0_f64, |a, b| if a.is_nan() || b.is_nan() { f64::NAN } else { a.max(b) });
        if err.is_nan() {
            break;
        }
        converged = err <= 1.0;
        if converged {
            break;
        }
        if it - checkpoint >= 50 {
            if !(err <= 0.5 * checkpoint_err) {
                break;
            }
            (checkpoint, checkpoint_err) = (it, err);
        }
        let (aw, bw) = products(&w, &mut spare);
        let s: Vec<&Vec<f64>> = x.iter().chain(&w).chain(&p).collect();
        let sa: Vec<&Vec<f64>> = ax.iter().chain(&aw).chain(&ap).collect();
        let sb: Vec<&Vec<f64>> = bx.iter().chain(&bw).chain(&bp).collect();
        let (vals, coefs) = ritz(&s, &sa, &sb);
        let nx = x.len();
        let step = |c: &[f64]| -> Vec<f64> { c.iter().enumerate().map(|(i, &v)| if i < nx { 0.0 } else { v }).collect() };
        let cleared = |spare: &mut Vec<Vec<f64>>, c: &[f64]| {
            let (mut x, mut ax, mut bx) = (combined(spare, &s, c), combined(spare, &sa, c), combined(spare, &sb, c));
            clear(&mut x, Some(&mut ax), Some(&mut bx));
            (x, ax, bx)
        };
        let (mut x2, mut ax2, mut bx2, mut p2, mut ap2, mut bp2) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for c in &coefs {
            let ((xc, axc, bxc), (pc, apc, bpc)) = (cleared(&mut spare, c), cleared(&mut spare, &step(c)));
            x2.push(xc);
            ax2.push(axc);
            bx2.push(bxc);
            p2.push(pc);
            ap2.push(apc);
            bp2.push(bpc);
        }
        let old = [std::mem::replace(&mut x, x2), std::mem::replace(&mut ax, ax2), std::mem::replace(&mut bx, bx2)];
        let older = [std::mem::replace(&mut p, p2), std::mem::replace(&mut ap, ap2), std::mem::replace(&mut bp, bp2)];
        spare.extend(old.into_iter().chain(older).flatten().chain(r));
        lam = vals;
        let used = if want_extra { [std::mem::replace(&mut lw, w), std::mem::replace(&mut law, aw), std::mem::replace(&mut lbw, bw)] } else { [w, aw, bw] };
        spare.extend(used.into_iter().flatten());
    }
    let mut extra = Vec::new();
    if want_extra && !p.is_empty() {
        let s: Vec<&Vec<f64>> = x.iter().chain(&p).chain(&lw).collect();
        let sa: Vec<&Vec<f64>> = ax.iter().chain(&ap).chain(&law).collect();
        let sb: Vec<&Vec<f64>> = bx.iter().chain(&bp).chain(&lbw).collect();
        let (vals, coefs) = ritz_all(&s, &sa, &sb);
        for (val, c) in vals.into_iter().zip(coefs) {
            if val < 0.0 {
                let mut v = combined(&mut spare, &s, &c);
                clear(&mut v, None, None);
                extra.push((val, v));
            }
        }
    }
    (lam, x, extra, it, converged)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lowest pairs of diag(1..=n) x = nu x, its products written over `spare`'s vectors as given (`fresh`
    /// counting those it had to make) or always over new ones; a poor preconditioner keeps it stepping to `steps`.
    fn run(n: usize, steps: usize, reuse: bool) -> (Vec<f64>, Vec<Vec<f64>>, usize) {
        let fresh = std::cell::Cell::new(0);
        let out = |spare: &mut Vec<Vec<f64>>| {
            if !reuse || spare.is_empty() {
                fresh.set(fresh.get() + 1);
                return vec![f64::NAN; n];
            }
            spare_of(spare, n)
        };
        let mut products = |vs: &[Vec<f64>], spare: &mut Vec<Vec<f64>>| -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
            let a = vs
                .iter()
                .map(|v| {
                    let mut o = out(spare);
                    o.iter_mut().zip(v).enumerate().for_each(|(i, (o, v))| *o = (i + 1) as f64 * v);
                    o
                })
                .collect();
            let b = vs
                .iter()
                .map(|v| {
                    let mut o = out(spare);
                    o.copy_from_slice(v);
                    o
                })
                .collect();
            (a, b)
        };
        let mut t = |rs: &[Vec<f64>], _: &mut Vec<Vec<f64>>| -> Vec<Vec<f64>> { rs.to_vec() };
        let (vals, vecs, _, it, _) = lobpcg_extra(n, &mut products, &mut t, (2, 2), &|_, _, _, _| 2.0, steps, &[], None, &[], false);
        assert_eq!(it, steps);
        (vals, vecs, fresh.get())
    }

    #[test]
    fn a_search_reuses_the_vectors_it_gives_back_to_the_same_answer() {
        let n = 3000;
        let ((vals, vecs, made), (fresh_vals, fresh_vecs, _)) = (run(n, 30, true), run(n, 30, false));
        assert!(vals.iter().zip(&fresh_vals).all(|(a, b)| a.to_bits() == b.to_bits()), "{vals:?} {fresh_vals:?}");
        assert!(vecs.iter().flatten().zip(fresh_vecs.iter().flatten()).all(|(a, b)| a.to_bits() == b.to_bits()));
        assert!(vals.iter().all(|v| v.is_finite()) && vals[0] < vals[1], "{vals:?}");
        // Products are made for the first steps only: ten steps or thirty make as many.
        assert_eq!(run(n, 10, true).2, made, "a search's products after its first steps are all written over spare vectors");
    }
}
