use crate::model::spin::{departs, hypot_up};
use crate::model::{Num, Turn};
use ink_core::eval::{Ctx, Inputs, eval_interval, eval_interval_cases, eval_interval_rates};
use ink_core::interval::{I, add_o, add_up, div_o, hull, mag, meet, mul_o, mul_up, sub_o};

pub(super) const ZERO: I = I { lo: 0.0, hi: 0.0 };

/// Bound over the step, bound at its middle, and the rate's bound: meeting the plain and
/// mean-value forms shrinks with the step's square.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Over {
    pub(super) v: I,
    pub(super) m: I,
    pub(super) d: I,
}

impl Over {
    pub(super) const ZERO: Over = Over { v: ZERO, m: ZERO, d: ZERO };

    pub(super) fn exact(x: I) -> Over {
        Over { v: x, m: x, d: ZERO }
    }

    pub(super) fn sub(self, o: Over) -> Over {
        Over { v: sub_o(self.v, o.v), m: sub_o(self.m, o.m), d: sub_o(self.d, o.d) }
    }

    pub(super) fn neg(self) -> Over {
        Over::ZERO.sub(self)
    }

    pub(super) fn times(self, k: I) -> Over {
        Over { v: mul_o(self.v, k), m: mul_o(self.m, k), d: mul_o(self.d, k) }
    }

    pub(super) fn div(self, o: Over) -> Over {
        let q = div_o(self.v, o.v);
        Over { v: q, m: div_o(self.m, o.m), d: div_o(sub_o(self.d, mul_o(q, o.d)), o.v) }
    }

    pub(super) fn within(self, by: f64) -> Over {
        let band = I::new(-by, by);
        Over { v: add_o(self.v, band), m: add_o(self.m, band), d: self.d }
    }

    pub(super) fn meet(self, o: Over) -> Over {
        Over { v: meet(self.v, o.v), m: meet(self.m, o.m), d: meet(self.d, o.d) }
    }

    pub(super) fn bound(self, r: f64) -> I {
        meet(self.v, self.centred(r))
    }

    pub(super) fn centred(self, r: f64) -> I {
        add_o(self.m, mul_o(self.d, I::new(-r, r)))
    }

    pub(super) fn narrow(self, r: f64) -> Over {
        Over { v: self.bound(r), ..self }
    }
}

pub(super) trait Ring: Copy {
    fn add(self, o: Self) -> Self;
    fn mul(self, o: Self) -> Self;
    fn most(self) -> f64;
}

impl Ring for Over {
    fn add(self, o: Over) -> Over {
        Over { v: add_o(self.v, o.v), m: add_o(self.m, o.m), d: add_o(self.d, o.d) }
    }

    fn mul(self, o: Over) -> Over {
        Over { v: mul_o(self.v, o.v), m: mul_o(self.m, o.m), d: add_o(mul_o(self.d, o.v), mul_o(self.v, o.d)) }
    }

    fn most(self) -> f64 {
        mag(self.v)
    }
}

impl Ring for I {
    fn add(self, o: I) -> I {
        add_o(self, o)
    }

    fn mul(self, o: I) -> I {
        mul_o(self, o)
    }

    fn most(self) -> f64 {
        mag(self)
    }
}

pub(super) fn dot<T: Ring>(a: [T; 3], b: [T; 3]) -> T {
    a[0].mul(b[0]).add(a[1].mul(b[1])).add(a[2].mul(b[2]))
}

/// Also the magnitudes summed before any cancel: a round body spinning steadily sums Jω² to
/// nothing, yet a moment's reading rounds at Jω²'s scale.
pub(super) fn share<T: Ring>(dr: &[[T; 3]; 3], dp: &[T; 3], rdd: &[[T; 3]; 3], acc: &[T; 3], (m, s, j): &(T, [T; 3], [[T; 3]; 3])) -> (T, f64) {
    let terms: [[T; 4]; 3] = std::array::from_fn(|l| {
        let jr: [T; 3] = std::array::from_fn(|i| dot(rdd[l], j[i]));
        [dot(dr[l], jr), dot(dr[l], *s).mul(acc[l]), dp[l].mul(dot(rdd[l], *s)), dp[l].mul(*m).mul(acc[l])]
    });
    let most = |x: [T; 3]| x.map(Ring::most);
    let sized = |a: [f64; 3], b: [f64; 3]| (0..3).fold(0.0, |x, i| add_up(x, mul_up(a[i], b[i])));
    let size = (0..3).fold(0.0, |size, l| {
        let (dr, rdd, s) = (most(dr[l]), most(rdd[l]), most(*s));
        let jr: [f64; 3] = std::array::from_fn(|i| sized(rdd, most(j[i])));
        let (dp, acc) = (dp[l].most(), acc[l].most());
        [sized(dr, jr), mul_up(sized(dr, s), acc), mul_up(dp, sized(rdd, s)), mul_up(mul_up(dp, m.most()), acc)].into_iter().fold(size, add_up)
    });
    (terms.into_iter().flatten().reduce(Ring::add).expect("twelve terms"), size)
}

pub(super) fn gap(a: I, b: I) -> f64 {
    (a.lo - b.hi).max(b.lo - a.hi).max(0.0)
}

pub(super) fn rows(x: &[Over]) -> [[Over; 3]; 3] {
    std::array::from_fn(|p| std::array::from_fn(|q| x[3 * p + q]))
}

pub(super) fn col(m: &[[Over; 3]; 3], c: usize) -> [Over; 3] {
    [m[0][c], m[1][c], m[2][c]]
}

pub(super) fn skew(a: [Over; 3]) -> [[Over; 3]; 3] {
    [[Over::ZERO, a[2].neg(), a[1]], [a[2], Over::ZERO, a[0].neg()], [a[1].neg(), a[0], Over::ZERO]]
}

pub(super) fn vee(w: &[[Over; 3]; 3]) -> [Over; 3] {
    let half = I::point(0.5);
    [w[2][1].sub(w[1][2]).times(half), w[0][2].sub(w[2][0]).times(half), w[1][0].sub(w[0][1]).times(half)]
}

pub(super) fn read(n: &Num, over: &Ctx, at: &Ctx) -> Option<Over> {
    match n {
        Num::C(c) => Some(Over::exact(I::point(*c))),
        Num::T(t) => {
            let origin = [I::point(0.0); 3];
            let (v, d) = eval_interval_rates(t, over, origin, &Inputs { t: true, params: Vec::new() });
            let m = eval_interval(t, at, origin, None);
            let d = d.first().copied().unwrap_or(I::ENTIRE);
            // No rate: a join lies in the step. Each side's own value there, then both (`Num::over_sides`).
            let sides = |x: I, c: &Ctx| if d.is_finite() { x } else { meet(x, eval_interval_cases(t, c, origin)) };
            Some(Over { v: sides(v, over), m: sides(m, at), d })
        }
        Num::S(..) => None,
    }
}

/// Jump 0 alone passes a straddled non-monotone select with unbounded rates, so rates must be finite;
/// a velocity jump inside a placement must fail both, or dt2 drops an impulse.
pub(in crate::model) fn smooth(n: &Num, over: &Ctx, base: &Ctx, step: (f64, f64)) -> bool {
    match n {
        Num::C(_) => true,
        Num::T(t) => {
            let origin = [I::point(0.0); 3];
            let (_, d, jump) = ink_core::eval::eval_interval_rates_jump(t, over, origin, &Inputs { t: true, params: Vec::new() });
            (jump == 0.0 && d.iter().all(|x| x.lo.is_finite() && x.hi.is_finite())) || ink_core::eval::continuous_in_time(t, base, origin, step)
        }
        Num::S(..) => false,
    }
}

pub(super) fn read_all<const N: usize>(ns: &[Num], over: &Ctx, at: &Ctx) -> Option<[Over; N]> {
    let v: Vec<Over> = ns.iter().map(|n| read(n, over, at)).collect::<Option<_>>()?;
    v.try_into().ok()
}

/// 1e-6 enclosed: g mm/s² to N.
pub(super) fn micro() -> I {
    I::new(1e-6f64.next_down(), 1e-6f64.next_up())
}

/// (m, S = m c, J = C + m c cᵀ) with C = (tr I / 2) 1 - I.
pub(super) type Moments = (I, [I; 3], [[I; 3]; 3]);

pub(super) fn moments(m: I, c: [I; 3], inertia: [[I; 3]; 3]) -> Moments {
    let s = c.map(|x| mul_o(m, x));
    let half = mul_o(I::point(0.5), add_o(add_o(inertia[0][0], inertia[1][1]), inertia[2][2]));
    let j = std::array::from_fn(|i| {
        std::array::from_fn(|k| {
            let own = if i == k { half } else { ZERO };
            add_o(sub_o(own, hull(inertia[i][k], inertia[k][i])), mul_o(m, mul_o(c[i], c[k])))
        })
    });
    (m, s, j)
}

pub(super) fn point3(v: [f64; 3]) -> [I; 3] {
    v.map(I::point)
}

/// u ↦ r u + t: (m, r S + m t, r J rᵀ + (r S) tᵀ + t (r S)ᵀ + m t tᵀ).
pub(super) fn carried((m, s, j): &Moments, r: &[[I; 3]; 3], t: &[I; 3]) -> Moments {
    let rs: [I; 3] = std::array::from_fn(|i| dot(r[i], *s));
    let rj: [[I; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|k| dot(r[i], [j[0][k], j[1][k], j[2][k]])));
    let second = std::array::from_fn(|i| std::array::from_fn(|k| add_o(add_o(dot(rj[i], r[k]), add_o(mul_o(rs[i], t[k]), mul_o(t[i], rs[k]))), mul_o(*m, mul_o(t[i], t[k])))));
    (*m, std::array::from_fn(|i| add_o(rs[i], mul_o(*m, t[i]))), second)
}

/// What a turn about the axis keeps (m, S_e, J_ee, mean J across) and the radii it moves
/// (h: S across; d2: twice a turn; d1: products with the axis).
pub(super) struct Spun {
    pub(super) kept: [I; 4],
    pub(super) departure: (f64, f64, f64),
}

pub(super) fn spun((m, s, j): &Moments, axis: usize) -> Spun {
    let (a, i, k) = (axis, (axis + 1) % 3, (axis + 2) % 3);
    let half = I::point(0.5);
    let either = |p: usize, q: usize| hull(j[p][q], j[q][p]);
    let twice = hypot_up(mag(mul_o(half, sub_o(j[i][i], j[k][k]))), mag(either(i, k)));
    let once = hypot_up(mag(either(i, a)), mag(either(k, a)));
    Spun { kept: [*m, s[a], j[a][a], mul_o(half, add_o(j[i][i], j[k][k]))], departure: (hypot_up(mag(s[i]), mag(s[k])), twice, once) }
}

pub(super) struct AtRest {
    pub(super) origin: [Over; 3],
    pub(super) along: Vec<Along>,
    pub(super) reach: Vec<[f64; 3]>,
}

pub(super) struct Along {
    pub(super) k: usize,
    pub(super) kept: [Over; 4],
    pub(super) turns: [[Over; 3]; 3],
    pub(super) slides: [Over; 3],
}

impl AtRest {
    pub(super) fn along(&self, k: usize) -> Option<&Along> {
        self.along.iter().find(|a| a.k == k)
    }
}

pub(super) struct Rigid {
    pub(super) a: [Over; 3],
    pub(super) o: [Over; 3],
    pub(super) turn: bool,
}

impl Rigid {
    pub(super) fn partial(&self, r: &[[Over; 3]; 3], p: &[Over; 3]) -> [Over; 12] {
        let a = self.a;
        let mut d = [Over::ZERO; 12];
        if self.turn {
            let w = skew(a);
            for i in 0..3 {
                for j in 0..3 {
                    d[3 * i + j] = dot(w[i], col(r, j));
                }
            }
            let arm: [Over; 3] = std::array::from_fn(|k| p[k].sub(self.o[k]));
            for (k, v) in cross_o(a, arm).into_iter().enumerate() {
                d[9 + k] = v;
            }
        } else {
            d[9..].copy_from_slice(&a);
        }
        d
    }

    pub(super) fn turns(&self, on: &[Over; 3]) -> ([[Over; 3]; 3], [Over; 3]) {
        let a = self.a;
        if !self.turn {
            return ([[Over::ZERO; 3]; 3], a);
        }
        (skew(a), cross_o(a, std::array::from_fn(|k| on[k].sub(self.o[k]))))
    }
}

fn cross_o(a: [Over; 3], b: [Over; 3]) -> [Over; 3] {
    std::array::from_fn(|k| {
        let (p, q) = ((k + 1) % 3, (k + 2) % 3);
        a[p].mul(b[q]).sub(a[q].mul(b[p]))
    })
}

impl Turn {
    pub(super) fn at_rest(&self, over: &Ctx, at: &Ctx, gv: [I; 3], gravity: [f64; 3], nq: usize, rigid: &[Rigid]) -> Option<AtRest> {
        let (a, i, j) = (self.axis, (self.axis + 1) % 3, (self.axis + 2) % 3);
        let (f, fd, fdd): ([Over; 12], [Over; 12], [Over; 12]) = (read_all(&self.frame, over, at)?, read_all(&self.dt, over, at)?, read_all(&self.dt2, over, at)?);
        let (rate, acc) = (read(&self.rate, over, at)?, read(&self.acc, over, at)?);
        let (r, rd, rdd) = (rows(&f), rows(&fd), rows(&fdd));
        let seen = |m: &[[Over; 3]; 3]| vee(&std::array::from_fn(|p| std::array::from_fn(|q| dot(col(&r, p), col(m, q)))));
        let (w, wd) = (seen(&rd), seen(&rdd));
        let lin: [Over; 3] = std::array::from_fn(|l| fdd[9 + l].sub(Over::exact(gv[l])));
        let cross = skew(col(&r, a));
        let two = I::point(2.0);
        let mut ks: Vec<usize> = self.dq.iter().map(|d| d.0).chain(self.along.iter().map(|d| d.0)).collect();
        ks.sort_unstable();
        ks.dedup();
        let mut along = Vec::with_capacity(ks.len() + rigid.len());
        let make = |k: usize, d: [Over; 12], th: Over| {
            let (dr, dp) = (rows(&d), [d[9], d[10], d[11]]);
            let line = [dot(dp, lin), dot(col(&dr, a), lin).add(dot(dp, col(&rdd, a))), dot(col(&dr, a), col(&rdd, a))];
            let ak = seen(&dr);
            let gyro = rate.times(two).add(w[a]).mul(ak[i].mul(w[j]).sub(ak[j].mul(w[i])));
            let disc = ak[i].mul(wd[i]).add(ak[j].mul(wd[j])).add(ak[a].add(th).mul(wd[a].add(acc)).times(two)).add(gyro);
            let turns = std::array::from_fn(|p| std::array::from_fn(|q| dot(dr[p], r[q]).add(th.mul(cross[p][q]))));
            Along { k, kept: [line[0], line[1], line[2], disc], turns, slides: dp }
        };
        for k in ks {
            let d: [Over; 12] = match self.dq.iter().find(|d| d.0 == k) {
                Some((_, d)) => read_all(d, over, at)?,
                None => [Over::ZERO; 12],
            };
            let th = match self.along.iter().find(|d| d.0 == k) {
                Some((_, n)) => read(n, over, at)?,
                None => Over::ZERO,
            };
            along.push(make(k, d, th));
        }
        let origin = [f[9], f[10], f[11]];
        for (b, g) in rigid.iter().enumerate() {
            along.push(make(nq + b, g.partial(&r, &origin), Over::ZERO));
        }
        let mut reach = self.reach(over, gravity, nq);
        let motions: Vec<([I; 3], [I; 3])> = rigid
            .iter()
            .map(|g| {
                let d = g.partial(&r, &origin);
                (if g.turn { g.a.map(|x| x.v) } else { [ZERO; 3] }, [d[9].v, d[10].v, d[11].v])
            })
            .collect();
        reach.extend(self.reach_rigid(over, gravity, &motions));
        Some(AtRest { origin, along, reach })
    }
}

/// max(w, 0) is absolutely continuous: its rate lies in hull(w', 0).
pub(super) fn positive(w: Over) -> Over {
    let up = |x: I| I { lo: x.lo.max(0.0), hi: x.hi.max(0.0) };
    Over { v: up(w.v), m: up(w.m), d: hull(w.d, ZERO) }
}

/// P = W² B (Bᵀ W² B)⁻¹, computed as W C (Cᵀ C)⁻¹ S⁻¹ with C = W B S⁻¹ and S per-coordinate
/// powers of 2 (any S > 0 gives the same split).
pub(super) fn weighted(ratios: &[Vec<Over>], weights: &[Over], r: f64) -> Option<Vec<Vec<Over>>> {
    let n = ratios.first().map_or(0, Vec::len);
    let s: Vec<I> = (0..n)
        .map(|k| {
            let most = ratios.iter().zip(weights).map(|(row, w)| mag(mul_o(row[k].v, w.v))).fold(0.0, f64::max);
            I::point(if most > 0.0 && most.is_finite() { (-most.log2().round()).exp2() } else { 1.0 })
        })
        .collect();
    let c: Vec<Vec<Over>> = ratios.iter().zip(weights).map(|(row, w)| (0..n).map(|k| row[k].mul(*w).times(s[k]).narrow(r)).collect()).collect();
    let g = (0..n).map(|j| (0..n).map(|k| c.iter().map(|row| row[j].mul(row[k])).reduce(Ring::add).expect("drives").narrow(r)).collect()).collect();
    let gi = invert(g, r)?;
    let p = c
        .iter()
        .zip(weights)
        .map(|(row, w)| (0..n).map(|k| (0..n).map(|j| row[j].mul(gi[j][k])).reduce(Ring::add).expect("coordinates").narrow(r).mul(*w).times(s[k]).narrow(r)).collect())
        .collect();
    Some(p)
}

/// None where a pivot is under 1e-9 of the largest entry: drives::effort_split shares those directions.
pub(super) fn invert(m: Vec<Vec<Over>>, r: f64) -> Option<Vec<Vec<Over>>> {
    let n = m.len();
    let least = |x: Over| {
        if x.v.lo > 0.0 {
            x.v.lo
        } else if x.v.hi < 0.0 {
            -x.v.hi
        } else {
            0.0
        }
    };
    let largest = m.iter().flatten().map(|x| mag(x.v)).fold(0.0, f64::max);
    let one = |i: usize, j: usize| Over::exact(I::point(if i == j { 1.0 } else { 0.0 }));
    let mut a: Vec<Vec<Over>> = m.into_iter().enumerate().map(|(i, row)| row.into_iter().chain((0..n).map(|j| one(i, j))).collect()).collect();
    for col in 0..n {
        let p = (col..n).max_by(|&x, &y| least(a[x][col]).total_cmp(&least(a[y][col])))?;
        if !(least(a[p][col]) > 1e-9 * largest) {
            return None;
        }
        a.swap(col, p);
        let pivot = a[col][col];
        for j in 0..2 * n {
            a[col][j] = if j == col { Over::exact(I::point(1.0)) } else { a[col][j].div(pivot).narrow(r) };
        }
        for row in (0..n).filter(|&x| x != col) {
            let k = a[row][col];
            if k.v == ZERO {
                continue;
            }
            for j in 0..2 * n {
                a[row][j] = if j == col { Over::ZERO } else { a[row][j].sub(k.mul(a[col][j])).narrow(r) };
            }
        }
    }
    Some(a.into_iter().map(|row| row[n..].to_vec()).collect())
}

pub(super) fn depart_bound(dep: (f64, f64, f64), reach: [f64; 3]) -> f64 {
    departs(dep, reach)
}
