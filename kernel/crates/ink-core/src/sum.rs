//! Sums whose bits do not depend on the thread pool.

use rayon::prelude::*;

/// `a . b` in fixed 8192-value chunks, each summed in index order, then the
/// chunks' totals in index order: the same bits on any number of threads. Two
/// chunks or fewer are not worth a thread.
pub fn dot(a: &[f64], b: &[f64]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    let chunk = |(ac, bc): (&[f64], &[f64])| {
        let mut s = -0.0;
        for (&p, &q) in ac.iter().zip(bc) {
            s += p * q;
        }
        s
    };
    if a.len() <= 16_384 {
        return a.chunks(8192).zip(b.chunks(8192)).map(chunk).sum();
    }
    let parts: Vec<f64> = a.par_chunks(8192).zip(b.par_chunks(8192)).map(chunk).collect();
    parts.iter().sum()
}

#[cfg(test)]
mod tests {
    use rayon::prelude::*;

    /// Both crates' copies this replaced, to the bit: one folded Rayon's
    /// chunks, one walked the slices' chunks.
    #[test]
    fn dot_is_the_serial_chunk_order_on_any_pool() {
        let a: Vec<f64> = (0..40_000)
            .map(|i| match i % 4 {
                0 => 1e16,
                1 => 0.1 * i as f64,
                2 => -1e16,
                _ => -0.3,
            })
            .collect();
        let b: Vec<f64> = (0..40_000).map(|i| 1.0 + 1e-3 * (i % 7) as f64).collect();
        for n in [0, 1, 8191, 8192, 8193, 16_384, 16_385, 24_576, 40_000] {
            let (a, b) = (&a[..n], &b[..n]);
            let want: f64 = a.chunks(8192).zip(b.chunks(8192)).map(|(ac, bc)| ac.iter().zip(bc).fold(-0.0, |s, (p, q)| s + p * q)).sum();
            for threads in [1, 2, 4] {
                let (got, folded) = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap().install(|| {
                    let parts: Vec<f64> = a.par_iter().zip(b).map(|(p, q)| p * q).fold_chunks(8192, || -0.0, |sum, x| sum + x).collect();
                    (super::dot(a, b), parts.iter().sum::<f64>())
                });
                assert_eq!(got.to_bits(), want.to_bits(), "{threads} threads, {n} values");
                assert_eq!(got.to_bits(), folded.to_bits(), "{threads} threads, {n} values");
            }
        }
    }
}
