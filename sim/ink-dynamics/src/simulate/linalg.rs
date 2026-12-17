pub(crate) struct Lu {
    factors: Vec<Vec<f64>>,
    perm: Vec<usize>,
    rows: Vec<f64>,
    cols: Vec<f64>,
}

impl Lu {
    pub(crate) fn of(mut a: Vec<Vec<f64>>) -> Option<Lu> {
        let n = a.len();
        let mut perm: Vec<usize> = (0..n).collect();
        let rows: Vec<_> = a.iter().map(|row| row.iter().map(|x| x.abs()).fold(0.0, f64::max)).collect();
        if rows.iter().any(|s| !s.is_finite() || *s == 0.0) {
            return None;
        }
        for (row, s) in a.iter_mut().zip(&rows) {
            row.iter_mut().for_each(|v| *v /= s);
        }
        let cols: Vec<_> = (0..n).map(|j| a.iter().map(|row| row[j].abs()).fold(0.0, f64::max)).collect();
        if cols.contains(&0.0) {
            return None;
        }
        for row in &mut a {
            row.iter_mut().zip(&cols).for_each(|(v, s)| *v /= s);
        }
        for c in 0..n {
            let p = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
            if !(a[p][c].abs() > 1e-14) {
                return None;
            }
            a.swap(c, p);
            perm.swap(c, p);
            for i in c + 1..n {
                let f = a[i][c] / a[c][c];
                a[i][c] = f;
                for k in c + 1..n {
                    a[i][k] -= f * a[c][k];
                }
            }
        }
        Some(Lu { factors: a, perm, rows, cols })
    }

    pub(crate) fn solve(&self, b: &[f64]) -> Vec<f64> {
        let a = &self.factors;
        let n = b.len();
        let mut y: Vec<f64> = self.perm.iter().map(|&p| b[p] / self.rows[p]).collect();
        for i in 0..n {
            y[i] -= (0..i).map(|k| a[i][k] * y[k]).sum::<f64>();
        }
        for i in (0..n).rev() {
            y[i] = (y[i] - (i + 1..n).map(|k| a[i][k] * y[k]).sum::<f64>()) / a[i][i];
        }
        y.iter_mut().zip(&self.cols).for_each(|(v, s)| *v /= s);
        y
    }
}

pub(super) fn solve(m: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    let scale: Vec<_> = (0..n).map(|i| m[i][i].sqrt()).collect();
    if scale.iter().any(|s| !s.is_finite() || *s == 0.0) {
        return None;
    }
    let l = cholesky(n, |i, j| m[i][j] / scale[i] / scale[j], 1e-12)?;
    let mut x = solve_upper(&l, &solve_lower(&l, |i| b[i] / scale[i]));
    x.iter_mut().zip(scale).for_each(|(v, s)| *v /= s);
    Some(x)
}

pub(super) fn cholesky(n: usize, entry: impl Fn(usize, usize) -> f64, min_pivot: f64) -> Option<Vec<Vec<f64>>> {
    let mut l = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..=i {
            let s = entry(i, j) - (0..j).map(|k| l[i][k] * l[j][k]).sum::<f64>();
            if i == j {
                if !(s > min_pivot) {
                    return None;
                }
                l[i][i] = s.sqrt();
            } else {
                l[i][j] = s / l[j][j];
            }
        }
    }
    Some(l)
}

fn solve_lower(l: &[Vec<f64>], rhs: impl Fn(usize) -> f64) -> Vec<f64> {
    let n = l.len();
    let mut y = vec![0.0; n];
    for i in 0..n {
        y[i] = (rhs(i) - (0..i).map(|k| l[i][k] * y[k]).sum::<f64>()) / l[i][i];
    }
    y
}

fn solve_upper(l: &[Vec<f64>], b: &[f64]) -> Vec<f64> {
    let n = l.len();
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        x[i] = (b[i] - (i + 1..n).map(|k| l[k][i] * x[k]).sum::<f64>()) / l[i][i];
    }
    x
}

pub(super) fn modes_of(m: &[Vec<f64>], k: &[Vec<f64>]) -> Option<(Vec<f64>, Vec<Vec<f64>>)> {
    let nw = m.len();
    let l = cholesky(nw, |i, j| m[i][j], 0.0)?;
    let cols: Vec<Vec<f64>> = (0..nw)
        .map(|j| {
            let e: Vec<f64> = (0..nw).map(|i| f64::from(u8::from(i == j))).collect();
            let u = solve_upper(&l, &e);
            let ku: Vec<f64> = (0..nw).map(|i| (0..nw).map(|q| k[i][q] * u[q]).sum()).collect();
            solve_lower(&l, |i| ku[i])
        })
        .collect();
    let a: Vec<Vec<f64>> = (0..nw).map(|i| (0..nw).map(|j| 0.5 * (cols[j][i] + cols[i][j])).collect()).collect();
    let (lam, vecs) = crate::model::eigen(&a);
    let shapes = (0..nw).map(|q| solve_upper(&l, &(0..nw).map(|r| vecs[r][q]).collect::<Vec<_>>())).collect();
    Some((lam, shapes))
}

pub(super) fn radius(j: &[Vec<f64>]) -> f64 {
    let n = j.len();
    let mut x: Vec<f64> = (0..n).map(|i| 1.0 + 0.1 * i as f64).collect();
    let mut log = 0.0;
    for k in 0..60 {
        let y: Vec<f64> = (0..n).map(|i| (0..n).map(|l| j[i][l] * x[l]).sum()).collect();
        let (a, b) = (x.iter().map(|v| v * v).sum::<f64>().sqrt(), y.iter().map(|v| v * v).sum::<f64>().sqrt());
        if !(b > 0.0 && a > 0.0) {
            return 0.0;
        }
        if k >= 20 {
            log += (b / a).ln();
        }
        x = y.iter().map(|v| v / b).collect();
    }
    (log / 40.0).exp()
}

/// e^X, phi1(X) = (e^X - 1) / X, phi2(X) = (e^X - 1 - X) / X^2, phi3(X) = (e^X - 1 - X - X^2 / 2) / X^3 and so on to
/// phi5 (phi_k the sum of X^j / (j + k)!): by their series on X halved until small, squared back (phi1(2z) = phi1(z)
/// (e^z + 1) / 2, phi2(2z) = (phi1(z)^2 + 2 phi2(z)) / 4, and phi_k(2z) = (e^z phi_k(z) + the sum over j = 1..k of
/// phi_j(z) / (k - j)!) / 2^k).
pub(super) fn exp_phi(x: &[Vec<f64>]) -> [Vec<Vec<f64>>; 6] {
    let n = x.len();
    let norm = (0..n).map(|j| (0..n).map(|i| x[i][j].abs()).sum::<f64>()).fold(0.0, f64::max);
    if !norm.is_finite() {
        return std::array::from_fn(|_| vec![vec![f64::NAN; n]; n]);
    }
    let s = if norm > 0.5 { (2.0 * norm).log2().ceil() as i32 } else { 0 };
    let y: Vec<Vec<f64>> = x.iter().map(|r| r.iter().map(|v| v / 2f64.powi(s)).collect()).collect();
    let mul = |a: &[Vec<f64>], b: &[Vec<f64>]| -> Vec<Vec<f64>> { (0..n).map(|i| (0..n).map(|j| (0..n).map(|k| a[i][k] * b[k][j]).sum()).collect()).collect() };
    let series = |k: usize| {
        let mut acc: Vec<Vec<f64>> = (0..n).map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect()).collect();
        for d in (k..k + 16).rev() {
            acc = mul(&y, &acc);
            for (i, row) in acc.iter_mut().enumerate() {
                row.iter_mut().for_each(|v| *v /= d as f64);
                row[i] += 1.0;
            }
        }
        acc
    };
    let scaled = |m: Vec<Vec<f64>>, by: f64| -> Vec<Vec<f64>> { m.into_iter().map(|r| r.into_iter().map(|v| by * v).collect()).collect() };
    let (mut e, mut phi, mut phi2, mut phi3) = (series(1), series(2), scaled(series(3), 0.5), scaled(series(4), 1.0 / 6.0));
    let (mut phi4, mut phi5) = (scaled(series(5), 1.0 / 24.0), scaled(series(6), 1.0 / 120.0));
    let each = |f: &dyn Fn(usize, usize) -> f64| -> Vec<Vec<f64>> { (0..n).map(|i| (0..n).map(|j| f(i, j)).collect()).collect() };
    for _ in 0..s {
        let turned = mul(&e, &phi5);
        phi5 = each(&|i, j| (turned[i][j] + phi[i][j] / 24.0 + phi2[i][j] / 6.0 + 0.5 * phi3[i][j] + phi4[i][j] + phi5[i][j]) / 32.0);
        let turned = mul(&e, &phi4);
        phi4 = each(&|i, j| (turned[i][j] + phi[i][j] / 6.0 + 0.5 * phi2[i][j] + phi3[i][j] + phi4[i][j]) / 16.0);
        let turned = mul(&e, &phi3);
        phi3 = (0..n).map(|i| (0..n).map(|j| 0.125 * (turned[i][j] + 0.5 * phi[i][j] + phi2[i][j] + phi3[i][j])).collect()).collect();
        let square = mul(&phi, &phi);
        phi2 = (0..n).map(|i| (0..n).map(|j| 0.25 * square[i][j] + 0.5 * phi2[i][j]).collect()).collect();
        let mut plus = e.clone();
        (0..n).for_each(|i| plus[i][i] += 1.0);
        phi = scaled(mul(&phi, &plus), 0.5);
        e = mul(&e, &e);
    }
    [e, phi, phi2, phi3, phi4, phi5]
}

#[cfg(test)]
mod tests {
    use super::exp_phi;

    #[test]
    fn the_exponential_and_its_phi_functions_are_their_closed_forms() {
        // A rotation by w: e^X is the rotation, phi1 and phi2 follow from it by X^-1 = -X / w^2.
        for w in [0.01f64, 0.3, 2.0, 40.0] {
            let [e, phi, phi2, phi3, ..] = exp_phi(&[vec![0.0, w], vec![-w, 0.0]]);
            let (c, s) = (w.cos(), w.sin());
            // phi3 = (phi2 - 1 / 2) X^-1: its even part (w - s) / w^3, its odd (w^2 / 2 - 1 + c) / w^3, by their series
            // (the sum of X^k / (k + 3)!) where those cancel.
            let series = |from: i32| (0..12).map(|k| (-w * w).powi(k) * w.powi(from) / (1..=2 * k + 3 + from).map(f64::from).product::<f64>()).sum::<f64>();
            let (even, odd) = if w < 1.0 { (series(0), series(1)) } else { ((w - s) / w.powi(3), (0.5 * w * w - 1.0 + c) / w.powi(3)) };
            let want = [
                [[c, s], [-s, c]],
                [[s / w, (1.0 - c) / w], [-(1.0 - c) / w, s / w]],
                [[(1.0 - c) / (w * w), (w - s) / (w * w)], [-(w - s) / (w * w), (1.0 - c) / (w * w)]],
                [[even, odd], [-odd, even]],
            ];
            for (got, want) in [e, phi, phi2, phi3].iter().zip(want) {
                for i in 0..2 {
                    for j in 0..2 {
                        assert!((got[i][j] - want[i][j]).abs() < 1e-12, "w = {w}: {got:?} against {want:?}");
                    }
                }
            }
        }
        // A place and its speed: a forcing g over a step moves the place h^2 g / 2, and one growing to g, h^2 g / 6.
        // One bent as x^2 times g (2 phi3 of it), h^2 g / 12, its speed h g / 3.
        let [_, phi, phi2, phi3, phi4, phi5] = exp_phi(&[vec![0.0, 1.0], vec![0.0, 0.0]]);
        assert_eq!((phi[0][1], phi2[0][1], phi[1][1], phi2[1][1]), (0.5, 1.0 / 6.0, 1.0, 0.5));
        assert!((2.0 * phi3[0][1] - 1.0 / 12.0).abs() < 1e-16 && (2.0 * phi3[1][1] - 1.0 / 3.0).abs() < 1e-16, "{phi3:?}");
        // One as x^3 times g (6 phi4 of it) moves the place h^2 g / 20 and the speed h g / 4; as x^4 (24 phi5), by 30 and 5.
        assert!((6.0 * phi4[0][1] - 0.05).abs() < 1e-16 && (6.0 * phi4[1][1] - 0.25).abs() < 1e-16, "{phi4:?}");
        assert!((24.0 * phi5[0][1] - 1.0 / 30.0).abs() < 1e-16 && (24.0 * phi5[1][1] - 0.2).abs() < 1e-16, "{phi5:?}");
        // Each by its closed form on a number, small (the series alone) and large (squared back five and ten times).
        for x in [0.3f64, -7.0, 300.0] {
            let got = exp_phi(&[vec![x]]);
            let mut want = x.exp();
            for (k, phi) in got.iter().enumerate() {
                assert!((phi[0][0] / want - 1.0).abs() < 1e-9, "phi{k}({x}): {} against {want}", phi[0][0]);
                want = (want - 1.0 / (1..=k).map(|d| d as f64).product::<f64>()) / x;
            }
        }
    }
}
