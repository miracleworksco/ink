use super::super::couplings::times_up;
use super::super::springs::{Give, Riding, Swing};
use super::super::{M3, Strip, V3, Wrench, mul, mv, rot, split, tr, vee};
use ink_core::interval::add_up;
use ink_core::v3::{cross, dot};

pub(super) struct Sums<'a> {
    pub(super) f: &'a mut [f64],
    pub(super) scale: &'a mut [f64],
    pub(super) gm: &'a mut [Vec<f64>],
    pub(super) heft: Option<&'a mut [f64]>,
    pub(super) wr: &'a mut [Wrench],
    pub(super) gv: V3,
}

// A NaN or negative error fails closed to infinity rather than reading as exact.
pub(super) fn known_err(s: &Strip) -> f64 {
    if s.err >= 0.0 { s.err } else { f64::INFINITY }
}

pub(super) fn by(err: f64, x: f64) -> f64 {
    if x == 0.0 { 0.0 } else { err * x }
}

// Scale-invariant (hypot), so a 1e-200 N load does not square to 0 and read as exact.
pub(in crate::model) fn size_of(v: V3) -> f64 {
    v[0].abs().hypot(v[1]).hypot(v[2])
}

fn projected_size(direction: V3, magnitude: V3) -> f64 {
    dot(direction.map(f64::abs), magnitude.map(f64::abs))
}

pub(super) struct Apart {
    pub(super) f: Vec<f64>,
    pub(super) size: Vec<f64>,
    pub(super) scale: Vec<f64>,
}

impl Sums<'_> {
    // `apart` sums on its own, so a larger need summed before it cannot round it away.
    pub(super) fn adding(&mut self, apart: Option<&mut Apart>, add: impl FnOnce(&mut Sums)) {
        let Some(apart) = apart else { return add(self) };
        let n = self.f.len();
        let (mut f, mut scale) = (vec![0.0; n], vec![0.0; n]);
        add(&mut Sums { f: &mut f, scale: &mut scale, gm: &mut *self.gm, heft: self.heft.as_deref_mut(), wr: &mut *self.wr, gv: self.gv });
        for k in 0..n {
            self.f[k] += f[k];
            self.scale[k] += scale[k];
        }
        for k in 0..apart.f.len() {
            apart.f[k] += f[k];
            apart.size[k] = add_up(apart.size[k], f[k].abs());
            apart.scale[k] = add_up(apart.scale[k], scale[k]);
        }
    }

    pub(super) fn react(&mut self, of: &[usize], x: V3, force: V3, torque: V3, size: (f64, f64)) {
        if of.is_empty() {
            return;
        }
        let moment = cross(x, force);
        // A force at the origin moves no moment there, even if its size is infinite.
        let moment_size = size.1 + times_up(size_of(x), size.0);
        for &r in of {
            let w = &mut self.wr[r];
            for k in 0..3 {
                w.force[k] += force[k];
                w.moment[k] += torque[k] + moment[k];
            }
            w.noise.0 += size.0;
            w.noise.1 += moment_size;
        }
    }

    pub(super) fn point(&mut self, mass: f64, x: V3, a: V3, dq: &[(usize, V3)], of: &[usize]) {
        let force: V3 = std::array::from_fn(|k| 1e-6 * mass * (a[k] - self.gv[k]));
        let size = 1e-6 * mass * (size_of(a) + size_of(self.gv));
        for &(k, jv) in dq {
            self.f[k] += dot(jv, force);
            self.scale[k] += 1e-6 * mass * projected_size(jv, std::array::from_fn(|i| a[i].abs() + self.gv[i].abs()));
            for &(l, kv) in dq {
                self.gm[k][l] += mass * dot(jv, kv);
            }
            if let Some(h) = self.heft.as_deref_mut() {
                h[k] += mass * dot(jv, jv);
            }
        }
        self.react(of, x, force, [0.0; 3], (size, 0.0));
    }

    pub(super) fn held(&mut self, mass: f64, x: V3, a: V3, on: &[(usize, f64)]) {
        let force: V3 = std::array::from_fn(|k| 1e-6 * mass * (a[k] - self.gv[k]));
        let size = 1e-6 * mass * (size_of(a) + size_of(self.gv));
        for &(r, w) in on {
            self.react(&[r], x, force.map(|f| w * f), [0.0; 3], (w.abs() * size, 0.0));
        }
    }

    pub(super) fn load(&mut self, force: V3, torque: V3, x: V3, dq: &[(usize, V3, V3)], of: &[usize]) {
        for &(k, jv, jw) in dq {
            self.f[k] -= dot(jv, force) + dot(jw, torque);
            self.scale[k] += projected_size(jv, force) + projected_size(jw, torque);
        }
        self.react(of, x, force.map(|v| -v), torque.map(|v| -v), (size_of(force), size_of(torque)));
    }

    pub(super) fn rigid(&mut self, posed: &Posed, mass: f64, c: V3, inertia: &M3, of: &[usize]) {
        let Posed { r, rd, rdd, pdd, w, .. } = posed;
        let (x, a, force) = posed.moving(mass, c, self.gv);
        let partial: Vec<_> = posed.partials(c).collect();
        let (iw, torque) = posed.turning(inertia);
        let (w, al) = (*w, posed.al);
        let diagonal = (0..3).map(|i| iw[i][i].abs()).sum::<f64>();
        let big = iw.iter().flatten().fold(0.0f64, |s, x| s.hypot(*x));
        let size = (1e-6 * mass * (size_of(a) + size_of(self.gv)), 1e-6 * big * (size_of(al) + size_of(w) * size_of(w)));
        // A steady spin's alpha cancels inside R'' R^T + R' R'^T: keep the products' magnitudes before it does.
        let al_terms = std::array::from_fn(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            0.5 * (projected_size(rdd[j], r[k]) + projected_size(rdd[k], r[j])) + projected_size(rd[j], rd[k])
        });
        let force_terms = std::array::from_fn(|i| 1e-6 * mass * (projected_size(rdd[i], c) + pdd[i].abs() + self.gv[i].abs()));
        let angular = iw.map(|row| projected_size(row, al_terms));
        let momentum = iw.map(|row| projected_size(row, w));
        let torque_terms = std::array::from_fn(|i| {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            1e-6 * (angular[i] + w[j].abs() * momentum[k] + w[k].abs() * momentum[j])
        });
        let turned: Vec<V3> = partial.iter().map(|(_, _, kw)| mv(&iw, kw)).collect();
        for &(k, jv, jw) in &partial {
            self.f[k] += dot(jv, force) + dot(jw, torque);
            self.scale[k] += projected_size(jv, force_terms) + projected_size(jw, torque_terms);
            for (&(l, kv, _), iwkw) in partial.iter().zip(&turned) {
                self.gm[k][l] += mass * dot(jv, kv) + dot(jw, *iwkw);
            }
            if let Some(h) = self.heft.as_deref_mut() {
                h[k] += mass * dot(jv, jv) + dot(jw, jw) * diagonal;
            }
        }
        self.react(of, x, force, torque, size);
    }
}

pub(super) struct Posed<'a> {
    pub(super) r: M3,
    pub(super) rd: M3,
    pub(super) rt: M3,
    pub(super) rdd: M3,
    pub(super) pdd: V3,
    pub(super) p: &'a [f64],
    pub(super) w: V3,
    pub(super) al: V3,
    partial: Vec<(usize, M3, V3, V3)>,
}

impl<'a> Posed<'a> {
    pub(super) fn new(r: &[f64], dr: &[f64], p: &'a [f64], dt2: &[f64], dq: &[(usize, [f64; 12])]) -> Self {
        let (r, rd) = (rot(r), rot(dr));
        let (rdd, pdd) = split(dt2);
        let rt = tr(&r);
        let w = vee(&mul(&rd, &rt));
        let al = {
            let (x, y) = (mul(&rdd, &rt), mul(&rd, &tr(&rd)));
            vee(&std::array::from_fn(|i| std::array::from_fn(|j| x[i][j] + y[i][j])))
        };
        let partial = dq
            .iter()
            .map(|(k, d)| {
                let (dr, dp) = split(d);
                (*k, dr, dp, vee(&mul(&dr, &rt)))
            })
            .collect();
        Posed { r, rd, rt, rdd, pdd, p, w, al, partial }
    }

    /// What this body needs for a give of the released joints that carry it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn give(&self, pd: V3, gv: V3, mass: f64, c: V3, inertia: &M3, released: &[usize], swings: &[Swing], out: &mut Give) {
        let (x, acceleration, _) = self.moving(mass, c, gv);
        // Its weight is as the base speeding up against gravity.
        let acceleration = std::array::from_fn(|k| acceleration[k] - gv[k]);
        let rdc = mv(&self.rd, &c);
        let rows: Vec<_> = self.partials(c).collect();
        let speed = std::array::from_fn(|k| pd[k] + rdc[k]);
        let inertia = mul(&mul(&self.r, inertia), &self.rt);
        Riding { turning: self.w, speeding: self.al, centre: x, speed, acceleration, rows: &rows, mass, inertia }.give(swings, released, out);
    }

    pub(super) fn moving(&self, mass: f64, c: V3, gv: V3) -> (V3, V3, V3) {
        let Posed { r, rdd, pdd, p, .. } = self;
        let (rc, rddc) = (mv(r, &c), mv(rdd, &c));
        let x: V3 = std::array::from_fn(|k| rc[k] + p[k]);
        let a: V3 = std::array::from_fn(|k| rddc[k] + pdd[k]);
        let force: V3 = std::array::from_fn(|k| 1e-6 * mass * (a[k] - gv[k]));
        (x, a, force)
    }

    pub(super) fn partials(&self, c: V3) -> impl Iterator<Item = (usize, V3, V3)> + '_ {
        self.partial.iter().map(move |&(k, dr, dp, jw)| {
            let drc = mv(&dr, &c);
            (k, std::array::from_fn(|i| drc[i] + dp[i]), jw)
        })
    }

    pub(super) fn turning(&self, inertia: &M3) -> (M3, V3) {
        let Posed { r, rt, w, al, .. } = self;
        let iw = mul(&mul(r, inertia), rt);
        let spin = cross(*w, mv(&iw, w));
        let ial = mv(&iw, al);
        (iw, std::array::from_fn(|k| 1e-6 * (ial[k] + spin[k])))
    }

    pub(super) fn still(&self) -> bool {
        #[cfg(test)]
        if crate::tests::FULL.get() {
            return false;
        }
        self.w == [0.0; 3] && self.al == [0.0; 3]
    }

    // Sums::rigid's effort and wrench for this body alone, to the bit. A still body's torque where its
    // inertia turns finite is skipped: Sums::rigid's is then a 0 of either sign, summed onto +0 alike.
    pub(super) fn alone(&self, mass: f64, c: V3, inertia: &M3, gv: V3, f: &mut [f64]) -> (V3, V3) {
        let (x, _, force) = self.moving(mass, c, gv);
        let torque = if self.still() && inertia_turns(inertia) { [0.0; 3] } else { self.turning(inertia).1 };
        for (k, jv, jw) in self.partials(c) {
            f[k] += dot(jv, force) + dot(jw, torque);
        }
        let moment = cross(x, force);
        // `0.0 +`: as Sums::react sums onto a +0 wrench.
        (std::array::from_fn(|k| 0.0 + force[k]), std::array::from_fn(|k| 0.0 + (torque[k] + moment[k])))
    }
}

// R I R^T entries are sums of nine of I's, each times at most 1: finite where every |I| <= 1e300.
pub(super) fn inertia_turns(inertia: &M3) -> bool {
    inertia.iter().flatten().all(|x| x.abs() <= 1e300)
}

#[cfg(test)]
mod tests {
    use super::{M3, Posed, Sums, V3, Wrench};

    // Still, every inertia gives the same numbers: a measure moving the inertia alone moves none.
    #[test]
    fn a_body_alone_is_its_rigid_share_to_the_bit() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |scale: f64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            scale * ((seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5)
        };
        let bits = |v: &[f64]| v.iter().map(|x| x.to_bits()).collect::<Vec<u64>>();
        for case in 0..500 {
            let size = [1e-3, 1.0, 1e3, 1e6][case % 4];
            let (u, v) = ([next(2.0), next(2.0), next(2.0)], next(6.3));
            let n = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
            let u = u.map(|x| x / n);
            let (s, c) = v.sin_cos();
            let r: Vec<f64> = (0..9)
                .map(|e| (e / 3, e % 3))
                .map(|(i, j)| u[i] * u[j] * (1.0 - c) + if i == j { c } else { [0.0, -u[2], u[1], u[2], 0.0, -u[0], -u[1], u[0], 0.0][3 * i + j] * s })
                .collect();
            let dr: Vec<f64> = (0..9).map(|_| next(10.0)).collect();
            let p: Vec<f64> = (0..3).map(|_| next(size)).collect();
            let dt2: Vec<f64> = (0..12).map(|_| next(1e4)).collect();
            let dq: Vec<(usize, [f64; 12])> = (0..1 + case % 4).map(|k| (k, std::array::from_fn(|_| next(2.0)))).collect();
            let mass = next(1e3).abs();
            let centre: V3 = std::array::from_fn(|_| next(size));
            let inertia: M3 = std::array::from_fn(|_| std::array::from_fn(|_| next(size * size)));
            let gv: V3 = [0.0, 0.0, -9810.0];
            let mut measures: Vec<(f64, V3, M3)> = vec![(0.0, [0.0; 3], [[0.0; 3]; 3]), (next(1e2), [0.0; 3], [[0.0; 3]; 3])];
            measures.extend((0..3).map(|k| (0.0, std::array::from_fn(|i| if i == k { next(size) } else { 0.0 }), [[0.0; 3]; 3])));
            for (i, j) in [(0, 0), (1, 1), (2, 2), (0, 1), (0, 2), (1, 2)] {
                let x = next(size * size);
                measures.push((0.0, [0.0; 3], std::array::from_fn(|a| std::array::from_fn(|b| if (a, b) == (i, j) || (a, b) == (j, i) { x } else { 0.0 }))));
            }
            measures.push((next(1e2), std::array::from_fn(|_| next(size)), std::array::from_fn(|_| std::array::from_fn(|_| next(size * size)))));
            let still_dt2: Vec<f64> = (0..12).map(|k| if k < 9 { 0.0 } else { dt2[k] }).collect();
            for (dr, dt2, still) in [(&dr[..], &dt2[..], false), (&[0.0; 9][..], &still_dt2[..], true), (&[0.0; 9][..], &dt2[..], false)] {
                let posed = Posed::new(&r, dr, &p, dt2, &dq);
                assert_eq!(posed.still(), still, "case {case}");
                let mut still_alone = None;
                for (dm, dc, di) in &measures {
                    let (mass, centre) = (mass + dm, std::array::from_fn(|k| centre[k] + dc[k]));
                    let inertia: M3 = std::array::from_fn(|i| std::array::from_fn(|j| inertia[i][j] + di[i][j]));
                    let n = 4;
                    let (mut f, mut scale, mut gm) = (vec![0.0; n], vec![0.0; n], vec![vec![0.0; n]; n]);
                    let mut wr = [Wrench { force: [0.0; 3], moment: [0.0; 3], frame: [0.0; 12], noise: (0.0, 0.0) }];
                    Sums { f: &mut f, scale: &mut scale, gm: &mut gm, heft: None, wr: &mut wr, gv }.rigid(&posed, mass, centre, &inertia, &[0]);
                    let mut g = vec![0.0; n];
                    let (force, moment) = posed.alone(mass, centre, &inertia, gv, &mut g);
                    assert_eq!(bits(&f), bits(&g), "case {case} still {still}: effort");
                    assert_eq!(bits(&wr[0].force), bits(&force), "case {case} still {still}: force");
                    assert_eq!(bits(&wr[0].moment), bits(&moment), "case {case} still {still}: moment");
                    if still && *dm == 0.0 && *dc == [0.0; 3] {
                        let alone = (bits(&g), bits(&force), bits(&moment));
                        assert_eq!(*still_alone.get_or_insert(alone.clone()), alone, "case {case}: an inertia moved alone");
                    }
                }
            }
        }
    }
}
