//! A bought cable keeps its length. Between its straight leads it is an
//! inextensible rod of equal circular arcs, each tangent to the next, the
//! first and last to the leads. Only the arcs' curvatures are solved, so
//! the cut length is exact by construction. They settle to least bending
//! and twist under a load toward the bias, held under the bend limit and
//! pushed clear of obstacles. The pieces are then checked as any route's.
use super::*;

pub(super) type Frame = [V3; 3];

// Coordinates inside a span are in units of its free length, from the
// end of the first lead, and curvatures are times that length.

/// Samples per arc for the load, obstacles and a bundle's formation.
pub(super) const SUB: usize = 3;
/// The load toward the bias, w L^3 / EI: many times a light ribbon's own
/// weight, so the slack keeps to the bias side as the ports move, short
/// of pressing it onto the bend limit.
const LOAD: f64 = 300.;
/// Curvature is penalised from this share of the bend limit, cubically so
/// that Newton's model sees the limit coming. At the limit the penalty
/// pulls ten thousand times harder than the bending.
const SNUG: f64 = 0.95;
const OVER: f64 = 1e4 / (1.5 * (1. - SNUG) * (1. - SNUG));
/// A bundle's wires hold their pitch along the row and may slide along
/// the run or bulge in depth: that takes up what twisting leaves them
/// longer or shorter than the centreline and keeps them apart.
const FORMATION: [f64; 3] = [1e8, 1e2, 1e2];
/// What turning the row costs at the far socket, against bending. A
/// cable held at both ends resists twisting, a flat one most, so it takes
/// the shape that leaves its row least to turn. That also keeps it from
/// the half turn either way of which a shape is a toss-up.
const TWIST: f64 = 10.;
/// The share of each piece of a lone path run straight after its arc.
pub(super) const STRAIGHT: f64 = 0.25;
/// The most arcs a span is laid out in: at 2.5 radians each at the bend
/// limit, a free length of 240 bend radii. A dense Newton solve over twice as
/// many curvatures is cubic in them: thousands would not finish, and past
/// usize a length does not even count.
pub const MOST_ARCS: usize = 96;
/// Homotopy steps from the first guess to the far lead.
const STEPS: usize = 24;
const EPS: f64 = 1e-6;

/// Why a length did not lay out.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Why {
    /// A lead itself meets an obstacle: no length can help.
    Leads,
    /// Longer than MOST_ARCS arcs at the bend limit lay out.
    Long,
    Short,
    Reach,
    Bend,
    Crowded,
    Blocked,
}

pub(super) fn rotate(x: V3, w: V3) -> V3 {
    rotation(w)(x)
}

fn rotation(w: V3) -> impl Fn(V3) -> V3 {
    let th2 = dot(w, w);
    let (s, c) = if th2 < 1e-6 {
        (1. - th2 / 6. * (1. - th2 / 20.), 0.5 - th2 / 24. * (1. - th2 / 30.))
    } else {
        let th = th2.sqrt();
        (libm::sin(th) / th, (1. - libm::cos(th)) / th2)
    };
    move |x| {
        let wx = cross(w, x);
        add(x, add(scale(wx, s), scale(cross(w, wx), c)))
    }
}

/// An arc of length h curving by (a, b) along its frame's (u, v): its
/// move and the frame at its end, turned about t x (a u + b v).
#[inline]
pub(super) fn arc_step(f: Frame, a: f64, b: f64, h: f64) -> (V3, Frame) {
    let [t, u, v] = f;
    let k2 = a * a + b * b;
    let th2 = k2 * h * h;
    let (s, c) = if th2 < 1e-6 {
        (h * (1. - th2 / 6. * (1. - th2 / 20.)), h * h * (0.5 - th2 / 24. * (1. - th2 / 30.)))
    } else {
        let k = k2.sqrt();
        (libm::sin(k * h) / k, (1. - libm::cos(k * h)) / k2)
    };
    let w = scale(sub(scale(v, a), scale(u, b)), h);
    (add(scale(t, s), scale(add(scale(u, a), scale(v, b)), c)), f.map(rotation(w)))
}

/// Every sample of the rod, SUB to a piece, with its frame.
pub(super) struct Walk {
    pub(super) points: Vec<V3>,
    pub(super) frames: Vec<Frame>,
}

/// A rod's frame where its free span starts, and the share of each
/// piece run straight after its arc: room for a ribbon to twist, as a
/// ribbon's section turns only along straights.
#[derive(Clone, Copy)]
pub(super) struct Rod {
    pub(super) f0: Frame,
    straight: f64,
}

impl Rod {
    /// Distance s along a piece of length h turning by (a, b) h in all.
    #[inline]
    fn step(&self, f: Frame, a: f64, b: f64, h: f64, s: f64) -> (V3, Frame) {
        let bent = (1. - self.straight) * h;
        let q = 1. / (1. - self.straight);
        if s <= bent {
            return arc_step(f, a * q, b * q, s);
        }
        let (d, g) = arc_step(f, a * q, b * q, bent);
        (add(d, scale(g[0], s - bent)), g)
    }

    pub(super) fn walk(&self, k: &[f64]) -> Walk {
        let n = k.len() / 2;
        let h = 1. / n as f64;
        let mut points = Vec::with_capacity(n * SUB + 1);
        let mut frames = Vec::with_capacity(n * SUB + 1);
        let (mut x, mut f) = ([0.; 3], self.f0);
        points.push(x);
        frames.push(f);
        for c in k.chunks(2) {
            for j in 1..=SUB {
                let (d, g) = self.step(f, c[0], c[1], h, h * j as f64 / SUB as f64);
                points.push(add(x, d));
                frames.push(g);
            }
            (x, f) = (points[points.len() - 1], frames[frames.len() - 1]);
        }
        Walk { points, frames }
    }

    /// How the walk moves with each curvature: a piece's own samples by
    /// differences of its one arc, and all after it turned with its end.
    fn vary(&self, k: &[f64]) -> Vary {
        let h = 2. / k.len() as f64;
        let walk = self.walk(k);
        let ways = (0..k.len())
            .map(|i| {
                let f = walk.frames[i / 2 * SUB];
                let c = [k[i & !1], k[i | 1]];
                let at = |by: f64, j: usize| {
                    let c = if i % 2 == 0 { [c[0] + by, c[1]] } else { [c[0], c[1] + by] };
                    self.step(f, c[0], c[1], h, h * j as f64 / SUB as f64)
                };
                let (a, p) = at(EPS, SUB);
                let (b, q) = at(-EPS, SUB);
                let own = std::array::from_fn(|j| {
                    let (x, y) = if j + 1 == SUB { (a, b) } else { (at(EPS, j + 1).0, at(-EPS, j + 1).0) };
                    scale(sub(x, y), 0.5 / EPS)
                });
                let g = walk.frames[(i / 2 + 1) * SUB];
                let turn = (0..3).fold([0.; 3], |w, a| add(w, scale(cross(g[a], sub(p[a], q[a])), 0.25 / EPS)));
                Way { own, turn }
            })
            .collect();
        Vary { walk, ways }
    }

    pub(super) fn end(&self, k: &[f64]) -> (V3, Frame) {
        let h = 2. / k.len() as f64;
        k.chunks(2).fold(([0.; 3], self.f0), |(x, f), c| {
            let (d, g) = self.step(f, c[0], c[1], h, h);
            (add(x, d), g)
        })
    }
}

/// What one curvature moves: its own piece's samples, and the rate its
/// piece's end turns, all after it with it.
struct Way {
    own: [V3; SUB],
    turn: V3,
}

struct Vary {
    walk: Walk,
    ways: Vec<Way>,
}

impl Vary {
    /// How sample j moves with curvature i.
    fn moves(&self, i: usize, j: usize) -> V3 {
        let end = (i / 2 + 1) * SUB;
        let way = &self.ways[i];
        if j <= end - SUB {
            [0.; 3]
        } else if j <= end {
            way.own[j + SUB - end - 1]
        } else {
            add(way.own[SUB - 1], cross(way.turn, sub(self.walk.points[j], self.walk.points[end])))
        }
    }

    fn end(&self) -> (V3, Frame) {
        (self.walk.points[self.walk.points.len() - 1], self.walk.frames[self.walk.frames.len() - 1])
    }

    /// The goal's five misses, one row per curvature.
    fn jacobian(&self, goal: &Goal) -> Vec<[f64; 5]> {
        let t = self.end().1[0];
        (0..self.ways.len())
            .map(|i| {
                let d = self.moves(i, self.walk.points.len() - 1);
                let dt = cross(self.ways[i].turn, t);
                [d[0], d[1], d[2], dot(dt, goal.across[0]), dot(dt, goal.across[1])]
            })
            .collect()
    }
}

/// Where the rod must end and the tangent it must end on.
#[derive(Clone, Copy)]
pub(super) struct Goal {
    pub(super) at: V3,
    tangent: V3,
    across: [V3; 2],
}

impl Goal {
    fn new(at: V3, tangent: V3) -> Self {
        let t = unit(tangent);
        let helper = if t[0].abs() < 0.6 { [1., 0., 0.] } else { [0., 1., 0.] };
        let e = unit(cross(t, helper));
        Self { at, tangent: t, across: [e, cross(t, e)] }
    }

    fn miss(&self, (x, f): (V3, Frame)) -> [f64; 5] {
        let d = sub(x, self.at);
        [d[0], d[1], d[2], dot(f[0], self.across[0]), dot(f[0], self.across[1])]
    }

    pub(super) fn met(&self, k: &[f64], rod: Rod) -> bool {
        let e = rod.end(k);
        self.miss(e).iter().all(|m| m.abs() < 1e-12) && dot(e.1[0], self.tangent) > 0.
    }
}

/// Gaussian elimination with partial pivoting, row-major n x n.
fn solve(mut m: Vec<f64>, n: usize, mut r: Vec<f64>) -> Option<Vec<f64>> {
    let size = m.iter().fold(0f64, |s, x| s.max(x.abs()));
    for c in 0..n {
        let p = (c..n).max_by(|&i, &j| m[i * n + c].abs().total_cmp(&m[j * n + c].abs()))?;
        if !(m[p * n + c].abs() > 1e-14 * size) {
            return None;
        }
        if p != c {
            for k in 0..n {
                m.swap(p * n + k, c * n + k);
            }
            r.swap(p, c);
        }
        let (above, below) = m.split_at_mut((c + 1) * n);
        let pivot = &above[c * n + c..];
        let inv = 1. / pivot[0];
        let (now, later) = r.split_at_mut(c + 1);
        for (row, r) in below.chunks_exact_mut(n).zip(later) {
            let row = &mut row[c..];
            let f = row[0] * inv;
            if f != 0. {
                row.iter_mut().zip(pivot).for_each(|(x, p)| *x -= f * p);
                *r -= f * now[c];
            }
        }
    }
    for c in (0..n).rev() {
        let s = (c + 1..n).fold(r[c], |s, k| s - m[c * n + k] * r[k]);
        r[c] = s / m[c * n + c];
    }
    r.iter().all(|x| x.is_finite()).then_some(r)
}

/// The least change of curvature that meets the goal: Newton steps of
/// minimum norm, each cut back until it misses by less.
pub(super) fn restore(rod: Rod, mut k: Vec<f64>, goal: &Goal) -> Option<Vec<f64>> {
    let size = |c: &[f64; 5]| c.iter().map(|x| x * x).sum::<f64>();
    let mut c = goal.miss(rod.end(&k));
    for _ in 0..20 {
        if goal.met(&k, rod) {
            return Some(k);
        }
        let j = rod.vary(&k).jacobian(goal);
        let mut jj = vec![0.; 25];
        for col in &j {
            for p in 0..5 {
                for q in 0..5 {
                    jj[p * 5 + q] += col[p] * col[q];
                }
            }
        }
        let y = solve(jj, 5, c.to_vec())?;
        let step: Vec<f64> = j.iter().map(|col| -(0..5).map(|p| col[p] * y[p]).sum::<f64>()).collect();
        let mut alpha = 1.;
        loop {
            let trial: Vec<f64> = k.iter().zip(&step).map(|(k, d)| k + alpha * d).collect();
            let ct = goal.miss(rod.end(&trial));
            if size(&ct) < size(&c) {
                (k, c) = (trial, ct);
                break;
            }
            alpha *= 0.5;
            if alpha < 1. / 64. {
                return None;
            }
        }
    }
    None
}

/// Carry the rod's end from where the guess leaves it to the goal.
pub(super) fn reach(rod: Rod, k: Vec<f64>, goal: &Goal) -> Option<Vec<f64>> {
    let (x0, g0) = rod.end(&k);
    let t0 = g0[0];
    let turn = cross(t0, goal.tangent);
    let angle = libm::atan2(norm(turn), dot(t0, goal.tangent));
    let axis = if norm(turn) > 1e-9 { unit(turn) } else { g0[1] };
    let most = 1. / STEPS as f64;
    let (mut k, mut s, mut step) = (k, 0., most);
    while s < 1. {
        let next = (s + step).min(1.);
        let g = if next >= 1. { *goal } else { Goal::new(add(x0, scale(sub(goal.at, x0), next)), rotate(t0, scale(axis, angle * next))) };
        match restore(rod, k.clone(), &g) {
            Some(r) => (k, s, step) = (r, next, (step * 2.).min(most)),
            None if step > 1e-3 => step *= 0.5,
            None => return None,
        }
    }
    Some(k)
}

/// The energy of one rod: bending, curvature past the limit, the load,
/// obstacles closer than the margin, and the formation if in a bundle.
struct Shape<'a> {
    router: &'a Router,
    fields: Vec<&'a Tape>,
    rod: Rod,
    origin: V3,
    length: f64,
    load: V3,
    limit: f64,
    reach: f64,
    margin: f64,
    weight: f64,
    formation: Option<&'a [Place]>,
    /// The far socket's row, for a centreline, and the roll its own is
    /// counted near: its roll costs TWIST.
    row: Option<(V3, f64)>,
}

/// Where a bundle's wire belongs at a sample, and the row, depth and
/// tangent directions there.
pub(super) struct Place {
    pub(super) at: V3,
    pub(super) axes: [V3; 3],
}

impl Place {
    fn misses(&self, x: V3) -> [f64; 3] {
        let d = sub(x, self.at);
        std::array::from_fn(|i| dot(d, self.axes[i]))
    }
}

/// How far a row is turned from a frame's own about its tangent: of the
/// turns that end alike, the nearest to `near`.
pub(super) fn rolled([t, u, _]: Frame, row: V3, near: f64) -> f64 {
    let r = libm::atan2(dot(cross(u, row), t), dot(u, row));
    r + std::f64::consts::TAU * ((near - r) / std::f64::consts::TAU).round()
}

impl Shape<'_> {
    /// The samples nearer an obstacle than the margin: which, how free in
    /// units of the free length, and of which obstacle.
    fn clearances(&self, points: &[V3]) -> Vec<(usize, f64, &Tape)> {
        if self.fields.is_empty() {
            return Vec::new();
        }
        let at: Vec<V3> = points.iter().map(|&x| add(self.origin, scale(x, self.length))).collect();
        let mut least = vec![(f64::INFINITY, 0); at.len()];
        let mut values = Vec::with_capacity(at.len());
        for (k, f) in self.fields.iter().enumerate() {
            values.clear();
            eval::eval_points(f, &self.router.ctx, &at, &mut values);
            for (l, &v) in least.iter_mut().zip(&values) {
                if v < l.0 {
                    *l = (v, k);
                }
            }
        }
        (least.into_iter().enumerate()).map(|(j, (d, k))| (j, (d - self.reach) / self.length, self.fields[k])).filter(|x| x.1 < self.margin).collect()
    }

    fn weights(n: usize) -> impl Fn(usize) -> f64 {
        let hs = 1. / (n * SUB) as f64;
        move |j| if j == 0 || j == n * SUB { 0.5 * hs } else { hs }
    }

    fn energy(&self, k: &[f64]) -> f64 {
        let n = k.len() / 2;
        let h = 1. / n as f64;
        let w = Self::weights(n);
        let mut e = 0.;
        for c in k.chunks(2) {
            let kap = libm::hypot(c[0], c[1]);
            e += h * (kap * kap + OVER * self.limit * self.limit * (kap / self.limit - SNUG).max(0.).powi(3));
        }
        let points = self.rod.walk(k).points;
        for (j, d, _) in self.clearances(&points) {
            e += self.weight / self.margin * w(j) * (self.margin - d).powi(3);
        }
        for (j, &x) in points.iter().enumerate() {
            e -= LOAD * w(j) * dot(self.load, x);
            if let Some(f) = self.formation {
                let d = f[j].misses(x);
                e += w(j) * (0..3).map(|i| FORMATION[i] * d[i] * d[i]).sum::<f64>();
            }
        }
        e + self.roll(k).map_or(0., |r| TWIST * r * r)
    }

    /// How far the far row is turned from the carried frame, about the tangent.
    fn roll(&self, k: &[f64]) -> Option<f64> {
        let (row, near) = self.row?;
        Some(rolled(self.rod.end(k).1, row, near))
    }

    /// The gradient and Gauss-Newton Hessian of the energy.
    fn model(&self, k: &[f64], vary: &Vary) -> (Vec<f64>, Vec<f64>) {
        let m = k.len();
        let n = m / 2;
        let h = 1. / n as f64;
        let w = Self::weights(n);
        let base = &vary.walk;
        let mut g = vec![0.; m];
        let mut hm = vec![0.; m * m];
        // A sample moves with the curvatures before it alone, and what comes of it is the same either side of the diagonal:
        // it is worked out below that, each piece's own four whole, and laid over at the end.
        let rank = |g: &mut [f64], hm: &mut [f64], row: &[f64], r: f64| {
            for (i, &own) in row.iter().enumerate().filter(|(_, x)| **x != 0.) {
                g[i] += 2. * r * own;
                let to = i | 1;
                for (h, x) in hm[i * m..=i * m + to].iter_mut().zip(&row[..=to]) {
                    *h += 2. * own * x;
                }
            }
        };
        for i in 0..m {
            g[i] += 2. * h * k[i];
            hm[i * m + i] += 2. * h;
        }
        let mut row = vec![0.; m];
        // P = c (rho - SNUG)^3 in rho = |K| / limit: its exact gradient and
        // Hessian, along K and across it.
        for i in 0..n {
            let kap = libm::hypot(k[2 * i], k[2 * i + 1]);
            let over = kap / self.limit - SNUG;
            if over > 0. {
                let c = h * OVER * self.limit * self.limit;
                let u = [k[2 * i] / kap, k[2 * i + 1] / kap];
                let along = 6. * c * over / (self.limit * self.limit);
                let slope = 3. * c * over * over / self.limit;
                for p in 0..2 {
                    g[2 * i + p] += slope * u[p];
                    for q in 0..2 {
                        let eye = if p == q { 1. } else { 0. };
                        hm[(2 * i + p) * m + 2 * i + q] += along * u[p] * u[q] + slope / kap * (eye - u[p] * u[q]);
                    }
                }
            }
        }
        for (j, d, f) in self.clearances(&base.points) {
            let [_, gx, gy, gz] = eval::eval_grad(f, &self.router.ctx, add(self.origin, scale(base.points[j], self.length)));
            let s = (self.weight / self.margin * w(j)).sqrt();
            let deep = self.margin - d;
            row.iter_mut().enumerate().for_each(|(i, x)| *x = -1.5 * s * deep.sqrt() * dot([gx, gy, gz], vary.moves(i, j)));
            rank(&mut g, &mut hm, &row, s * libm::pow(deep, 1.5));
        }
        // Keep only one sample's derivatives. Curvatures past its piece don't move it.
        let mut dp = vec![[0.; 3]; m];
        for (j, &x) in base.points.iter().enumerate() {
            let moves = &mut dp[..2 * j.div_ceil(SUB)];
            moves.iter_mut().enumerate().for_each(|(i, d)| *d = vary.moves(i, j));
            g.iter_mut().zip(moves.iter()).for_each(|(g, d)| *g -= LOAD * w(j) * dot(self.load, *d));
            if let Some(f) = self.formation {
                let d = f[j].misses(x);
                for c in 0..3 {
                    let s = (FORMATION[c] * w(j)).sqrt();
                    row.iter_mut().zip(moves.iter()).for_each(|(x, d)| *x = s * dot(*d, f[j].axes[c]));
                    rank(&mut g, &mut hm, &row[..moves.len()], s * d[c]);
                }
            }
        }
        if let Some((to, near)) = self.row {
            let [t, u, _] = vary.end().1;
            let (over, along) = (dot(cross(u, to), t), dot(u, to));
            let s = TWIST.sqrt() / (over * over + along * along);
            for i in 0..m {
                let w = vary.ways[i].turn;
                let (du, dt) = (cross(w, u), cross(w, t));
                row[i] = s * (along * (dot(cross(du, to), t) + dot(cross(u, to), dt)) - over * dot(du, to));
            }
            rank(&mut g, &mut hm, &row, TWIST.sqrt() * rolled([t, u, u], to, near));
        }
        for i in 0..m {
            for j in 0..i & !1 {
                hm[j * m + i] = hm[i * m + j];
            }
        }
        (g, hm)
    }

    /// The second derivatives Gauss-Newton leaves out: of the load, and
    /// of the goal under its multipliers, which grow with the tension: of
    /// S = mu . miss - load . sum of samples. A curvature turns all after
    /// its piece as one, a later curvature's effects with it, so only a
    /// piece's own pair needs differences, of its one arc.
    fn add_curvature(&self, k: &[f64], mu: &[f64], goal: &Goal, vary: &Vary, h: &mut [f64]) {
        const E2: f64 = 1e-4;
        let m = k.len();
        let step = 2. / m as f64;
        let w = Self::weights(m / 2);
        let (points, frames) = (&vary.walk.points, &vary.walk.frames);
        let (x_end, [t_end, ..]) = vary.end();
        let pull = [mu[0], mu[1], mu[2]];
        let bias = add(scale(goal.across[0], mu[3]), scale(goal.across[1], mu[4]));
        let load = scale(self.load, LOAD);
        // The samples past the piece: their weight, and it times where they are.
        let (mut mass, mut moment) = (0., [0.; 3]);
        for p in (0..m / 2).rev() {
            let (at, end) = (p * SUB, (p + 1) * SUB);
            let arm = sub(moment, scale(points[end], mass));
            for j in 2 * p..2 * p + 2 {
                let way = &vary.ways[j];
                let last = way.own[SUB - 1];
                let own = (0..SUB).fold([0.; 3], |v, s| add(v, scale(way.own[s], w(at + 1 + s))));
                let sum = add(own, add(scale(last, mass), cross(way.turn, arm)));
                let tip = add(last, cross(way.turn, sub(x_end, points[end])));
                // u . (w_i x v) = w_i . (v x u)
                let couple = sub(add(cross(tip, pull), cross(cross(way.turn, t_end), bias)), cross(sum, load));
                for i in 0..2 * p {
                    let v = dot(vary.ways[i].turn, couple);
                    h[i * m + j] += v;
                    h[j * m + i] += v;
                }
            }
            let g = frames[end];
            let within = |v: V3| g.map(|a| dot(a, v));
            let (tip, tangent, arm) = (within(sub(x_end, points[end])), within(t_end), within(arm));
            let s = |da: f64, db: f64| {
                let to = |j: usize| self.rod.step(frames[at], k[2 * p] + da, k[2 * p + 1] + db, step, step * j as f64 / SUB as f64);
                let (d, g) = to(SUB);
                let out = |v: V3| add(scale(g[0], v[0]), add(scale(g[1], v[1]), scale(g[2], v[2])));
                let own: f64 = (1..=SUB).map(|j| w(at + j) * dot(load, if j == SUB { d } else { to(j).0 })).sum();
                dot(pull, add(d, out(tip))) + dot(bias, out(tangent)) - own - dot(load, add(scale(d, mass), out(arm)))
            };
            let here = s(0., 0.);
            let twice = |a: f64, b: f64| (s(a, b) - 2. * here + s(-a, -b)) / (E2 * E2);
            h[2 * p * m + 2 * p] += twice(E2, 0.);
            h[(2 * p + 1) * m + 2 * p + 1] += twice(0., E2);
            let v = (s(E2, E2) - s(E2, -E2) - s(-E2, E2) + s(-E2, -E2)) / (4. * E2 * E2);
            h[2 * p * m + 2 * p + 1] += v;
            h[(2 * p + 1) * m + 2 * p] += v;
            for j in at + 1..=end {
                mass += w(j);
                moment = add(moment, scale(points[j], w(j)));
            }
        }
    }

    /// Descend the energy on the rods that meet the goal by Newton steps
    /// in its tangent space, damped where the energy is not convex there,
    /// each step restored onto the goal.
    fn settle(&self, mut k: Vec<f64>, goal: &Goal) -> Vec<f64> {
        let m = k.len();
        let size = m + 5;
        let mut e = self.energy(&k);
        let mut damping = 1e-8;
        let mut mu = vec![0.; 5];
        'outer: for _ in 0..100 {
            let vary = self.rod.vary(&k);
            let (g, mut hm) = self.model(&k, &vary);
            self.add_curvature(&k, &mu, goal, &vary, &mut hm);
            let jc = vary.jacobian(goal);
            let c = goal.miss(vary.end());
            loop {
                let mut a = vec![0.; size * size];
                let mut r = vec![0.; size];
                for i in 0..m {
                    a[i * size..i * size + m].copy_from_slice(&hm[i * m..(i + 1) * m]);
                    a[i * size + i] += damping * (1. + hm[i * m + i].abs());
                    for p in 0..5 {
                        a[i * size + m + p] = jc[i][p];
                        a[(m + p) * size + i] = jc[i][p];
                    }
                    r[i] = -g[i];
                }
                for p in 0..5 {
                    r[m + p] = -c[p];
                }
                let Some(x) = solve(a, size, r) else {
                    break 'outer;
                };
                let d = &x[..m];
                let slope: f64 = g.iter().zip(d).map(|(g, d)| g * d).sum();
                if d.iter().all(|d| d.abs() < 1e-10) || (slope <= 0. && slope > -1e-15 * (1. + e.abs())) {
                    break 'outer;
                }
                // Not downhill: the step went where the energy is concave.
                if slope > 0. {
                    damping = damping * 10. + 1e-6;
                    if damping > 1e6 {
                        break 'outer;
                    }
                    continue;
                }
                let mut alpha = 1.;
                while alpha > 1e-3 {
                    let trial: Vec<f64> = k.iter().zip(d).map(|(k, d)| k + alpha * d).collect();
                    if let Some(t) = restore(self.rod, trial, goal) {
                        let et = self.energy(&t);
                        if et <= e + 1e-4 * alpha * slope {
                            (k, e) = (t, et);
                            mu = x[m..].to_vec();
                            damping = if alpha == 1. { (damping * 0.1).max(1e-12) } else { damping * 4. };
                            continue 'outer;
                        }
                    }
                    alpha *= 0.5;
                }
                damping = damping * 10. + 1e-6;
                if damping > 1e6 {
                    break 'outer;
                }
            }
        }
        k
    }
}

/// One conductor's span between the ends of its leads.
pub(super) struct Span {
    start: V3,
    origin: V3,
    pub(super) rod: Rod,
    pub(super) length: f64,
    pub(super) goal: Goal,
    finish: V3,
}

impl Span {
    pub(super) fn new(a: Port, b: Port, offset: f64, lead: (f64, f64), length: f64, straight: f64) -> Self {
        let start = add(a.point, scale(a.row, offset));
        let finish = add(b.point, scale(b.row, offset));
        let origin = add(start, scale(a.exit, lead.0));
        let free = length - lead.0 - lead.1;
        let at = scale(sub(add(finish, scale(b.exit, lead.1)), origin), 1. / free);
        let rod = Rod { f0: [a.exit, a.row, cross(a.exit, a.row)], straight };
        Self { start, origin, rod, length: free, goal: Goal::new(at, scale(b.exit, -1.)), finish }
    }

    pub(super) fn world(&self, x: V3) -> V3 {
        add(self.origin, scale(x, self.length))
    }

    /// The largest mean curvature a piece may take within the bend radius.
    pub(super) fn limit(&self, bend: f64) -> f64 {
        (1. - self.rod.straight) * self.length / bend
    }

    /// The lead, each piece's arc and straight, the lead: exact lines and arcs.
    pub(super) fn pieces(&self, k: &[f64]) -> Vec<Piece> {
        let h = 2. / k.len() as f64;
        let bent = (1. - self.rod.straight) * h;
        let mut path = vec![Piece { a: self.start, b: self.origin, arc: None }];
        let (mut x, mut f) = ([0.; 3], self.rod.f0);
        for c in k.chunks(2) {
            let (d, g) = self.rod.step(f, c[0], c[1], h, bent);
            let (a, b) = (self.world(x), self.world(add(x, d)));
            let kap = libm::hypot(c[0], c[1]) / (1. - self.rod.straight);
            path.push(if kap * bent < 1e-9 {
                Piece { a, b, arc: None }
            } else {
                let n = scale(add(scale(f[1], c[0]), scale(f[2], c[1])), 1. / libm::hypot(c[0], c[1]));
                let r = self.length / kap;
                Piece { a, b, arc: Some((add(a, scale(n, r)), cross(f[0], n), r, kap * bent)) }
            });
            (x, f) = (add(x, d), g);
            if self.rod.straight > 0. {
                let d = scale(f[0], h - bent);
                path.push(Piece { a: self.world(x), b: self.world(add(x, d)), arc: None });
                x = add(x, d);
            }
        }
        path.push(Piece { a: self.world(x), b: self.finish, arc: None });
        path
    }
}

/// The guide's turning, stretched or squeezed onto n equal pieces, plus a
/// first buckling mode toward the load sized for the slack.
fn guess(guide: &[Piece], lead: (f64, f64), f0: Frame, n: usize, load: V3, slack: f64) -> Vec<f64> {
    let total: f64 = guide.iter().map(|p| p.length()).sum();
    let span = (total - lead.0 - lead.1).max(1e-9);
    let h = 1. / n as f64;
    let turning = |s0: f64, s1: f64| {
        let mut at = 0.;
        let mut w = [0.; 3];
        for p in guide {
            let (lo, hi) = (s0.max(at), s1.min(at + p.length()));
            if let Some((_, axis, r, _)) = p.arc
                && hi > lo
            {
                w = add(w, scale(axis, (hi - lo) / r));
            }
            at += p.length();
        }
        w
    };
    let amp = (4. * std::f64::consts::PI * slack.max(1e-4).sqrt()).min(3. * std::f64::consts::PI);
    let mut f = f0;
    let mut k = Vec::with_capacity(2 * n);
    for i in 0..n {
        let s0 = lead.0 + span * i as f64 * h;
        let [t, u, v] = f;
        let side = sub(load, scale(t, dot(t, load)));
        let up = if norm(side) > 1e-6 { unit(side) } else { u };
        let bow = scale(cross(t, up), amp * h * libm::cos(2. * std::f64::consts::PI * (i as f64 + 0.5) * h));
        let w = add(turning(s0, s0 + span * h), bow);
        let w = sub(w, scale(t, dot(t, w)));
        let (a, b) = (dot(w, v) / h, -dot(w, u) / h);
        k.extend([a, b]);
        f = arc_step(f, a, b, h).1;
    }
    k
}

/// How far a bundle's row turns from the centreline's carried frame at
/// each sample: the far socket's roll, eased in over a window placed so
/// that the curvature across the row sums to zero. Then a wire offset
/// along the row is as long as the centreline, to first order, and every
/// wire can keep its place in the row at one length.
fn twist(k: &[f64], roll: f64) -> Vec<f64> {
    let across = |c: f64| across(k, &ease(k.len() / 2, roll, c, 2. * c.min(1. - c)));
    let grid: Vec<f64> = (0..=28).map(|i| 0.15 + 0.7 * i as f64 / 28.).collect();
    let values: Vec<f64> = grid.iter().map(|&c| across(c)).collect();
    // Where nothing turns across the row, centre the twist.
    let best = if values.iter().all(|v| v.abs() < 1e-12) { 0.5 } else { grid.iter().zip(&values).min_by(|a, b| a.1.abs().total_cmp(&b.1.abs())).map_or(0.5, |(c, _)| *c) };
    let mut roots = Vec::new();
    for i in 1..grid.len() {
        if (values[i - 1] < 0.) != (values[i] < 0.) {
            let (mut lo, mut hi, flo) = (grid[i - 1], grid[i], values[i - 1]);
            for _ in 0..40 {
                let mid = 0.5 * (lo + hi);
                if (across(mid) < 0.) == (flo < 0.) { lo = mid } else { hi = mid }
            }
            roots.push(0.5 * (lo + hi));
        }
    }
    let c = roots.into_iter().min_by(|x, y| (x - 0.5).abs().total_cmp(&(y - 0.5).abs())).unwrap_or(best);
    ease(k.len() / 2, roll, c, 2. * c.min(1. - c))
}

/// The roll at each sample, eased in over a window `w` wide about c.
fn ease(n: usize, roll: f64, c: f64, w: f64) -> Vec<f64> {
    let total = n * SUB;
    (0..=total)
        .map(|j| {
            let u = ((j as f64 / total as f64 - c) / w + 0.5).clamp(0., 1.);
            roll * u * u * (3. - 2. * u)
        })
        .collect()
}

/// The curvature across the row, summed along the run.
fn across(k: &[f64], turn: &[f64]) -> f64 {
    let weight = Shape::weights(k.len() / 2);
    (turn.iter().enumerate())
        .map(|(j, &t)| {
            let i = (j.max(1) - 1) / SUB;
            weight(j) * (k[2 * i] * libm::cos(t) + k[2 * i + 1] * libm::sin(t))
        })
        .sum()
}

/// `twist` for a cable followed as it moves: its window's centre slides
/// from where it was at the pose before to the nearest that trades the
/// curvature across the row against keeping to the middle. A root of that
/// curvature comes and goes as the shape changes; this least does not jump.
pub(super) fn twist_from(k: &[f64], roll: f64, from: f64) -> (Vec<f64>, f64) {
    // As wide as fits in the run, without the corner a least has at 1/2.
    let window = |c: f64| 2. * libm::pow(c.powi(-4) + (1. - c).powi(-4), -0.25);
    let turned = |c: f64| ease(k.len() / 2, roll, c, window(c));
    let cost = |c: f64| across(k, &turned(c)).powi(2) + 0.1 * (c - 0.5).powi(2);
    let golden = 0.5 * (5f64.sqrt() - 1.);
    let mut c = from;
    for _ in 0..12 {
        let (mut lo, mut hi) = ((c - 0.06).max(0.15), (c + 0.06).min(0.85));
        let span = (lo, hi);
        for _ in 0..36 {
            let (x, y) = (hi - golden * (hi - lo), lo + golden * (hi - lo));
            if cost(x) < cost(y) { hi = y } else { lo = x }
        }
        c = 0.5 * (lo + hi);
        if (c - span.0).abs() > 1e-6 && (c - span.1).abs() > 1e-6 {
            break;
        }
    }
    (turned(c), c)
}

pub fn path_length(path: &[Piece]) -> f64 {
    path.iter().map(|p| p.length()).sum()
}

/// A cable laid out: its pieces, and the curvatures of the centreline and
/// of each wire they were made of, bowing toward `load` and settled at a
/// `round`'s margin.
pub(super) struct Rods {
    pub(super) paths: Vec<Vec<Piece>>,
    pub(super) centre: Vec<f64>,
    pub(super) wires: Vec<Vec<f64>>,
    pub(super) roll: f64,
    pub(super) round: i32,
}

/// The rounds a layout settles in, each pushed further off the obstacles.
pub(super) const ROUNDS: i32 = 3;

impl Router {
    /// Settle one rod: k at its least energy that meets its goal.
    pub(super) fn settle(&self, s: &Span, k: &[f64], round: i32, load: V3, reach: f64, formation: Option<&[Place]>, row: Option<(V3, f64)>) -> Vec<f64> {
        let margin = (0.5 * (self.radius + self.gap)).max(0.05) * 3f64.powi(round);
        let points = s.rod.walk(k).points;
        Shape {
            router: self,
            fields: self.near(s, &points, reach + margin),
            rod: s.rod,
            origin: s.origin,
            length: s.length,
            load,
            limit: s.limit(self.bend),
            reach,
            margin: margin / s.length,
            weight: 1e6 * 10f64.powi(round),
            formation,
            row,
        }
        .settle(k.to_vec(), &s.goal)
    }

    /// Each sample's place for the wire `offset` along the row: the
    /// centreline's, carried round the bends and turned by `turn`.
    pub(super) fn places(centre: &Span, w: &Walk, turn: &[f64], s: &Span, offset: f64) -> Vec<Place> {
        (w.points.iter().zip(&w.frames).zip(turn))
            .map(|((&p, f), t)| {
                let (sin, cos) = libm::sincos(*t);
                let row = add(scale(f[1], cos), scale(f[2], sin));
                let at = scale(sub(add(centre.world(p), scale(row, offset)), s.origin), 1. / s.length);
                Place { at, axes: [row, cross(f[0], row), f[0]] }
            })
            .collect()
    }

    /// Nearby obstacles for the penalties: those the interval bound cannot
    /// put beyond the margin of a generous box about the rod.
    fn near(&self, span: &Span, points: &[V3], pad: f64) -> Vec<&Tape> {
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for &x in points {
            let p = span.world(x);
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        let pad = pad + 0.25 * span.length;
        let bounds: [I; 3] = std::array::from_fn(|i| I::new(lo[i] - pad, hi[i] + pad));
        let mut slots = Vec::new();
        self.fields
            .iter()
            .filter(|f| eval::eval_interval_plain_in(f, &self.ctx, bounds, None, &mut slots).lo <= pad && eval::eval_interval(f, &self.ctx, bounds, None).lo <= pad)
            .map(|f| f.as_ref())
            .collect()
    }

    /// Pieces enough that none turns a radian at the bend limit, up to 48,
    /// past which a piece may turn up to 2.5 radians (its bounds need under pi).
    /// None past MOST_ARCS: each is a curvature of a dense solve, cubic in them.
    /// Never fewer than `least`.
    fn arcs(&self, free: f64, straight: f64, least: usize) -> Option<usize> {
        let turn = free * (1. - straight) / self.bend;
        let most = (turn / 2.5).ceil();
        if !(most <= MOST_ARCS as f64) {
            return None;
        }
        Some((turn.ceil().min(48.) as usize).clamp(least, 48).max(most as usize))
    }

    /// The directions the slack may bow, preferred first: the bias across
    /// the span, then around it, as the detours are tried.
    pub(super) fn loads(&self, a: Port, b: Port, bias: V3) -> Vec<V3> {
        let along = unit(sub(b.point, a.point));
        let side = cross(along, bias);
        let side = if norm(side) > 1e-9 { unit(side) } else { unit(cross(along, a.row)) };
        let up = unit(cross(side, along));
        let neg = |v: V3| scale(v, -1.);
        vec![up, side, neg(side), neg(up), unit(add(up, side)), unit(sub(up, side)), unit(sub(side, up)), neg(unit(add(up, side)))]
    }

    /// Lay every conductor at this length, bowing toward load.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lay(&self, a: Port, b: Port, guide: &[Piece], count: usize, pitch: f64, length: f64, load: V3, straight: f64, least: usize) -> Result<Rods, Why> {
        let lead = (a.lead.max(self.radius), b.lead.max(self.radius));
        let offset = |i: usize| pitch * (i as f64 - (count - 1) as f64 / 2.);
        let spans: Vec<Span> = (0..count).map(|i| Span::new(a, b, offset(i), lead, length, straight)).collect();
        let centre = Span::new(a, b, 0., lead, length, straight);
        if spans.iter().chain([&centre]).any(|s| !(s.length > 0.) || !(norm(s.goal.at) < 1. - 1e-9)) {
            return Err(Why::Short);
        }
        let n = self.arcs(centre.length, straight, least).ok_or(Why::Long)?;
        let slack = (length - path_length(guide)) / centre.length;
        let mut kc = reach(centre.rod, guess(guide, lead, centre.rod.f0, n, load, slack), &centre.goal).ok_or(Why::Reach)?;
        let half = if count > 1 { offset(count - 1) } else { 0. };
        let mut ks: Vec<Vec<f64>> = Vec::new();
        for round in 0..ROUNDS {
            kc = self.settle(&centre, &kc, round, load, self.radius + self.gap + half, None, Some((b.row, 0.)));
            // Each wire's place: the centreline offset along its row, carried
            // round the bends. Near half a turn the row may roll either way.
            let w = centre.rod.walk(&kc);
            let last = w.frames[w.frames.len() - 1];
            let roll = rolled(last, b.row, 0.);
            let rolls = match count {
                1 => vec![0.],
                _ if roll.abs() > std::f64::consts::FRAC_PI_2 => vec![roll, roll - std::f64::consts::TAU.copysign(roll)],
                _ => vec![roll],
            };
            let mut blocked = false;
            for roll in rolls {
                ks = if count == 1 {
                    vec![kc.clone()]
                } else {
                    use rayon::prelude::*;
                    let turn = twist(&kc, roll);
                    let previous = std::mem::take(&mut ks);
                    let solved: Option<Vec<Vec<f64>>> = (0..count)
                        .into_par_iter()
                        .map(|i| {
                            let s = &spans[i];
                            let place = Self::places(&centre, &w, &turn, s, offset(i));
                            let k = reach(s.rod, previous.get(i).cloned().unwrap_or_else(|| kc.clone()), &s.goal)?;
                            Some(self.settle(s, &k, round, load, self.radius + self.gap, Some(&place), None))
                        })
                        .collect();
                    solved.ok_or(Why::Reach)?
                };
                let paths: Vec<Vec<Piece>> = spans.iter().zip(&ks).map(|(s, k)| s.pieces(k)).collect();
                match self.checked(&paths, a, b, pitch, Some(length)) {
                    Ok(()) => return Ok(Rods { paths, centre: kc, wires: ks, roll, round }),
                    // Rolled the other way they may lie apart.
                    Err(Why::Crowded) => ks.clear(),
                    Err(Why::Blocked) => {
                        blocked = true;
                        break;
                    }
                    Err(why) => return Err(why),
                }
            }
            if !blocked {
                return Err(Why::Crowded);
            }
        }
        Err(Why::Blocked)
    }

    /// Without a clear shortest route, guide the rod by the rounded
    /// corners a detour-free candidate would take.
    fn guide(&self, a: Port, b: Port) -> Vec<Piece> {
        let p = add(a.point, scale(a.exit, a.lead + self.bend));
        let q = add(b.point, scale(b.exit, b.lead + self.bend));
        rounded(&[a.point, p, q, b.point], a, b, self.bend).unwrap_or_else(|| vec![Piece { a: a.point, b: b.point, arc: None }])
    }

    /// What guides a cable: its clear corridor. A bundle by one wire as wide
    /// as its row: straight wherever that is clear, as the wires' own
    /// corridor need not be.
    pub(super) fn guided(&self, a: Port, b: Port, corridor: Option<&[Vec<Piece>]>, count: usize, pitch: f64, bias: V3) -> Vec<Piece> {
        let centre = if count == 1 {
            corridor.map(|c| c[0].clone())
        } else {
            let half = pitch * (count - 1) as f64 / 2.;
            let wide = Router {
                fields: self.fields.clone(),
                ctx: self.ctx.clone(),
                radius: self.radius + half,
                gap: self.gap,
                bend: self.bend.max(self.radius + half + 1e-6),
                by_solid: self.by_solid,
            };
            wide.route(a, b, 1, 0., bias).map(|c| c[0].clone())
        };
        centre.unwrap_or_else(|| self.guide(a, b))
    }

    /// Whether a conductor's straight lead meets an obstacle, which no length or slack can help.
    pub(super) fn leads_blocked(&self, a: Port, b: Port, count: usize, pitch: f64) -> bool {
        let lead = (a.lead.max(self.radius), b.lead.max(self.radius));
        let leads: Vec<Vec<Piece>> = (0..count)
            .map(|i| {
                let s = Span::new(a, b, pitch * (i as f64 - (count - 1) as f64 / 2.), lead, 1., 0.);
                vec![Piece { a: s.start, b: s.origin, arc: None }, Piece { a: add(s.finish, scale(b.exit, lead.1)), b: s.finish, arc: None }]
            })
            .collect();
        self.blocked_in(&leads, &mut Vec::new(), &mut Vec::new()).is_some()
    }

    /// A bought length, laid out, or why not: too short, with the least
    /// length found to lay out, or the slack's trouble and the shortest
    /// clear route found.
    pub(super) fn fixed(&self, a: Port, b: Port, corridor: Option<&[Vec<Piece>]>, count: usize, pitch: f64, bias: V3, length: f64) -> Result<Vec<Vec<Piece>>, (Why, Option<f64>)> {
        let lead = (a.lead.max(self.radius), b.lead.max(self.radius));
        let offset = |i: usize| pitch * (i as f64 - (count - 1) as f64 / 2.);
        if self.arcs(length - lead.0 - lead.1, if count == 1 { STRAIGHT } else { 0. }, 16).is_none() {
            return Err((Why::Long, None));
        }
        if self.leads_blocked(a, b, count, pitch) {
            return Err((Why::Leads, None));
        }
        // A clear route already this long is the cable pulled taut.
        if let Some(c) = corridor
            && c.iter().all(|p| (path_length(p) - length).abs() < 1e-9 * length)
        {
            return Ok(c.to_vec());
        }
        let guide = self.guided(a, b, corridor, count, pitch, bias);
        // A lone path may be a ribbon: give it straights to twist along.
        let (straight, least) = if count == 1 { (STRAIGHT, 16) } else { (0., 24) };
        let lay = |l: f64, load: V3| self.lay(a, b, &guide, count, pitch, l, load, straight, least);
        let loads = self.loads(a, b, bias);
        let mut first = None;
        for &load in &loads {
            match lay(length, load) {
                Ok(rods) => return Ok(rods.paths),
                Err(why) => {
                    first.get_or_insert(why);
                    if why == Why::Short {
                        break;
                    }
                }
            }
        }
        let found = corridor.map(|c| c.iter().map(|p| path_length(p)).fold(0., f64::max));
        let why = first.unwrap_or(Why::Reach);
        // A length is too short if a longer one lays out. Past a clear
        // route, or with none, the slack's own trouble is likelier: try
        // only the preferred bow, from just past this length.
        let short = why == Why::Short || found.is_some_and(|f| length < f);
        let taut = (0..count)
            .map(|i| {
                let s = Span::new(a, b, offset(i), lead, 1., 0.);
                lead.0 + lead.1 + norm(sub(add(s.finish, scale(b.exit, lead.1)), s.origin))
            })
            .fold(0., f64::max);
        let tried = if short { &loads[..] } else { &loads[..1] };
        let fits = |l: f64| tried.iter().copied().find(|&d| lay(l, d).is_ok());
        let mut hi = if short { found.unwrap_or(0.).max(taut).max(length) } else { length };
        let mut load = None;
        for _ in 0..10 {
            hi = hi * 1.02 + 0.2;
            load = fits(hi);
            if load.is_some() {
                break;
            }
        }
        let Some(load) = load else { return Err((why, found)) };
        let mut lo = length;
        // Halving to 0.01 mm: at most 64 steps, and none where the two sides
        // are adjacent doubles (a length past 4e13 mm).
        for _ in 0..64 {
            let mid = 0.5 * (lo + hi);
            if !(hi - lo > 0.01) || mid <= lo || mid >= hi {
                break;
            }
            if lay(mid, load).is_ok() {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        Err((Why::Short, Some(hi)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: V3 = [0., 0., 1.];

    fn router(radius: f64, gap: f64, bend: f64) -> Router {
        Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius, gap, bend, by_solid: false }
    }

    fn port(point: V3, exit: V3, row: V3) -> Port {
        let exit = unit(exit);
        Port { point, exit, lead: 4., row: unit(sub(row, scale(exit, dot(row, exit)))) }
    }

    /// The far socket of a board that slides in 40 mm, 20 out to the side
    /// and back, 10 up, and turns 30 degrees about z, 20 about y and rolls 60.
    fn moving(tau: f64) -> Port {
        let (yaw, pitch, roll) = ((30. * tau).to_radians(), (20. * tau).to_radians(), (60. * tau).to_radians());
        let exit = add(scale([-libm::cos(yaw), -libm::sin(yaw), 0.], libm::cos(pitch)), [0., 0., -libm::sin(pitch)]);
        let r0 = unit(cross(exit, UP));
        let row = add(scale(r0, libm::cos(roll)), scale(cross(exit, r0), libm::sin(roll)));
        port([100. - 40. * tau, 20. * libm::sin(std::f64::consts::PI * tau), 10. * tau], exit, row)
    }

    fn lay(r: &Router, a: Port, b: Port, count: usize, pitch: f64, length: f64) -> Result<Vec<Vec<Piece>>, (Why, Option<f64>)> {
        let corridor = r.route(a, b, count, pitch, UP);
        r.fixed(a, b, corridor.as_deref(), count, pitch, UP, length)
    }

    /// Each wire is the length, from its pin to its pin, leaving and
    /// meeting the leads, tangent throughout, no bend under the radius.
    fn check(router: &Router, a: Port, b: Port, paths: &[Vec<Piece>], length: f64, pitch: f64) {
        let count = paths.len();
        for (i, path) in paths.iter().enumerate() {
            let d = pitch * (i as f64 - (count - 1) as f64 / 2.);
            let total = path_length(path);
            assert!((total - length).abs() < 1e-6, "conductor {i} measures {total}, not {length}");
            assert!(norm(sub(path[0].a, add(a.point, scale(a.row, d)))) < 1e-9);
            assert!(norm(sub(path[path.len() - 1].b, add(b.point, scale(b.row, d)))) < 1e-9);
            let mut tangent = a.exit;
            let mut point = path[0].a;
            for p in path {
                assert!(norm(sub(p.a, point)) < 1e-8, "pieces meet");
                let (t0, t1) = match p.arc {
                    Some((c, n, r, angle)) => {
                        assert!(r >= router.bend * (1. - 1e-9), "radius {r}");
                        assert!(angle < std::f64::consts::PI);
                        (unit(cross(n, sub(p.a, c))), unit(cross(n, sub(p.b, c))))
                    }
                    None => (unit(sub(p.b, p.a)), unit(sub(p.b, p.a))),
                };
                assert!(norm(sub(t0, tangent)) < 1e-7, "tangent continuous");
                (tangent, point) = (t1, p.b);
            }
            assert!(norm(sub(tangent, scale(b.exit, -1.))) < 1e-7);
        }
    }

    fn stations(paths: &[Vec<Piece>]) -> Vec<V3> {
        paths.iter().flat_map(|p| (0..=100).map(|j| super::super::elastic::station(p, path_length(p) * j as f64 / 100.))).collect()
    }

    /// A length past what the dense solve can lay out is refused before any solve, where 15 m at
    /// a 5 mm bend once took hours, 1e8 mm asked for petabytes and 1e308 overflowed the count of arcs.
    #[test]
    fn a_length_past_the_router_is_refused_before_it_is_solved() {
        let r = router(0.43, 0.2, 5.);
        let (a, b) = (port([0.; 3], [1., 0., 0.], [0., 1., 0.]), port([100., 0., 0.], [-1., 0., 0.], [0., 1., 0.]));
        for l in [15000., 1e8, 1e308] {
            let begun = std::time::Instant::now();
            assert!(matches!(lay(&r, a, b, 2, 1.25, l), Err((Why::Long, None))), "{l}");
            assert!(begun.elapsed().as_secs_f64() < 5., "{l}: {:?}", begun.elapsed());
        }
        assert_eq!(r.arcs(1e308, 0., 24), None);
        let paths = lay(&r, a, b, 2, 1.25, 150.).unwrap();
        check(&r, a, b, &paths, 150., 1.25);
    }

    #[test]
    fn a_bought_cable_bows_its_slack_and_keeps_its_length() {
        let r = router(0.6, 0.3, 8.);
        let a = port([0.; 3], [1., 0., 0.], [0., 1., 0.]);
        let b = port([100., 0., 0.], [-1., 0., 0.], [0., 1., 0.]);
        let mut rise = Vec::new();
        for length in [100.5, 110., 150., 220.] {
            let paths = lay(&r, a, b, 1, 0., length).unwrap();
            check(&r, a, b, &paths, length, 0.);
            let z: Vec<f64> = stations(&paths).iter().map(|p| p[2]).collect();
            assert!(z.iter().all(|&z| z > -1e-6), "bows toward the bias");
            rise.push(z.iter().fold(f64::MIN, |m, &z| m.max(z)));
        }
        assert!(rise.windows(2).all(|w| w[1] > w[0]), "{rise:?}");
        // The straight run is 100 mm: shorter is refused, naming a length
        // that lays out within a hundredth of a millimetre of it.
        let (why, need) = lay(&r, a, b, 1, 0., 99.).unwrap_err();
        assert!(why == Why::Short && need.is_some_and(|n| (100.0..100.02).contains(&n)), "{why:?} {need:?}");
        check(&r, a, b, &lay(&r, a, b, 1, 0., need.unwrap()).unwrap(), need.unwrap(), 0.);
    }

    #[test]
    fn a_bought_bundle_keeps_its_row_between_turned_sockets() {
        let r = router(0.43, 0.2, 10.);
        let a = port([0.; 3], [1., 0., 0.], [0., 1., 0.]);
        // The rows a quarter turn apart; the far socket turned about all
        // three axes; two sockets side by side, facing up, their rows
        // along the run so the bundle must roll to bend.
        let up = |x: f64| port([x, 0., 0.], UP, [1., 0., 0.]);
        for (a, b) in [(a, port([100., 0., 0.], [-1., 0., 0.], UP)), (a, moving(1.)), (up(0.), up(60.))] {
            let paths = lay(&r, a, b, 5, 1.25, 150.).unwrap_or_else(|e| panic!("{e:?}"));
            check(&r, a, b, &paths, 150., 1.25);
        }
    }

    #[test]
    fn its_slack_bows_round_an_obstacle_in_the_way() {
        // A roof over the run, from 5 mm up: where the slack would bow.
        let mut g = Graph::new();
        let sides: Vec<NodeId> = [(Var::X, 50., 25.), (Var::Y, 0., 30.), (Var::Z, 25., 20.)]
            .into_iter()
            .map(|(v, c, h)| {
                let (v, c, h) = (g.var(v), g.constant(c), g.constant(h));
                let d = g.sub(v, c);
                let a = g.un(UnOp::Abs, d);
                g.sub(a, h)
            })
            .collect();
        let m = g.max(sides[0], sides[1]);
        let f = g.max(m, sides[2]);
        let roof = Arc::new(Tape::new(&g, f));
        let a = port([0.; 3], [1., 0., 0.], [0., 1., 0.]);
        let b = port([100., 0., 0.], [-1., 0., 0.], [0., 1., 0.]);
        let open = router(0.6, 0.3, 8.);
        let ctx = Ctx::new(0., vec![]);
        let reach = open.radius + open.gap;
        let hits = |paths: &[Vec<Piece>]| stations(paths).iter().filter(|&&p| eval_point(&roof, &ctx, p) < reach).count();
        assert!(hits(&lay(&open, a, b, 1, 0., 150.).unwrap()) > 0, "in open space the slack bows up through the roof");
        let walled = Router { fields: vec![roof.clone()], ..router(0.6, 0.3, 8.) };
        let paths = lay(&walled, a, b, 1, 0., 150.).unwrap();
        check(&walled, a, b, &paths, 150., 0.);
        assert_eq!(hits(&paths), 0);
    }

    #[test]
    fn a_moving_socket_moves_a_bought_cable_smoothly() {
        // Between poses the socket moves up to 3.8 mm and turns up to 3
        // degrees: a wire, a 12 mm ribbon and a five-way jumper follow it.
        let ribbon = router(0.5 * libm::hypot(12f64, 0.2), 0.5, 10.);
        for (r, count, pitch) in [(router(0.6, 0.3, 8.), 1, 0.), (ribbon, 1, 0.), (router(0.43, 0.2, 10.), 5, 1.25)] {
            let a = port([0.; 3], [1., 0., 0.], [0., 1., 0.]);
            let mut last: Option<Vec<V3>> = None;
            for i in 0..=20 {
                let b = moving(i as f64 / 20.);
                let paths = lay(&r, a, b, count, pitch, 150.).unwrap_or_else(|e| panic!("pose {i}: {e:?}"));
                check(&r, a, b, &paths, 150., pitch);
                let now = stations(&paths);
                if let Some(before) = &last {
                    let step = before.iter().zip(&now).map(|(p, q)| norm(sub(*p, *q))).fold(0., f64::max);
                    assert!(step < 10., "{count} wire(s), pose {i}: the cable jumps {step} mm");
                }
                last = Some(now);
            }
        }
    }
}
