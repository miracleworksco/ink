// Residual threshold in ULPs above column-scaled rounding (keeps near-cancelling opposing loads).
const SPANNED_ULPS: f64 = 16.0;

fn max_abs(r: &[f64]) -> f64 {
    r.iter().map(|x| x.abs()).fold(0.0, f64::max)
}

fn propose(rows: &[&[f64]], one: bool) -> (Vec<usize>, Vec<Vec<f64>>) {
    let n = rows.first().map_or(0, |r| r.len());
    let most: Vec<f64> = (0..n).map(|j| rows.iter().map(|r| r[j].abs()).fold(0.0, f64::max)).collect();
    let mut left: Vec<Vec<f64>> = rows.iter().map(|r| (0..n).filter(|&j| most[j] > 0.0).map(|j| r[j] / most[j]).chain(one.then_some(1.0)).collect()).collect();
    let mut along: Vec<Vec<f64>> = vec![Vec::new(); rows.len()];
    let mut picked: Vec<usize> = Vec::new();
    // Scaled L2 norm avoids underflow when squaring subnormal rows.
    let size = |r: &[f64]| {
        let m = max_abs(r);
        if m == 0.0 { 0.0 } else { m * r.iter().map(|x| (x / m) * (x / m)).sum::<f64>().sqrt() }
    };
    let own: Vec<f64> = left.iter().map(|r| size(r)).collect();
    while picked.len() < left.first().map_or(0, |r| r.len()) {
        let (k, far) = left
            .iter()
            .map(|r| size(r))
            .zip(&own)
            .enumerate()
            .filter(|(i, (far, own))| !picked.contains(i) && far.is_finite() && *far > SPANNED_ULPS * f64::EPSILON * **own)
            .fold((0, 0.0), |b, (i, (far, _))| if far > b.1 { (i, far) } else { b });
        if far == 0.0 {
            break;
        }
        let q: Vec<f64> = left[k].iter().map(|x| x / far).collect();
        for (i, (r, a)) in left.iter_mut().zip(&mut along).enumerate() {
            if i == k {
                r.fill(0.0);
                a.push(far);
                continue;
            }
            let r_max = max_abs(r);
            let part = if r_max == 0.0 { 0.0 } else { r_max * r.iter().zip(&q).map(|(x, y)| (x / r_max) * y).sum::<f64>() };
            r.iter_mut().zip(&q).for_each(|(x, y)| *x -= part * y);
            a.push(part);
        }
        picked.push(k);
    }
    if picked.is_empty() {
        return (vec![0], vec![vec![1.0]; rows.len()]);
    }
    let weights = along
        .iter()
        .map(|a| {
            let mut w = vec![0.0; picked.len()];
            for j in (0..picked.len()).rev() {
                let above: f64 = (j + 1..picked.len()).map(|i| w[i] * along[picked[i]][j]).sum();
                w[j] = (a[j] - above) / along[picked[j]][j];
            }
            w
        })
        .collect();
    (picked, weights)
}

pub(super) struct Basis {
    pub picked: Vec<usize>,
    pub weights: Vec<Vec<f64>>,
    /// Independent errors in original load units, to pay for with unit-load solves.
    pub residuals: Vec<Vec<(usize, f64)>>,
}

/// Certify the proposed weights componentwise. A small residual relative to
/// the applied forces can be the entire net force. Where no load band can
/// account for it, solve that moment directly.
pub(super) fn basis(rows: &[&[f64]], one: bool, can_bound: impl Fn(usize) -> bool) -> Basis {
    use ink_core::interval::{I, add_o, mag, mul_o, sub_o};
    let (mut picked, mut weights) = propose(rows, one);
    let count = picked.len();
    let mut residuals = vec![Vec::new(); rows.len()];
    for (i, w) in weights.iter_mut().enumerate() {
        let own = picked.iter().position(|&p| rows[p] == rows[i]);
        if own.is_none() {
            let reconstruct = |value: &dyn Fn(usize) -> f64| {
                picked[..count].iter().zip(w.iter()).fold(I::point(0.0), |sum, (&p, &weight)| add_o(sum, mul_o(I::point(weight), I::point(value(p)))))
            };
            if !one || reconstruct(&|_| 1.0) == I::point(1.0) {
                let differences: Vec<_> = rows[i]
                    .iter()
                    .enumerate()
                    .filter_map(|(j, &v)| {
                        let error = mag(sub_o(I::point(v), reconstruct(&|p| rows[p][j])));
                        (error != 0.0).then_some((j, error))
                    })
                    .collect();
                if differences.is_empty() || (!one && can_bound(i) && differences.iter().all(|(_, d)| d.is_finite())) {
                    residuals[i] = differences;
                    continue;
                }
            }
        }
        let k = own.unwrap_or_else(|| {
            picked.push(i);
            picked.len() - 1
        });
        w.clear();
        w.resize(k + 1, 0.0);
        w[k] = 1.0;
    }
    for w in &mut weights {
        w.resize(picked.len(), 0.0);
    }
    Basis { picked, weights, residuals }
}

pub(super) fn spanning(rows: &[&[f64]], one: bool) -> (Vec<usize>, Vec<Vec<f64>>) {
    let b = basis(rows, one, |_| false);
    (b.picked, b.weights)
}

#[cfg(test)]
mod tests {
    use super::spanning;

    fn check(rows: &[Vec<f64>], one: bool, want: usize) {
        let refs: Vec<&[f64]> = rows.iter().map(|r| r.as_slice()).collect();
        let (directions, _) = super::propose(&refs, one);
        assert_eq!(directions.len(), want, "{directions:?}");
        let (picked, weights) = spanning(&refs, one);
        for (r, w) in rows.iter().zip(&weights) {
            for j in 0..r.len() {
                let sum: f64 = picked.iter().zip(w).map(|(&p, w)| w * rows[p][j]).sum();
                assert_eq!(sum, r[j], "row {r:?} column {j}");
            }
            if one {
                assert_eq!(w.iter().sum::<f64>(), 1.0, "{w:?}");
            }
        }
    }

    #[test]
    fn every_row_is_a_sum_of_the_rows_picked() {
        let hoist = [vec![0.0, -10.0, 0.0, 50.0], vec![0.0, -12.0, 0.0, 60.0], vec![0.0, 8.0, 0.0, -40.0]];
        check(&hoist, false, 1);
        check(&hoist, true, 2);
        let turn: Vec<Vec<f64>> = (0..33).map(|i| (i as f64 * 0.2).sin_cos()).map(|(s, c)| vec![3.0 * c, 0.0, 3.0 * s, 4000.0 * s, 1e-3 * c]).collect();
        check(&turn, false, 2);
        check(&turn, true, 3);
        check(&[vec![0.0; 3], vec![0.0; 3]], false, 1);
        let mut tilted = turn;
        tilted[7][1] = 1e-5;
        check(&tilted, false, 3);
    }

    #[test]
    fn opposing_loads_a_newton_apart_are_kept() {
        let c = 2f64.powi(40);
        let rows = [vec![c - 1.0, c], vec![2.0 * c - 1.0, 2.0 * c - 1.0]];
        let refs: Vec<&[f64]> = rows.iter().map(|r| r.as_slice()).collect();
        let (picked, weights) = spanning(&refs, false);
        assert_eq!(picked.len(), 2, "{picked:?}");
        for (r, w) in rows.iter().zip(&weights) {
            let sum = |j: usize| picked.iter().zip(w).map(|(&p, w)| w * rows[p][j]).sum::<f64>();
            assert!(((sum(0) - sum(1)) - (r[0] - r[1])).abs() < 1e-3, "row {r:?}: net {}", sum(0) - sum(1));
        }
    }

    #[test]
    fn a_row_far_smaller_than_its_columns_is_kept() {
        let rows = [vec![1e200, 1e200], vec![1.0, 0.0]];
        let refs: Vec<&[f64]> = rows.iter().map(|r| r.as_slice()).collect();
        let (picked, weights) = spanning(&refs, false);
        assert_eq!(picked.len(), 2, "{picked:?}");
        let sum = |j: usize| picked.iter().zip(&weights[1]).map(|(&p, w)| w * rows[p][j]).sum::<f64>();
        assert!((sum(0) - 1.0).abs() < 1e-9 && sum(1).abs() < 1e-9, "{:?}", weights[1]);
        let big = 2.0f64.powi(500);
        let tiny = 2.0f64.powi(-574);
        let sub_rows = [vec![big; 8], (0..8).map(|i| if i % 2 == 0 { tiny } else { -tiny }).collect()];
        let sub_refs: Vec<&[f64]> = sub_rows.iter().map(|r| r.as_slice()).collect();
        let (sub_picked, sub_weights) = spanning(&sub_refs, false);
        assert_eq!(sub_picked.len(), 2, "{sub_picked:?}");
        assert!(sub_weights.iter().flatten().all(|w| w.is_finite()), "{sub_weights:?}");
    }

    #[test]
    fn affine_basis_keeps_a_unit_difference_in_large_opposing_loads() {
        let f = 2f64.powi(50);
        let (picked, _) = spanning(&[&[f, f], &[f, f - 1.0]], true);
        assert_eq!(picked.len(), 2);
    }
}
