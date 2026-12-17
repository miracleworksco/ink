use super::*;
use curve::{Ex, Sl, Tape, X, XP};
use ink_core::interval::I;

mod events;
mod ghost;
mod moving;

use ghost::{Ghost, branch};
pub(crate) use moving::Moving;

#[derive(Clone, Copy, Debug)]
enum Wall {
    Line(P, f64),
    // |p - c| = r; s = +1 if interior is inside circle, -1 if outside.
    Circle(P, f64, f64),
}

impl Wall {
    fn moved(self, d: f64) -> Wall {
        match self {
            Wall::Line(n, k) => Wall::Line(n, k + d),
            Wall::Circle(c, r, s) => Wall::Circle(c, r + s * d, s),
        }
    }

    fn foot(self, p: P) -> P {
        match self {
            Wall::Line(n, k) => sub(p, mul(n, dot(n, p) - k)),
            Wall::Circle(c, r, _) => add(c, mul(unit(sub(p, c)), r)),
        }
    }
}

fn meet(a: Wall, b: Wall, near: P, eps: f64) -> Option<P> {
    let pick = |c: [P; 2]| if norm(sub(c[0], near)) <= norm(sub(c[1], near)) { c[0] } else { c[1] };
    match (a, b) {
        (Wall::Line(n1, k1), Wall::Line(n2, k2)) => {
            let det = cross(n1, n2);
            if det.abs() <= 1e-12 {
                return (dot(n1, n2) > 0.0 && (k1 - k2).abs() <= eps).then(|| a.foot(near));
            }
            Some([(k1 * n2[1] - k2 * n1[1]) / det, (n1[0] * k2 - n2[0] * k1) / det])
        }
        (Wall::Line(n, k), Wall::Circle(c, r, _)) | (Wall::Circle(c, r, _), Wall::Line(n, k)) => {
            let h = k - dot(n, c);
            let foot = add(c, mul(n, h));
            let q = r * r - h * h;
            if q < -2.0 * r * eps {
                return None;
            }
            let s = q.max(0.0).sqrt();
            let t = [-n[1], n[0]];
            Some(pick([add(foot, mul(t, s)), sub(foot, mul(t, s))]))
        }
        (Wall::Circle(c1, r1, _), Wall::Circle(c2, r2, _)) => {
            let e = sub(c2, c1);
            let d = norm(e);
            if d <= eps {
                return ((r1 - r2).abs() <= eps).then(|| a.foot(near));
            }
            let along = (d * d + r1 * r1 - r2 * r2) / (2.0 * d);
            let q = r1 * r1 - along * along;
            if q < -2.0 * r1 * eps {
                return None;
            }
            let (u, s) = (mul(e, 1.0 / d), q.max(0.0).sqrt());
            let m = add(c1, mul(u, along));
            let t = [-u[1], u[0]];
            Some(pick([add(m, mul(t, s)), sub(m, mul(t, s))]))
        }
    }
}

/// Where walls a and b meet over t, each given at t = 0 and 1 (as `meet` reads
/// them at each height: the same branch, nearer `near`), and what is >= 0 where
/// they meet at all.
fn meet_x(a: (Wall, Wall), b: (Wall, Wall), near: P, eps: f64) -> (XP, Option<X>) {
    use curve::{kx, padd, pk, pscale, psub, xadd, xdiv, xlin, xmul, xsqrt, xsub};
    let band = |d: &X| Some(xsub(&kx(eps * eps), &xmul(d, d)));
    let lc = |(n, k0, k1): (P, f64, f64), (c, r0, r1): (P, f64, f64)| {
        let (h, r) = (xlin(k0 - dot(n, c), k1 - dot(n, c)), xlin(r0, r1));
        let q = xmul(&xsub(&r, &h), &xadd(&r, &h));
        let t = [-n[1], n[0]];
        let s = if dot(t, sub(c, near)) <= 0.0 { 1.0 } else { -1.0 };
        let foot = padd(&pk(c), &pscale(&pk(n), &h));
        (padd(&foot, &pscale(&pk(mul(t, s)), &xsqrt(&q))), Some(xadd(&q, &xmul(&kx(2.0 * eps), &r))))
    };
    match (a, b) {
        ((Wall::Line(n1, k10), Wall::Line(_, k11)), (Wall::Line(n2, k20), Wall::Line(_, k21))) => {
            let (k1, k2) = (xlin(k10, k11), xlin(k20, k21));
            let det = cross(n1, n2);
            if det.abs() <= 1e-12 {
                let foot = psub(&pk(near), &pscale(&pk(n1), &xsub(&kx(dot(n1, near)), &k1)));
                return (foot, if dot(n1, n2) > 0.0 { band(&xsub(&k1, &k2)) } else { Some(kx(-1.0)) });
            }
            let x = xdiv(&xsub(&xmul(&k1, &kx(n2[1])), &xmul(&k2, &kx(n1[1]))), &kx(det));
            let y = xdiv(&xsub(&xmul(&kx(n1[0]), &k2), &xmul(&kx(n2[0]), &k1)), &kx(det));
            ([x, y], None)
        }
        ((Wall::Line(n, k0), Wall::Line(_, k1)), (Wall::Circle(c, r0, _), Wall::Circle(_, r1, _)))
        | ((Wall::Circle(c, r0, _), Wall::Circle(_, r1, _)), (Wall::Line(n, k0), Wall::Line(_, k1))) => lc((n, k0, k1), (c, r0, r1)),
        ((Wall::Circle(c1, r10, _), Wall::Circle(_, r11, _)), (Wall::Circle(c2, r20, _), Wall::Circle(_, r21, _))) => {
            let (e, (r1, r2)) = (sub(c2, c1), (xlin(r10, r11), xlin(r20, r21)));
            let d = norm(e);
            if d <= eps {
                return (padd(&pk(c1), &pscale(&pk(unit(sub(near, c1))), &r1)), band(&xsub(&r1, &r2)));
            }
            let u = mul(e, 1.0 / d);
            let t = [-u[1], u[0]];
            let s = if dot(t, sub(c1, near)) <= 0.0 { 1.0 } else { -1.0 };
            let (sum, dif, kd) = (xadd(&r1, &r2), xsub(&r1, &r2), kx(d));
            let along = xdiv(&xadd(&kx(d * d), &xmul(&dif, &sum)), &kx(2.0 * d));
            let q4 = xmul(&xmul(&xsub(&sum, &kd), &xadd(&sum, &kd)), &xmul(&xsub(&kd, &dif), &xadd(&kd, &dif)));
            let q = xdiv(&q4, &kx(4.0 * d * d));
            let p = padd(&padd(&pk(c1), &pscale(&pk(u), &along)), &pscale(&pk(mul(t, s)), &xsqrt(&q)));
            (p, Some(xadd(&q, &xmul(&kx(2.0 * eps), &r1))))
        }
        _ => unreachable!("a wall is a line or a circle at both ends"),
    }
}

/// The nearest point of wall w (given at t = 0 and 1) to p, over t.
fn foot_x(w: (Wall, Wall), p: &XP) -> XP {
    use curve::{padd, pdot, pk, pnorm, pscale, psub, xdiv, xlin, xsub};
    match w {
        (Wall::Line(n, k0), Wall::Line(_, k1)) => psub(p, &pscale(&pk(n), &xsub(&pdot(&pk(n), p), &xlin(k0, k1)))),
        (Wall::Circle(c, r0, _), Wall::Circle(_, r1, _)) => {
            let u = psub(p, &pk(c));
            padd(&pk(c), &pscale(&u, &xdiv(&xlin(r0, r1), &pnorm(&u))))
        }
        _ => unreachable!("a wall is a line or a circle at both ends"),
    }
}

/// Whether a section (as `solve` gives it) lies within `by` of one segment: it
/// has closed on a point or a ridge. Its arcs count by how far they bow.
fn thin(q: &[[f64; 3]], by: f64) -> bool {
    let m = q.len();
    let p = |i: usize| [q[i % m][0], q[i % m][1]];
    let (mut a, mut b, mut far) = (p(0), p(0), -1.0);
    for i in 0..m {
        for j in i + 1..m {
            let d = norm(sub(p(i), p(j)));
            if d > far {
                (a, b, far) = (p(i), p(j), d);
            }
        }
    }
    let e = sub(b, a);
    let off = |x: P| {
        let s = if far > 0.0 { (dot(sub(x, a), e) / dot(e, e)).clamp(0.0, 1.0) } else { 0.0 };
        norm(sub(x, add(a, mul(e, s))))
    };
    (0..m).all(|i| {
        let (u, v, bl) = (p(i), p(i + 1), q[i][2].abs());
        let l = norm(sub(v, u));
        let bow = if bl <= 1.0 { bl * l / 2.0 } else { l * (1.0 + bl * bl) / (2.0 * bl) };
        off(u).max(off(v)) + bow <= by
    })
}

/// O(64) bisection in IEEE 754 float order between a passing `ok_z` and a failing `no_z`,
/// returning the furthest representable float from `ok_z` toward `no_z` where `holds` passes.
fn retreat_height(ok_z: f64, no_z: f64, mut holds: impl FnMut(f64) -> bool) -> f64 {
    let ord = |x: f64| {
        let b = x.to_bits();
        if b >> 63 != 0 { !b } else { b ^ (1 << 63) }
    };
    let unord = |u: u64| f64::from_bits(if u >> 63 != 0 { u ^ (1 << 63) } else { !u });
    let (mut ok, mut no) = (ord(ok_z), ord(no_z));
    while ok.abs_diff(no) > 1 {
        let mid = ok.min(no) + ok.abs_diff(no) / 2;
        if holds(unord(mid)) { ok = mid } else { no = mid }
    }
    unord(ok)
}

/// The first t from t0 toward t1 past which a condition is not certain to hold,
/// the t found failing (or the next float), and which condition.
fn reach(conds: &[Cond], t0: f64, t1: f64) -> (f64, f64, Option<usize>) {
    let (mut upto, mut fail, mut which) = (t1, t1, None);
    let (mut ibuf, mut iout) = (Vec::new(), Vec::new());
    let (mut sbuf, mut sout) = (Vec::new(), Vec::new());
    for (k, c) in conds.iter().enumerate() {
        let (u, f) = curve::reach(|t| c.over_in(t, &mut ibuf, &mut iout, &mut sbuf, &mut sout), t0, fail);
        if u != fail {
            (upto, fail, which) = (u, f, Some(k));
        }
    }
    (upto, fail, which)
}

/// Interval condition keeping corner `k` of a moving loop unfolded.
pub(super) fn corner_cond(pts: &[XP], eps: f64, at_t: f64, k: usize) -> (Vec<X>, Box<dyn Fn(&[I]) -> bool>) {
    use curve::exact::{kx, pcross, pdot, psub, xmul};
    let n = pts.len();
    let (u, v) = (psub(&pts[k % n], &pts[(k + n - 1) % n]), psub(&pts[(k + 1) % n], &pts[k % n]));
    let (uf, vf) = (curve::at(&u, at_t), curve::at(&v, at_t));
    let q0 = cross(uf, vf);
    let class = if q0.abs() > eps * (norm(uf) + norm(vf)) { q0.signum() } else { 0.0 };
    (vec![pdot(&u, &v), xmul(&kx(class), &pcross(&u, &v))], Box::new(move |b| b[0].lo > 0.0 || (class != 0.0 && b[1].lo > 0.0)))
}

/// Shared interval conditions keeping a moving loop's non-adjacent edges uncrossed.
pub(super) fn crossing_conds(pts: &[XP], eps: f64, lo: f64, hi: f64, mut push: impl FnMut(Vec<X>, Box<dyn Fn(&[I]) -> bool>, &'static str, usize)) {
    use curve::exact::{pcross, psub};
    let n = pts.len();
    let p = |k: usize| pts[k % n].clone();
    let boxes: Vec<[I; 2]> = (0..n).map(|i| curve::bounds(&pts[i], lo, hi)).collect();
    for i in 0..n {
        for j in i + 2..n {
            if i == 0 && j == n - 1 {
                continue;
            }
            let (a, b, c, d) = (boxes[i], boxes[(i + 1) % n], boxes[j], boxes[(j + 1) % n]);
            if (0..2).any(|k| a[k].hi.max(b[k].hi) + eps < c[k].lo.min(d[k].lo) || c[k].hi.max(d[k].hi) + eps < a[k].lo.min(b[k].lo)) {
                continue;
            }
            let (a, b, c, d) = (p(i), p(i + 1), p(j), p(j + 1));
            let (s, o) = (psub(&b, &a), psub(&d, &c));
            let mut qs = vec![pcross(&s, &psub(&c, &a)), pcross(&s, &psub(&d, &a)), pcross(&o, &psub(&a, &c)), pcross(&o, &psub(&b, &c))];
            qs.extend([a, b, c, d].into_iter().flatten());
            push(
                qs,
                Box::new(move |q| {
                    let same = |x: I, y: I| (x.lo > 0.0 && y.lo > 0.0) || (x.hi < 0.0 && y.hi < 0.0);
                    let (a, b, c, d) = ([q[4], q[5]], [q[6], q[7]], [q[8], q[9]], [q[10], q[11]]);
                    let boxed = (0..2).any(|k| a[k].hi.max(b[k].hi) + eps < c[k].lo.min(d[k].lo) || c[k].hi.max(d[k].hi) + eps < a[k].lo.min(b[k].lo));
                    boxed || same(q[0], q[1]) || same(q[2], q[3])
                }),
                "the profile does not cross itself",
                i,
            );
        }
    }
}

pub(super) fn side_cond(pts: &[XP], a: usize, b: usize, p: usize, on: bool, slack: f64) -> (Vec<X>, Box<dyn Fn(&[I]) -> bool>, &'static str) {
    use curve::exact::{pcross, pnorm, psub, xdiv};
    let n = pts.len();
    let e = psub(&pts[b % n], &pts[a % n]);
    let d = xdiv(&pcross(&e, &psub(&pts[p % n], &pts[a % n])), &pnorm(&e));
    let what = if on { "a point on a hull edge stays on it" } else { "a point stays inside the convex hull of its piece" };
    (vec![d], Box::new(move |b| b[0].lo >= -slack && (!on || b[0].hi <= slack)), what)
}

pub(super) fn along_cond(pts: &[XP], p: usize, q: usize, a: usize, b: usize) -> (Vec<X>, Box<dyn Fn(&[I]) -> bool>, &'static str) {
    use curve::exact::{pdot, psub};
    let n = pts.len();
    let d = pdot(&psub(&pts[q % n], &pts[p % n]), &psub(&pts[b % n], &pts[a % n]));
    (vec![d], Box::new(|b| b[0].lo > 0.0), "a run of edges along a hull edge stays in order")
}

/// An angle th (-pi..pi) read as the sweep nearest `sweep0`, an arc's sweep when
/// drawn: within a construction an arc turns less than a quarter turn from it, so a
/// major arc's sweep stays major, never wrapped round to its ends' other side.
fn drawn(th: f64, sweep0: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    sweep0 + (th - sweep0 + PI).rem_euclid(TAU) - PI
}

/// Why the walls left past a trim are no construction: they have collapsed (too
/// few to close, or opposite walls meeting: the section has closed there, if it is
/// thin and not growing), or the trim is one ink refuses. Each says why.
enum Cut {
    Collapsed(String),
    Refused(String),
}

const PART: &str = "its two walls no longer meet (tangent walls that lean differently part: round the corner, or give them one draft)";
const MISFIT: &str = "its round does not fit between its walls";

/// A wall's direction at x, the way its profile runs.
fn tangent(w: Wall, x: P) -> P {
    match w {
        Wall::Line(n, _) => [-n[1], n[0]],
        Wall::Circle(c, _, s) => {
            let u = unit(sub(x, c));
            [-s * u[1], s * u[0]]
        }
    }
}

/// The constructions a drafted profile takes from z = 0 toward one end of its
/// span, each with the heights it holds over, and where its section closes.
#[derive(Default)]
struct Course {
    stages: Vec<(Walls, [f64; 2])>,
    closed: Option<f64>,
}

#[derive(Clone)]
pub(crate) struct Walls {
    pts: Vec<P>,
    bs: Vec<f64>,
    slopes: Vec<f64>,
    rounds: Vec<f64>,
    walls: Vec<Wall>,
    turn: Vec<f64>,
    given: Vec<usize>,
    eps: f64,
    ghosts: Vec<Ghost>,
}

fn segment(a: P, q: P, b: f64) -> f64 {
    if b == 0.0 {
        return 0.0;
    }
    let (th, r) = (4.0 * b.abs().atan(), arc_of(a, q, b).r);
    b.signum() * r * r * (th - th.sin())
}

fn tangents(a: P, q: P, b: f64) -> (P, P) {
    let t = unit(sub(q, a));
    let h = 2.0 * b.atan();
    (rot(t, -h), rot(t, h))
}

impl Walls {
    pub(crate) fn new(input: &[[f64; 4]], slopes: &[f64]) -> Result<Walls, String> {
        let eps = allowance(input);
        let indices = corners(input, eps);
        let mut pts: Vec<P> = indices.iter().map(|&(i, _)| [input[i][0], input[i][1]]).collect();
        let mut bs: Vec<f64> = indices.iter().map(|&(_, i)| input[i][2]).collect();
        let mut rounds: Vec<f64> = indices.iter().map(|&(i, _)| input[i][3]).collect();
        let mut ss: Vec<f64> = indices.iter().map(|&(_, i)| slopes[i]).collect();
        let mut given: Vec<_> = indices.into_iter().map(|(i, _)| i).collect();
        let n = pts.len();
        closes(n, &bs)?;
        let area = chord_area(&pts) + (0..n).map(|i| segment(pts[i], pts[(i + 1) % n], bs[i])).sum::<f64>();
        if area < 0.0 {
            let edge = |k: usize| (2 * n - 2 - k) % n;
            pts.reverse();
            rounds.reverse();
            given.reverse();
            bs = (0..n).map(|k| -bs[edge(k)]).collect();
            ss = (0..n).map(|k| ss[edge(k)]).collect();
        }
        let walls: Vec<Wall> = (0..n)
            .map(|i| {
                let (a, q) = (pts[i], pts[(i + 1) % n]);
                if bs[i] == 0.0 {
                    let nn = right(a, q);
                    Wall::Line(nn, dot(nn, a))
                } else {
                    let arc = arc_of(a, q, bs[i]);
                    Wall::Circle(arc.c, arc.r, bs[i].signum())
                }
            })
            .collect();
        let turn: Vec<f64> = (0..n)
            .map(|i| {
                let j = (i + n - 1) % n;
                let (_, t_in) = tangents(pts[j], pts[i], bs[j]);
                let (t_out, _) = tangents(pts[i], pts[(i + 1) % n], bs[i]);
                let s = cross(t_in, t_out).atan2(dot(t_in, t_out));
                if s.abs() <= 1e-6 { 0.0 } else { s.signum() }
            })
            .collect();
        let w = Walls { pts, bs, slopes: ss, rounds, walls, turn, given, eps, ghosts: Vec::new() };
        for i in 0..n {
            if w.rounds[i] < 0.0 {
                return Err(format!("the polygon's corner at {} has a negative round", w.at(i)));
            }
            if w.rounds[i] > 0.0 && w.turn[i] == 0.0 {
                return Err(format!("the polygon's corner at {} is smooth (its edges are tangent): it has no corner to round", w.at(i)));
            }
        }
        Ok(w)
    }

    fn wall_at(&self, i: usize, z: f64) -> Wall {
        self.walls[i].moved(z * self.slopes[i])
    }

    fn at(&self, i: usize) -> String {
        let p = self.pts[i];
        format!("({}, {}) (point {})", p[0], p[1], self.given[i] + 1)
    }

    pub(crate) fn solve(&self, z: f64) -> Result<(Vec<[f64; 3]>, Vec<Src>), String> {
        let n = self.pts.len();
        let (w, ends) = self.ends(z)?;
        let (mut out, mut of) = (Vec::with_capacity(2 * n), Vec::with_capacity(2 * n));
        for i in 0..n {
            let (t0, t1, rb) = ends[i];
            let next = ends[(i + 1) % n].0;
            let short = || format!("the polygon's edge from {} to {}: its corners' rounds overlap, or its walls cross, at z = {z}", self.at(i), self.at((i + 1) % n));
            let b = match w[i] {
                Wall::Line(..) => {
                    if dot(sub(next, t1), sub(self.pts[(i + 1) % n], self.pts[i])) <= 0.0 {
                        return Err(short());
                    }
                    0.0
                }
                Wall::Circle(c, _, _) => self.sweep(i, c, t1, next).ok_or_else(short)?,
            };
            if rb != 0.0 {
                out.push([t0[0], t0[1], rb]);
                of.push(Src::RoundIn(i));
            }
            out.push([t1[0], t1[1], b]);
            of.push(if rb != 0.0 { Src::RoundOut(i) } else { Src::Corner(i) });
        }
        Ok((out, of))
    }

    /// The bulge of arc wall i from u to v about its centre c, on the branch its
    /// drawn arc turns: None where it has turned back (by a quarter turn or more).
    fn sweep(&self, i: usize, c: P, u: P, v: P) -> Option<f64> {
        let sweep0 = 4.0 * self.bs[i].atan();
        let (u, v) = (sub(u, c), sub(v, c));
        let mut sweep = cross(u, v).atan2(dot(u, v));
        if sweep0 > 0.0 && sweep <= 0.0 {
            sweep += std::f64::consts::TAU;
        } else if sweep0 < 0.0 && sweep >= 0.0 {
            sweep -= std::f64::consts::TAU;
        }
        (!((sweep - sweep0).abs() >= std::f64::consts::FRAC_PI_2)).then(|| (sweep / 4.0).tan())
    }

    /// Each wall at height z, and each corner's ends there: where its round
    /// leaves the wall before it and joins the wall after (one point if sharp),
    /// and the round's bulge.
    fn ends(&self, z: f64) -> Result<(Vec<Wall>, Vec<(P, P, f64)>), String> {
        let n = self.pts.len();
        let w: Vec<Wall> = (0..n).map(|i| self.wall_at(i, z)).collect();
        let lost = |i: usize, what: &str| format!("the polygon's corner at {}: {what} at z = {z}", self.at(i));
        let mut ends: Vec<(P, P, f64)> = Vec::with_capacity(n);
        for i in 0..n {
            let (a, b) = (w[(i + n - 1) % n], w[i]);
            let corner = meet(a, b, self.pts[i], self.eps).ok_or_else(|| lost(i, PART))?;
            let r = self.rounds[i];
            if r == 0.0 {
                ends.push((corner, corner, 0.0));
                continue;
            }
            let s = self.turn[i];
            let c = meet(a.moved(-s * r), b.moved(-s * r), corner, self.eps).ok_or_else(|| lost(i, MISFIT))?;
            let (t0, t1) = (a.foot(c), b.foot(c));
            let (u0, u1) = (sub(t0, c), sub(t1, c));
            let sweep = cross(u0, u1).atan2(dot(u0, u1));
            if sweep * s <= 0.0 {
                return Err(lost(i, MISFIT));
            }
            ends.push((t0, t1, (sweep / 4.0).tan()));
        }
        Ok((w, ends))
    }

    pub(crate) fn drafted(&self, z0: f64, z1: f64) -> Result<Drafted, String> {
        // A span's ends read on from where its pieces were last built (everything
        // moving under the allowance there) hold that section only where it does not
        // change on the way: a spur pinched shut there is no sliver to carry on, but a
        // change, trimmed or refused as any other.
        let changes = |p: &[Piece]| {
            let last = p.len() - 1;
            [(p[0].held[0], z0), (p[last].held[1], z1)].into_iter().any(|(h, end)| h != end && !matches!(self.event(h, end), Ok(None)))
        };
        let (pieces, mut closed) = match self.pieces(z0, z1) {
            Ok(p) if !changes(&p) => (p, [None, None]),
            Ok(p) => match self.staged(z0, z1) {
                Ok(s) => s,
                Err(None) => (p, [None, None]),
                Err(Some(e)) => return Err(e),
            },
            Err(e) => self.staged(z0, z1).map_err(|s| s.unwrap_or(e))?,
        };
        let last = pieces.len() - 1;
        // A section closing on the span's very end (a ridge at z1) ends the polygon
        // there: its pieces stop just short of it, and are not read on straight
        // beyond, however narrow it was to start with. A profile drawn collapsed
        // (within its allowance of a segment at the span's other end too) closes
        // nowhere.
        let wide = |k: usize, e: usize| pieces[k].mv.w.solve(pieces[k].held[e]).is_ok_and(|(q, _)| !thin(&q, pieces[k].mv.w.eps));
        for (e, k) in [(0, 0), (1, last)] {
            if closed[e].is_none() && wide(last - k, 1 - e) {
                closed[e] = pieces[k].mv.w.shut(pieces[k].held[e], [z0, z1][e]);
            }
        }
        let cap = |k: usize, h: f64, shut: Option<f64>| shut.is_none().then(|| pieces[k].mv.w.solve(h).ok().map(|s| s.0)).flatten();
        let caps = [cap(0, pieces[0].held[0], closed[0]), cap(last, pieces[last].held[1], closed[1])];
        let mut box_ = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in &pieces {
            let (lo, hi) = p.mv.extent(p.held);
            for k in 0..2 {
                box_.0[k] = box_.0[k].min(lo[k]);
                box_.1[k] = box_.1[k].max(hi[k]);
            }
        }
        let pieces = pieces.into_iter().map(|p| Part { t: p.t, range: p.range, held: p.held, mv: p.mv.path() }).collect();
        Ok(Drafted { pieces, lo: box_.0, hi: box_.1, caps, closed })
    }

    /// One construction's pieces over z0..z1: each built where the one below
    /// stops holding, a degenerate end read within the allowance.
    fn pieces(&self, z0: f64, z1: f64) -> Result<Vec<Piece>, String> {
        let eps = [z0, z1].into_iter().filter_map(|z| self.solve(z).ok()).map(|(q, _)| allowance(&q)).reduce(f64::max).unwrap_or(self.eps);
        let slack = 100.0 * eps;
        let mut pieces: Vec<Piece> = Vec::new();
        let mut why = String::new();
        let (mut from, mut at) = (z0, z0);
        loop {
            let c = match self.next(pieces.last(), [from, z1], at, eps) {
                Ok(c) => c,
                Err(e) => {
                    if let Some(p) = pieces.last_mut()
                        && p.mv.still(p.held[1], z1, slack)
                    {
                        p.range[1] = z1;
                        break;
                    }
                    return Err(e.unwrap_or(why));
                }
            };
            let Try { t, mv, lo, up, fail, which, h } = c;
            let bottom = match pieces.last_mut() {
                None => z0,
                Some(p) => {
                    let third = (p.range[1] - lo) / 3.0;
                    p.range[1] -= third;
                    p.held[1] = p.range[1];
                    lo + third
                }
            };
            let mut hi = mv.height(up);
            if hi > from && mv.t_at(hi).hi > up {
                hi = retreat_height(from, hi, |m| mv.t_at(m).hi <= up);
            }
            let done = up >= mv.t_at(z1).hi;
            if let Some(w) = which {
                why = w;
            }
            let top = if done { z1 } else { hi };
            let held = [if pieces.is_empty() { lo } else { bottom }, top];
            pieces.push(Piece { t, range: [bottom, top], held, mv });
            if done {
                break;
            }
            (from, at) = (h, fail);
        }
        Ok(pieces)
    }

    fn next(&self, last: Option<&Piece>, window: [f64; 2], at: f64, eps: f64) -> Result<Try, Option<String>> {
        let farther = std::iter::successors(Some(window[1]), |&h| {
            let m = 0.5 * (at + h);
            (m != at && m != h).then_some(m)
        });
        let (mut here, mut near, mut held, mut inside) = (None, None, None, f64::MAX);
        for (k, h) in std::iter::once(at).chain(farther).enumerate() {
            match self.attempt(last, window, h, eps) {
                Ok(c) => return Ok(c),
                Err(Not::Built(e)) if k == 0 => here = Some(e),
                Err(Not::Built(e)) => near = Some(e),
                Err(Not::Held(e)) if k == 0 && last.is_none() => held = Some(e),
                Err(Not::Held(_)) => {}
                Err(Not::Short(lo)) => inside = inside.min(lo),
                Err(Not::Cert(e)) => return Err(Some(e)),
            }
        }
        let why = here.or(near).or(held);
        Err(if last.is_none() && inside < window[1] { why.map(|e| format!("{e}. Built inside the span, it holds from z = {inside}. Start the span there")) } else { why })
    }

    fn attempt(&self, last: Option<&Piece>, window: [f64; 2], h: f64, eps: f64) -> Result<Try, Not> {
        let (q, src) = self.solve(h).map_err(Not::Built)?;
        let n = q.len();
        for i in 0..n {
            let (a, b) = ([q[i][0], q[i][1]], [q[(i + 1) % n][0], q[(i + 1) % n][1]]);
            let l = norm(sub(b, a));
            if l <= eps || (q[i][2] != 0.0 && (q[i][2] * l / 2.0).abs() <= eps) {
                let what = match src[i] {
                    Src::Corner(c) | Src::RoundOut(c) => format!("edge from {} to {}", self.at(c), self.at((c + 1) % self.pts.len())),
                    Src::RoundIn(c) => format!("round at {}", self.at(c)),
                };
                return Err(Not::Built(format!("the polygon's {what} vanishes at z = {h} (under its allowance, {eps}): shorten the span or the drafts")));
            }
        }
        let (t, l, tr) = build(&q, eps).map_err(|e| Not::Built(format!("{e} (drafted, at z = {h})")))?;
        if last.is_some_and(|p| p.mv.l.defs == l.defs && same(&p.t, &t)) {
            return Err(Not::Held(String::new()));
        }
        let mv = Moving::new(self, l, src, window, h).map_err(Not::Built)?;
        let conds = mv.conditions(&tr.obs);
        let tb = (h - window[0]) / (window[1] - window[0]);
        let uncertified = |which: Option<usize>, upto: f64| {
            which.filter(|&w| conds[w].cert).map(|w| {
                Not::Cert(format!(
                    "the drafted polygon near its corner at {}: ink cannot certify that {} past z = {}: the paths the field reads are not proven within polygon's allowance, {:e}, of its walls there (rounding at coordinates far larger than the profile, or walls meeting nearly tangentially, can pass it): refused, not built unproven",
                    mv.corner(conds[w].at),
                    conds[w].what,
                    mv.height(upto),
                    100.0 * eps
                ))
            })
        };
        let below = last.map_or(window[0], |p| p.range[1]);
        let lo = if tb > 0.0 {
            let (back, _, which) = reach(&conds, tb, 0.0);
            let mut lo = mv.height(back);
            if mv.t_at(lo).lo < back {
                let Some(ok_hi) = [h, window[1]].into_iter().find(|&z| mv.t_at(z).lo >= back) else {
                    return Err(Not::Held(String::new()));
                };
                lo = if lo < ok_hi { retreat_height(ok_hi, lo, |m| mv.t_at(m).lo >= back) } else { ok_hi };
            }
            if lo >= below
                && let Some(e) = uncertified(which, back)
            {
                return Err(e);
            }
            lo
        } else {
            window[0]
        };
        if !(lo < below || (last.is_none() && (lo <= window[0] || mv.still(window[0], lo, 100.0 * eps)))) {
            return Err(if last.is_none() { Not::Short(lo) } else { Not::Held(String::new()) });
        }
        let end = mv.t_at(window[1]).hi;
        let (up, fail, which) = reach(&conds, tb, end);
        if let Some(e) = uncertified(which, up) {
            return Err(e);
        }
        let which = which.map(|w| {
            format!(
                "the drafted polygon near its corner at {}: {} only up to z = {} (as its walls lean its hull, a pocket or an arc's part changes, and built again past there it does not carry on): shorten the span or the drafts",
                mv.corner(conds[w].at),
                conds[w].what,
                mv.height(up)
            )
        });
        if up < end && mv.height(up) <= below {
            return Err(Not::Held(which.unwrap_or_default()));
        }
        Ok(Try { t, h, lo, up, fail: mv.height(fail), which, mv })
    }
}

enum Not {
    Built(String),
    Held(String),
    Short(f64),
    Cert(String),
}

struct Try {
    t: T,
    mv: Moving,
    h: f64,
    lo: f64,
    up: f64,
    fail: f64,
    which: Option<String>,
}

fn same(a: &T, b: &T) -> bool {
    match (a, b) {
        (T::Lin(.., x), T::Lin(.., y)) => x == y,
        (T::Disc(.., x), T::Disc(.., y)) => x == y,
        (T::Round { drafted: a, .. }, T::Round { drafted: b, .. }) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (T::Neg(a), T::Neg(b)) => same(a, b),
        (T::Max(a), T::Max(b)) | (T::Min(a), T::Min(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        _ => false,
    }
}

/// A drafted polygon as lowering reads it: its pieces' sections and how each moves,
/// without what solved them (so it is kept on disk, `cache::drafted`).
pub(crate) struct Drafted {
    pub(crate) pieces: Vec<Part>,
    pub(crate) lo: P,
    pub(crate) hi: P,
    /// The section at each end of the pieces, read straight beyond (None where it
    /// is not built, or where the section closes).
    pub(crate) caps: [Option<Vec<[f64; 3]>>; 2],
    /// Where the section closes below and above: the polygon is empty past there.
    pub(crate) closed: [Option<f64>; 2],
}

struct Piece {
    t: T,
    range: [f64; 2],
    held: [f64; 2],
    mv: Moving,
}

/// A `Piece` as lowering reads it.
pub(crate) struct Part {
    pub(crate) t: T,
    pub(crate) range: [f64; 2],
    pub(crate) held: [f64; 2],
    pub(crate) mv: Path,
}

/// What lowering reads of a `Moving`: its span, its points and edge circles over
/// it, the walls each point lies on, and which edges are arcs.
pub(crate) struct Path {
    pub(crate) z: [f64; 2],
    pub(crate) pts: Vec<XP>,
    pub(crate) circles: Vec<(XP, X)>,
    pub(crate) on_walls: Vec<Vec<usize>>,
    pub(crate) planes: Vec<Option<(P, f64, f64)>>,
    pub(crate) arcs: Vec<bool>,
    pub(crate) eps: f64,
}

impl Path {
    pub(crate) fn arc(&self, e: usize) -> bool {
        self.arcs[e]
    }

    pub(crate) fn eps(&self) -> f64 {
        self.eps
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Src {
    Corner(usize),
    RoundIn(usize),
    RoundOut(usize),
}

impl Src {
    fn walls(self, n: usize) -> Vec<usize> {
        match self {
            Src::Corner(c) => vec![(c + n - 1) % n, c],
            Src::RoundIn(c) => vec![(c + n - 1) % n],
            Src::RoundOut(c) => vec![c],
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum On {
    Wall,
    Round(usize),
}

struct Cond {
    qs: Tape,
    holds: Box<dyn Fn(&[I]) -> bool>,
    what: &'static str,
    at: usize,
    cert: bool,
}

impl Cond {
    fn over(&self, t: I) -> bool {
        let (mut ibuf, mut iout, mut sbuf, mut sout) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        self.over_in(t, &mut ibuf, &mut iout, &mut sbuf, &mut sout)
    }

    fn over_in(&self, t: I, ibuf: &mut Vec<I>, iout: &mut Vec<I>, sbuf: &mut Vec<Sl>, sout: &mut Vec<Sl>) -> bool {
        // Every `holds` predicate is monotone in interval width, and `Sl.e = meet(plain, form) ⊆ plain`.
        // Plain interval arithmetic proves most sub-intervals ~15x faster than second-order slopes,
        // and at a point interval (`lo == hi`) `Sl.e == plain` identically.
        self.qs.eval_into(t, ibuf, iout);
        if (self.holds)(iout) {
            return true;
        }
        if t.lo == t.hi {
            return false;
        }
        self.qs.eval_into(Sl::of(t), sbuf, sout);
        iout.clear();
        iout.extend(sout.iter().map(|q| q.e));
        (self.holds)(iout)
    }
}
