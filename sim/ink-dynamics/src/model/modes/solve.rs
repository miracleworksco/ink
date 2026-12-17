use super::{Joint, Mode, Moves, Velocity};
use crate::model::{M3, V3, dot, dot_n, eigen, mv, springs};

pub(super) fn joint_value(j: &Joint, nq: usize, n: usize, released: &[String]) -> Vec<f64> {
    let mut h = vec![0.0; n];
    h[..nq].copy_from_slice(&j.along);
    if let Some(i) = released.iter().position(|p| *p == j.path) {
        h[nq + i] = 1.0;
    }
    h
}

#[allow(clippy::too_many_arguments)]
pub(super) fn solve_modes(
    m: &[Vec<f64>],
    terms: Vec<(Vec<f64>, f64)>,
    constraints: &[Vec<f64>],
    partials: &[(f64, M3, Vec<Velocity>)],
    group: &[String],
    joints: &[Joint],
    released: &[String],
    nq: usize,
    n: usize,
) -> Vec<Mode> {
    let d: Vec<f64> = (0..n).map(|i| if m[i][i] > 0.0 { 1.0 / m[i][i].sqrt() } else { 1.0 }).collect();
    let scale = |a: &[Vec<f64>]| -> Vec<Vec<f64>> { (0..n).map(|i| (0..n).map(|j| d[i] * a[i][j] * d[j]).collect()).collect() };
    let terms: Vec<(Vec<f64>, f64)> = terms.into_iter().map(|(g, s)| ((0..n).map(|i| g[i] * d[i]).collect(), s)).collect();
    let mut ks = vec![vec![0.0; n]; n];
    for (g, s) in &terms {
        (0..n).for_each(|a| (0..n).for_each(|b| ks[a][b] += s * g[a] * g[b]));
    }
    let ms = scale(m);
    let stiffness =
        |y: &[f64]| -> (f64, bool) { terms.iter().fold((0.0, false), |(k, held), (g, s)| (k + s * dot_n(g, y).powi(2), held || (*s > 0.0 && springs::stretches(g, y)))) };
    let basis: Vec<Vec<f64>> = if constraints.is_empty() {
        (0..n).map(|i| (0..n).map(|j| f64::from(u8::from(i == j))).collect()).collect()
    } else {
        let c: Vec<Vec<f64>> = constraints
            .iter()
            .map(|g| {
                let r: Vec<f64> = (0..n).map(|i| g[i] * d[i]).collect();
                let size = r.iter().map(|x| x * x).sum::<f64>().sqrt();
                r.iter().map(|x| x / size).collect()
            })
            .collect();
        let ctc: Vec<Vec<f64>> = (0..n).map(|i| (0..n).map(|j| c.iter().map(|r| r[i] * r[j]).sum()).collect()).collect();
        let (e, vecs) = eigen(&ctc);
        let top = e.iter().fold(0.0f64, |a, x| a.max(x.abs()));
        (0..n).filter(|&i| e[i] <= 1e-12 * top).map(|i| (0..n).map(|r| vecs[r][i]).collect()).collect()
    };
    let project = |a: &[Vec<f64>]| -> Vec<Vec<f64>> {
        let nb = basis.len();
        (0..nb).map(|p| (0..nb).map(|q| (0..n).map(|i| basis[p][i] * (0..n).map(|j| a[i][j] * basis[q][j]).sum::<f64>()).sum()).collect()).collect()
    };
    let (m1, k1) = (project(&ms), project(&ks));
    let nb = basis.len();
    let (e, vecs) = eigen(&m1);
    let top = e.iter().fold(0.0f64, |a, x| a.max(x.abs()));
    let heavy: Vec<usize> = (0..nb).filter(|&i| e[i] > 1e-10 * top).collect();
    let light: Vec<usize> = (0..nb).filter(|&i| e[i] <= 1e-10 * top).collect();
    let col = |i: usize, s: f64| -> Vec<f64> { (0..nb).map(|r| s * vecs[r][i]).collect() };
    let w: Vec<Vec<f64>> = heavy.iter().map(|&i| col(i, 1.0 / e[i].sqrt())).collect();
    let y: Vec<Vec<f64>> = light.iter().map(|&i| col(i, 1.0)).collect();
    let form = |a: &[Vec<f64>], b: &[Vec<f64>]| -> Vec<Vec<f64>> {
        a.iter().map(|p| b.iter().map(|q| (0..nb).map(|i| p[i] * (0..nb).map(|j| k1[i][j] * q[j]).sum::<f64>()).sum()).collect()).collect()
    };
    let kww = form(&w, &w);
    let kwy = form(&w, &y);
    let kyy = form(&y, &y);
    let full = |zb: &[f64]| -> Vec<f64> { (0..n).map(|r| (0..nb).map(|p| basis[p][r] * zb[p]).sum()).collect() };
    let kyy_inv = {
        let (_, v) = eigen(&kyy);
        let ny = kyy.len();
        let keep: Vec<f64> = (0..ny)
            .map(|q| {
                let along: Vec<f64> = (0..nb).map(|r| (0..ny).map(|c| v[c][q] * y[c][r]).sum()).collect();
                match stiffness(&full(&along)) {
                    (k, true) if k > 0.0 => 1.0 / k,
                    _ => 0.0,
                }
            })
            .collect();
        (0..ny).map(|i| (0..ny).map(|j| (0..ny).map(|q| v[i][q] * keep[q] * v[j][q]).sum()).collect()).collect::<Vec<Vec<f64>>>()
    };
    let nw = w.len();
    let ny = y.len();
    let follow: Vec<Vec<f64>> = (0..ny).map(|a| (0..nw).map(|b| -(0..ny).map(|c| kyy_inv[a][c] * kwy[b][c]).sum::<f64>()).collect()).collect();
    let kc: Vec<Vec<f64>> = (0..nw).map(|a| (0..nw).map(|b| kww[a][b] + (0..ny).map(|c| kwy[a][c] * follow[c][b]).sum::<f64>()).collect()).collect();
    let (_, phi) = eigen(&kc);
    let shapes: Vec<Vec<f64>> = (0..nw)
        .map(|i| {
            let wi: Vec<f64> = (0..nw).map(|a| phi[a][i]).collect();
            let mut zb = vec![0.0; nb];
            for (a, wv) in w.iter().enumerate() {
                (0..nb).for_each(|r| zb[r] += wi[a] * wv[r]);
            }
            for (c, yv) in y.iter().enumerate() {
                let s: f64 = (0..nw).map(|b| follow[c][b] * wi[b]).sum();
                (0..nb).for_each(|r| zb[r] += s * yv[r]);
            }
            full(&zb)
        })
        .collect();
    let quad = |a: &[f64], b: &[f64]| -> f64 { (0..n).map(|i| a[i] * (0..n).map(|j| ms[i][j] * b[j]).sum::<f64>()).sum() };
    // Refine Rayleigh-Ritz stiffest-first: rounding from the stiffest spring can distort softer modes.
    let ritz = |vs: &[Vec<f64>]| -> Vec<Vec<f64>> {
        let k = vs.len();
        let (mu, u) = eigen(&(0..k).map(|a| (0..k).map(|b| quad(&vs[a], &vs[b])).collect()).collect::<Vec<Vec<f64>>>());
        let unit: Vec<Vec<f64>> = (0..k).map(|c| (0..n).map(|i| (0..k).map(|a| u[a][c] * vs[a][i]).sum::<f64>() / mu[c].sqrt()).collect()).collect();
        let along = |a: &[f64], b: &[f64]| -> f64 { terms.iter().map(|(g, s)| s * dot_n(g, a) * dot_n(g, b)).sum() };
        let (lam, q) = eigen(&(0..k).map(|a| (0..k).map(|b| along(&unit[a], &unit[b])).collect()).collect::<Vec<Vec<f64>>>());
        let mut by: Vec<usize> = (0..k).collect();
        by.sort_by(|&a, &b| lam[a].total_cmp(&lam[b]));
        by.iter().map(|&c| (0..n).map(|i| (0..k).map(|a| q[a][c] * unit[a][i]).sum()).collect()).collect()
    };
    let mut below = shapes;
    let mut shapes: Vec<Vec<f64>> = Vec::new();
    while !below.is_empty() {
        below = ritz(&below);
        shapes.extend(below.pop());
    }
    let shapes: Vec<(Vec<f64>, f64)> = shapes
        .into_iter()
        .map(|zs| {
            let inertia = quad(&zs, &zs);
            let lam = match stiffness(&zs) {
                (k, _) if inertia > 0.0 => k / inertia,
                _ => 0.0,
            };
            (zs, lam)
        })
        .collect();
    let mut order: Vec<usize> = (0..nw).collect();
    order.sort_by(|&a, &b| shapes[a].1.total_cmp(&shapes[b].1));
    let unit = |v: &[f64]| -> Vec<f64> {
        let size = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        v.iter().map(|x| if size > 0.0 { x / size } else { 0.0 }).collect()
    };
    let units: Vec<Vec<f64>> = shapes.iter().map(|(zs, _)| unit(zs)).collect();
    let mut rows: Vec<Vec<f64>> = terms.iter().filter(|(_, s)| *s > 0.0).map(|(g, _)| unit(g)).map(|g| units.iter().map(|z| dot_n(&g, z)).collect()).collect();
    let mut held = 0;
    for col in 0..nw {
        let Some(p) = (held..rows.len()).max_by(|&a, &b| rows[a][col].abs().total_cmp(&rows[b][col].abs())).filter(|&p| rows[p][col].abs() > springs::HELD) else { continue };
        rows.swap(held, p);
        let pivot = rows[held].clone();
        for r in rows.iter_mut().skip(held + 1) {
            let f = r[col] / pivot[col];
            r.iter_mut().zip(&pivot).for_each(|(x, y)| *x -= f * y);
        }
        held += 1;
    }
    let shapes: Vec<(Vec<f64>, f64)> = {
        let free: Vec<usize> = order.iter().copied().take(nw - held.min(nw)).collect();
        shapes.into_iter().enumerate().map(|(i, (zs, lam))| (zs, if free.contains(&i) { 0.0 } else { lam })).collect()
    };
    let mut out = Vec::new();
    for &i in &order {
        let (zs, lam) = &shapes[i];
        let z: Vec<f64> = (0..n).map(|r| d[r] * zs[r]).collect();
        let mut shares: Vec<(String, f64)> = Vec::new();
        for ((mass, iw, vel), g) in partials.iter().zip(group) {
            let v: V3 = std::array::from_fn(|a| vel.iter().map(|(k, jv, _)| jv[a] * z[*k]).sum());
            let om: V3 = std::array::from_fn(|a| vel.iter().map(|(k, _, jw)| jw[a] * z[*k]).sum());
            let e = mass * dot(v, v) + dot(om, mv(iw, &om));
            match shares.iter_mut().find(|s| s.0 == *g) {
                Some(s) => s.1 += e,
                None => shares.push((g.clone(), e)),
            }
        }
        let total: f64 = shares.iter().map(|s| s.1).sum();
        shares.iter_mut().for_each(|s| s.1 /= total);
        shares.sort_by(|a, b| b.1.total_cmp(&a.1));
        let motion = |path: &str| -> Option<(bool, f64)> {
            let j = joints.iter().find(|j| j.path == path)?;
            let dv: f64 = joint_value(j, nq, n, released).iter().zip(&z).map(|(h, x)| h * x).sum();
            Some((j.turn, if j.turn { dv.to_degrees() } else { dv }))
        };
        let lead = shares.iter().find_map(|s| motion(&s.0).filter(|m| m.1 != 0.0)).map_or(1.0, |m| m.1);
        let moves = shares
            .iter()
            .filter(|s| s.1 >= 1e-3)
            .map(|(p, e)| {
                let m = motion(p);
                Moves { joint: p.clone(), turn: m.is_some_and(|m| m.0), motion: m.map(|m| m.1 / lead), energy: *e }
            })
            .collect();
        out.push(Mode { frequency: (1e6 * lam).sqrt() / (2.0 * std::f64::consts::PI), moves });
    }
    out
}
