//! The one freeform surface builder (FREEFORM.md): a closed solid skinned through sections of
//! true surface points.
//!
//! `point(angle, station)` is the oracle: the true point of the surface on the ray at `angle`
//! (radians, counter-clockwise, period 2π) of the section at `station` (0 to 1). Each section is
//! sampled at evenly spaced angles and interpolated by a closed cubic B-spline that is C2
//! through its seam; SolidCore lofts the sections (cubic across them, or linear between two for
//! straight rulings), shares the seam and closes the ends on planes.
//!
//! Nothing is trusted from the knots alone. Every section is tested between its knots against
//! fresh oracle points, then the wall SolidCore actually built is read back and every cell of it
//! is tested by dropping a fresh oracle point onto it. The test places are offset by an
//! irrational step, so they never fall on a knot of this or any coarser or finer grid and a lobe
//! count that aliases with the grid is still seen. Angles and stations double until every test
//! is within half the fit tolerance; past the work cap the build refuses.
//!
//! A section need not be smooth. Where a fit fails, the section is searched for a joint (a
//! jump of its tangent or of its curvature: [`creases`]); each joint found is followed along
//! the stations, and the wall is split there into one patch per stretch between joints, each
//! its own B-spline clamped at the joints, sharing them as edges. Joints may move with the
//! station and fade. A crease at an end section that opens into a round away from it is the
//! round's tip: the round's two edges are followed as bends and held a hair apart at the tip.
//! Where two joints cross part-way, or a crease opens part-way, the skin is cut there and each
//! length built as its own skin, then joined; where they do not join, they are built again with the
//! section they share fitted closer ([`SHARED`]). Every joint is found afresh between sections
//! and tested against the edge as built. A flat patch comes back from SolidCore as a plane, and
//! is tested as one.

mod creases;

use std::collections::HashMap;
use std::f64::consts::TAU;

use creases::{Frame, Kind, Traced, Track};

use solidcore_ops::Body;
use solidcore_ops::boolean::BooleanOp;
use solidcore_ops::check::CheckLevel;
use solidcore_ops::sweep::{self, Curve};
use solidcore_record::brep::Surface;

/// The fit asked of the wall, mm.
const FIT: f64 = 1e-3;
/// Tests must land this far inside [`FIT`]: sampled evidence wants margin.
const ACCEPT: f64 = 0.5 * FIT;
/// The same for a section two lengths of a cut skin share, where they do not join as they are:
/// SolidCore takes outlines within its 1e-5 mm for one, and any further apart may cross and
/// leave slivers it refuses. Not asked at first: it costs many more angles, and a section cut
/// where a crease is just opening may never reach it.
const SHARED: f64 = 2e-6;
/// Angles round a section to begin with, and at most.
const ANGLES: [usize; 2] = [32, 4096];
/// Sections along a curved skin to begin with, and at most.
const STATIONS: [usize; 2] = [5, 257];
/// Oracle points one build may ask for (each length of a skin cut where joints cross is its
/// own build).
const WORK: usize = 600_000;
/// Failing spans one pass searches for a joint (the worst first).
const LOOKS: usize = 64;
/// Skins one build may be cut into where joints cross.
const PIECES: usize = 8;
/// Joints that cross within this of an end station meet there.
const NEAR_END: f64 = 1e-3;
/// How far apart, mm, joints that meet at an end section are held (SolidCore's loft takes no
/// patch that closes to a point): a tenth of a micron, a fifth of what a test must land within.
const HAIR: f64 = 1e-4;

type P3 = [f64; 3];

fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn dist(a: P3, b: P3) -> f64 {
    dot(sub(a, b), sub(a, b)).sqrt()
}

/// A place strictly between knots for test `i`, `j`: within 0.2 of the middle of the span (where
/// an interpolant strays most), stepped by the golden ratio so no two grids share it.
fn between(i: usize, j: usize, salt: f64) -> f64 {
    let x = (i as f64 * 0.618_033_988_749_894_9 + j as f64 * 0.754_877_666_246_692_7 + salt).fract();
    0.3 + 0.4 * x
}

/// The span of `t` and the values and first derivatives of the `p + 1` B-splines of degree
/// `p <= 3` that are not zero there, for `points` control points on `knots`.
fn basis(knots: &[f64], points: usize, p: usize, t: f64) -> (usize, [f64; 4], [f64; 4]) {
    let t = t.clamp(knots[p], knots[points]);
    let mut k = knots[p..=points].partition_point(|&x| x <= t) + p - 1;
    k = k.clamp(p, points - 1);
    let (mut n, mut lower) = ([0.0; 4], [0.0; 4]);
    n[0] = 1.0;
    for j in 1..=p {
        if j == p {
            lower = n;
        }
        let mut saved = 0.0;
        for r in 0..j {
            let (right, left) = (knots[k + r + 1] - t, t - knots[k + 1 + r - j]);
            let temp = n[r] / (right + left);
            n[r] = saved + right * temp;
            saved = left * temp;
        }
        n[j] = saved;
    }
    let mut d = [0.0; 4];
    for r in 0..=p {
        let i = k - p + r;
        if r >= 1 {
            d[r] += p as f64 * lower[r - 1] / (knots[i + p] - knots[i]);
        }
        if r < p {
            d[r] -= p as f64 * lower[r] / (knots[i + p + 1] - knots[i + 1]);
        }
    }
    (k - p, n, d)
}

/// A closed section: the clamped cubic B-spline through `samples` (at angles `TAU * i / n`),
/// C2 everywhere, its seam at angle 0 included.
struct Section {
    knots: Vec<f64>,
    points: Vec<P3>,
}

impl Section {
    fn through(samples: &[P3]) -> Section {
        let n = samples.len();
        // The periodic uniform cubic through the samples: (d[i-1] + 4 d[i] + d[i+1]) / 6 = p[i].
        // Jacobi halves the error each round (the matrix is circulant, 4 against 1 + 1).
        let mut d = samples.to_vec();
        for _ in 0..64 {
            let prev = d.clone();
            for i in 0..n {
                let (a, b) = (prev[(i + n - 1) % n], prev[(i + 1) % n]);
                for c in 0..3 {
                    d[i][c] = (6.0 * samples[i][c] - a[c] - b[c]) / 4.0;
                }
            }
        }
        // The same curve on a clamped knot vector: the poles between the ends are unchanged, the
        // two at each end are the first span's Bezier points.
        let third = |a: P3, b: P3| [0, 1, 2].map(|c| (2.0 * a[c] + b[c]) / 3.0);
        let mut points = vec![samples[0], third(d[0], d[1])];
        points.extend_from_slice(&d[1..]);
        points.push(third(d[0], d[n - 1]));
        points.push(samples[0]);
        let mut knots = vec![0.0; 4];
        knots.extend((1..n).map(|i| i as f64 / n as f64));
        knots.extend([1.0; 4]);
        Section { knots, points }
    }

    /// An open patch: the clamped cubic B-spline through `samples` (evenly spaced in its
    /// parameter, five or more), its end tangents read from the samples (five-point one-sided
    /// differences, so the fit keeps its fourth order up to the ends).
    fn open(samples: &[P3]) -> Section {
        let n = samples.len() - 1;
        let h = 1.0 / n as f64;
        let mut knots = vec![0.0; 4];
        knots.extend((1..n).map(|i| i as f64 * h));
        knots.extend([1.0; 4]);
        let slope = |q: [P3; 5]| [0, 1, 2].map(|c| (-25.0 * q[0][c] + 48.0 * q[1][c] - 36.0 * q[2][c] + 16.0 * q[3][c] - 3.0 * q[4][c]) / 12.0);
        let (d0, dn) = (slope([0, 1, 2, 3, 4].map(|i| samples[i])), slope([0, 1, 2, 3, 4].map(|i| samples[n - i])));
        let mut points = vec![[0.0; 3]; n + 3];
        (points[0], points[n + 2]) = (samples[0], samples[n]);
        points[1] = [0, 1, 2].map(|c| samples[0][c] + d0[c] / 3.0);
        points[n + 1] = [0, 1, 2].map(|c| samples[n][c] + dn[c] / 3.0);
        // The poles between: one row to each inner sample (three poles meet at a knot), solved
        // down and back up the diagonal.
        let rows: Vec<[f64; 3]> = (1..n).map(|k| basis(&knots, n + 3, 3, k as f64 * h)).map(|(_, b, _)| [b[0], b[1], b[2]]).collect();
        let mut rhs: Vec<P3> = samples[1..n].to_vec();
        for c in 0..3 {
            rhs[0][c] -= rows[0][0] * points[1][c];
            rhs[n - 2][c] -= rows[n - 2][2] * points[n + 1][c];
        }
        let mut diag: Vec<f64> = rows.iter().map(|r| r[1]).collect();
        for k in 1..n - 1 {
            let w = rows[k][0] / diag[k - 1];
            diag[k] -= w * rows[k - 1][2];
            for c in 0..3 {
                rhs[k][c] -= w * rhs[k - 1][c];
            }
        }
        for k in (0..n - 1).rev() {
            for c in 0..3 {
                let above = if k + 1 < n - 1 { rows[k][2] * points[k + 3][c] } else { 0.0 };
                points[k + 2][c] = (rhs[k][c] - above) / diag[k];
            }
        }
        Section { knots, points }
    }

    fn at(&self, t: f64) -> P3 {
        let (first, n, _) = basis(&self.knots, self.points.len(), 3, t);
        let mut out = [0.0; 3];
        for r in 0..4 {
            for c in 0..3 {
                out[c] += n[r] * self.points[first + r][c];
            }
        }
        out
    }

    fn curve(&self) -> Curve {
        Curve::Nurbs { degree: 3, points: self.points.iter().map(|p| [p[0], p[1], p[2], 1.0]).collect(), knots: self.knots.clone() }
    }
}

/// Build an open clamped cubic B-spline through `samples` (5+ evenly spaced points) and return
/// both an evaluator on `[0, 1]` and its SolidCore `Curve::Nurbs`.
pub(super) fn open_curve(samples: &[P3]) -> (Box<dyn Fn(f64) -> P3>, Curve) {
    let sec = Section::open(samples);
    let curve = sec.curve();
    (Box::new(move |t| sec.at(t)), curve)
}

/// The wall as SolidCore holds it, read back from the body.
struct Wall {
    knots: [Vec<f64>; 2],
    degree: [usize; 2],
    points: Vec<Vec<P3>>,
    /// Whether the wall closes on itself along its first, second parameter.
    closed: [bool; 2],
}

impl Wall {
    fn read(surface: &Surface) -> Result<Option<Wall>, String> {
        let Surface::Spline { u_knots, v_knots, points } = surface else {
            return Ok(None);
        };
        let counts = [points.len(), points.first().map_or(0, Vec::len)];
        let knots = [u_knots.clone(), v_knots.clone()];
        let mut degree = [0; 2];
        for a in 0..2 {
            degree[a] = knots[a]
                .len()
                .checked_sub(counts[a] + 1)
                .filter(|p| (1..=3).contains(p) && counts[a] > *p)
                .ok_or("freeform skin: the loft's wall is not a B-spline of degree 1 to 3")?;
        }
        let mut wall = Wall { knots, degree, points: points.clone(), closed: [false; 2] };
        let size = points.iter().flatten().fold(0.0_f64, |m, p| m.max(p[0].abs()).max(p[1].abs()).max(p[2].abs()));
        for a in 0..2 {
            let [lo, hi] = wall.domain(a);
            let [l, h] = wall.domain(1 - a);
            wall.closed[a] = (0..=8).all(|i| {
                let t = l + (h - l) * i as f64 / 8.0;
                let (p, q) = if a == 0 { (wall.at([lo, t]).0, wall.at([hi, t]).0) } else { (wall.at([t, lo]).0, wall.at([t, hi]).0) };
                dist(p, q) <= 1e-9 * (1.0 + size)
            });
        }
        Ok(Some(wall))
    }

    fn domain(&self, a: usize) -> [f64; 2] {
        let count = if a == 0 { self.points.len() } else { self.points[0].len() };
        [self.knots[a][self.degree[a]], self.knots[a][count]]
    }

    /// The point at `uv` and its two first derivatives.
    fn at(&self, uv: [f64; 2]) -> (P3, P3, P3) {
        let (iu, nu, du) = basis(&self.knots[0], self.points.len(), self.degree[0], uv[0]);
        let (iv, nv, dv) = basis(&self.knots[1], self.points[0].len(), self.degree[1], uv[1]);
        let (mut s, mut su, mut sv) = ([0.0; 3], [0.0; 3], [0.0; 3]);
        for r in 0..=self.degree[0] {
            for q in 0..=self.degree[1] {
                let p = self.points[iu + r][iv + q];
                for c in 0..3 {
                    s[c] += nu[r] * nv[q] * p[c];
                    su[c] += du[r] * nv[q] * p[c];
                    sv[c] += nu[r] * dv[q] * p[c];
                }
            }
        }
        (s, su, sv)
    }

    /// `uv` brought back into the wall: wrapped along a closed parameter, clamped along an open.
    fn inside(&self, mut uv: [f64; 2]) -> [f64; 2] {
        for a in 0..2 {
            let [lo, hi] = self.domain(a);
            uv[a] = if self.closed[a] { lo + (uv[a] - lo).rem_euclid(hi - lo) } else { uv[a].clamp(lo, hi) };
        }
        uv
    }

    /// The foot of `p` on the wall near `guess` (Gauss-Newton), and its distance. A foot that
    /// stops short of the nearest point only reads further away: the test stays conservative.
    fn drop(&self, p: P3, guess: [f64; 2]) -> ([f64; 2], f64) {
        let mut uv = self.inside(guess);
        let mut best = (uv, dist(self.at(uv).0, p));
        for _ in 0..24 {
            let (s, su, sv) = self.at(uv);
            let r = sub(p, s);
            let (a, b, c) = (dot(su, su), dot(su, sv), dot(sv, sv));
            let det = a * c - b * b;
            if !(det > 0.0) {
                break;
            }
            let (x, y) = (dot(su, r), dot(sv, r));
            let step = [(c * x - b * y) / det, (a * y - b * x) / det];
            let mut scale = 1.0;
            let mut moved = false;
            for _ in 0..6 {
                let next = self.inside([uv[0] + scale * step[0], uv[1] + scale * step[1]]);
                let d = dist(self.at(next).0, p);
                if d < best.1 {
                    (uv, best, moved) = (next, (next, d), true);
                    break;
                }
                scale *= 0.5;
            }
            if !moved {
                break;
            }
        }
        best
    }

    /// Where the wall is nearest `p` among a scan of every span (four places each way): a start
    /// for [`Wall::drop`] where nothing is known yet.
    fn scan(&self, p: P3, fixed: Option<(usize, f64)>) -> [f64; 2] {
        let places = |a: usize| -> Vec<f64> {
            if let Some((f, t)) = fixed
                && f == a
            {
                return vec![t];
            }
            let (k, [lo, hi]) = (&self.knots[a], self.domain(a));
            let mut out = vec![];
            for w in k.windows(2).filter(|w| w[1] > w[0] && w[0] >= lo && w[1] <= hi) {
                out.extend((0..4).map(|i| w[0] + (w[1] - w[0]) * (i as f64 + 0.5) / 4.0));
            }
            out
        };
        let (us, vs) = (places(0), places(1));
        let mut best = ([us[0], vs[0]], f64::INFINITY);
        for &u in &us {
            for &v in &vs {
                let d = dist(self.at([u, v]).0, p);
                if d < best.1 {
                    best = ([u, v], d);
                }
            }
        }
        best.0
    }
}

/// How the wall's parameters follow angle and station, found from the wall itself.
struct Chart<'a> {
    wall: &'a Wall,
    /// Which wall parameter runs round the section.
    round: usize,
    /// The wall parameter at angle 0 and what a full turn adds to it (signed).
    zero: f64,
    turn: f64,
    /// The wall parameter of each section, in order.
    across: Vec<f64>,
}

impl<'a> Chart<'a> {
    /// The chart of a wall that closes round its sections: `grid[j][i]` is the true point of
    /// section `j` at turn `i / n`.
    fn closed(wall: &'a Wall, grid: &[Vec<P3>]) -> Result<Chart<'a>, String> {
        let round = match wall.closed {
            [true, false] => 0,
            [false, true] => 1,
            _ => return Err("freeform skin: the loft's wall does not close round its sections alone".into()),
        };
        let n = grid[0].len();
        let start = wall.drop(grid[0][0], wall.scan(grid[0][0], None));
        if start.1 > ACCEPT {
            return Err(lost());
        }
        let start = start.0;
        let [lo, hi] = wall.domain(round);
        let span = hi - lo;
        // one knot on: which way round the wall's parameter runs
        let mut next = start;
        let mut sign = 0.0;
        for s in [1.0, -1.0] {
            let mut guess = start;
            guess[round] += s * span / n as f64;
            let (uv, d) = wall.drop(grid[0][1], guess);
            if d <= ACCEPT {
                (next, sign) = (uv, s);
                break;
            }
        }
        if sign == 0.0 {
            return Err(lost());
        }
        let mut step = (next[round] - start[round]) * sign;
        step = step.rem_euclid(span) * sign;
        if (step.abs() * n as f64 - span).abs() > 0.5 * span {
            return Err(lost());
        }
        Chart { wall, round, zero: start[round], turn: sign * span, across: vec![] }.with_sections(grid, start[1 - round])
    }

    /// The chart of one patch's wall, open both ways: `grid[j]` is section `j`'s true points
    /// from one crease to the next, evenly spaced in the patch's parameter. `None` where the
    /// wall is not this patch's (its corners and first knot are elsewhere).
    fn open(wall: &'a Wall, grid: &[Vec<P3>], size: f64) -> Option<Chart<'a>> {
        let (first, last) = (&grid[0], &grid[grid.len() - 1]);
        let n = first.len() - 1;
        let near = |uv: [f64; 2], p: P3| dist(wall.at(uv).0, p) <= 1e-7 * (1.0 + size);
        for round in [0, 1] {
            let ([r0, r1], [a0, a1]) = (wall.domain(round), wall.domain(1 - round));
            for (zero, turn) in [(r0, r1 - r0), (r1, r0 - r1)] {
                for (from, to) in [(a0, a1), (a1, a0)] {
                    let uv = |u: f64, across: f64| {
                        let mut uv = [0.0; 2];
                        (uv[round], uv[1 - round]) = (zero + u * turn, across);
                        uv
                    };
                    let probes = [(0.0, from, first[0]), (1.0, from, first[n]), (1.0 / n as f64, from, first[1]), (0.0, to, last[0]), (1.0, to, last[n])];
                    if probes.iter().all(|&(u, across, p)| near(uv(u, across), p)) {
                        return Chart { wall, round, zero, turn, across: vec![] }.with_sections(grid, from).ok();
                    }
                }
            }
        }
        None
    }

    /// The wall parameter of each section, found from each section's first point.
    fn with_sections(mut self, grid: &[Vec<P3>], first: f64) -> Result<Chart<'a>, String> {
        let (wall, round) = (self.wall, self.round);
        let mut start = [0.0; 2];
        (start[round], start[1 - round]) = (self.zero, first);
        self.across = vec![first];
        for row in &grid[1..] {
            let mut guess = start;
            guess[1 - round] = wall.scan(row[0], Some((round, start[round])))[1 - round];
            let (uv, d) = wall.drop(row[0], guess);
            if d > ACCEPT {
                return Err(lost());
            }
            self.across.push(uv[1 - round]);
        }
        let across = &self.across;
        if across.windows(2).any(|w| (w[1] - w[0]) * (across[across.len() - 1] - across[0]) <= 0.0) {
            return Err(lost());
        }
        Ok(self)
    }

    /// The distance from the true point `p` at `u` (0 to 1) of the way round the wall, `f` of
    /// the way from section `j` to the next, to the wall.
    fn miss(&self, p: P3, u: f64, j: usize, f: f64) -> f64 {
        let mut guess = [0.0; 2];
        guess[self.round] = self.zero + u * self.turn;
        guess[1 - self.round] = self.across[j] + f * (self.across[j + 1] - self.across[j]);
        self.wall.drop(p, guess).1
    }
}

fn lost() -> String {
    "freeform skin: the loft's wall does not pass through its own sections".to_string()
}

/// One patch's face as SolidCore built it: its wall, or the plane SolidCore knew a flat wall
/// for (a point of it and its unit normal).
enum Side<'a> {
    Wall(Chart<'a>),
    Plane(P3, P3),
}

impl Side<'_> {
    /// The distance from the true point `p` (`u` of the way round the patch, `f` of the way
    /// from section `j` to the next) to the face.
    fn miss(&self, p: P3, u: f64, j: usize, f: f64) -> f64 {
        match self {
            Side::Wall(chart) => chart.miss(p, u, j, f),
            Side::Plane(origin, normal) => dot(sub(p, *origin), *normal).abs(),
        }
    }
}

/// A true point to test the built wall against: a point of `patch` (`u` of the way round it,
/// `f` of the way from section `j` to the next), and the neighbouring patch and place the
/// point may lie on instead. A joint's point (`edge`) must lie on both.
struct Probe {
    p: P3,
    patch: usize,
    u: f64,
    j: usize,
    f: f64,
    other: Option<(usize, f64)>,
    edge: bool,
}

impl Probe {
    fn miss(&self, sides: &[Side]) -> f64 {
        let here = sides[self.patch].miss(self.p, self.u, self.j, self.f);
        match self.other {
            Some((patch, u)) if self.edge => here.max(sides[patch].miss(self.p, u, self.j, self.f)),
            Some((patch, u)) if here > ACCEPT => here.min(sides[patch].miss(self.p, u, self.j, self.f)),
            _ => here,
        }
    }
}

/// The closed solid whose wall passes within 1 µm of `point(angle, station)` for every angle
/// (radians, counter-clockwise, period 2π) and station (0 to 1), its ends closed on the planes
/// of its first and last sections. `straight` says the wall is ruled: straight lines join the
/// two end sections at each angle, and only those two sections are built. Sections may have
/// creases and bends (see the module's notes); the wall is one face between each two.
///
/// Refuses (and builds nothing) where the oracle does, where the fit is not reached within the
/// work cap, where a ruled wall's true points leave its rulings, where creases meet in a way
/// the skin cannot cut round, where an end section is not planar, and where SolidCore does not
/// return one valid closed solid.
pub(super) fn skin(point: impl Fn(f64, f64) -> Result<[f64; 3], String>, straight: bool) -> Result<Body, String> {
    let mut bodies = lengths(&point, straight, ACCEPT)?;
    if bodies.len() == 1 {
        return Ok(bodies.remove(0));
    }
    join(bodies).or_else(|first| lengths(&point, straight, SHARED).and_then(join).map_err(|_| first))
}

/// The skin's lengths, in order, cut where its joints cross; the sections they share are
/// fitted within `shared`.
fn lengths(point: &dyn Fn(f64, f64) -> Result<P3, String>, straight: bool, shared: f64) -> Result<Vec<Body>, String> {
    let mut todo = vec![[0.0, 1.0]];
    let mut bodies: Vec<Body> = vec![];
    while let Some([a, b]) = todo.pop() {
        let accept = [if a > 0.0 { shared } else { ACCEPT }, if b < 1.0 { shared } else { ACCEPT }];
        match piece(&|angle, s| point(angle, a + (b - a) * s), straight, accept)? {
            Built::Body(body) => bodies.push(body),
            Built::Cut(s) => {
                if straight || todo.len() + bodies.len() + 2 > PIECES {
                    return Err(format!("freeform skin: its joints meet at more places along it than {PIECES} skins can cut round"));
                }
                let cut = a + (b - a) * s;
                todo.extend([[cut, b], [a, cut]]);
            }
        }
    }
    Ok(bodies)
}

/// The lengths of a skin as one valid solid.
fn join(bodies: Vec<Body>) -> Result<Body, String> {
    let mut bodies = bodies.into_iter();
    let mut whole = bodies.next().ok_or("freeform skin: nothing built")?;
    for next in bodies {
        whole = match crate::brep_ops::boolean_past_rims(&whole, &next, BooleanOp::Union) {
            Ok(Some(body)) => body,
            Ok(None) => return Err("freeform skin: joining two lengths of the skin left nothing".into()),
            Err(e) => return Err(format!("freeform skin: joining two lengths of the skin failed: {e}")),
        };
    }
    checked(whole)
}

/// One length of a skin: its solid, or the station to cut it at (two joints cross there, or a
/// crease opens into a round), each side to be built as its own skin.
enum Built {
    Body(Body),
    Cut(f64),
}

/// Its two end sections are fitted within `ends`.
fn piece(point: &dyn Fn(f64, f64) -> Result<P3, String>, straight: bool, ends: [f64; 2]) -> Result<Built, String> {
    let mut asked = 0usize;
    let mut known: HashMap<(u64, u64), P3> = HashMap::new();
    let mut ask = |turn: f64, station: f64| -> Result<P3, String> {
        let key = (turn.rem_euclid(1.0).to_bits(), station.to_bits());
        if let Some(p) = known.get(&key) {
            return Ok(*p);
        }
        asked += 1;
        if asked > WORK {
            return Err(format!("freeform skin: no fit within {FIT} mm after {WORK} surface points"));
        }
        let p = point(turn * TAU, station)?;
        if !p.iter().all(|c| c.is_finite()) {
            return Err("freeform skin: a surface point is not finite".into());
        }
        known.insert(key, p);
        Ok(p)
    };
    // The joints, in order round the section, and the spans of each patch between them (of
    // the one closed wall where there are none); the tips of rounds at the end sections.
    let mut tracks: Vec<Track> = vec![];
    let mut tips: Vec<(f64, f64)> = vec![];
    let mut spans = vec![ANGLES[0]];
    let mut m = if straight { 2 } else { STATIONS[0] };
    let mut last_miss = f64::INFINITY;
    let mut frame = Frame { size: 0.0, normal: [0.0, 0.0, 1.0] };
    loop {
        let station = |j: usize| j as f64 / (m - 1) as f64;
        let k = tracks.len();
        let patches = k.max(1);

        // each joint's turn at each section
        let mut corners = vec![vec![0.0; k]; m];
        let mut fixed = vec![vec![false; k]; m];
        for j in 0..m {
            for (c, track) in tracks.iter_mut().enumerate() {
                let (t, real) = track.at(&mut ask, frame, station(j))?;
                (corners[j][c], fixed[j][c]) = (t, real && track.kind == Kind::Crease);
            }
        }
        // in one order all along: where two change places, the skin is cut (or, at an end,
        // they meet there and are held a hair apart)
        let apart = |row: &[f64], c: usize| end_of(row, c) - row[c] > 1e-9;
        let middle = m / 2;
        for c in 0..k {
            if k < 2 {
                break;
            }
            if !apart(&corners[middle], c) {
                return Err(format!("freeform skin: two joints run together at station {:.4}", station(middle)));
            }
            // out from the middle each way, to the first section where the two have changed places
            for way in [-1isize, 1] {
                let mut j = middle as isize + way;
                while j >= 0 && (j as usize) < m && apart(&corners[j as usize], c) {
                    j += way;
                }
                if j < 0 || j as usize >= m {
                    continue;
                }
                let j = j as usize;
                let s = crossing(&mut ask, frame, &mut tracks, c, station(j), station((j as isize - way) as usize))?;
                if (j == 0 && s <= NEAR_END) || (j == m - 1 && s >= 1.0 - NEAR_END) {
                    continue;
                }
                if straight || s <= NEAR_END || s >= 1.0 - NEAR_END {
                    return Err(format!("freeform skin: two joints cross at station {s:.6}"));
                }
                return Ok(Built::Cut(s));
            }
        }
        for j in [0, m - 1] {
            let s = station(j);
            let here: Vec<f64> = tips.iter().filter(|tip| tip.0 == s).map(|tip| tip.1).collect();
            // a hair, in turns, by how fast the section runs there
            let mut hair = |t: f64| -> Result<f64, String> {
                let speed = dist(ask(t + 1e-6, s)?, ask(t - 1e-6, s)?) / 2e-6;
                Ok(if speed > 0.0 { (HAIR / speed).min(1e-5) } else { 1e-5 })
            };
            pinch(&mut corners[j], &fixed[j], &here, &mut hair)?;
        }
        if let Some(j) = (0..m).find(|&j| k >= 2 && (0..k).any(|c| !(end_of(&corners[j], c) - corners[j][c] > 0.0))) {
            return Err(format!("freeform skin: two joints meet at station {:.4}", station(j)));
        }

        // grid[c][j]: patch c of section j, from its joint to the next
        let mut grid: Vec<Vec<Vec<P3>>> = Vec::with_capacity(patches);
        for c in 0..patches {
            let n = spans[c];
            let mut rows = Vec::with_capacity(m);
            for (j, row) in corners.iter().enumerate() {
                let count = if k == 0 { n } else { n + 1 };
                // a patch ends on the next patch's first point, the very same
                let turn = |i: usize| if i < n { turn_of(row, c, i as f64 / n as f64) } else { row[(c + 1) % k] };
                rows.push((0..count).map(|i| ask(turn(i), station(j))).collect::<Result<Vec<_>, _>>()?);
            }
            grid.push(rows);
        }
        if frame.size == 0.0 {
            let all = || grid.iter().flatten().flatten();
            let reach = [0, 1, 2].map(|c| all().map(|p| p[c]).fold(f64::NEG_INFINITY, f64::max) - all().map(|p| p[c]).fold(f64::INFINITY, f64::min));
            // the first section's area vector: the way its angles run
            let ring = &grid[0][0];
            let mut area = [0.0; 3];
            for (i, a) in ring.iter().enumerate() {
                let b = ring[(i + 1) % ring.len()];
                area = [area[0] + a[1] * b[2] - a[2] * b[1], area[1] + a[2] * b[0] - a[0] * b[2], area[2] + a[0] * b[1] - a[1] * b[0]];
            }
            let length = dot(area, area).sqrt();
            if !(length > 0.0) {
                return Err("freeform skin: its first section encloses no area".into());
            }
            frame = Frame { size: dot(reach, reach).sqrt(), normal: area.map(|c| c / length) };
        }
        let sections: Vec<Vec<Section>> = grid.iter().map(|rows| rows.iter().map(|row| if k == 0 { Section::through(row) } else { Section::open(row) }).collect()).collect();

        // each section between its knots
        let mut fails: Vec<(f64, usize, usize, usize)> = vec![];
        for c in 0..patches {
            let n = spans[c];
            for j in 0..m {
                let accept = if j == 0 {
                    ends[0]
                } else if j == m - 1 {
                    ends[1]
                } else {
                    ACCEPT
                };
                for i in 0..n {
                    let mut worst = 0.0_f64;
                    for f in [0.5, between(i, j, 0.37 * c as f64)] {
                        let u = (i as f64 + f) / n as f64;
                        worst = worst.max(dist(sections[c][j].at(u), ask(turn_of(&corners[j], c, u), station(j))?));
                    }
                    if worst > accept {
                        fails.push((worst, c, j, i));
                    }
                }
            }
        }
        if !fails.is_empty() {
            // A joint the fit cannot follow? Look where it fails worst.
            fails.sort_by(|a, b| b.0.total_cmp(&a.0));
            let mut found: Vec<(usize, f64)> = vec![];
            let mut fresh: Vec<Track> = vec![];
            let mut changed = false;
            let mut looks = 0;
            for &(_, c, j, i) in &fails {
                let (n, s) = (spans[c] as f64, station(j));
                let (lo, hi) = (i as f64 - 1.0, i as f64 + 2.0);
                // clear of the patch's own joints at its ends
                let (lo, hi) = if k == 0 { (lo / n, hi / n) } else { (turn_of(&corners[j], c, lo.max(0.0) / n) + 1e-7, turn_of(&corners[j], c, hi.min(n) / n) - 1e-7) };
                if found.iter().any(|&(at, t)| at == j && (t - lo).rem_euclid(1.0) <= hi - lo) {
                    continue;
                }
                if looks == LOOKS {
                    break;
                }
                looks += 1;
                // a crease there, and a bend beside it (on the failing span's side of any crease)
                let middle = if k == 0 { (i as f64 + 0.5) / n } else { turn_of(&corners[j], c, (i as f64 + 0.5) / n) };
                let mut follow = vec![];
                follow.extend(creases::bend(&mut ask, frame, s, lo, hi, None, Some(middle))?);
                follow.extend(creases::crease(&mut ask, frame, s, lo, hi, None)?);
                follow.retain(|joint| !tips.iter().any(|&(at, t)| at == s && ((joint.t - t + 0.5).rem_euclid(1.0) - 0.5).abs() <= creases::WINDOW));
                found.extend(follow.iter().map(|joint| (j, joint.t)));
                let mut follow: Vec<(f64, creases::Joint)> = follow.into_iter().map(|joint| (s, joint)).collect();
                while let Some((s, joint)) = follow.pop() {
                    if let Some(taken) = tracks.iter_mut().chain(&mut fresh).find_map(|track| track.adopt(s, joint)) {
                        changed |= taken;
                        continue;
                    }
                    match creases::trace(&mut ask, frame, joint, s)? {
                        // a bend seen at one station only is not followed: nothing confirms it
                        Traced::Track(track) if track.kind == Kind::Bend && track.seen() < 2 => {}
                        Traced::Track(track) => fresh.push(track),
                        Traced::Opens(_) if straight => return Err("freeform skin: a crease opens into a round along straight rulings".into()),
                        Traced::Opens(at) => return Ok(Built::Cut(at)),
                        Traced::Tip { station: end, t, jump, reach } => {
                            // the round's two edges, looked for a little way in from its tip
                            tips.push((end, t));
                            let mut inward = 4.0 * reach.max(4e-6);
                            while inward <= 1.0 / 64.0 {
                                let s = if end == 0.0 { inward } else { 1.0 - inward };
                                let (lo, hi) = (t - creases::WINDOW, t + creases::WINDOW);
                                let first = creases::bend(&mut ask, frame, s, lo, hi, Some(jump.signum()), Some(t))?;
                                let second = creases::bend(&mut ask, frame, s, lo, hi, Some(-jump.signum()), Some(t))?;
                                if let (Some(a), Some(b)) = (first, second)
                                    && a.t < b.t
                                {
                                    follow.extend([(s, a), (s, b)]);
                                    break;
                                }
                                inward *= 4.0;
                            }
                        }
                    }
                }
            }
            if !fresh.is_empty() {
                // in order half-way along; each new patch starts from its share of the patch
                // it was cut from
                let mut old = vec![];
                for c in 0..k {
                    old.push(tracks[c].at(&mut ask, frame, 0.5)?.0);
                }
                let old: Vec<(f64, f64, usize)> = if k == 0 { vec![(0.0, 1.0, spans[0])] } else { (0..k).map(|c| (old[c], end_of(&old, c), spans[c])).collect() };
                tracks.append(&mut fresh);
                let mut order = vec![];
                for mut track in tracks.drain(..) {
                    let t = track.at(&mut ask, frame, 0.5)?.0;
                    track.shift(-t.floor());
                    order.push((t - t.floor(), track));
                }
                order.sort_by(|a, b| a.0.total_cmp(&b.0));
                let first: Vec<f64> = order.iter().map(|x| x.0).collect();
                tracks = order.into_iter().map(|x| x.1).collect();
                spans = (0..first.len())
                    .map(|c| {
                        let (a, b) = (first[c], end_of(&first, c));
                        let (from, to, n) = old.iter().copied().find(|&(from, to, _)| (0.5 * (a + b) - from).rem_euclid(1.0) < to - from).unwrap_or(old[0]);
                        ((n as f64 * (b - a) / (to - from)).ceil() as usize).clamp(4, ANGLES[1])
                    })
                    .collect();
                continue;
            }
            if changed {
                continue;
            }
            for c in 0..patches {
                if let Some(&(worst, ..)) = fails.iter().find(|f| f.1 == c) {
                    if spans[c] >= ANGLES[1] {
                        return Err(format!("freeform skin: a section is still {worst:.3e} mm off at {} angles", spans[c]));
                    }
                    spans[c] *= 2;
                }
            }
            continue;
        }

        // true points between sections and between knots, and each joint found afresh there
        let mut probes = vec![];
        for j in 0..m - 1 {
            let gap = station(j + 1) - station(j);
            for c in 0..patches {
                let n = spans[c];
                let f = between(j, c, 0.75);
                let s = station(j) + f * gap;
                if k > 0
                    && let (t, true) = tracks[c].at(&mut ask, frame, s)?
                {
                    // a crease lies on both its walls; a bend, where the wall runs on smoothly, on either
                    probes.push(Probe { p: ask(t, s)?, patch: c, u: 0.0, j, f, other: Some(((c + k - 1) % k, 1.0)), edge: tracks[c].kind == Kind::Crease });
                }
                for i in 0..n {
                    let (u, f) = ((i as f64 + between(i, j, 0.25 + 0.37 * c as f64)) / n as f64, between(j, i, 0.5));
                    let s = station(j) + f * gap;
                    // between the sections' own joints, as the wall's edges run
                    let turn = turn_of(&corners[j], c, u) + f * (turn_of(&corners[j + 1], c, u) - turn_of(&corners[j], c, u));
                    let other = if k == 0 {
                        None
                    } else if i == 0 {
                        Some(((c + k - 1) % k, 1.0))
                    } else if i == n - 1 {
                        Some(((c + 1) % k, 0.0))
                    } else {
                        None
                    };
                    probes.push(Probe { p: ask(turn, s)?, patch: c, u, j, f, other, edge: false });
                }
            }
        }

        let curves: Vec<Vec<Curve>> = (0..m).map(|j| sections.iter().map(|s| s[j].curve()).collect()).collect();
        let body = sweep::loft(&curves, if straight { 1 } else { 3 }, true).map_err(|e| format!("freeform skin: loft: {e}"))?;
        let (record, _) = body.to_record().map_err(|e| format!("freeform skin: to_record: {e}"))?;
        let (mut walls, mut planes) = (vec![], vec![]);
        for face in &record.faces {
            if let Some(wall) = Wall::read(face.nurbs.as_deref().unwrap_or(&face.surface))? {
                walls.push(wall);
                continue;
            }
            let (origin, a, b) = match face.surface {
                Surface::Plane { origin, u_axis, v_axis } => (origin, u_axis, v_axis),
                Surface::PlaneThrough { origin, u_point, v_point } => (origin, sub(u_point, origin), sub(v_point, origin)),
                _ => return Err("freeform skin: the loft made a face that is neither a wall nor a plane".into()),
            };
            let normal = [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
            let length = dot(normal, normal).sqrt();
            planes.push((origin, normal.map(|c| c / length)));
        }
        if record.faces.len() != patches + 2 {
            return Err(format!("freeform skin: the loft made {} faces, not {patches} sides and two planar ends", record.faces.len()));
        }
        // each patch's face: its wall (SolidCore's own order first), or the plane a flat
        // patch was built on
        let mut sides: Vec<Side> = Vec::with_capacity(patches);
        if k == 0 {
            let [wall] = walls.as_slice() else { return Err(format!("freeform skin: the loft made {} walls, not one sharing its seam", walls.len())) };
            sides.push(Side::Wall(Chart::closed(wall, &grid[0])?));
        } else {
            let mut free = vec![true; walls.len()];
            for c in 0..patches {
                let wall = (0..walls.len()).map(|o| (c + o) % walls.len()).filter(|&w| free[w]).find_map(|w| Chart::open(&walls[w], &grid[c], frame.size).map(|chart| (w, chart)));
                if let Some((w, chart)) = wall {
                    free[w] = false;
                    sides.push(Side::Wall(chart));
                    continue;
                }
                let flat = |&(o, n): &(P3, P3)| grid[c].iter().flatten().all(|&p| dot(sub(p, o), n).abs() <= 1e-6 * (1.0 + frame.size));
                let &(origin, normal) = planes.iter().find(|plane| flat(plane)).ok_or_else(lost)?;
                sides.push(Side::Plane(origin, normal));
            }
        }

        // the wall as built, in every cell between sections and between knots
        let mut misses = vec![0.0_f64; patches];
        for probe in &probes {
            let miss = probe.miss(&sides);
            misses[probe.patch] = misses[probe.patch].max(miss);
            if let (true, Some((other, _))) = (probe.edge, probe.other) {
                misses[other] = misses[other].max(miss);
            }
        }
        let miss = misses.iter().fold(0.0_f64, |a, &b| a.max(b));
        if miss <= ACCEPT {
            return checked(body).map(Built::Body);
        }
        let widen = |spans: &mut Vec<usize>| {
            let mut any = false;
            for c in (0..patches).filter(|&c| misses[c] > ACCEPT) {
                if spans[c] < ANGLES[1] {
                    (spans[c], any) = (spans[c] * 2, true);
                }
            }
            any
        };
        if straight {
            // The sections fit, so the true surface leaves the straight line between them.
            if miss > 4.0 * ACCEPT || !widen(&mut spans) {
                return Err(format!("freeform skin: the surface is {miss:.3e} mm off the straight rulings between its two sections"));
            }
            continue;
        }
        // More sections; more angles too when the last doubling of sections did not help (the
        // shape between sections turns faster than at them).
        let widened = (miss > 0.5 * last_miss || m >= STATIONS[1]) && widen(&mut spans);
        if m < STATIONS[1] {
            m = 2 * m - 1;
        } else if !widened {
            return Err(format!("freeform skin: the wall is still {miss:.3e} mm off at {} angles and {m} sections", spans.iter().sum::<usize>()));
        }
        last_miss = miss;
    }
}

/// The station between `bad` and `good` where joint `c` and the next change places (they are
/// apart, in order, at `good`, and not at `bad`).
fn crossing(ask: creases::Ask, frame: Frame, tracks: &mut [Track], c: usize, bad: f64, good: f64) -> Result<f64, String> {
    let k = tracks.len();
    let mut gap = |s: f64| -> Result<f64, String> {
        let next = tracks[(c + 1) % k].at(ask, frame, s)?.0 + if c + 1 == k { 1.0 } else { 0.0 };
        Ok(next - tracks[c].at(ask, frame, s)?.0)
    };
    let (mut a, mut ga, mut b, mut gb) = (bad, gap(bad)?, good, gap(good)?);
    if ga >= 0.0 {
        return Ok(a);
    }
    for round in 0..24 {
        if (b - a).abs() <= 1e-9 {
            break;
        }
        // the straight line's crossing, and every other time the middle
        let s = if round % 2 == 0 { a - ga * (b - a) / (gb - ga) } else { 0.5 * (a + b) };
        let g = gap(s)?;
        if g < 0.0 { (a, ga) = (s, g) } else { (b, gb) = (s, g) }
    }
    Ok(a - ga * (b - a) / (gb - ga))
}

/// Hold the joints of an end section's `row` a hair apart where they meet there (a round
/// closing to its tip, a bend running into a crease): each run of joints closer than
/// `hair(turn)` is spread a hair apart, in order, about its crease (`fixed`), else about the
/// tip it closes on (`tips`), else about its middle.
fn pinch(row: &mut [f64], fixed: &[bool], tips: &[f64], hair: &mut dyn FnMut(f64) -> Result<f64, String>) -> Result<(), String> {
    let k = row.len();
    if k < 2 {
        return Ok(());
    }
    // from just past the widest gap, so no run wraps round the end of the row
    let widest = (0..k).max_by(|&a, &b| (end_of(row, a) - row[a]).total_cmp(&(end_of(row, b) - row[b]))).unwrap_or(0);
    let start = (widest + 1) % k;
    let wrapped = |i: usize| if (start + i) % k < start { 1.0 } else { 0.0 };
    let mut v: Vec<f64> = (0..k).map(|i| row[(start + i) % k] + wrapped(i)).collect();
    let mut i = 0;
    while i < k {
        let gap = hair(v[i])?;
        let mut e = i;
        while e + 1 < k && v[e + 1] - v[e] < gap {
            e += 1;
        }
        if e > i {
            let held: Vec<usize> = (i..=e).filter(|&x| fixed[(start + x) % k]).collect();
            let (index, turn) = match held.as_slice() {
                [] => {
                    let middle = (i..=e).map(|x| v[x]).sum::<f64>() / (e - i + 1) as f64;
                    let tip = tips.iter().map(|&t| middle + ((t - middle + 0.5).rem_euclid(1.0) - 0.5)).find(|t| (t - middle).abs() <= creases::WINDOW);
                    (0.5 * (i + e) as f64, tip.unwrap_or(middle))
                }
                [x] => (*x as f64, v[*x]),
                _ => return Err("freeform skin: two creases meet at an end section".into()),
            };
            for x in i..=e {
                v[x] = turn + (x as f64 - index) * gap;
            }
        }
        i = e + 1;
    }
    for i in 0..k {
        row[(start + i) % k] = v[i] - wrapped(i);
    }
    Ok(())
}

/// The turn where patch `c` ends: the next joint's, a full turn on for the last patch.
fn end_of(row: &[f64], c: usize) -> f64 {
    if c + 1 < row.len() { row[c + 1] } else { row[0] + 1.0 }
}

/// The turn `u` of the way round patch `c` of a section whose joints are at `row` (round the
/// whole section where there are none).
fn turn_of(row: &[f64], c: usize, u: f64) -> f64 {
    if row.is_empty() { u } else { row[c] + (end_of(row, c) - row[c]) * u }
}

pub(super) fn checked(body: Body) -> Result<Body, String> {
    let report = body.check(CheckLevel::All).map_err(|e| format!("freeform skin: check: {e}"))?;
    if !report.is_valid() {
        return Err(format!("freeform skin: the lofted solid is not valid: {}", report.text.lines().next().unwrap_or("")));
    }
    Ok(body)
}

/// Piecewise linear along the span, cubic round the section. Never interpolate
/// across a supplied station, where the tangent can change discontinuously.
pub(super) fn ruled(point: impl Fn(f64, f64) -> Result<P3, String>, spans: usize) -> Result<Body, String> {
    let (mut n, mut m) = (ANGLES[0], spans);
    let mut remaining = WORK;
    'fit: loop {
        if n > ANGLES[1] || m >= STATIONS[1] || 3 * n * (m + 1) > remaining {
            return Err(format!("station loft: no fit within {FIT} mm"));
        }
        remaining -= 3 * n * (m + 1);
        let ask = |u: f64, v: f64| {
            let p = point(TAU * u / n as f64, v / m as f64)?;
            if p.iter().all(|x| x.is_finite()) { Ok(p) } else { Err("non-finite station".to_string()) }
        };
        let mut sections: Vec<Section> = vec![];
        for j in 0..=m {
            let samples = (0..n).map(|i| ask(i as f64, j as f64)).collect::<Result<Vec<_>, _>>()?;
            let sec = Section::through(&samples);
            for i in 0..samples.len() {
                let a = i as f64 + between(i, j, 0.25);
                if dist(sec.at(a / n as f64), ask(a, j as f64)?) > ACCEPT * 0.5 {
                    n *= 2;
                    continue 'fit;
                }
            }
            sections.push(sec);
        }
        for (j, w) in sections.windows(2).enumerate() {
            for i in 0..n {
                let a = i as f64 + between(i, j, 0.25);
                let f = between(j, i, 0.5);
                let [p, q] = [0, 1].map(|k| w[k].at(a / n as f64));
                let on_ruling = std::array::from_fn(|k| p[k] + f * (q[k] - p[k]));
                if dist(on_ruling, ask(a, j as f64 + f)?) > ACCEPT {
                    m *= 2;
                    continue 'fit;
                }
            }
        }
        let curves: Vec<_> = sections.iter().map(|s| vec![s.curve()]).collect();
        return checked(sweep::loft(&curves, 1, true).map_err(|e| e.to_string())?);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solidcore_ops::boolean::boolean;

    fn valid(body: &Body) {
        let report = body.check(CheckLevel::All).unwrap();
        assert!(report.is_valid(), "{}", report.text);
        assert_eq!(body.counts().unwrap()[0], 3, "a wall and two planar ends");
    }

    /// The volume of the solid of `point`, by its own sections (a fine midpoint sum, no B-rep).
    fn volume(point: impl Fn(f64, f64) -> [f64; 3]) -> f64 {
        let (n, m) = (4000, 400);
        let mut total = 0.0;
        for j in 0..m {
            let s = (j as f64 + 0.5) / m as f64;
            let ring: Vec<_> = (0..n).map(|i| point(TAU * i as f64 / n as f64, s)).collect();
            let area: f64 = (0..n).map(|i| (ring[i][0] * ring[(i + 1) % n][1] - ring[(i + 1) % n][0] * ring[i][1]) / 2.0).sum();
            let dz = point(0.0, (j + 1) as f64 / m as f64)[2] - point(0.0, j as f64 / m as f64)[2];
            total += area * dz;
        }
        total
    }

    #[test]
    fn straight_lobed_prism_is_a_valid_solid_of_the_true_volume() {
        // 96 lobes: three to each starting knot span, so knots alone see a plain circle
        let r = |a: f64| 10.0 + 0.3 * (96.0 * a).cos();
        let point = |a: f64, s: f64| [r(a) * a.cos(), r(a) * a.sin(), 12.0 * s];
        let body = skin(|a, s| Ok(point(a, s)), true).unwrap();
        valid(&body);
        let exact = std::f64::consts::PI * (100.0 + 0.09 / 2.0) * 12.0;
        let got = body.volume(1e-6).unwrap();
        assert!((got - exact).abs() < 2e-3 * 2.0 * std::f64::consts::PI * 10.0 * 12.0, "{got} vs {exact}");
    }

    #[test]
    fn twisting_tapering_skin_is_a_valid_solid_and_takes_a_cut() {
        let point = |a: f64, s: f64| {
            let r = 8.0 + 3.0 * s * s + (1.0 - 0.5 * s) * (5.0 * a + 2.0 * s).cos();
            [r * a.cos() + 2.0 * s, r * a.sin(), 20.0 * s]
        };
        let body = skin(|a, s| Ok(point(a, s)), false).unwrap();
        valid(&body);
        let (exact, got) = (volume(point), body.volume(1e-6).unwrap());
        assert!((got - exact).abs() < 0.05, "{got} vs {exact}");

        let hole = solidcore_ops::body::make_cylinder([1.0, 0.0, -1.0], 3.0, 22.0).unwrap();
        let cut = boolean(body, hole, BooleanOp::Subtract).unwrap().unwrap();
        let report = cut.check(CheckLevel::All).unwrap();
        assert!(report.is_valid(), "{}", report.text);
        let bored = cut.volume(1e-6).unwrap();
        let bore = std::f64::consts::PI * 9.0 * 20.0;
        assert!((got - bored - bore).abs() < 1e-3 * bore, "{got} - {bored} vs {bore}");
    }

    #[test]
    fn refuses_what_it_cannot_resolve_or_rule() {
        // lobes finer than the work cap can follow
        let fine = |a: f64, s: f64| {
            let r = 10.0 + 0.3 * (100_000.0 * a).cos();
            Ok([r * a.cos(), r * a.sin(), 5.0 * s])
        };
        assert!(skin(fine, true).is_err());
        // a wall that bulges between its ends is not ruled
        let barrel = |a: f64, s: f64| {
            let r = 10.0 + 2.0 * s * (1.0 - s);
            Ok([r * a.cos(), r * a.sin(), 5.0 * s])
        };
        assert!(skin(barrel, true).unwrap_err().contains("straight rulings"));
        // the oracle's own refusal comes through
        assert_eq!(skin(|_, _| Err("no root".to_string()), false).unwrap_err(), "no root");
    }

    /// Faces of the body by kind: planes, everything else.
    fn faces(body: &Body) -> [usize; 2] {
        let (record, _) = body.to_record().unwrap();
        let planes = record.faces.iter().filter(|f| matches!(f.surface, Surface::Plane { .. } | Surface::PlaneThrough { .. })).count();
        [planes, record.faces.len() - planes]
    }

    fn sound(body: &Body) {
        let report = body.check(CheckLevel::All).unwrap();
        assert!(report.is_valid(), "{}", report.text);
    }

    /// The point of the level set of `f` (rising along every ray from the origin) at `angle`.
    fn on_ray(f: impl Fn(f64, f64) -> f64, angle: f64) -> [f64; 2] {
        let (mut lo, mut hi) = (0.0, 100.0);
        for _ in 0..64 {
            let mid = 0.5 * (lo + hi);
            if f(mid * angle.cos(), mid * angle.sin()) > 0.0 { hi = mid } else { lo = mid }
        }
        let r = 0.5 * (lo + hi);
        [r * angle.cos(), r * angle.sin()]
    }

    #[test]
    fn sharp_rectangular_prism_is_six_planes() {
        let point = |a: f64, s: f64| {
            let [x, y] = on_ray(|x, y| (x.abs() - 4.0).max(y.abs() - 1.5), a);
            Ok([x + 1.0, y - 2.0, 7.0 * s])
        };
        let body = skin(point, true).unwrap();
        sound(&body);
        assert_eq!(faces(&body), [6, 0]);
        let got = body.volume(1e-9).unwrap();
        assert!((got - 8.0 * 3.0 * 7.0).abs() < 1e-5, "{got}");
    }

    #[test]
    fn many_toothed_prism_is_one_wall_between_each_two_creases() {
        // 24 teeth: a root arc, a rising flank, a tip arc and a falling flank to each
        let teeth = 24.0;
        let r = |a: f64| {
            let phase = (a * teeth / TAU).rem_euclid(1.0);
            let rise = |from: f64| ((phase - from) / 0.1).clamp(0.0, 1.0);
            9.0 + 2.0 * (rise(0.3) - rise(0.8))
        };
        let body = skin(|a, s| Ok([r(a) * a.cos(), r(a) * a.sin(), 5.0 * s]), true).unwrap();
        sound(&body);
        assert_eq!(faces(&body), [2, 96]);
        // a tooth's area, by the trapezoid of r squared over its phase
        let mean = 0.3 * 81.0 + 0.4 * 121.0 + 0.2 * (81.0 + 99.0 + 121.0) / 3.0 + 0.1 * 81.0;
        let (exact, got) = (std::f64::consts::PI * mean * 5.0, body.volume(1e-7).unwrap());
        assert!((got - exact).abs() < 2e-3 * TAU * 11.0 * 5.0, "{got} vs {exact}");
    }

    /// The section at blend `k` of Ink's loft of a 4 x 2 rectangle into a 6 x 5 one: eight
    /// creases, four fading at each end.
    fn blended(k: f64, a: f64) -> [f64; 2] {
        on_ray(|x, y| (1.0 - k) * (x.abs() - 2.0).max(y.abs() - 1.0) + k * (x.abs() - 3.0).max(y.abs() - 2.5), a)
    }

    #[test]
    fn loft_between_unlike_rectangles_keeps_creases_that_fade() {
        let body = skin(|a, s| Ok([blended(s, a)[0], blended(s, a)[1], 10.0 * s]), false).unwrap();
        sound(&body);
        assert_eq!(faces(&body), [6, 4]);
        // a quarter of the section: (0,0) (x,0) (x,1+k) (1.5+1.5k,y) (0,y), x = 2+k, y = 1+1.5k
        let quarter = |k: f64| {
            let p = [[0.0, 0.0], [2.0 + k, 0.0], [2.0 + k, 1.0 + k], [1.5 + 1.5 * k, 1.0 + 1.5 * k], [0.0, 1.0 + 1.5 * k]];
            (0..5).map(|i| (p[i][0] * p[(i + 1) % 5][1] - p[(i + 1) % 5][0] * p[i][1]) / 2.0).sum::<f64>()
        };
        let exact = 4.0 * 10.0 * (quarter(0.0) + 4.0 * quarter(0.5) + quarter(1.0)) / 6.0;
        let got = body.volume(1e-9).unwrap();
        assert!((got - exact).abs() < 2e-2, "{got} vs {exact}");
    }

    #[test]
    fn twisting_square_keeps_four_sharp_edges_on_curved_walls() {
        let point = |a: f64, s: f64| {
            let turned = a - 0.8 * s;
            let r = (3.0 + s) / turned.cos().abs().max(turned.sin().abs());
            [r * a.cos(), r * a.sin(), 12.0 * s]
        };
        let body = skin(|a, s| Ok(point(a, s)), false).unwrap();
        sound(&body);
        assert_eq!(faces(&body), [2, 4]);
        // squares of side 2 (3 + s): 4 * 12 * the mean of (3 + s)^2
        let (exact, got) = (4.0 * 12.0 * (9.0 + 3.0 + 1.0 / 3.0), body.volume(1e-7).unwrap());
        assert!((got - exact).abs() < 0.02, "{got} vs {exact}");
    }

    #[test]
    fn creases_that_meet_refuse() {
        // a square's corners cut by a chamfer that closes to nothing at the far end
        let point = |a: f64, s: f64| {
            let [x, y] = on_ray(|x, y| (x.abs() - 2.0).max(y.abs() - 2.0).max((x.abs() + y.abs() - 3.0 - s) / 2f64.sqrt()), a);
            Ok([x, y, 4.0 * s])
        };
        assert!(skin(point, false).is_err());
    }

    /// Ink's field of a rectangle of half sides `h` about the origin: the signed distance.
    fn rect(h: [f64; 2], x: f64, y: f64) -> f64 {
        let q = [x.abs() - h[0], y.abs() - h[1]];
        q[0].max(0.0).hypot(q[1].max(0.0)) + q[0].max(q[1]).min(0.0)
    }

    /// Ink's `loft-z` of field `from` into field `to` over 20 mm, as the skin's oracle.
    fn ink_loft(from: impl Fn(f64, f64) -> f64, to: impl Fn(f64, f64) -> f64) -> impl Fn(f64, f64) -> [f64; 3] {
        move |a, s| {
            let [x, y] = on_ray(|x, y| (1.0 - s) * from(x, y) + s * to(x, y), a);
            [x, y, 20.0 * s]
        }
    }

    fn lofts_to_its_volume(point: impl Fn(f64, f64) -> [f64; 3]) -> Body {
        let body = skin(|a, s| Ok(point(a, s)), false).unwrap();
        sound(&body);
        let (exact, got) = (volume(&point), body.volume(1e-6).unwrap());
        assert!((got - exact).abs() < 0.05, "{got} vs {exact}");
        body
    }

    #[test]
    fn ink_loft_of_a_rectangle_into_a_smaller_like_one() {
        // each small corner is the tip of a round that widens down the loft; the large
        // rectangle's corners run in along its diagonals as creases and cross the rounds' edges
        lofts_to_its_volume(ink_loft(|x, y| rect([15.0, 10.0], x, y), |x, y| rect([9.0, 6.0], x, y)));
    }

    #[test]
    fn ink_loft_of_a_rectangle_into_a_square() {
        let body = lofts_to_its_volume(ink_loft(|x, y| rect([15.0, 10.0], x, y), |x, y| rect([8.0, 8.0], x, y)));
        // built as three lengths, whose slivers SolidCore refuses where the sections they share
        // are not fitted closer: nothing is left between them, only its two ends face along it
        let (record, _) = body.to_record().unwrap();
        let level = |face: &&solidcore_record::brep::Face| match face.surface {
            Surface::Plane { u_axis, v_axis, .. } => u_axis[2].abs().max(v_axis[2].abs()) < 1e-9,
            Surface::PlaneThrough { origin, u_point, v_point } => (u_point[2] - origin[2]).abs().max((v_point[2] - origin[2]).abs()) < 1e-9,
            _ => false,
        };
        assert_eq!(record.faces.iter().filter(level).count(), 2, "a ledge where two lengths join");
    }

    #[test]
    fn ink_loft_of_a_rectangle_into_circles_inside_and_outside_it() {
        lofts_to_its_volume(ink_loft(|x, y| rect([15.0, 10.0], x, y), |x, y| x.hypot(y) - 6.0));
        lofts_to_its_volume(ink_loft(|x, y| rect([15.0, 10.0], x, y), |x, y| x.hypot(y) - 21.0));
    }
}
