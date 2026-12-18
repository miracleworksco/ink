use rayon::prelude::*;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// The larger of two bounds, NaN read as unbounded (`f64::max` would drop it).
#[inline]
pub(crate) fn max_nonfinite(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() { f64::INFINITY } else { a.max(b) }
}

pub(crate) const PAR_DOFS: usize = 32_768;

/// `f(y, x)` down two vectors, in parallel from `PAR_DOFS` values.
pub(crate) fn each_pair(y: &mut [f64], x: &[f64], f: impl Fn(&mut f64, f64) + Sync + Send) {
    if y.len() >= PAR_DOFS {
        y.par_iter_mut().with_min_len(crate::GRAIN).zip(x).for_each(|(y, &x)| f(y, x));
    } else {
        y.iter_mut().zip(x).for_each(|(y, &x)| f(y, x));
    }
}

/// Fixed 8192-value chunks summed in index order: the bits are independent of the Rayon pool size.
#[cfg(test)]
pub fn ordered_sum(values: impl IndexedParallelIterator<Item = f64>) -> f64 {
    let parts: Vec<f64> = values.fold_chunks(8192, || -0.0, |sum, x| sum + x).collect();
    parts.iter().sum()
}

pub fn dot(a: &[f64], b: &[f64]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    if a.len() <= 16_384 {
        return a
            .chunks(8192)
            .zip(b.chunks(8192))
            .map(|(ac, bc)| {
                let mut s = -0.0;
                for (&p, &q) in ac.iter().zip(bc) {
                    s += p * q;
                }
                s
            })
            .sum();
    }
    let parts: Vec<f64> = a
        .par_chunks(8192)
        .zip(b.par_chunks(8192))
        .map(|(ac, bc)| {
            let mut s = -0.0;
            for (&p, &q) in ac.iter().zip(bc) {
                s += p * q;
            }
            s
        })
        .collect();
    parts.iter().sum()
}

/// How many vectors `dots` takes at once.
pub(crate) const DOTS: usize = 8;

/// `dot(g, x)` for each of up to `DOTS` vectors `gs`, in one pass down `x`: each to the bit.
pub(crate) fn dots(gs: &[&[f64]], x: &[f64]) -> Vec<f64> {
    debug_assert!(gs.len() <= DOTS && gs.iter().all(|g| g.len() == x.len()));
    let chunk = |(ci, xc): (usize, &[f64])| {
        let mut sums = [-0.0; DOTS];
        for (s, g) in sums.iter_mut().zip(gs) {
            for (&p, &q) in g[ci * 8192..].iter().zip(xc) {
                *s += p * q;
            }
        }
        sums
    };
    let parts: Vec<[f64; DOTS]> = if x.len() <= 16_384 { x.chunks(8192).enumerate().map(chunk).collect() } else { x.par_chunks(8192).enumerate().map(chunk).collect() };
    (0..gs.len()).map(|k| parts.iter().map(|p| p[k]).sum()).collect()
}

/// `dot(g, x)` for a `g` that is zero but at the indices `at` (ascending): the products that are
/// not zero, summed chunk by chunk as `dot` sums them. The same value; where `dot` gives a zero,
/// a zero of either sign.
pub(crate) fn dot_at(g: &[f64], x: &[f64], at: &[u32]) -> f64 {
    let (mut sum, mut part, mut chunk) = (-0.0, -0.0, usize::MAX);
    for &i in at {
        let i = i as usize;
        if i / 8192 != chunk {
            sum += part;
            (part, chunk) = (-0.0, i / 8192);
        }
        part += g[i] * x[i];
    }
    sum + part
}

/// `a -= alpha * b` and returns `dot(a, a)` in one 8192-chunked pass (bit-identical to `dot`).
pub(crate) fn sub_scaled_norm2(a: &mut [f64], alpha: f64, b: &[f64]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    if a.len() <= 16_384 {
        return a
            .chunks_mut(8192)
            .zip(b.chunks(8192))
            .map(|(ac, bc)| {
                let mut s = -0.0;
                for (r, &ap) in ac.iter_mut().zip(bc) {
                    *r -= alpha * ap;
                    let v = *r;
                    s += v * v;
                }
                s
            })
            .sum();
    }
    let parts: Vec<f64> = a
        .par_chunks_mut(8192)
        .zip(b.par_chunks(8192))
        .map(|(ac, bc)| {
            let mut s = -0.0;
            for (r, &ap) in ac.iter_mut().zip(bc) {
                *r -= alpha * ap;
                let v = *r;
                s += v * v;
            }
            s
        })
        .collect();
    parts.iter().sum()
}

/// Fused `x += alpha * p`, `r -= alpha * ap`, returning `dot(r, r)` in one 8192-chunked pass.
pub(crate) fn pcg_step_norm2(x: &mut [f64], p: &[f64], r: &mut [f64], ap: &[f64], alpha: f64) -> f64 {
    debug_assert_eq!(x.len(), p.len());
    debug_assert_eq!(x.len(), r.len());
    debug_assert_eq!(x.len(), ap.len());
    if x.len() <= 16_384 {
        return x
            .chunks_mut(8192)
            .zip(p.chunks(8192))
            .zip(r.chunks_mut(8192))
            .zip(ap.chunks(8192))
            .map(|(((xc, pc), rc), apc)| {
                let mut s = -0.0;
                for (((xv, &pv), rv), &apv) in xc.iter_mut().zip(pc).zip(rc.iter_mut()).zip(apc) {
                    *xv += alpha * pv;
                    *rv -= alpha * apv;
                    let v = *rv;
                    s += v * v;
                }
                s
            })
            .sum();
    }
    let parts: Vec<f64> = x
        .par_chunks_mut(8192)
        .zip(p.par_chunks(8192))
        .zip(r.par_chunks_mut(8192))
        .zip(ap.par_chunks(8192))
        .map(|(((xc, pc), rc), apc)| {
            let mut s = -0.0;
            for (((xv, &pv), rv), &apv) in xc.iter_mut().zip(pc).zip(rc.iter_mut()).zip(apc) {
                *xv += alpha * pv;
                *rv -= alpha * apv;
                let v = *rv;
                s += v * v;
            }
            s
        })
        .collect();
    parts.iter().sum()
}

/// Symmetric Gram matrices `(G_a, G_b)` where `G_a[i,j] = 0.5*(dot(s[i], sa[j]) + dot(s[j], sa[i]))`,
/// computed in a single 8192-chunked pass (bit-identical to individual `dot` calls).
pub(crate) fn gram_pair(s: &[&Vec<f64>], sa: &[&Vec<f64>], sb: &[&Vec<f64>]) -> (Vec<f64>, Vec<f64>) {
    let m = s.len();
    let n = s.first().map_or(0, |v| v.len());
    let nchunks = n.div_ceil(8192);
    let pairs = m * m;
    let chunk_sums = |ci: usize| -> (Vec<f64>, Vec<f64>) {
        let lo = ci * 8192;
        let hi = (lo + 8192).min(n);
        let mut ca = vec![-0.0; pairs];
        let mut cb = vec![-0.0; pairs];
        for i in 0..m {
            let si = &s[i][lo..hi];
            for j in 0..m {
                let saj = &sa[j][lo..hi];
                let sbj = &sb[j][lo..hi];
                let mut da = -0.0;
                let mut db = -0.0;
                for k in 0..(hi - lo) {
                    let v = si[k];
                    da += v * saj[k];
                    db += v * sbj[k];
                }
                ca[i * m + j] = da;
                cb[i * m + j] = db;
            }
        }
        (ca, cb)
    };
    let all: Vec<(Vec<f64>, Vec<f64>)> = if n <= 16_384 { (0..nchunks).map(chunk_sums).collect() } else { (0..nchunks).into_par_iter().map(chunk_sums).collect() };
    let mut raw_a = vec![0.0; pairs];
    let mut raw_b = vec![0.0; pairs];
    for (ca, cb) in &all {
        for idx in 0..pairs {
            raw_a[idx] += ca[idx];
            raw_b[idx] += cb[idx];
        }
    }
    let mut ga = vec![0.0; pairs];
    let mut gb = vec![0.0; pairs];
    for i in 0..m {
        for j in i..m {
            let va = 0.5 * (raw_a[i * m + j] + raw_a[j * m + i]);
            let vb = 0.5 * (raw_b[i * m + j] + raw_b[j * m + i]);
            ga[i * m + j] = va;
            ga[j * m + i] = va;
            gb[i * m + j] = vb;
            gb[j * m + i] = vb;
        }
    }
    (ga, gb)
}

/// Error-free transformation: `s + e == a + b` over the reals whenever `s` is finite.
#[inline]
pub(crate) fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let (s, e) = knuth_two_sum(a, b);
    if s.is_finite() && !e.is_finite() && a.is_finite() && b.is_finite() {
        // `s - a` overflowed: that needs both operands at or above 2^970 in magnitude, so
        // quartering them is exact and rounds their sum the same way.
        let (_, e4) = knuth_two_sum(a * 0.25, b * 0.25);
        return (s, e4 * 4.0);
    }
    (s, e)
}

#[inline]
fn knuth_two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let b_virt = s - a;
    let a_virt = s - b_virt;
    let b_round = b - b_virt;
    let a_round = a - a_virt;
    (s, a_round + b_round)
}

/// Adds `b` to a nonoverlapping floating-point expansion `e` (Shewchuk's Grow-Expansion).
/// Returns `false` if `b` is non-finite or any intermediate sum overflows.
pub(crate) fn grow_expansion(e: &mut Vec<f64>, mut b: f64) -> bool {
    if !b.is_finite() {
        return false;
    }
    if b == 0.0 {
        return true;
    }
    let mut write = 0;
    for read in 0..e.len() {
        let (q, h) = two_sum(b, e[read]);
        if !q.is_finite() {
            return false;
        }
        if h != 0.0 {
            e[write] = h;
            write += 1;
        }
        b = q;
    }
    e.truncate(write);
    if b != 0.0 {
        e.push(b);
    }
    true
}

/// Compresses a nonoverlapping expansion `e` while preserving its exact real sum, returning the
/// leading component (within 1 ULP of the exact sum, and `0.0` iff the exact sum is `0.0`),
/// or `None` if an intermediate sum overflows.
pub(crate) fn expansion_sum(e: &mut Vec<f64>) -> Option<f64> {
    if e.is_empty() {
        return Some(0.0);
    }
    let mut q = *e.last().unwrap();
    let mut bottom = e.len() - 1;
    for i in (0..e.len() - 1).rev() {
        let (hi, lo) = two_sum(q, e[i]);
        if !hi.is_finite() {
            return None;
        }
        if lo != 0.0 {
            e[bottom] = hi;
            bottom -= 1;
            q = lo;
        } else {
            q = hi;
        }
    }
    e[bottom] = q;
    let mut top = 0;
    for i in (bottom + 1)..e.len() {
        let (hi, lo) = two_sum(e[i], q);
        if !hi.is_finite() {
            return None;
        }
        if lo != 0.0 {
            e[top] = lo;
            top += 1;
        }
        q = hi;
    }
    e.truncate(top);
    if q != 0.0 {
        e.push(q);
    }
    Some(e.last().copied().unwrap_or(0.0))
}

/// Picks the worse `(abs, net)` RHS conditioning pair (larger `abs / net`, with non-finite
/// values worst, followed by `abs > 0, net == 0`).
pub(crate) fn worse_rhs_pair(cur: (f64, f64), cand: (f64, f64)) -> (f64, f64) {
    let (a, n) = cand;
    if a == 0.0 && n.is_finite() {
        return cur;
    }
    if !a.is_finite() || !n.is_finite() {
        return (f64::INFINITY, 0.0);
    }
    let (ca, cn) = cur;
    if !ca.is_finite() || !cn.is_finite() {
        return cur;
    }
    if ca == 0.0 {
        return (a, n);
    }
    let worse = if n == 0.0 {
        cn > 0.0 || a > ca
    } else if cn == 0.0 {
        false
    } else {
        a / n > ca / cn
    };
    if worse { (a, n) } else { cur }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_expansion_recovers_swamped_terms_and_exact_zeros() {
        let h = (1u64 << 60) as f64;
        let mut e = Vec::new();
        assert!(grow_expansion(&mut e, h));
        assert!(grow_expansion(&mut e, 1.0));
        assert!(grow_expansion(&mut e, -h));
        assert_eq!(expansion_sum(&mut e), Some(1.0));
        assert_eq!((h + 1.0) - h, 0.0);

        let mut z = Vec::new();
        assert!(grow_expansion(&mut z, h));
        assert!(grow_expansion(&mut z, -h));
        assert_eq!(expansion_sum(&mut z), Some(0.0));

        let mut z4 = Vec::new();
        for v in [h, 1.0, -h, -1.0] {
            assert!(grow_expansion(&mut z4, v));
        }
        assert_eq!(expansion_sum(&mut z4), Some(0.0));

        let mut noisy = Vec::new();
        for v in [1e14, 1.0, -1e14] {
            assert!(grow_expansion(&mut noisy, v));
        }
        assert_eq!(expansion_sum(&mut noisy), Some(1.0));

        let big = (1u64 << 53) as f64;
        let tiny = 2.0_f64.powi(-100);
        let mut deep = Vec::new();
        for v in [big, -(big - 1.0), -1.0, tiny] {
            assert!(grow_expansion(&mut deep, v));
        }
        assert_eq!(expansion_sum(&mut deep), Some(tiny));

        let mut ov = Vec::new();
        assert!(grow_expansion(&mut ov, 1e308));
        assert!(!grow_expansion(&mut ov, 1e308));
    }

    #[test]
    fn two_sum_near_the_overflow_threshold_stays_exact() {
        let (a, b) = (-3.0 * 2f64.powi(970), f64::MAX);
        assert!(!knuth_two_sum(a, b).1.is_finite(), "the plain transformation overflows here");
        let (s, e) = two_sum(a, b);
        assert!(s.is_finite() && e.is_finite(), "({s}, {e})");
        // Quartered, every term is exact: a/4 + b/4 - s/4 - e/4 must sum to exactly zero.
        let mut check = Vec::new();
        for v in [a * 0.25, b * 0.25, -s * 0.25, -e * 0.25] {
            assert!(grow_expansion(&mut check, v));
        }
        assert_eq!(expansion_sum(&mut check), Some(0.0));
        let mut ex = Vec::new();
        assert!(grow_expansion(&mut ex, b) && grow_expansion(&mut ex, a));
        assert!(ex.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn sums_match_the_serial_chunk_order_across_pools() {
        let values: Vec<f64> = (0..16_387)
            .map(|i| match i % 4 {
                0 => 1e16,
                1 => 0.1 * i as f64,
                2 => -1e16,
                _ => -0.3,
            })
            .collect();
        for v in [&values[..], &values[..8192], &[-0.0][..], &[][..]] {
            let want: f64 = v.chunks(8192).map(|c| c.iter().sum::<f64>()).sum();
            for threads in [1, 2, 4] {
                let got = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| ordered_sum(v.par_iter().copied()));
                assert_eq!(got.to_bits(), want.to_bits(), "{threads} threads, {} values", v.len());
            }
        }
    }
}

/// FxHash (rustc's): a fast hash for maps keyed by small integers and
/// cell coordinates, only ever looked up, never iterated in order.
#[derive(Default)]
pub(crate) struct FxHasher(u64);

impl Hasher for FxHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        let (chunks, rem) = bytes.as_chunks::<8>();
        for &c in chunks {
            let v = u64::from_ne_bytes(c);
            h = (h.rotate_left(5) ^ v).wrapping_mul(0x517cc1b727220a95);
        }
        for &b in rem {
            h = (h.rotate_left(5) ^ u64::from(b)).wrapping_mul(0x517cc1b727220a95);
        }
        self.0 = h;
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn write_i64(&mut self, i: i64) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x517cc1b727220a95);
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(i)).wrapping_mul(0x517cc1b727220a95);
    }
}

pub(crate) type FxHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
