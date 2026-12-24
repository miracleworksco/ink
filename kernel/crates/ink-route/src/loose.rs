//! Loose wires, let go and settled together. Each is an inextensible elastic
//! rod of its own weight and bending stiffness, held by its two leads, that
//! rests on the parts, on the other wires and in its clips and ties. It
//! starts on the shortest way round the parts, and through what it is laid by
//! (`via`), and comes to rest where the forces on it balance: bending, weight and
//! contact, with no twist and no set from earlier bending. Friction moves
//! nothing: it only stops a slide that would gain less than rubbing takes.
//!
//! They start as threads and swell to their thickness as their spare length is
//! fed in, so that where each ends up follows from where it is laid and not
//! from which of them happened to meet first.
//!
//! The rest shape is found on points along each wire (`Loom`), by Newton
//! steps with each contact a plane where it stands. Then each wire is drawn as
//! tangent arcs of exactly its length, and those arcs are what is proven clear
//! of the parts, by the sign of their fields, and of each other. What the proof
//! comes on is a contact from then on, and they settle again.
use super::slack::{Place, SUB, Span, arc_step, reach};
use super::*;
use rayon::prelude::*;
use std::collections::HashMap;

/// N/mm of a gram per metre.
const G: f64 = 9.80665e-6;
/// Points to a bend radius, and the most free bend radii a wire may have: an
/// arc of the 320 it is drawn in then turns under 2.5 radians.
const FINE: f64 = 2.2;
const ARCS: usize = 320;
/// And to this many times what its bend asks for: of 1100 rests drawn true none took over 4 times, and twice that takes seconds.
const FINER: usize = 7;
const LONGEST: f64 = 2.5 * ARCS as f64;
/// The least free run a wire is settled over, in its bend radius.
const LEAST: f64 = 0.1;
/// Times they are settled, proven and settled again; the steps of each.
const ROUNDS: usize = 24;
const STEPS: usize = 300;

// Lengths, in a wire's radius.
/// At rest: no point is farther than this from where its forces would balance.
const REST: f64 = 0.05;
/// Contact begins this far outside the clearance asked.
const SOFT: f64 = 0.15;
/// The longest step beside something: as far as its plane tells of it.
const NEAR: f64 = 0.5;
/// How far beyond contact neighbours are gathered.
const SKIN: f64 = 5.;
/// A clip holds, a tie closes and the arcs lie on the rest shape to this.
const TRUE: f64 = 0.1;

/// The longest step in the open, and the length fed in a step, of its own.
const STRIDE: f64 = 0.02;
const FEED: f64 = 0.012;
/// Bends are held to this share of the limit, this much stiffer past it.
const SNUG: f64 = 0.93;
const STIFF: f64 = 300.;
/// Contact's stiffness against a wire bent to its limit over its own radius.
const HARD: f64 = 6.;
/// What a step is damped by at first, against the softest a wire bends between its ends.
const DAMP: f64 = 0.01;
/// Softer than this it is as good as not held: against the same, and against what its weight holds a swing by.
const SLACK: [f64; 2] = [1e-6, 1e-2];
/// A wire's thickness at first, as a share, and what it gains in a step.
const THREAD: f64 = 0.01;
const GROW: f64 = 0.01;
/// A wire slides where that gains more than this share of its contacts' push over the way it slides.
const MU: f64 = 0.15;
/// Contact's stiffness grows from round to round to this many times what it was.
const FIRM: f64 = 4.;
/// Segments to a stretch, and places looked at on each.
const RUN: usize = 8;
const LOOK: usize = 3;
/// The most points, cells and pairs of segments near each other that are taken on: about a gigabyte, all told.
const POINTS: f64 = 1e5;
const CELLS: f64 = 4e6;
const PAIRS: usize = 5_000_000;
/// Points solved for on one thread at a time, at least: waking another costs more than fewer do.
const GRAIN: usize = 1500;

#[derive(Clone, Copy, Debug)]
pub struct Kind {
    pub radius: f64,
    pub bend: f64,
    /// Bending stiffness, N mm^2.
    pub ei: f64,
    /// Weight, g/m.
    pub weight: f64,
}

/// What holds or guides a wire on its way, in order from its first end.
#[derive(Clone, Copy, Debug)]
pub enum Stop {
    /// Laid through here, then let go.
    Via(V3),
    /// Held here for good, free to slide through along the direction.
    Clip(V3, V3),
}

#[derive(Clone, Debug)]
pub struct Loose {
    pub a: Port,
    pub b: Port,
    pub kind: Kind,
    pub length: Cut,
    pub stops: Vec<Stop>,
    /// Obstacles it comes out of, by index, and for how many mm from its first end; under 0, from its last.
    pub enters: Vec<(usize, f64)>,
}

/// How long a wire is cut.
#[derive(Clone, Copy, Debug)]
pub enum Cut {
    /// To this, mm.
    To(f64),
    /// This much longer than the shortest it is laid, up to a whole mm.
    Spare(f64),
    /// This much longer and no more: pulled through between two clamps.
    Drawn(f64),
}

impl Loose {
    /// How far from each end it is in obstacle k, where it comes out of that.
    fn socket(&self, k: usize) -> [f64; 2] {
        self.enters.iter().filter(|e| e.0 == k).fold([0.; 2], |[a, b], &(_, mm)| [a.max(mm), b.max(-mm)])
    }

    /// Where its free run starts and ends.
    fn ends(&self) -> [V3; 2] {
        [self.a, self.b].map(|p| add(p.point, scale(p.exit, p.lead)))
    }

    /// The two places a clip holds it by, either side of the clip's middle.
    fn held_by(&self) -> impl Iterator<Item = (V3, V3)> {
        let half = 0.2 * self.kind.bend;
        self.stops
            .iter()
            .filter_map(|s| if let Stop::Clip(p, d) = *s { Some((p, d)) } else { None })
            .flat_map(move |(p, d)| [(sub(p, scale(d, half)), d), (add(p, scale(d, half)), d)])
    }
}

/// Wires drawn together: at a point, or `Err` mm along the first of them.
#[derive(Clone, Debug)]
pub struct Tie {
    pub wires: Vec<usize>,
    pub at: Result<V3, f64>,
    /// How much of the wires it goes round.
    pub wide: f64,
}

/// Where a tie came to rest: its middle, the way the wires run, the radius it closes on, and where its lock is.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Tied {
    pub at: V3,
    pub along: V3,
    pub radius: f64,
    pub across: V3,
}

/// Why wires do not settle, each by its place in the list, and where.
#[derive(Clone, Copy, Debug)]
pub enum Trouble {
    /// Longer than the solver draws.
    Long(usize),
    /// More of them than are settled at once, or too close and too many.
    Many,
    /// Its leads leave it this much free run, too little to bend in.
    Stub(usize, f64),
    /// What it comes out of, by index, may hold all of its free run.
    Buried(usize, usize),
    /// Too short: about what would reach, and what it is.
    Short(usize, f64, f64),
    Bend(usize, V3, f64),
    /// An obstacle, by index, in the way; or not shown to be out of it, its field nowhere under 0 there.
    Part(usize, V3, usize, bool),
    Wires(usize, usize, V3),
    /// It does not pass through a clip, or a tie, that holds it here, or its clips in another order.
    Free(usize, V3),
    /// It is this long, which a tie, by its place in the list, is to hold it beyond.
    Beyond(usize, f64),
    /// A tie, by its place in the list, has no room there for what an obstacle is, or else a tie before it or one of the wires.
    Tie(usize, V3, Result<usize, Beside>),
    /// Still moving after all its steps.
    Restless(usize),
    /// No arcs lie along its rest shape, here least.
    Shape(usize, V3),
    /// Nobody waits for it any more: nothing is said of the wires.
    Stopped,
}

/// What a tie has beside it that settles with it, by its place in the list.
#[derive(Clone, Copy, Debug)]
pub enum Beside {
    Wire(usize),
    Tie(usize),
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Settled {
    pub paths: Vec<Vec<Piece>>,
    pub ties: Vec<Tied>,
}

type M3 = [f64; 9];

fn outer(m: &mut M3, a: V3, b: V3, k: f64) {
    for i in 0..3 {
        for j in 0..3 {
            m[3 * i + j] += k * a[i] * b[j];
        }
    }
}
fn eye(m: &mut M3, k: f64) {
    m[0] += k;
    m[4] += k;
    m[8] += k;
}
fn times(m: &M3, v: V3) -> V3 {
    [m[0] * v[0] + m[1] * v[1] + m[2] * v[2], m[3] * v[0] + m[4] * v[1] + m[5] * v[2], m[6] * v[0] + m[7] * v[1] + m[8] * v[2]]
}
fn times_t(m: &M3, v: V3) -> V3 {
    [m[0] * v[0] + m[3] * v[1] + m[6] * v[2], m[1] * v[0] + m[4] * v[1] + m[7] * v[2], m[2] * v[0] + m[5] * v[1] + m[8] * v[2]]
}
/// a - b c^T.
fn less(a: &mut M3, b: &M3, c: &M3) {
    for i in 0..3 {
        for j in 0..3 {
            a[3 * i + j] -= b[3 * i] * c[3 * j] + b[3 * i + 1] * c[3 * j + 1] + b[3 * i + 2] * c[3 * j + 2];
        }
    }
}
/// The lower Cholesky factor, in place.
fn chol(m: &mut M3) -> bool {
    for j in 0..3 {
        for k in 0..j {
            for i in j..3 {
                m[3 * i + j] -= m[3 * i + k] * m[3 * j + k];
            }
        }
        if !(m[4 * j] > 0.) {
            return false;
        }
        let d = m[4 * j].sqrt();
        for i in j..3 {
            m[3 * i + j] /= d;
        }
    }
    m[1] = 0.;
    m[2] = 0.;
    m[5] = 0.;
    true
}
/// X with X L^T = m.
fn right(m: &mut M3, l: &M3) {
    for i in 0..3 {
        m[3 * i] /= l[0];
        m[3 * i + 1] = (m[3 * i + 1] - m[3 * i] * l[3]) / l[4];
        m[3 * i + 2] = (m[3 * i + 2] - m[3 * i] * l[6] - m[3 * i + 1] * l[7]) / l[8];
    }
}
fn down(l: &M3, v: V3) -> V3 {
    let a = v[0] / l[0];
    let b = (v[1] - l[3] * a) / l[4];
    [a, b, (v[2] - l[6] * a - l[7] * b) / l[8]]
}
fn up(l: &M3, v: V3) -> V3 {
    let c = v[2] / l[8];
    let b = (v[1] - l[7] * c) / l[4];
    [(v[0] - l[3] * b - l[6] * c) / l[0], b, c]
}

/// A wire's own stiffness: a block for each point and its two neighbours before it.
#[derive(Clone)]
struct Band {
    rows: Vec<[M3; 3]>,
}

impl Band {
    fn add(&mut self, i: usize, j: usize, m: &M3) {
        // The block (i, j), i >= j, kept with i.
        let to = &mut self.rows[i][i - j];
        for (a, b) in to.iter_mut().zip(m) {
            *a += b;
        }
    }

    fn apply(&self, p: &[V3], out: &mut [V3]) {
        for (i, r) in self.rows.iter().enumerate() {
            let mut v = times(&r[0], p[i]);
            for d in 1..=2.min(i) {
                v = add(v, times(&r[d], p[i - d]));
                out[i - d] = add(out[i - d], times_t(&r[d], p[i]));
            }
            out[i] = add(out[i], v);
        }
    }

    fn factor(&mut self) -> bool {
        for i in 0..self.rows.len() {
            let (before, here) = self.rows.split_at_mut(i);
            let r = &mut here[0];
            if i >= 2 {
                right(&mut r[2], &before[i - 2][0]);
            }
            if i >= 1 {
                if i >= 2 {
                    let far = r[2];
                    less(&mut r[1], &far, &before[i - 1][1]);
                }
                right(&mut r[1], &before[i - 1][0]);
            }
            let (one, two) = (r[1], r[2]);
            if i >= 1 {
                less(&mut r[0], &one, &one);
            }
            if i >= 2 {
                less(&mut r[0], &two, &two);
            }
            if !chol(&mut r[0]) {
                return false;
            }
        }
        true
    }

    fn solve(&self, v: &mut [V3]) {
        let n = self.rows.len();
        for i in 0..n {
            let mut s = v[i];
            for d in 1..=2.min(i) {
                s = sub(s, times(&self.rows[i][d], v[i - d]));
            }
            v[i] = down(&self.rows[i][0], s);
        }
        for i in (0..n).rev() {
            let mut s = v[i];
            for d in 1..=2.min(n - 1 - i) {
                s = sub(s, times_t(&self.rows[i + d][d], v[i + d]));
            }
            v[i] = up(&self.rows[i][0], s);
        }
    }
}

/// One wire as points: its lead's, those that are free between, its other lead's.
struct Strand {
    /// Where its points are among all, and the first and last of the free run, which stay with the leads.
    from: usize,
    to: usize,
    p: usize,
    q: usize,
    kind: Kind,
    /// How far along the wire each point is, mm.
    along: Vec<f64>,
    /// The free run's spacing when all its length is in, and now, mm.
    h: f64,
    fed: f64,
    /// The way it leaves its lead, and enters the other.
    out: V3,
    into: V3,
    /// The share of a full step it takes.
    stride: f64,
}

impl Strand {
    /// The softest it bends between its ends, a point's share, N/mm.
    fn soft(&self) -> f64 {
        self.kind.ei / self.h.powi(3) * (4.73 / (self.q - self.p).max(1) as f64).powi(4)
    }

    /// Contact is this stiff per mm.
    fn hard(&self, hard: f64) -> f64 {
        hard * self.kind.ei / (self.kind.bend * self.kind.bend * self.kind.radius)
    }

    /// Stretching is held this much stiffer than bending from point to point,
    /// and than its own weight pulls: a part in ten thousand, about.
    fn tight(&self) -> f64 {
        let weight = self.kind.weight * G * self.h * (self.q - self.p) as f64;
        (400. * self.kind.ei / (self.h * self.h)).max(1e4 * weight) / self.h
    }

    /// Past its bend limit it is this stiff, N mm^2: against its bending, and its own weight's pull.
    fn stiff(&self) -> f64 {
        let weight = self.kind.weight * G * self.h * (self.q - self.p) as f64;
        STIFF * self.kind.ei.max(0.1 * weight * self.kind.bend * self.kind.bend)
    }

    /// The bend at a point of the free run: its second difference, and its curvature.
    fn bent(&self, i: usize, x: &[V3]) -> (V3, f64) {
        let b = if i == self.p {
            sub(sub(x[i + 1], x[i]), scale(self.out, self.fed))
        } else if i == self.q {
            sub(scale(self.into, self.fed), sub(x[i], x[i - 1]))
        } else {
            add(sub(x[i + 1], scale(x[i], 2.)), x[i - 1])
        };
        (b, self.half(i) * norm(b) / (self.fed * self.fed))
    }

    /// A clamp bends over half a segment, so by twice as much.
    fn half(&self, i: usize) -> f64 {
        if i == self.p || i == self.q { 2. } else { 1. }
    }

    /// Each free segment's length at rest: an arc's chord is shorter than the arc.
    fn rests(&self, x: &[V3]) -> Vec<f64> {
        let k: Vec<f64> = (self.p..=self.q).map(|i| self.bent(i, x).1).collect();
        k.windows(2).map(|k| self.fed * (1. - (0.5 * (k[0] + k[1]) * self.h).powi(2) / 24.)).collect()
    }
}

/// A contact, clip or tie, made a plane where it is now: over the points and
/// weights at `v`, r = c - sum w n . x is pushed to 0, only from above it but for a clip.
struct Row {
    v: (u32, u32),
    n: V3,
    c: f64,
    k: f64,
    both: bool,
}

#[derive(Default)]
struct Rows {
    rows: Vec<Row>,
    ends: Vec<(u32, f64)>,
}

impl Rows {
    fn push(&mut self, ends: impl IntoIterator<Item = (usize, f64)>, n: V3, c: f64, k: f64, both: bool) {
        let from = self.ends.len() as u32;
        self.ends.extend(ends.into_iter().filter(|e| e.1 != 0.).map(|(i, w)| (i as u32, w)));
        self.rows.push(Row { v: (from, self.ends.len() as u32), n, c, k, both });
    }
    fn of(&self, r: &Row) -> &[(u32, f64)] {
        &self.ends[r.v.0 as usize..r.v.1 as usize]
    }
    fn miss(&self, r: &Row, x: &[V3]) -> f64 {
        let miss = r.c - self.of(r).iter().map(|&(i, w)| w * dot(r.n, x[i as usize])).sum::<f64>();
        if r.both { miss } else { miss.max(0.) }
    }
}

/// An obstacle close to a stretch of a wire.
struct Close {
    field: usize,
    wire: usize,
    /// Its first segment and how many.
    seg: usize,
    n: usize,
    /// The obstacle's surface by each place looked at, as planes (normal, offset):
    /// where it was met last, and before if it still stands there, as both walls of a corner do.
    planes: Vec<Vec<(V3, f64)>>,
    /// The least the obstacle was away, and from where.
    least: f64,
    seen: Vec<V3>,
    /// The obstacle cut down to what of it matters in a box about the stretch.
    cut: Option<(Tape, [I; 3])>,
}

/// Which obstacles may have material near each cell the wires pass, and those
/// about them. By the sign of their fields alone, as a field promises no
/// distance: one that a cell does not list has none within `reach` of it.
struct Cells {
    side: f64,
    reach: f64,
    near: HashMap<[i32; 3], Vec<u32>>,
}

/// Cells kept beyond the runs of wire they are gathered for, so that they last while those move.
const ABOUT: i32 = 2;

impl Cells {
    fn new(router: &Router, runs: &[[I; 3]], reach: f64) -> Option<Self> {
        let side = 2. * reach;
        let spans: Vec<[(i32, i32); 3]> = runs.iter().map(|b| Self::span(side, *b)).collect::<Option<_>>()?;
        let wide = |(l, h): (i32, i32)| (h - l + 1 + 2 * ABOUT) as f64;
        if spans.iter().map(|s| s.iter().map(|s| wide(*s)).product::<f64>()).sum::<f64>() > CELLS {
            return None;
        }
        let mut cells: Vec<[i32; 3]> = Vec::new();
        for [x, y, z] in spans {
            let out = |(l, h): (i32, i32)| l - ABOUT..=h + ABOUT;
            cells.extend(out(z).flat_map(|z| out(y).flat_map(move |y| out(x).map(move |x| [x, y, z]))));
        }
        cells.sort_unstable();
        cells.dedup();
        // Obstacle by obstacle, halving the cells until some have none of it.
        let hits: Vec<Vec<[i32; 3]>> = (router.fields.par_iter())
            .map(|f| {
                let (mut out, mut slots) = (Vec::new(), Vec::new());
                let mut cells = cells.clone();
                let mut open = vec![(0, cells.len())];
                while let Some((from, to)) = open.pop() {
                    let here = &mut cells[from..to];
                    let ends: [(i32, i32); 3] = std::array::from_fn(|i| here.iter().fold((i32::MAX, i32::MIN), |(l, h), c| (l.min(c[i]), h.max(c[i]))));
                    let at = ends.map(|(l, h)| I::new(side * l as f64 - reach, side * (h + 1) as f64 + reach));
                    if here.is_empty() || eval::eval_interval_plain_in(f, &router.ctx, at, None, &mut slots).lo > 0. {
                        continue;
                    }
                    if let [cell] = here {
                        out.push(*cell);
                        continue;
                    }
                    let k = (0..3).max_by_key(|&i| ends[i].1 - ends[i].0).unwrap();
                    let half = here.len() / 2;
                    here.select_nth_unstable_by_key(half, |c| c[k]);
                    open.extend([(from, from + half), (from + half, to)]);
                }
                out
            })
            .collect();
        let mut near: HashMap<[i32; 3], Vec<u32>> = cells.into_iter().map(|c| (c, Vec::new())).collect();
        for (k, cells) in hits.into_iter().enumerate() {
            for c in cells {
                near.get_mut(&c).expect("one of the cells").push(k as u32);
            }
        }
        Some(Self { side, reach, near })
    }

    /// The cells a box lies in, where they can be counted.
    fn span(side: f64, b: [I; 3]) -> Option<[(i32, i32); 3]> {
        let ends = b.map(|b| ((b.lo / side).floor(), (b.hi / side).floor()));
        ends.iter().all(|(l, h)| l.abs() < 1e9 && h.abs() < 1e9).then(|| ends.map(|(l, h)| (l as i32, h as i32)))
    }

    /// The obstacles near a box, in order; none said where it leaves the cells.
    fn about(&self, b: [I; 3]) -> Option<Vec<u32>> {
        let [x, y, z] = Self::span(self.side, b)?;
        let mut out = Vec::new();
        for z in z.0..=z.1 {
            for y in y.0..=y.1 {
                for x in x.0..=x.1 {
                    out.extend_from_slice(self.near.get(&[x, y, z])?);
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        Some(out)
    }
}

/// Where material is about the wires, on a lattice, to find them a way. A guess
/// to start from: nothing is proven by it.
struct Space {
    lo: V3,
    step: f64,
    n: [usize; 3],
    /// How far each node is from material and of which obstacle: the square of the steps, up to WIDE, over 16 bits of it.
    clear: Vec<u32>,
    /// Nodes a wire laid before passes.
    used: Vec<bool>,
}

/// The lattice's nodes at most, how far from material they look, and how much
/// longer a way is worth taking to not go through a step of it.
const NODES: f64 = 2e7;
const WIDE: i64 = 5;
const THROUGH: f64 = 2000.;
/// A wire is laid with this much room about it, in its radius, where there is.
const SNUGLY: f64 = 1.4;

impl Space {
    /// None if it was stopped.
    fn new(router: &Router, wires: &[&Loose], room: [I; 3], stop: StopAsked) -> Option<Self> {
        let (lo, hi) = (room.map(|r| r.lo), room.map(|r| r.hi));
        let size = sub(hi, lo);
        let thin = wires.iter().map(|w| w.kind.radius).fold(f64::INFINITY, f64::min);
        let least = 0.6 * thin;
        let more = libm::cbrt(size[0] * size[1] * size[2] / NODES) / least;
        let step = least * libm::exp2((8. * libm::log2(more.max(1.))).ceil() / 8.);
        // The nodes stand still in space, so that a wire's end moved a little finds the same way.
        let lo = lo.map(|l| (l / step).floor() * step);
        let n: [usize; 3] = std::array::from_fn(|a| ((hi[a] - lo[a]) / step) as usize + 1);
        // Obstacle by obstacle, halving the lattice until a block has none or is small.
        let blocks: Vec<Vec<usize>> = (router.fields.par_iter())
            .map(|f| {
                let (mut out, mut slots) = (Vec::new(), Vec::new());
                let mut open = vec![([0; 3], n)];
                while let Some((a, b)) = open.pop() {
                    if stop() {
                        return None;
                    }
                    let at: [I; 3] = std::array::from_fn(|i| I::new(lo[i] + step * a[i] as f64, lo[i] + step * (b[i] - 1) as f64));
                    let mut choices = vec![tape::BOTH; if b.iter().zip(a).all(|(b, a)| b - a <= 16) { f.len() } else { 0 }];
                    let small = !choices.is_empty();
                    if eval::eval_interval_plain_in(f, &router.ctx, at, small.then_some(choices.as_mut_slice()), &mut slots).lo > 0. {
                        continue;
                    }
                    if small {
                        let nodes: Vec<[usize; 3]> = (a[2]..b[2]).flat_map(|z| (a[1]..b[1]).flat_map(move |y| (a[0]..b[0]).map(move |x| [x, y, z]))).collect();
                        let points: Vec<V3> = nodes.iter().map(|p| std::array::from_fn(|i| lo[i] + step * p[i] as f64)).collect();
                        let mut read = Vec::with_capacity(points.len());
                        eval::eval_points(&f.simplify(&choices), &router.ctx, &points, &mut read);
                        out.extend(nodes.iter().zip(read).filter(|(_, v)| *v < 0.).map(|(p, _)| p[0] + n[0] * (p[1] + n[1] * p[2])));
                        continue;
                    }
                    let k = (0..3).max_by_key(|&i| b[i] - a[i]).unwrap();
                    let (mut c, mut d) = (b, a);
                    c[k] = (a[k] + b[k]) / 2;
                    d[k] = c[k];
                    open.extend([(a, c), (d, b)]);
                }
                Some(out)
            })
            .collect::<Option<_>>()?;
        let all = n[0] * n[1] * n[2];
        const NONE: u32 = u16::MAX as u32;
        let far = ((WIDE * WIDE) as u32) << 16 | NONE;
        let mut clear = vec![far; all];
        for (k, nodes) in blocks.into_iter().enumerate() {
            for i in nodes {
                clear[i] = k as u32 & NONE;
            }
        }
        // An axis at a time, a row of nodes at a time: along it, then from the rows beside it.
        let row = n[0];
        for (a, stride) in [(0, 1), (1, row), (2, row * n[1])] {
            let from = clear;
            clear = vec![far; all];
            clear.par_chunks_mut(row).with_min_len(4096 / row + 1).enumerate().for_each(|(r, out)| {
                let at = (r * row / stride % n[a]) as i64;
                for d in -WIDE..=WIDE {
                    let more = ((d * d) as u32) << 16;
                    let (skip, end) = match a {
                        0 => ((-d).max(0) as usize, row.saturating_sub(d.max(0) as usize)),
                        _ if (0..n[a] as i64).contains(&(at + d)) => (0, row),
                        _ => continue,
                    };
                    if skip < end {
                        let near = &from[((r * row + skip) as i64 + d * stride as i64) as usize..][..end - skip];
                        // (Of two as near, the later.)
                        out[skip..end].iter_mut().zip(near).for_each(|(o, c)| *o = if c & NONE != NONE && (c + more) >> 16 <= *o >> 16 { c + more } else { *o });
                    }
                }
            });
        }
        Some(Self { lo, step, n, clear, used: vec![false; all] })
    }

    fn node(&self, p: V3) -> [i64; 3] {
        std::array::from_fn(|i| (((p[i] - self.lo[i]) / self.step).round() as i64).clamp(0, self.n[i] as i64 - 1))
    }

    fn index(&self, p: [i64; 3]) -> usize {
        p[0] as usize + self.n[0] * (p[1] as usize + self.n[1] * p[2] as usize)
    }

    /// How much room there is about a point for wire w, in its radius: none counts by what it comes out of there.
    fn room(&self, w: &Loose, p: V3) -> f64 {
        self.room_at(w, self.index(self.node(p)), || p)
    }

    /// As `room`, by the node nearest the point.
    fn room_at(&self, w: &Loose, node: usize, p: impl Fn() -> V3) -> f64 {
        let clear = self.clear[node];
        let room = ((clear >> 16) as f32).sqrt() as f64 * self.step / w.kind.radius;
        // (A wire comes out of many: which is asked where it matters.)
        if room >= 1.5 {
            return room;
        }
        let (p, [a, b]) = (p(), w.ends());
        let [first, last] = w.socket(clear as usize & 0xffff);
        let out = |e: V3, mm: f64, lead: f64| mm > 0. && norm(sub(p, e)) < mm - lead + 2. * w.kind.radius;
        if out(a, first, w.a.lead) || out(b, last, w.b.lead) { room.max(1.5) } else { room }
    }

    /// Whether a wire is stopped on the straight from a to b.
    fn blocks(&self, w: &Loose, a: V3, b: V3, room: f64) -> bool {
        let far = norm(sub(b, a));
        let m = (far / self.step).ceil().max(1.) as usize;
        (0..=m).map(|k| add(a, scale(sub(b, a), k as f64 / m as f64))).any(|p| self.room(w, p) < room)
    }

    /// The shortest way from a to b clear for a wire this thick, keeping off
    /// walls where it can and beside, not in, the wires before it. None if it was stopped.
    fn way(&self, w: &Loose, a: V3, b: V3, stop: StopAsked) -> Option<Vec<V3>> {
        use std::cmp::Reverse;
        const HOP: i64 = 2;
        let (from, to) = (self.node(a), self.node(b));
        // On every other node, counted from the start.
        let snap = |p: [i64; 3]| -> [i64; 3] { std::array::from_fn(|i| from[i] + (p[i] - from[i]).div_euclid(HOP) * HOP) };
        let to = snap(to);
        let place = |p: [i64; 3]| -> V3 { std::array::from_fn(|i| self.lo[i] + self.step * p[i] as f64) };
        let left = |p: [i64; 3]| (((p[0] - to[0]).pow(2) + (p[1] - to[1]).pow(2) + (p[2] - to[2]).pow(2)) as f64).sqrt();
        let key = |x: f64| (x * 1024.) as u64;
        // (Small, and in the same order: there are millions.)
        let pack = |p: [i64; 3]| p.into_iter().fold(0, |n, i| n << 21 | i as u64);
        let unpack = |n: u64| [42, 21, 0].map(|k| (n >> k & 0x1f_ffff) as i64);
        // Each node's cost so far and the way it was come by: by hops from the corner the start stands off.
        let off: [i64; 3] = std::array::from_fn(|i| from[i] % HOP);
        let m: [usize; 3] = std::array::from_fn(|i| self.n[i] / HOP as usize + 1);
        let at = |p: [i64; 3]| ((p[0] - off[0]) / HOP) as usize + m[0] * (((p[1] - off[1]) / HOP) as usize + m[1] * ((p[2] - off[2]) / HOP) as usize);
        let mut best = vec![(f32::INFINITY, 13u8); m[0] * m[1] * m[2]];
        best[at(from)] = (0., 13);
        let turn = |d: i64| [HOP * (d % 3 - 1), HOP * (d / 3 % 3 - 1), HOP * (d / 9 - 1)];
        let mut open = std::collections::BinaryHeap::from([Reverse((key(left(from)), pack(from), 0f32.to_bits()))]);
        let mut read = 0;
        while let Some(Reverse((_, p, cost))) = open.pop() {
            let p = unpack(p);
            // (There are millions, where it is far: seconds.)
            read += 1;
            if read % 4096 == 0 && stop() {
                return None;
            }
            let so_far = best[at(p)].0;
            if p == to {
                break;
            }
            if so_far.to_bits() < cost {
                continue;
            }
            for d in (0..27).filter(|&d| d != 13) {
                let t = turn(d);
                let q: [i64; 3] = std::array::from_fn(|i| p[i] + t[i]);
                if (0..3).any(|i| !(off[i]..self.n[i] as i64).contains(&q[i])) {
                    continue;
                }
                // A hop goes over a node: a thin wall may stand there.
                let room = |p: [i64; 3]| self.room_at(w, self.index(p), || place(p));
                let room = room(q).min(room(std::array::from_fn(|i| (p[i] + q[i]) / 2)));
                // A crack no wider than the wire is no way to lay it, though it would go.
                let price = if room < 1. {
                    THROUGH
                } else if room < SNUGLY {
                    0.01 * THROUGH
                } else {
                    1. + 8. * (2. - room).max(0.).powi(2)
                } + if self.used[self.index(q)] { 1. } else { 0. };
                let cost = so_far + (((t[0] * t[0] + t[1] * t[1] + t[2] * t[2]) as f64).sqrt() * price) as f32;
                if cost < best[at(q)].0 {
                    best[at(q)] = (cost, d as u8);
                    open.push(Reverse((key(cost as f64 + left(q)), pack(q), cost.to_bits())));
                }
            }
        }
        let mut way = vec![b];
        let mut p = to;
        while p != from {
            let t = turn(best[at(p)].1 as i64);
            p = std::array::from_fn(|i| p[i] - t[i]);
            way.push(place(p));
        }
        way.reverse();
        way[0] = a;
        Some(way)
    }

    /// A way pulled tight: each stretch as far on as is in plain sight.
    fn taut(&self, w: &Loose, way: Vec<V3>) -> Vec<V3> {
        let mut line = vec![way[0]];
        let mut i = 0;
        while i + 1 < way.len() {
            i = (i + 2..way.len()).take_while(|&j| !self.blocks(w, way[i], way[j], SNUGLY)).last().unwrap_or(i + 1);
            line.push(way[i]);
        }
        line
    }

    /// Note where a wire is laid, for those after it.
    fn use_up(&mut self, line: &[V3], r: f64) {
        let m = (r / self.step).ceil() as i64;
        for p in line.windows(2).flat_map(|s| dotted(&[Piece { a: s[0], b: s[1], arc: None }], r)) {
            let c = self.node(p);
            for d in 0..(2 * m + 1).pow(3) {
                let q = [c[0] + d % (2 * m + 1) - m, c[1] + d / (2 * m + 1) % (2 * m + 1) - m, c[2] + d / (2 * m + 1).pow(2) - m];
                if (0..3).all(|i| (0..self.n[i] as i64).contains(&q[i])) {
                    let i = self.index(q);
                    self.used[i] = true;
                }
            }
        }
    }
}

/// The nearest points of two segments, as shares along each, eased toward
/// their middles by a little so that parallel ones do not jump.
fn nearest(a: V3, b: V3, c: V3, d: V3) -> (f64, f64) {
    let (u, v, w) = (sub(b, a), sub(d, c), sub(a, c));
    let e = 0.02 * (dot(u, u) + dot(v, v));
    let (uu, vv, uv) = (dot(u, u) + e, dot(v, v) + e, dot(u, v));
    let (p, q) = (0.5 * e - dot(u, w), 0.5 * e + dot(v, w));
    let s = ((p * vv + uv * q) / (uu * vv - uv * uv)).clamp(0., 1.);
    let t = ((q + s * uv) / vv).clamp(0., 1.);
    (((p + t * uv) / uu).clamp(0., 1.), t)
}

/// Two directions square to one, and to each other.
fn across(d: V3) -> [V3; 2] {
    let e = unit(cross(d, if d[0].abs() < 0.6 { [1., 0., 0.] } else { [0., 1., 0.] }));
    [e, cross(d, e)]
}

/// The radius of the circle that holds these discs, about: the known best for up to seven alike.
fn bundled(radii: &[f64]) -> f64 {
    let n = radii.len() as f64;
    let round = match radii.len() {
        1 => 1.,
        2 => 2.,
        3 => 2.155,
        4 => 2.415,
        5 => 2.702,
        6 | 7 => 3.,
        _ => (n / 0.65).sqrt(),
    };
    (round * (radii.iter().map(|r| r * r).sum::<f64>() / n).sqrt()).max(radii.iter().fold(0f64, |m, r| m.max(*r)))
}

/// Points of a path, no farther apart than this.
fn dotted(path: &[Piece], step: f64) -> Vec<V3> {
    let mut out: Vec<V3> = path
        .iter()
        .flat_map(|p| {
            let n = (p.length() / step).ceil().max(1.) as usize;
            (0..n).map(move |i| super::elastic::station(&[*p], p.length() * i as f64 / n as f64))
        })
        .collect();
    out.extend(path.last().map(|p| p.b));
    out
}

/// The box about some points.
fn bounds(x: &[V3]) -> [I; 3] {
    std::array::from_fn(|a| x.iter().fold(I::new(f64::INFINITY, f64::NEG_INFINITY), |b, p| I::new(b.lo.min(p[a]), b.hi.max(p[a]))))
}

/// The wires in short stretches, as (wire, first segment, segments), and the box of each.
fn stretches(strands: &[Strand], x: &[V3]) -> (Vec<(usize, usize, usize)>, Vec<[I; 3]>) {
    let runs: Vec<_> =
        (strands.iter().enumerate()).filter(|(_, s)| s.q > s.p).flat_map(|(w, s)| (s.from..s.to - 1).step_by(RUN).map(move |seg| (w, seg, RUN.min(s.to - 1 - seg)))).collect();
    let boxes = runs.iter().map(|&(_, seg, n)| bounds(&x[seg..=seg + n])).collect();
    (runs, boxes)
}

struct Loom<'a> {
    router: &'a Router,
    wires: &'a [Loose],
    /// What each is cut to.
    lengths: Vec<f64>,
    ties: &'a [Tie],
    /// Weight's pull, unit.
    down: V3,
    gap: f64,
    hard: f64,
    /// How much of their thickness the wires have yet.
    grown: f64,
    x: Vec<V3>,
    held: Vec<bool>,
    strands: Vec<Strand>,
    cells: Cells,
    closes: Vec<Close>,
    pairs: Vec<(u32, u32)>,
    /// Points of the parts that a wire's proof came on, and how much farther apart two wires are to be held for theirs.
    pins: Vec<(usize, V3)>,
    apart: HashMap<(usize, usize), f64>,
    /// What each segment is pulled with, by the last step, N: under 0, pushed.
    pushed: Vec<f64>,
    /// Wires friction does not hold: those that came too near something, till they are clear.
    slip: Vec<bool>,
    /// Where the points were when neighbours were gathered.
    gathered: Vec<V3>,
    stop: StopAsked<'a>,
}

/// Whether to stop, asked as it goes.
pub(super) type StopAsked<'a> = &'a (dyn Fn() -> bool + Sync);

impl<'a> Loom<'a> {
    fn new(router: &'a Router, wires: &'a [Loose], ties: &'a [Tie], down: V3, gap: f64, stop: StopAsked<'a>) -> Result<Self, Trouble> {
        let mut lengths = Vec::new();
        let (mut x, mut held, mut strands) = (Vec::new(), Vec::new(), Vec::new());
        for (i, (w, line)) in wires.iter().zip(lay_out(router, wires, down, stop)?).enumerate() {
            let [start, end] = w.ends();
            let line: Vec<Piece> = line.windows(2).map(|s| Piece { a: s[0], b: s[1], arc: None }).filter(|p| p.length() > 1e-12).collect();
            let total = super::slack::path_length(&line);
            let length = match w.length {
                Cut::To(l) => l,
                Cut::Spare(mm) => (w.a.lead + total + w.b.lead + mm).ceil(),
                Cut::Drawn(mm) => w.a.lead + total + w.b.lead + mm,
            };
            lengths.push(length);
            let free = length - w.a.lead - w.b.lead;
            let far = norm(sub(end, start));
            // As long as it is far, it is straight if its leads are: nothing of it moves.
            let taut = (free - far).abs() <= 1e-9 * length && norm(sub(w.a.point, w.b.point)) >= length * (1. - 1e-9);
            if let Some(p) = [w.a, w.b].iter().zip([1., -1.]).find(|(p, way)| taut && dot(p.exit, unit(sub(w.b.point, w.a.point))) * way < 1. - 1e-6).map(|p| p.0.point) {
                return Err(Trouble::Bend(i, p, 0.));
            }
            if !(taut || free > far) {
                return Err(Trouble::Short(i, length - free + far, length));
            }
            if !(length <= LONGEST * w.kind.bend) {
                return Err(Trouble::Long(i));
            }
            if !taut && free < LEAST * w.kind.bend {
                return Err(Trouble::Stub(i, free));
            }
            // It is in the open somewhere.
            for &(k, _) in &w.enters {
                let [first, last] = w.socket(k);
                if first + last >= length || !taut && (first - w.a.lead).max(0.) + (last - w.b.lead).max(0.) >= free {
                    return Err(Trouble::Buried(i, k));
                }
            }
            if x.len() as f64 + length * FINE / w.kind.bend > POINTS {
                return Err(Trouble::Many);
            }
            let from = x.len();
            let n = (free / (w.kind.bend / FINE)).ceil().max(12.) as usize;
            let h = if taut { w.kind.bend / FINE } else { free / n as f64 };
            let lay = |p: V3, d: V3, l: f64, s: f64, back: bool| -> Vec<(V3, f64)> {
                let m = (l * FINE / w.kind.bend).ceil() as usize;
                let mut out: Vec<(V3, f64)> = (0..m).map(|k| l * k as f64 / m as f64).map(|t| (add(p, scale(d, t)), s + if back { -t } else { t })).collect();
                if back {
                    out.reverse();
                }
                out
            };
            let mut points = lay(w.a.point, w.a.exit, if taut { length } else { w.a.lead }, 0., false);
            let (p, mut fed) = (from + points.len(), h);
            if taut {
                points.push((w.b.point, length));
            } else {
                let laid: Vec<V3> = (0..=n).map(|k| super::elastic::station(&line, total * k as f64 / n as f64)).collect();
                fed = total / n as f64;
                points.extend(laid.into_iter().enumerate().map(|(k, v)| (v, w.a.lead + k as f64 * h)));
                points.extend(lay(w.b.point, w.b.exit, w.b.lead, length, true));
            }
            let q = if taut { p } else { p + n };
            held.extend((from..from + points.len()).map(|j| taut || j <= p || j >= q));
            let to = from + points.len();
            strands.push(Strand { from, to, p, q, kind: w.kind, along: points.iter().map(|p| p.1).collect(), h, fed, out: w.a.exit, into: scale(w.b.exit, -1.), stride: 1. });
            x.extend(points.into_iter().map(|p| p.0));
        }
        if let Some(t) = ties.iter().position(|t| t.at.is_err_and(|mm| mm > lengths[t.wires[0]])) {
            return Err(Trouble::Beyond(t, lengths[ties[t].wires[0]]));
        }
        let widest = strands.iter().map(|s| s.kind.radius).fold(0., f64::max);
        let cells = Cells::new(router, &stretches(&strands, &x).1, (1. + SOFT + SKIN) * widest + gap).ok_or(Trouble::Many)?;
        Ok(Self {
            pushed: vec![0.; x.len()],
            router,
            wires,
            lengths,
            ties,
            down,
            gap,
            hard: HARD,
            grown: THREAD,
            x,
            held,
            strands,
            cells,
            closes: Vec::new(),
            pairs: Vec::new(),
            pins: Vec::new(),
            apart: HashMap::new(),
            slip: vec![false; wires.len()],
            gathered: Vec::new(),
            stop,
        })
    }

    fn owner(&self, i: usize) -> usize {
        self.strands.partition_point(|s| s.to <= i)
    }

    /// A place on a wire, a share t along segment i, as weights of its points: on
    /// the curve through them, which stands off the chord. On the chords a bent
    /// wire has flats, and what slides over it catches on each.
    fn at(&self, (i, t): (usize, f64)) -> [(usize, f64); 4] {
        let s = &self.strands[self.owner(i)];
        let b = 0.25 * t * (1. - t);
        if i < s.p || i >= s.q {
            [(i, 1. - t), (i + 1, t), (i, 0.), (i, 0.)]
        } else if i == s.p {
            [(i, 1. - t - 2. * b), (i + 1, t + 4. * b), (i + 2, -2. * b), (i, 0.)]
        } else if i + 1 == s.q {
            [(i - 1, -2. * b), (i, 1. - t + 4. * b), (i + 1, t - 2. * b), (i, 0.)]
        } else {
            [(i - 1, -b), (i, 1. - t + b), (i + 1, t + b), (i + 2, -b)]
        }
    }

    fn on(&self, p: (usize, f64)) -> V3 {
        self.at(p).iter().fold([0.; 3], |sum, &(i, w)| add(sum, scale(self.x[i], w)))
    }

    /// What is near what, gathered with some room so that it lasts.
    fn gather(&mut self) -> Result<(), Trouble> {
        let mut old: HashMap<(usize, usize, usize), Close> = self.closes.drain(..).map(|c| ((c.field, c.wire, c.seg), c)).collect();
        let (runs, boxes) = stretches(&self.strands, &self.x);
        let about = |cells: &Cells| boxes.iter().map(|b| cells.about(*b)).collect::<Option<Vec<_>>>();
        let near = match about(&self.cells) {
            Some(near) => near,
            None => {
                self.cells = Cells::new(self.router, &boxes, self.cells.reach).ok_or(Trouble::Many)?;
                about(&self.cells).ok_or(Trouble::Many)?
            }
        };
        for (&(wire, seg, n), near) in runs.iter().zip(near) {
            for field in near.into_iter().map(|k| k as usize) {
                let new = || Close { field, wire, seg, n, planes: vec![Vec::new(); n * LOOK], least: f64::NEG_INFINITY, seen: Vec::new(), cut: None };
                self.closes.push(old.remove(&(field, wire, seg)).unwrap_or_else(new));
            }
        }
        // Segments near each other, by the cells their middles lie in.
        let x = &self.x;
        let long = self.strands.iter().map(|s| s.h.max(s.fed)).fold(0., f64::max);
        let cell = 2. * self.cells.reach + long;
        let key = |p: V3| p.map(|c| (c / cell).floor() as i64);
        let mut cells: HashMap<[i64; 3], Vec<(usize, usize)>> = HashMap::new();
        for (w, s) in self.strands.iter().enumerate() {
            for i in s.from..s.to - 1 {
                cells.entry(key(mid(x[i], x[i + 1]))).or_default().push((w, i));
            }
        }
        let count = std::sync::atomic::AtomicUsize::new(0);
        self.pairs = (self.strands.par_iter().enumerate())
            .flat_map_iter(|(w, s)| {
                let mut out = Vec::new();
                for i in s.from..s.to - 1 {
                    if count.load(std::sync::atomic::Ordering::Relaxed) > PAIRS {
                        break;
                    }
                    let m = mid(x[i], x[i + 1]);
                    let c = key(m);
                    for d in 0..27 {
                        for &(v, j) in cells.get(&[c[0] + d % 3 - 1, c[1] + d / 3 % 3 - 1, c[2] + d / 9 - 1]).into_iter().flatten() {
                            // On one wire, no closer along it than its tightest turn back.
                            let apart = if v == w { (j as f64 - i as f64 - 1.) * s.h.min(s.fed) > std::f64::consts::PI * s.kind.bend } else { v > w };
                            let r = s.kind.radius + self.strands[v].kind.radius;
                            if apart
                                && !(self.held[i] && self.held[i + 1] && self.held[j] && self.held[j + 1])
                                && norm(sub(m, mid(x[j], x[j + 1]))) < (1. + SOFT + SKIN) * r + self.gap + long
                            {
                                out.push((i as u32, j as u32));
                                count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                        }
                    }
                }
                out.sort_unstable();
                out.into_iter()
            })
            .collect();
        self.gathered = self.x.clone();
        if count.into_inner() > PAIRS { Err(Trouble::Many) } else { Ok(()) }
    }

    /// The parts' surfaces by the wires, looked at again where a wire has moved by one.
    fn look(&mut self) {
        let mut closes = std::mem::take(&mut self.closes);
        let me = &*self;
        closes.par_iter_mut().for_each(|c| {
            let s = &me.strands[c.wire];
            let r = s.kind.radius;
            let within = (1. + SOFT + 2. * NEAR) * r + me.gap;
            let at: Vec<V3> = (0..c.n * LOOK).map(|j| me.on((c.seg + j / LOOK, (j % LOOK) as f64 / LOOK as f64))).collect();
            let moved = at.iter().zip(&c.seen).map(|(a, b)| norm(sub(*a, *b))).fold(0., f64::max);
            if !c.seen.is_empty() && (c.least - 1.5 * moved > within || moved < 0.01 * r) {
                return;
            }
            // The walks down to the surface stay in this box.
            let span: [I; 3] =
                std::array::from_fn(|a| at.iter().fold(I::new(f64::INFINITY, f64::NEG_INFINITY), |b, p| I::new(b.lo.min(p[a] - 1.5 * within), b.hi.max(p[a] + 1.5 * within))));
            if c.cut.as_ref().is_none_or(|(_, b)| (0..3).any(|a| span[a].lo < b[a].lo || span[a].hi > b[a].hi)) {
                let whole = &*me.router.fields[c.field];
                let wide = span.map(|i| I::new(i.lo - SKIN * r, i.hi + SKIN * r));
                let mut choices = vec![tape::BOTH; whole.len()];
                eval::eval_interval_plain_in(whole, &me.router.ctx, wide, Some(choices.as_mut_slice()), &mut Vec::new());
                c.cut = Some((whole.simplify(&choices), wide));
            }
            let (new, least) = surfaces(&c.cut.as_ref().unwrap().0, &me.router.ctx, &at, within, r);
            for ((old, new), p) in c.planes.iter_mut().zip(new).zip(&at) {
                // How far the part is by a plane; no plane says less than the truth but in a corner.
                let away = |(n, d): (V3, f64)| dot(n, *p) - d;
                old.retain(|o| new.is_some_and(|new| dot(o.0, new.0) < 0.94 && away(*o) > away(new) - 0.02 * r && away(*o) < within));
                old.truncate(2);
                old.extend(new);
            }
            (c.least, c.seen) = (least, at);
        });
        self.closes = closes;
    }

    /// The place on a wire nearest a point.
    fn passing(&self, w: usize, p: V3) -> (usize, f64) {
        let s = &self.strands[w];
        let share = |i: usize| {
            let d = sub(self.x[i + 1], self.x[i]);
            (dot(sub(p, self.x[i]), d) / dot(d, d).max(1e-300)).clamp(0., 1.)
        };
        (s.from..s.to - 1).map(|i| (i, share(i))).min_by(|a, b| norm(sub(self.on(*a), p)).total_cmp(&norm(sub(self.on(*b), p)))).expect("a wire has a segment")
    }

    /// Where a tie is now: its middle, each wire's place by it, and the radius it closes on.
    fn tied(&self, tie: &Tie) -> (V3, Vec<(usize, f64)>, f64) {
        let about = tie.at.unwrap_or_else(|mm| {
            let s = &self.strands[tie.wires[0]];
            let i = s.along.partition_point(|a| *a <= mm).clamp(1, s.along.len() - 1);
            self.on((s.from + i - 1, (mm - s.along[i - 1]) / (s.along[i] - s.along[i - 1])))
        });
        let by: Vec<(usize, f64)> = tie.wires.iter().map(|&w| self.passing(w, about)).collect();
        let middle = tie.at.unwrap_or_else(|_| scale(by.iter().map(|&p| self.on(p)).fold([0.; 3], add), 1. / by.len() as f64));
        let radii: Vec<f64> = tie.wires.iter().map(|&w| (1. + 0.5 * SOFT) * self.strands[w].kind.radius + 0.5 * self.gap).collect();
        (middle, by, bundled(&radii))
    }

    /// Every contact, clip and tie as it stands.
    fn rows(&self) -> Rows {
        let mut out = Rows::default();
        for c in &self.closes {
            let (s, wire) = (&self.strands[c.wire], &self.wires[c.wire]);
            for (j, planes) in c.planes.iter().enumerate() {
                let (i, t) = (c.seg + j / LOOK, (j % LOOK) as f64 / LOOK as f64);
                let at = s.along[i - s.from] * (1. - t) + s.along[i + 1 - s.from] * t;
                let [first, last] = wire.socket(c.field);
                let inside = at < first || at > self.lengths[c.wire] - last;
                for &(n, d) in planes.iter().filter(|_| !(inside || self.held[i] && self.held[i + 1])) {
                    out.push(self.at((i, t)), n, self.grown * ((1. + SOFT) * s.kind.radius + self.gap) + d, s.hard(self.hard) / LOOK as f64, false);
                }
            }
        }
        for &(w, p) in &self.pins {
            let s = &self.strands[w];
            let by = self.passing(w, p);
            let d = sub(self.on(by), p);
            if norm(d) > 1e-6 && norm(d) < 3. * s.kind.radius + self.gap {
                let n = unit(d);
                out.push(self.at(by), n, (1. + SOFT) * s.kind.radius + self.gap + dot(n, p), 5. * s.hard(self.hard), false);
            }
        }
        for &(i, j) in &self.pairs {
            let (i, j) = (i as usize, j as usize);
            let (s, t) = nearest(self.x[i], self.x[i + 1], self.x[j], self.x[j + 1]);
            let (v, w) = (self.owner(i), self.owner(j));
            let (a, b) = (&self.strands[v], &self.strands[w]);
            let thin = a.kind.radius.min(b.kind.radius);
            let reach = self.grown * (a.kind.radius + b.kind.radius + SOFT * thin + self.gap + self.apart.get(&(v, w)).unwrap_or(&0.));
            let d = sub(self.on((i, s)), self.on((j, t)));
            if norm(d) < reach + 2. * NEAR * thin {
                let n = if norm(d) > 1e-9 { unit(d) } else { unit(cross(sub(self.x[i + 1], self.x[i]), sub(self.x[j + 1], self.x[j]))) };
                out.push(self.at((i, s)).into_iter().chain(self.at((j, t)).map(|(k, w)| (k, -w))), n, reach, a.hard(self.hard).min(b.hard(self.hard)), false);
            }
        }
        for (w, wire) in self.wires.iter().enumerate() {
            for (p, d) in wire.held_by() {
                let by = self.passing(w, p);
                for n in across(d) {
                    out.push(self.at(by), n, dot(n, p), 20. * self.strands[w].hard(self.hard), true);
                }
            }
        }
        for tie in self.ties {
            let (middle, by, round) = self.tied(tie);
            for (&w, &p) in tie.wires.iter().zip(&by) {
                let s = &self.strands[w];
                let (d, run) = (sub(middle, self.on(p)), unit(sub(self.x[p.0 + 1], self.x[p.0])));
                let d = sub(d, scale(run, dot(d, run)));
                if norm(d) < 1e-9 {
                    continue;
                }
                let (n, most) = (unit(d), round - s.kind.radius);
                let mut ends = self.at(p).to_vec();
                let mut c = -most;
                match tie.at {
                    Ok(at) => c += dot(n, at),
                    Err(_) => ends.extend(by.iter().flat_map(|&q| self.at(q)).map(|(i, v)| (i, -v / by.len() as f64))),
                }
                out.push(ends, n, c, 5. * s.hard(self.hard), false);
            }
        }
        out
    }

    /// The energy in all, and each wire's own with that of all it presses on.
    fn energy(&self, x: &[V3], rests: &[Vec<f64>], rows: &Rows) -> (f64, Vec<f64>) {
        let mut own: Vec<f64> = (self.strands.par_iter().zip(rests))
            .map(|(s, rests)| {
                if s.p == s.q {
                    return 0.;
                }
                let (ei, h) = (s.kind.ei, s.h);
                let mut e = 0.;
                for i in s.p..=s.q {
                    let (b, k) = s.bent(i, x);
                    let half = s.half(i);
                    e += 0.5 * half * ei / (h * h * h) * dot(b, b) + s.stiff() / half * h * (k - SNUG / s.kind.bend).max(0.).powi(2)
                        - s.kind.weight * G * h / half * dot(self.down, x[i]);
                }
                e + (s.p..s.q).zip(rests).map(|(i, rest)| 0.5 * s.tight() * (norm(sub(x[i + 1], x[i])) - rest).powi(2)).sum::<f64>()
            })
            .collect();
        let mut all: f64 = own.iter().sum();
        for r in &rows.rows {
            let e = 0.5 * r.k * rows.miss(r, x).powi(2);
            if e > 0. {
                all += e;
                let mut last = usize::MAX;
                for w in rows.of(r).iter().map(|&(i, _)| self.owner(i as usize)) {
                    if w != last {
                        own[w] += e;
                        last = w;
                    }
                }
            }
        }
        (all, own)
    }

    /// The pull on every point, and each wire's own stiffness: alone, and with its contacts'.
    fn model(&self, x: &[V3], rests: &[Vec<f64>], rows: &Rows, exact: &[bool]) -> (Vec<V3>, Vec<Band>, Vec<Band>) {
        let parts: Vec<(Vec<V3>, Band)> = (self.strands.par_iter().zip(rests).zip(exact))
            .map(|((s, rests), &exact)| {
                let mut f = vec![[0.; 3]; s.to - s.from];
                let mut band = Band { rows: vec![[[0.; 9]; 3]; s.to - s.from] };
                // Push points with weights along `push`, stiff by m.
                let mut put = |ends: &[(usize, f64)], push: V3, m: &M3| {
                    for &(a, wa) in ends.iter().filter(|e| !self.held[e.0]) {
                        f[a - s.from] = sub(f[a - s.from], scale(push, wa));
                        for &(c, wc) in ends.iter().filter(|e| !self.held[e.0] && e.0 <= a) {
                            band.add(a - s.from, c - s.from, &m.map(|v| v * wa * wc));
                        }
                    }
                };
                let (ei, h) = (s.kind.ei, s.h);
                for i in (s.p..=s.q).filter(|_| s.q > s.p) {
                    let (b, k) = s.bent(i, x);
                    let half = s.half(i);
                    let mut push = scale(b, half * ei / (h * h * h));
                    let mut m = [0.; 9];
                    eye(&mut m, half * ei / (h * h * h));
                    let over = k - SNUG / s.kind.bend;
                    if over > 0. {
                        // E = c over^2, k = half |b| / fed^2.
                        let (c, rate) = (s.stiff() / half * h, half / (s.fed * s.fed));
                        let u = unit(b);
                        push = add(push, scale(u, 2. * c * over * rate));
                        let side = 2. * c * over * rate / norm(b);
                        eye(&mut m, side);
                        outer(&mut m, u, u, 2. * c * rate * rate - side);
                    }
                    if i == s.p {
                        put(&[(i + 1, 1.)], push, &m);
                    } else if i == s.q {
                        put(&[(i - 1, 1.)], push, &m);
                    } else {
                        put(&[(i + 1, 1.), (i, -2.), (i - 1, 1.)], push, &m);
                        put(&[(i, 1.)], scale(self.down, -s.kind.weight * G * h), &[0.; 9]);
                    }
                }
                for (i, rest) in (s.p..s.q).zip(rests) {
                    let d = sub(x[i + 1], x[i]);
                    let l = norm(d).max(1e-12);
                    let u = scale(d, 1. / l);
                    let pull = s.tight() * (l - rest);
                    // Pushed along itself it gives sideways, under 0: left out while it is far from rest among others.
                    // By the push it is to come to: a hair of stretch, which a step takes out, is many times that.
                    let side = if exact { self.pushed[i] / l } else { (pull / l).max(0.) };
                    let mut m = [0.; 9];
                    eye(&mut m, side);
                    outer(&mut m, u, u, s.tight() - side);
                    put(&[(i + 1, 1.), (i, -1.)], scale(u, pull), &m);
                }
                for i in (s.from..s.to).filter(|&i| self.held[i]) {
                    eye(&mut band.rows[i - s.from][0], 1.);
                }
                (f, band)
            })
            .collect();
        let (force, bands): (Vec<_>, Vec<_>) = parts.into_iter().unzip();
        let mut force = force.concat();
        let mut near = bands.clone();
        for r in &rows.rows {
            let miss = rows.miss(r, x);
            if miss == 0. {
                continue;
            }
            let ends = rows.of(r);
            for &(i, w) in ends.iter().filter(|e| !self.held[e.0 as usize]) {
                let i = i as usize;
                force[i] = add(force[i], scale(r.n, r.k * miss * w));
                let v = self.owner(i);
                let from = self.strands[v].from;
                for &(j, u) in ends {
                    let j = j as usize;
                    if !self.held[j] && j <= i && i - j <= 2 && j >= from {
                        let mut m = [0.; 9];
                        outer(&mut m, r.n, r.n, r.k * w * u);
                        near[v].add(i - from, j - from, &m);
                    }
                }
            }
        }
        (force, bands, near)
    }

    /// The step that would balance the forces on the wires that are free to move, the others
    /// standing still: by conjugate gradients, each wire's own stiffness inverted.
    fn descend(&self, force: &[V3], bands: &[Band], near: &[Band], rows: &Rows, free: &[bool]) -> Vec<V3> {
        let on: Vec<(&[(u32, f64)], V3, f64)> = rows.rows.iter().filter(|r| rows.miss(r, &self.x) != 0.).map(|r| (rows.of(r), r.n, r.k)).collect();
        let by_wire = |from: &[V3], to: &mut [V3], f: &(dyn Fn(usize, &[V3], &mut [V3]) + Sync)| {
            let mut parts = Vec::with_capacity(self.strands.len());
            let mut rest = to;
            for (w, s) in self.strands.iter().enumerate() {
                let (a, b) = rest.split_at_mut(s.to - s.from);
                parts.push((w, &from[s.from..s.to], a));
                rest = b;
            }
            let tasks = self.x.len() / GRAIN + 1;
            if tasks == 1 {
                parts.into_iter().for_each(|(w, a, b)| f(w, a, b));
            } else {
                let each = parts.len().div_ceil(tasks);
                parts.into_par_iter().with_min_len(each).for_each(|(w, a, b)| f(w, a, b));
            }
        };
        let precond = |r: &[V3], z: &mut [V3]| {
            by_wire(r, z, &|w, r, z| {
                if free[w] {
                    z.copy_from_slice(r);
                    near[w].solve(z);
                } else {
                    z.fill([0.; 3]);
                }
            });
        };
        let apply = |p: &[V3], out: &mut [V3]| {
            by_wire(p, out, &|w, p, out| {
                out.fill([0.; 3]);
                bands[w].apply(p, out);
            });
            for (ends, n, k) in &on {
                let q = k * ends.iter().map(|&(i, w)| w * dot(*n, p[i as usize])).sum::<f64>();
                for &(i, w) in ends.iter().filter(|e| !self.held[e.0 as usize]) {
                    out[i as usize] = add(out[i as usize], scale(*n, q * w));
                }
            }
        };
        let inner = |a: &[V3], b: &[V3]| a.iter().zip(b).map(|(a, b)| dot(*a, *b)).sum::<f64>();
        let mut d = vec![[0.; 3]; force.len()];
        let (mut r, mut z, mut ap) = (force.to_vec(), d.clone(), d.clone());
        precond(&r, &mut z);
        let mut p = z.clone();
        let mut rz = inner(&r, &z);
        let first = rz;
        for _ in 0..300 {
            if !(rz > 1e-7 * first) {
                break;
            }
            apply(&p, &mut ap);
            let bends = inner(&p, &ap);
            if !(bends > 0.) {
                // Together they give way along here.
                if d.iter().all(|d| *d == [0.; 3]) {
                    d = p;
                }
                break;
            }
            let a = rz / bends;
            for i in 0..d.len() {
                d[i] = add(d[i], scale(p[i], a));
                r[i] = sub(r[i], scale(ap[i], a));
            }
            precond(&r, &mut z);
            let next = inner(&r, &z);
            for i in 0..p.len() {
                p[i] = add(z[i], scale(p[i], next / rz));
            }
            rz = next;
        }
        d
    }

    /// What each segment is pulled with, N.
    fn pulls(&self, x: &[V3], rests: &[Vec<f64>]) -> Vec<f64> {
        let mut out = vec![0.; x.len()];
        for (s, rests) in self.strands.iter().zip(rests) {
            (s.p..s.q).zip(rests).for_each(|(i, rest)| out[i] = s.tight() * (norm(sub(x[i + 1], x[i])) - rest));
        }
        out
    }

    /// What friction in its contacts would take from each wire over a move, N mm: of them all, or of it alone.
    fn rubs(&self, rows: &Rows, d: &[V3], alone: bool) -> Vec<f64> {
        let mut hold = vec![0f64; self.strands.len()];
        for r in rows.rows.iter().filter(|r| rows.miss(r, &self.x) > 0.) {
            let mut seen = usize::MAX;
            for w in rows.of(r).iter().map(|e| self.owner(e.0 as usize)) {
                if w != seen {
                    let slip = (rows.of(r).iter().filter(|e| !alone || self.owner(e.0 as usize) == w)).fold([0.; 3], |v, &(i, w)| add(v, scale(d[i as usize], w)));
                    let slip = norm(sub(slip, scale(r.n, dot(slip, r.n))));
                    hold[w] += r.k * rows.miss(r, &self.x) * slip;
                    seen = w;
                }
            }
        }
        hold
    }

    /// Each wire's stiffness made one that holds, by as little more on every
    /// point as does it, and inverted: whether each gave way as it was, and whether it would have gone too far.
    ///
    /// A wire in the open is held by enough that its step under these forces is no longer than it may be:
    /// so it swings by that much, and what is stiff in it is done in full.
    fn steady(&self, bands: &mut [Band], near: &mut [Band], damp: f64, force: &[V3], open: &[Option<f64>]) -> (Vec<bool>, Vec<bool>) {
        (self.strands.par_iter().zip(bands).zip(near).zip(open))
            .map(|(((s, band), near), open)| {
                let soft = s.soft();
                let least = SLACK[0] * soft + SLACK[1] * s.kind.weight * G / (s.q - s.p).max(1) as f64;
                let mut more = least + damp * soft;
                let (mut gave, mut far) = (false, false);
                loop {
                    let mut tried = near.clone();
                    tried.rows.iter_mut().for_each(|r| eye(&mut r[0], more));
                    let holds = tried.factor();
                    if holds && let Some(most) = *open {
                        let mut by = force[s.from..s.to].to_vec();
                        tried.solve(&mut by);
                        let long = by.iter().map(|v| norm(*v)).fold(0., f64::max) / most;
                        if long > 1. {
                            far = true;
                            more = (more * long.clamp(1.5, 10.)).max(1e-6 * soft);
                            continue;
                        }
                    }
                    if holds || more > 1e30 * soft {
                        *near = tried;
                        band.rows.iter_mut().for_each(|r| eye(&mut r[0], more));
                        return (gave, far);
                    }
                    gave = true;
                    more = (3. * more).max(1e-4 * soft);
                }
            })
            .unzip()
    }

    /// Take out what pull there is over what is due along these wires' segments, as they were before
    /// this move: along those it turns nothing, and what swings most easily would swing far.
    fn mend(&self, to: &mut [V3], near: &[Band], now: &[f64], due: &[f64], which: impl Fn(usize) -> bool) {
        for (w, s) in self.strands.iter().enumerate().filter(|(w, _)| which(*w)) {
            let mut by = vec![[0.; 3]; s.to - s.from];
            for i in s.p..s.q {
                let f = scale(unit(sub(self.x[i + 1], self.x[i])), now[i] - due[i]);
                for (i, f) in [(i, f), (i + 1, scale(f, -1.))] {
                    if !self.held[i] {
                        by[i - s.from] = add(by[i - s.from], f);
                    }
                }
            }
            near[w].solve(&mut by);
            to[s.from..s.to].iter_mut().zip(by).for_each(|(x, by)| *x = add(*x, by));
        }
    }

    /// All where a wire goes that a knock of its own radius tips over, though all is in balance:
    /// one that stands on end, on its own or against another.
    fn tipped(&self, rests: &[Vec<f64>], rows: &Rows) -> Option<(usize, Vec<V3>)> {
        let n = self.strands.len();
        let (force, mut bands, _) = self.model(&self.x, rests, rows, &vec![true; n]);
        // By its own stiffness: what it leans on holds it one way only.
        let mut near = bands.clone();
        let (gave, _) = self.steady(&mut bands, &mut near, 0., &force, &vec![None; n]);
        let (e, _) = self.energy(&self.x, rests, rows);
        (0..n).filter(|&w| gave[w]).find_map(|w| {
            let s = &self.strands[w];
            let mut v = vec![[0.; 3]; self.x.len()];
            v[s.from..s.to].copy_from_slice(&self.weakest(w, &near[w]));
            let rub = MU * self.rubs(rows, &v, true)[w] * s.kind.radius;
            [1., -1.].into_iter().find_map(|way| {
                let mut to: Vec<V3> = self.x.iter().zip(&v).map(|(x, v)| add(*x, scale(*v, way * s.kind.radius))).collect();
                (0..8).find_map(|_| {
                    let now = self.pulls(&to, rests);
                    self.mend(&mut to, &near, &now, &self.pushed, |v| v == w);
                    (self.energy(&to, rests, rows).0 + rub < e - 1e-11 * e.abs()).then(|| (w, to.clone()))
                })
            })
        })
    }

    /// The way wire w gives most easily, its farthest point by 1.
    fn weakest(&self, w: usize, near: &Band) -> Vec<V3> {
        let s = &self.strands[w];
        let mut v: Vec<V3> = (s.from..s.to).map(|i| if self.held[i] { [0.; 3] } else { add(self.down, scale([1., 0.7, 0.4], 0.1 + libm::sin((i - s.from) as f64))) }).collect();
        for _ in 0..8 {
            near.solve(&mut v);
            let most = v.iter().map(|v| norm(*v)).fold(1e-300, f64::max);
            v.iter_mut().for_each(|v| *v = scale(*v, 1. / most));
        }
        v
    }

    /// Feed in what length is left, and step until the forces balance: the
    /// wire farthest from that, if they do not.
    ///
    /// Each step is Newton's, a wire's held to what its planes are good for. They
    /// promise each wire a fall in energy. Where the planes met there take it
    /// back, its contacts swap from face to face: it steps shorter, and longer
    /// again as promises are kept.
    fn settle(&mut self, steps: usize) -> Result<(), Trouble> {
        let mut promised: Option<(Vec<f64>, Vec<f64>)> = None;
        let (mut damp, mut still, mut last) = (DAMP, 0, 0);
        let mut rests = vec![Vec::new(); self.strands.len()];
        // Whether all are close to rest, and stepped by all that softens them.
        let mut close = false;
        let mut sure = false;
        self.gathered.clear();
        self.strands.iter_mut().for_each(|s| s.stride = 1.);
        'steps: for _ in 0..steps {
            if (self.stop)() {
                return Err(Trouble::Stopped);
            }
            let thin = self.strands.iter().map(|s| s.kind.radius).fold(f64::INFINITY, f64::min);
            if self.gathered.is_empty() || self.x.iter().zip(&self.gathered).any(|(a, b)| norm(sub(*a, *b)) > (0.5 * SKIN - NEAR) * thin) {
                self.gather()?;
            }
            let feeding = self.grown < 1. || self.strands.iter().any(|s| s.fed != s.h);
            self.grown = (self.grown + GROW).min(1.);
            for s in &mut self.strands {
                s.fed += (s.h - s.fed).clamp(-FEED * s.h, FEED * s.h);
                if (s.fed - s.h).abs() < 1e-12 * s.h {
                    s.fed = s.h;
                }
            }
            self.look();
            let rows = self.rows();
            // They stand while they are true enough: each change is a pull many times a wire's weight.
            for (s, rests) in self.strands.iter().zip(&mut rests).filter(|(s, _)| s.q > s.p) {
                let new = s.rests(&self.x);
                if rests.len() != new.len() || rests.iter().zip(&new).any(|(a, b)| (a - b).abs() > 1e-5 * s.h) {
                    *rests = new;
                }
            }
            let (e0, own) = self.energy(&self.x, &rests, &rows);
            let mut touched = vec![false; self.strands.len()];
            for &(i, _) in rows.rows.iter().filter(|r| rows.miss(r, &self.x) != 0.).flat_map(|r| rows.of(r)) {
                touched[self.owner(i as usize)] = true;
            }
            let touching = touched.contains(&true);
            let exact: Vec<bool> = touched.iter().map(|t| !feeding && (close || !t)).collect();
            if let Some((was, due)) = promised.take()
                && !feeding
            {
                for (w, s) in self.strands.iter_mut().enumerate() {
                    let (kept, due) = (was[w] - own[w], was[w] - due[w]);
                    if kept < 0.2 * due {
                        s.stride = (0.5 * s.stride).max(0.02);
                    } else if kept > 0.6 * due {
                        s.stride = (1.4 * s.stride).min(1.);
                    }
                }
            }
            // A wire may go as far as its planes tell of it, or half the way to what it has not met; in the open, far.
            let mut room: Vec<f64> = self.strands.iter().map(|s| STRIDE * s.h * (s.q - s.p) as f64).collect();
            for c in &self.closes {
                room[c.wire] = room[c.wire].min(0.5 * c.least);
            }
            for &(i, j) in &self.pairs {
                for w in [self.owner(i as usize), self.owner(j as usize)] {
                    room[w] = room[w].min(self.strands[w].kind.radius);
                }
            }
            for &(i, _) in rows.rows.iter().flat_map(|r| rows.of(r)) {
                room[self.owner(i as usize)] = 0.;
            }
            let mut most: Vec<f64> = self.strands.iter().zip(room).map(|(s, room)| s.stride * room.max(NEAR * s.kind.radius)).collect();
            // By these planes, to where they balance: which of them press changes on the way.
            let start = self.x.clone();
            let open: Vec<Option<f64>> = most.iter().zip(&touched).map(|(most, touched)| (!feeding && !touched).then_some(*most)).collect();
            let (mut e, mut due, mut went) = (e0, own.clone(), false);
            let mut free = vec![true; self.strands.len()];
            if feeding {
                self.pushed = self.pulls(&self.x, &rests);
            }
            for pass in 0..if self.grown < 1. || !touching { 6 } else { 4 } {
                let (force, mut bands, mut near) = self.model(&self.x, &rests, &rows, &exact);
                let (_, cut) = self.steady(&mut bands, &mut near, damp, &force, &open);
                let far = |d: &[V3]| -> Vec<f64> { self.strands.iter().map(|s| d[s.from..s.to].iter().map(|v| norm(*v)).fold(0., f64::max)).collect() };
                // Which of them a step moves: it gains the wire more than friction in its contacts would take, N mm.
                let slides = |d: &[V3], free: &[bool], alone: bool| -> Vec<bool> {
                    let (hold, moves) = (self.rubs(&rows, d, alone), far(d));
                    let one = |(w, s): (usize, &Strand)| {
                        let gain: f64 = (s.from..s.to).map(|i| dot(force[i], d[i])).sum();
                        free[w] && (cut[w] || moves[w] >= REST * s.kind.radius) && gain > 1e-11 * own[w].abs() && (self.slip[w] || gain > MU * hold[w])
                    };
                    self.strands.iter().enumerate().map(one).collect()
                };
                let mut d = self.descend(&force, &bands, &near, &rows, &free);
                if pass == 0 && !feeding {
                    // One that friction holds stands still, and the rest are asked again with it where it is.
                    let narrow = |free: &mut Vec<bool>, d: &mut Vec<V3>| loop {
                        let now = slides(d, free, false);
                        if now == *free || !now.contains(&true) {
                            *free = now;
                            break;
                        }
                        *free = now;
                        *d = self.descend(&force, &bands, &near, &rows, free);
                    };
                    narrow(&mut free, &mut d);
                    if !free.contains(&true) {
                        // None do together: then any that would with all the others standing still.
                        let mut one = force.clone();
                        self.strands.iter().zip(&near).for_each(|(s, near)| near.solve(&mut one[s.from..s.to]));
                        let (all, moves) = (vec![true; free.len()], far(&one));
                        free = slides(&one, &all, true);
                        if let Some(most) =
                            (0..free.len()).filter(|&w| free[w]).max_by(|&a, &b| (moves[a] / self.strands[a].kind.radius).total_cmp(&(moves[b] / self.strands[b].kind.radius)))
                        {
                            d = self.descend(&force, &bands, &near, &rows, &free);
                            narrow(&mut free, &mut d);
                            if !free.contains(&true) {
                                free[most] = true;
                                d = self.descend(&force, &bands, &near, &rows, &free);
                            }
                        }
                    }
                }
                let moves = far(&d);
                let off = |w: usize| moves[w] / self.strands[w].kind.radius;
                // What pulls on each segment after the whole step.
                let mut next = self.pulls(&self.x, &rests);
                for s in &self.strands {
                    (s.p..s.q).for_each(|i| next[i] += s.tight() * dot(unit(sub(self.x[i + 1], self.x[i])), sub(d[i + 1], d[i])));
                }
                if pass == 0 {
                    last = (0..moves.len()).filter(|&w| free[w]).max_by(|&a, &b| off(a).total_cmp(&off(b))).unwrap_or(last);
                    if free.contains(&true) {
                        (still, sure) = (0, false);
                    } else if damp > 0. {
                        // A damped step is short wherever it is, and so is one that leaves out what is soft: ask again with neither.
                        (damp, close, still) = (0., true, 0);
                        continue 'steps;
                    } else {
                        // In balance; but does it hold? That is asked with the pull it is in balance with.
                        if !sure {
                            (self.pushed, sure) = (next, true);
                            continue 'steps;
                        }
                        if let Some((w, to)) = self.tipped(&rests, &rows) {
                            (self.x, still, last, sure) = (to, 0, w, false);
                            continue 'steps;
                        }
                        // By both stiffnesses: they step differently, and either may find a slide that the other does not.
                        still += 1;
                        if still == 2 {
                            return Ok(());
                        }
                        close = !close;
                        continue 'steps;
                    }
                    for (most, free) in most.iter_mut().zip(&free) {
                        *most *= if *free { 1. } else { 0. };
                    }
                } else if (0..moves.len()).all(|w| off(w) < 0.2 * REST) {
                    break;
                }
                let pulled = |part: f64| -> Vec<f64> { self.pushed.iter().zip(&next).map(|(a, b)| a + part * (b - a)).collect() };
                // No farther from where it started than its planes are good for.
                let keep = |to: &mut [V3]| {
                    for (s, most) in self.strands.iter().zip(&most) {
                        for i in s.from..s.to {
                            let go = sub(to[i], start[i]);
                            to[i] = add(start[i], scale(go, (most / norm(go).max(1e-300)).min(1.)));
                        }
                    }
                };
                let took = (0..16).find_map(|k| {
                    let part = 0.5f64.powi(k);
                    let mut to = self.x.clone();
                    to.iter_mut().zip(&d).for_each(|(x, d)| *x = add(*x, scale(*d, part)));
                    keep(&mut to);
                    // A wire that swings stretches on the way, by many times what the swing gains: that is taken out before it is judged.
                    let mut over = f64::INFINITY;
                    for mend in 0..if exact.contains(&true) { 8 } else { 1 } {
                        if mend > 0 {
                            let (now, due) = (self.pulls(&to, &rests), pulled(part));
                            self.mend(&mut to, &near, &now, &due, |w| exact[w] && most[w] > 0.);
                            keep(&mut to);
                        }
                        let (now, by) = self.energy(&to, &rests, &rows);
                        if now < e {
                            return Some((to, now, by, part));
                        }
                        if now - e > 0.3 * over {
                            break;
                        }
                        over = now - e;
                    }
                    None
                });
                let Some((to, now, by, part)) = took else { break };
                self.pushed = pulled(part);
                let gain = e - now;
                (self.x, e, due, went) = (to, now, by, true);
                if gain
                    < (if self.grown < 1. {
                        0.01
                    } else if touching {
                        0.05
                    } else {
                        1e-6
                    }) * (e0 - e)
                {
                    break;
                }
            }
            if went {
                promised = Some((own, due));
            }
            damp = match (went, close) {
                (true, true) => {
                    if damp > 1e-6 {
                        0.3 * damp
                    } else {
                        0.
                    }
                }
                (true, false) => (0.5 * damp).max(DAMP),
                (false, _) => (10. * damp).clamp(1e-4, 1e3),
            };
        }
        Err(Trouble::Restless(last))
    }

    /// The free run where it rests, at this share of its length: a cubic through the points.
    fn point(&self, w: usize, u: f64) -> V3 {
        let s = &self.strands[w];
        let f = u * (s.q - s.p) as f64;
        let k = (f as usize).min(s.q - s.p - 1);
        let (i, t) = (s.p + k, f - k as f64);
        let (p, q) = (self.x[i], self.x[i + 1]);
        let before = if i == s.p { sub(q, scale(s.out, 2. * s.h)) } else { self.x[i - 1] };
        let after = if i + 1 == s.q { add(p, scale(s.into, 2. * s.h)) } else { self.x[i + 2] };
        let (m, n) = (scale(sub(q, before), 0.5), scale(sub(after, p), 0.5));
        let (t2, t3) = (t * t, t * t * t);
        add(add(scale(p, 2. * t3 - 3. * t2 + 1.), scale(m, t3 - 2. * t2 + t)), add(scale(q, 3. * t2 - 2. * t3), scale(n, t3 - t2)))
    }

    /// The wire as tangent arcs of its exact length, on its rest shape: the
    /// shape's own turning, then the old rod settled on it as a bundle's wire is in its place.
    fn arcs(&self, w: usize) -> Result<(Vec<Piece>, Option<V3>), Trouble> {
        let (wire, s) = (&self.wires[w], &self.strands[w]);
        if s.p == s.q {
            return Ok((vec![Piece { a: wire.a.point, b: wire.b.point, arc: None }], None));
        }
        let span = Span::new(wire.a, wire.b, 0., (wire.a.lead, wire.b.lead), self.lengths[w], 0.);
        let router = Router { fields: Vec::new(), ctx: self.router.ctx.clone(), radius: wire.kind.radius, gap: self.gap, bend: wire.kind.bend, by_solid: true };
        // The turning at each point, over the half segments either side of it.
        let way = |i: usize| {
            if i == s.p {
                s.out
            } else if i > s.q {
                s.into
            } else {
                unit(sub(self.x[i], self.x[i - 1]))
            }
        };
        let turns: Vec<V3> = (s.p..=s.q).map(|i| (way(i), way(i + 1))).map(|(u, v)| scale(unit(cross(u, v)), libm::atan2(norm(cross(u, v)), dot(u, v)))).collect();
        let mut n = ((span.length / (1.3 * wire.kind.bend)).ceil() as usize).clamp(12, ARCS);
        let finest = FINER * n;
        let (mut last, mut stalled) = (f64::INFINITY, 0);
        loop {
            let next = (n * 8 / 5).min(ARCS);
            let done = n == ARCS || next > finest;
            let per = (s.q - s.p) as f64 / n as f64;
            let mut f = span.rod.f0;
            let mut k = Vec::with_capacity(2 * n);
            for a in 0..n {
                let turn = turns.iter().enumerate().fold([0.; 3], |sum, (i, t)| {
                    let (l, h) = ((i as f64 - 0.5).max(0.), (i as f64 + 0.5).min(turns.len() as f64 - 1.));
                    add(sum, scale(*t, ((h.min((a + 1) as f64 * per) - l.max(a as f64 * per)) / (h - l)).max(0.)))
                });
                let c = [dot(turn, f[2]) * n as f64, -dot(turn, f[1]) * n as f64];
                let most = (0.97 * span.limit(wire.kind.bend) / libm::hypot(c[0], c[1]).max(1e-300)).min(1.);
                k.extend(c.map(|v| v * most));
                f = arc_step(f, k[2 * a], k[2 * a + 1], 1. / n as f64).1;
            }
            let samples = n * SUB;
            // The rod's own weights for a place, evened: a bundle's wire is held tightest along its row.
            let axes = [[3., 0., 0.], [0., 3e3, 0.], [0., 0., 3e3]];
            let places: Vec<Place> =
                (0..=samples).map(|j| Place { at: scale(sub(self.point(w, j as f64 / samples as f64), span.world([0.; 3])), 1. / span.length), axes }).collect();
            if let Some(k) = reach(span.rod, k, &span.goal) {
                let k = router.settle(&span, &k, 0, [0.; 3], wire.kind.radius, Some(&places), None);
                let walked = span.rod.walk(&k);
                let missed = walked.points.iter().zip(&places).map(|(p, q)| norm(sub(*p, q.at)) * span.length).enumerate();
                let (at, off) = missed.fold((0, 0.), |most, one| if one.1 > most.1 { one } else { most });
                // Where more arcs come no nearer, twice, its shape bends as no wire of its make can. Once says little:
                // from 12 to 19 a plain sag can gain a sixth, and be nearly there. Going on to the finest makes such a
                // refusal 45 s of work instead of one.
                stalled += (off > 0.8 * last) as usize;
                if off < TRUE * wire.kind.radius || done || stalled == 2 {
                    return Ok((span.pieces(&k), (off >= TRUE * wire.kind.radius).then(|| self.point(w, at as f64 / samples as f64))));
                }
                last = off;
            }
            if done {
                return Err(Trouble::Shape(w, self.point(w, 0.5)));
            }
            n = next;
        }
    }

    /// What is wrong with these arcs, and where a wire came too near a part.
    fn faults(&self, paths: &[Vec<Piece>]) -> (Vec<Trouble>, Vec<(usize, V3)>) {
        let bounds: Vec<Vec<[I; 3]>> = paths.iter().map(|p| p.iter().map(|q| q.bounds(0.)).collect()).collect();
        let found: Vec<(Vec<Trouble>, Vec<(usize, V3)>)> = ((0..paths.len()).into_par_iter())
            .map(|w| {
                let (wire, path) = (&self.wires[w], &paths[w]);
                let Kind { radius, bend, .. } = wire.kind;
                let router = Router { fields: Vec::new(), ctx: self.router.ctx.clone(), radius, gap: self.gap, bend, by_solid: true };
                let (mut out, mut pins) = (Vec::new(), Vec::new());
                out.extend(router.flaw(path, wire.a, wire.b, Some(self.lengths[w])).map(|flaw| match flaw {
                    Flaw::Astray(p) => Trouble::Shape(w, p),
                    Flaw::Bend(p, r) => Trouble::Bend(w, p, r),
                    Flaw::Doubled(p) => Trouble::Wires(w, w, p),
                }));
                for v in w + 1..paths.len() {
                    // Touching is clear, to a nanometre.
                    let gap = radius + self.wires[v].kind.radius + self.gap - 1e-6;
                    let near = |b: &[I; 3], c: &[I; 3]| (0..3).all(|i| b[i].lo - c[i].hi <= gap && c[i].lo - b[i].hi <= gap);
                    let meet = path.iter().zip(&bounds[w]).find(|(p, b)| paths[v].iter().zip(&bounds[v]).any(|(q, c)| near(b, c) && !apart(**p, *q, gap, 0., 30)));
                    out.extend(meet.map(|(p, _)| Trouble::Wires(w, v, p.a)));
                }
                let reach = radius + self.gap;
                let (mut slots, mut choices, mut at) = (Vec::new(), Vec::new(), 0.);
                for p in path {
                    // Enough to go on with: it is not at its place yet.
                    if pins.len() >= 12 {
                        break;
                    }
                    let near = self.cells.about(p.bounds(0.)).unwrap_or_else(|| (0..self.router.fields.len() as u32).collect());
                    for k in near.into_iter().map(|k| k as usize) {
                        let field = &*self.router.fields[k];
                        choices.clear();
                        choices.resize(field.len(), tape::BOTH);
                        if eval::eval_interval_plain_in(field, &router.ctx, p.bounds(reach), Some(choices.as_mut_slice()), &mut slots).lo > 0. {
                            continue;
                        }
                        let field = field.simplify(&choices);
                        let [first, last] = wire.socket(k);
                        if let Some(q) = inside(*p, first - at, self.lengths[w] - last - at) {
                            // Looked at first, which finds most of what is wrong; proven where that finds nothing.
                            let spots = dotted(&[q], 0.5 * radius);
                            let seen = surfaces(&field, &router.ctx, &spots, 1.2 * reach, radius).0;
                            let least = spots.iter().zip(seen).filter_map(|(p, s)| s.map(|(n, d)| (dot(n, *p) - d, *p, n))).min_by(|a, b| a.0.total_cmp(&b.0));
                            let close = least.filter(|l| l.0 < reach - 1e-3 * radius).map(|(d, p, n)| (sub(p, scale(n, d)), true));
                            let blocked = close.or_else(|| {
                                let by = router.blocked_at(&field, q, reach)?;
                                // Material a hair further in, or only a field that reads 0.
                                let [d, x, y, z] = eval::eval_grad(&field, &router.ctx, by);
                                Some((by, d < 0. || eval_point(&field, &router.ctx, sub(by, scale(unit([x, y, z]), 0.05 * radius))) < 0.))
                            });
                            if let Some((by, solid)) = blocked {
                                pins.push((w, by));
                                out.push(Trouble::Part(w, by, k, solid));
                            }
                        }
                    }
                    at += p.length();
                }
                (out, pins)
            })
            .collect();
        let (mut out, mut pins) = (Vec::new(), Vec::new());
        for (t, p) in found {
            out.extend(t);
            pins.extend(p);
        }
        (out, pins)
    }

    /// The first clip or tie these arcs do not pass through as it holds them, a wire's clips in their order, else where the ties are.
    fn held(&self, paths: &[Vec<Piece>]) -> Result<Vec<Tied>, Trouble> {
        for (w, wire) in self.wires.iter().enumerate() {
            let near = 1.5 * TRUE * wire.kind.radius;
            wire.held_by().try_fold(0., |from, (p, d)| {
                let on = passes(&paths[w], p, d).into_iter().find(|(s, q, way)| *s >= from && *way > 0. && norm(sub(*q, p)) < near);
                on.map(|(s, ..)| s).ok_or(Trouble::Free(w, p))
            })?;
        }
        self.ties
            .iter()
            .map(|tie| {
                let (middle, by, round) = self.tied(tie);
                let runs = by.iter().map(|&(i, _)| unit(sub(self.x[i + 1], self.x[i])));
                let along = unit(runs.fold([0.; 3], |s, d| if dot(s, d) < 0. { sub(s, d) } else { add(s, d) }));
                let mut radius = 0f64;
                for &w in &tie.wires {
                    let r = self.wires[w].kind.radius;
                    // How far out it reaches where it goes through the tie `s` along it, a wire askew the farther.
                    let out = |s: f64, r: f64| {
                        let p = add(middle, scale(along, s));
                        let through = passes(&paths[w], p, along);
                        through.iter().map(|(_, q, way)| norm(sub(*q, p)) + r / way.abs()).fold(f64::INFINITY, f64::min)
                    };
                    if !(out(0., r) <= round + 0.5 * r) {
                        return Err(Trouble::Free(w, middle));
                    }
                    // Where it ends inside the tie, at a hold, it goes on straight.
                    radius = (-2..=2).map(|k| out(0.25 * k as f64 * tie.wide, super::stands(r))).filter(|r| r.is_finite()).fold(radius, f64::max);
                }
                let across = unit(cross(if along[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] }, along));
                Ok(Tied { at: middle, along, radius, across })
            })
            .collect()
    }

    /// How much longer than its length a wire is held out, as a share.
    fn stretched(&self, w: usize) -> f64 {
        let s = &self.strands[w];
        let long: f64 = (s.p..s.q).map(|i| norm(sub(self.x[i + 1], self.x[i]))).sum();
        long / s.rests(&self.x).iter().sum::<f64>() - 1.
    }
}

/// Where each wire is laid before it is let go. The space about them is looked
/// at where they are, wires that come near each other together.
fn lay_out(router: &Router, wires: &[Loose], down: V3, stop: StopAsked) -> Result<Vec<Vec<V3>>, Trouble> {
    let mut rooms: Vec<(Vec<usize>, [I; 3])> = Vec::new();
    for (i, w) in wires.iter().enumerate() {
        let [start, end] = w.ends();
        let through: Vec<V3> = std::iter::once(start)
            .chain(w.stops.iter().map(|s| match *s {
                Stop::Via(p) | Stop::Clip(p, _) => p,
            }))
            .chain([end])
            .collect();
        if !(through.windows(2).map(|p| norm(sub(p[1], p[0]))).sum::<f64>() <= LONGEST * w.kind.bend) {
            return Err(Trouble::Long(i));
        }
        let mut room = (vec![i], bounds(&through).map(|b| I::new(b.lo - 5. * w.kind.bend, b.hi + 5. * w.kind.bend)));
        // Take in every room this one meets, till it meets none.
        while let Some(k) = rooms.iter().position(|(_, b)| (0..3).all(|a| b[a].lo <= room.1[a].hi && room.1[a].lo <= b[a].hi)) {
            let (also, b) = rooms.remove(k);
            room.0.extend(also);
            room.1 = std::array::from_fn(|a| I::new(b[a].lo.min(room.1[a].lo), b[a].hi.max(room.1[a].hi)));
        }
        rooms.push(room);
    }
    let mut out = vec![Vec::new(); wires.len()];
    for (mut on, room) in rooms {
        on.sort_unstable();
        let all: Vec<&Loose> = on.iter().map(|&w| &wires[w]).collect();
        let mut space = if router.fields.is_empty() { None } else { Some(Space::new(router, &all, room, stop).ok_or(Trouble::Stopped)?) };
        for w in on {
            out[w] = laid(&wires[w], down, space.as_mut(), stop).ok_or(Trouble::Stopped)?;
        }
    }
    Ok(out)
}

/// Where a wire is laid before it is let go: from lead to lead through its
/// stops. With none, one sweep between the leads, bowed a little the way its weight pulls. What of that a part stops goes the
/// shortest way round it.
fn laid(w: &Loose, down: V3, space: Option<&mut Space>, stop: StopAsked) -> Option<Vec<V3>> {
    let [start, end] = w.ends();
    let free = if let Cut::To(l) = w.length { l - w.a.lead - w.b.lead } else { 1.1 * norm(sub(end, start)) };
    let mut line = vec![start];
    if w.stops.is_empty() {
        let chord = sub(end, start);
        let far = norm(chord).max(0.5 * free).min(1.5 * norm(chord).max(4. * w.kind.bend));
        let along = direction(chord).unwrap_or(w.a.exit);
        let hang = sub(down, scale(along, dot(down, along)));
        let bow = scale(direction(hang).unwrap_or(w.a.row), 0.02 * free);
        line.extend((1..64).map(|i| i as f64 / 64.).map(|t| {
            let (t2, t3) = (t * t, t * t * t);
            let p =
                add(add(scale(start, 2. * t3 - 3. * t2 + 1.), scale(w.a.exit, far * (t3 - 2. * t2 + t))), add(scale(end, 3. * t2 - 2. * t3), scale(w.b.exit, -far * (t3 - t2))));
            add(p, scale(bow, 16. * t2 * (1. - t) * (1. - t)))
        }));
    }
    for s in &w.stops {
        match *s {
            Stop::Via(p) => line.push(p),
            Stop::Clip(p, d) => line.extend([sub(p, scale(d, 0.5 * w.kind.bend)), add(p, scale(d, 0.5 * w.kind.bend))]),
        }
    }
    line.push(end);
    if let Some(space) = space {
        let r = w.kind.radius;
        let stopped = |line: &[V3]| line.windows(2).any(|s| space.blocks(w, s[0], s[1], SNUGLY));
        if w.stops.is_empty() && stopped(&line) {
            line = vec![start, end];
        }
        // A way is looked for from where the wire has come clear of its lead: its end faces that way.
        let from = |e: V3, d: V3| (1..=4).map(|k| add(e, scale(d, 0.3 * k as f64 * w.kind.bend))).take_while(|p| !space.blocks(w, e, *p, SNUGLY)).last().unwrap_or(e);
        if w.stops.is_empty() && line.len() == 2 {
            line = vec![start, from(start, w.a.exit), from(end, w.b.exit), end];
        }
        let mut whole = vec![start];
        for s in line.windows(2) {
            if w.stops.is_empty() && line.len() > 4 || !stopped(s) { whole.push(s[1]) } else { whole.extend(space.taut(w, space.way(w, s[0], s[1], stop)?).into_iter().skip(1)) }
        }
        line = whole;
        space.use_up(&line, r);
    }
    Some(line)
}

/// The part's nearest material by each point, as a plane, and the least it is
/// away. The field gives a face wherever it is read; the nearest place within
/// all the faces met so far is read next, until it is on the part. So at an
/// edge it is the edge, and moves as smoothly as the point does. A field of
/// more than a distance in the air by a part (a cut's overrun) only adds a face.
fn surfaces(field: &Tape, ctx: &Ctx, points: &[V3], within: f64, r: f64) -> (Vec<Option<(V3, f64)>>, f64) {
    let (mut out, mut near) = (vec![None; points.len()], vec![false; points.len()]);
    let mut least = f64::INFINITY;
    let mut walks: Vec<(usize, V3, Vec<(V3, f64)>)> = points.iter().enumerate().map(|(i, p)| (i, *p, Vec::new())).collect();
    for step in 0..9 {
        let mut read = eval::eval_grads(field, ctx, &walks.iter().map(|w| w.1).collect::<Vec<_>>()).into_iter();
        walks.retain_mut(|(i, q, faces)| {
            let [d, gx, gy, gz] = read.next().expect("a reading each");
            let (p, size) = (points[*i], norm([gx, gy, gz]));
            if !(size > 0.) || !d.is_finite() {
                return false;
            }
            let (n, d) = (scale([gx, gy, gz], 1. / size), d / size);
            if step == 0 {
                least = least.min(d);
                near[*i] = d <= within;
                if d > within {
                    return false;
                }
            }
            let off = sub(p, *q);
            if d < 0. {
                // In it from the first: out by its slope, though that may say little of how deep.
                out[*i] = Some(if norm(off) < 1e-3 * r { (n, dot(n, p) - d.max(-r)) } else { (unit(off), dot(unit(off), *q)) });
                return false;
            }
            // A hair past the face, where its material is if it has any.
            faces.push((n, dot(n, *q) - d - 1e-3 * r));
            let next = within_all(p, faces);
            *q = next.unwrap_or(p);
            next.is_some_and(|q| norm(sub(q, p)) < 1.5 * within)
        });
    }
    for (i, p) in points.iter().enumerate() {
        if out[i].is_none() && near[i] {
            out[i] = around(field, ctx, *p, within);
        }
    }
    (out, least)
}

/// The nearest material found by looking out from a point every way, then
/// closer about the best: for where a field's faces close on nothing, as
/// between two shapes that make one part.
fn around(field: &Tape, ctx: &Ctx, p: V3, within: f64) -> Option<(V3, f64)> {
    let mut ways: Vec<V3> = (0..27).filter(|&i| i != 13).map(|i| unit([(i % 3) as f64 - 1., (i / 3 % 3) as f64 - 1., (i / 9) as f64 - 1.])).collect();
    let mut best: Option<(f64, V3)> = None;
    for turn in 1..6 {
        let far = best.map_or(within, |b| b.0);
        let spots: Vec<V3> = ways.iter().flat_map(|w| (1..=8).map(move |j| add(p, scale(*w, far * j as f64 / 8.)))).collect();
        let mut read = Vec::with_capacity(spots.len());
        eval::eval_points(field, ctx, &spots, &mut read);
        for (w, r) in ways.iter().zip(read.chunks(8)) {
            let Some(j) = r.iter().position(|v| *v < 0.) else { continue };
            let (mut lo, mut hi) = (far * j as f64 / 8., far * (j + 1) as f64 / 8.);
            for _ in 0..8 {
                let m = 0.5 * (lo + hi);
                if eval_point(field, ctx, add(p, scale(*w, m))) < 0. { hi = m } else { lo = m }
            }
            if best.is_none_or(|b| hi < b.0) {
                best = Some((hi, *w));
            }
        }
        let (_, w) = best?;
        let ([u, v], tilt) = (across(w), 0.5 / turn as f64);
        ways = (0..8).map(|k| libm::sincos(k as f64 * std::f64::consts::FRAC_PI_4)).map(|(s, c)| unit(add(w, add(scale(u, tilt * c), scale(v, tilt * s))))).collect();
    }
    best.map(|(d, w)| (scale(w, -1.), -dot(w, add(p, scale(w, d)))))
}

/// The point nearest p that is within every face (n, c), n . x <= c, the last of them met.
fn within_all(p: V3, faces: &[(V3, f64)]) -> Option<V3> {
    let (last, rest) = faces.split_last()?;
    let mut best: Option<(f64, V3)> = None;
    let mut try_on = |on: &[(V3, f64)]| {
        // p less the least mix of normals that puts it on these faces, each pushing inward.
        let gap: Vec<f64> = on.iter().map(|(n, c)| dot(*n, p) - c).collect();
        let g = |i: usize, j: usize| dot(on[i].0, on[j].0);
        let mix = match on.len() {
            1 => vec![gap[0]],
            2 => {
                let det = 1. - g(0, 1) * g(0, 1);
                vec![(gap[0] - g(0, 1) * gap[1]) / det, (gap[1] - g(0, 1) * gap[0]) / det]
            }
            _ => {
                let m = [[1., g(0, 1), g(0, 2)], [g(0, 1), 1., g(1, 2)], [g(0, 2), g(1, 2), 1.]];
                if ink_core::v3::det3(&m).abs() < 1e-9 {
                    return;
                }
                ink_core::v3::solve3(&m, [gap[0], gap[1], gap[2]]).to_vec()
            }
        };
        if mix.iter().all(|m| *m >= -1e-12) {
            let x = on.iter().zip(&mix).fold(p, |x, ((n, _), m)| sub(x, scale(*n, *m)));
            let far = norm(sub(x, p));
            if faces.iter().all(|(n, c)| dot(*n, x) <= c + 1e-9) && best.is_none_or(|b| far < b.0) {
                best = Some((far, x));
            }
        }
    };
    try_on(&[*last]);
    for (i, a) in rest.iter().enumerate() {
        try_on(&[*last, *a]);
        for b in &rest[i + 1..] {
            try_on(&[*last, *a, *b]);
        }
    }
    best.map(|b| b.1)
}

/// Where a path goes through the plane by p square to n: how far along it, the
/// point, and whether it goes the way of n there or against it.
fn passes(path: &[Piece], p: V3, n: V3) -> Vec<(f64, V3, f64)> {
    let (mut out, mut at) = (Vec::new(), 0.);
    for q in path {
        let l = q.length();
        let along: Vec<f64> = match q.arc {
            None => vec![dot(sub(p, q.a), n) / dot(unit(sub(q.b, q.a)), n)],
            Some((c, axis, r, turn)) => {
                // n . (c + d cos t + axis x d sin t - p) = 0.
                let d = sub(q.a, c);
                let (a, b, off) = (dot(n, d), dot(n, cross(axis, d)), dot(n, sub(p, c)));
                let (mid, half) = (libm::atan2(b, a), libm::acos(off / libm::hypot(a, b)));
                [mid - half, mid + half]
                    .map(|t| t.rem_euclid(std::f64::consts::TAU))
                    .into_iter()
                    .map(|t| if t > turn + 1e-9 && t > std::f64::consts::TAU - 1e-9 { 0. } else { t * r })
                    .collect()
            }
        };
        // None where it runs beside the plane.
        for s in along.into_iter().filter(|s| (-1e-9..=l + 1e-9).contains(s)) {
            let way = match q.arc {
                None => unit(sub(q.b, q.a)),
                Some((c, axis, ..)) => unit(cross(axis, sub(super::elastic::station(&[*q], s), c))),
            };
            out.push((at + s, super::elastic::station(&[*q], s), dot(way, n)));
        }
        at += l;
    }
    out
}

/// The part of a piece from one distance along it to another.
fn inside(p: Piece, from: f64, to: f64) -> Option<Piece> {
    let l = p.length();
    let (lo, hi) = (from.max(0.), to.min(l));
    let on = |s: f64| super::elastic::station(&[p], s);
    (hi - lo > 1e-9).then(|| if hi - lo >= l { p } else { Piece { a: on(lo), b: on(hi), arc: p.arc.map(|(c, n, r, _)| (c, n, r, (hi - lo) / r)) } })
}

/// The wires laid through the ties that stand somewhere, each in its place in
/// the pack as the pack starts out, drawn in to what the tie closes on.
fn gathered(wires: &[Loose], ties: &[Tie], gap: f64) -> Vec<Loose> {
    let mut out = wires.to_vec();
    for tie in ties {
        let Ok(at) = tie.at else { continue };
        let from = |w: &usize| wires[*w].ends()[0];
        let middle = scale(tie.wires.iter().map(from).fold([0.; 3], add), 1. / tie.wires.len() as f64);
        let wide = tie.wires.iter().map(|w| norm(sub(from(w), middle))).fold(0., f64::max);
        let radii: Vec<f64> = tie.wires.iter().map(|&w| wires[w].kind.radius + 0.5 * gap).collect();
        for w in &tie.wires {
            let place = scale(sub(from(w), middle), (0.8 * bundled(&radii) / wide.max(1e-9)).min(1.));
            // Before whatever else it is laid through that lies farther on.
            let far = |p: V3| norm(sub(p, from(w)));
            let k = out[*w]
                .stops
                .iter()
                .take_while(|s| match **s {
                    Stop::Via(p) | Stop::Clip(p, _) => far(p) < far(at),
                })
                .count();
            out[*w].stops.insert(k, Stop::Via(add(at, place)));
        }
    }
    out
}

/// Let the wires go and find where they rest.
pub(super) fn settle(router: &Router, wires: &[Loose], ties: &[Tie], down: V3, gap: f64, stop: StopAsked) -> Result<Settled, Trouble> {
    let wires = &gathered(wires, ties, gap)[..];
    let mut loom = Loom::new(router, wires, ties, down, gap, stop)?;
    let (mut trouble, mut lay, mut drawn) = (None, Vec::new(), Vec::new());
    for round in 0..ROUNDS {
        let rest = loom.settle(if round == 0 { STEPS } else { STEPS / 3 });
        if let Err(no @ (Trouble::Many | Trouble::Stopped)) = rest {
            return Err(no);
        }
        // A wire that has not moved since the last round is drawn as it was.
        let runs: Vec<Vec<V3>> = loom.strands.iter().map(|s| loom.x[s.from..s.to].to_vec()).collect();
        let still = |w: usize| drawn.get(w).filter(|_| lay[w] == runs[w]).cloned();
        drawn = (0..wires.len()).into_par_iter().map(|w| still(w).map_or_else(|| loom.arcs(w), Ok)).collect::<Result<Vec<_>, _>>()?;
        lay = runs;
        let (paths, off): (Vec<Vec<Piece>>, Vec<Option<V3>>) = drawn.iter().cloned().unzip();
        let (mut faults, pins) = loom.faults(&paths);
        for (w, at) in off.into_iter().enumerate().filter_map(|(w, at)| Some((w, at?))) {
            // Held out longer than it is: what it lies on is too far round for it.
            let by = loom.stretched(w);
            faults.insert(0, if by > 2e-3 { Trouble::Short(w, loom.lengths[w] * (1. + by), loom.lengths[w]) } else { Trouble::Shape(w, at) });
        }
        trouble = faults.first().copied().or(rest.err());
        if trouble.is_none() {
            return Ok(Settled { ties: loom.held(&paths)?, paths });
        }
        loom.pins.extend(pins);
        loom.slip.fill(false);
        for f in &faults {
            match *f {
                Trouble::Wires(v, w, _) => (loom.slip[v], loom.slip[w]) = (true, true),
                Trouble::Bend(w, ..) | Trouble::Part(w, ..) | Trouble::Shape(w, _) | Trouble::Short(w, ..) => loom.slip[w] = true,
                _ => {}
            }
        }
        for f in &faults {
            if let Trouble::Wires(v, w, at) = *f {
                let near = |w: usize| {
                    let far = 2. * wires[w].kind.bend;
                    let by: Vec<Piece> = paths[w].iter().filter(|p| p.bounds(far).iter().zip(at).all(|(b, x)| b.lo <= x && x <= b.hi)).copied().collect();
                    dotted(&by, 0.2 * wires[w].kind.radius)
                };
                let (a, b) = (near(v), near(w));
                let far = a.iter().flat_map(|p| b.iter().map(move |q| norm(sub(*p, *q)))).fold(f64::INFINITY, f64::min);
                let thin = wires[v].kind.radius.min(wires[w].kind.radius);
                let more = loom.apart.entry((v, w)).or_default();
                *more = (*more + (wires[v].kind.radius + wires[w].kind.radius + gap - far).max(0.03 * thin)).min(0.3 * thin);
            }
        }
        // Harder, to a point: past it a contact is met or not, and holds all up.
        loom.hard = (1.5 * loom.hard).min(FIRM * HARD);
    }
    Err(trouble.expect("a round that ends well returns"))
}

#[cfg(test)]
mod tests {
    use super::super::elastic::station;
    use super::super::slack::path_length;
    use super::*;

    const DOWN: V3 = [0., 0., -1.];

    fn settle(router: &Router, wires: &[Loose], ties: &[Tie], down: V3, gap: f64) -> Result<Settled, Trouble> {
        super::settle(router, wires, ties, down, gap, &|| false)
    }

    /// AWG 24 in FEP, as std works it out, midway in stiffness.
    const F24: Kind = Kind { radius: 0.63, bend: 3.8, ei: 238., weight: 3.97 };

    fn open(fields: Vec<Arc<Tape>>) -> Router {
        Router { fields, ctx: Ctx::new(0., vec![]), radius: 0., gap: 0., bend: 0., by_solid: true }
    }

    fn port(point: V3, exit: V3, lead: f64) -> Port {
        Port { point, exit: unit(exit), lead, row: across(unit(exit))[0] }
    }

    /// Between clamps this far apart, facing, level, with leads of 4.
    fn level(y: f64, far: f64, kind: Kind, length: f64) -> Loose {
        Loose { a: port([-4., y, 0.], [1., 0., 0.], 4.), b: port([far + 4., y, 0.], [-1., 0., 0.], 4.), kind, length: Cut::To(length), stops: vec![], enters: vec![] }
    }

    fn alone(wire: Loose, fields: Vec<Arc<Tape>>) -> Result<Vec<Piece>, Trouble> {
        settle(&open(fields), &[wire], &[], DOWN, 0.).map(|mut s| s.paths.remove(0))
    }

    /// A box, its field times `times`.
    fn block(lo: V3, hi: V3, times: f64) -> Arc<Tape> {
        let mut g = Graph::new();
        let sides: Vec<NodeId> = (0..3)
            .flat_map(|i| {
                let v = g.var([Var::X, Var::Y, Var::Z][i]);
                let (l, h) = (g.constant(lo[i]), g.constant(hi[i]));
                [g.sub(l, v), g.sub(v, h)]
            })
            .collect();
        let f = sides[1..].iter().fold(sides[0], |m, &s| g.max(m, s));
        let times = g.constant(times);
        let f = g.mul(f, times);
        Arc::new(Tape::new(&g, f))
    }

    /// Its length, end to end, smooth, within its bend.
    fn sound(w: &Loose, path: &[Piece]) {
        let Cut::To(length) = w.length else { panic!() };
        assert!((path_length(path) - length).abs() < 1e-6, "{} is not {length}", path_length(path));
        assert!(norm(sub(path[0].a, w.a.point)) < 1e-9 && norm(sub(path[path.len() - 1].b, w.b.point)) < 1e-9);
        let (mut way, mut at) = (w.a.exit, w.a.point);
        for p in path {
            let (t0, t1) = match p.arc {
                Some((c, n, r, turn)) => {
                    assert!(r >= w.kind.bend && turn < std::f64::consts::PI, "{r} {turn}");
                    (unit(cross(n, sub(p.a, c))), unit(cross(n, sub(p.b, c))))
                }
                None => (unit(sub(p.b, p.a)), unit(sub(p.b, p.a))),
            };
            assert!(norm(sub(p.a, at)) < 1e-7 && norm(sub(t0, way)) < 1e-6, "a kink");
            (way, at) = (t1, p.b);
        }
        assert!(norm(sub(way, scale(w.b.exit, -1.))) < 1e-6);
    }

    /// 100 mm between clamps 70 apart, held level. Weightless it is Euler's
    /// elastica, which hangs k / K(k) of its length where 2 E(k) / K(k) - 1 is
    /// 0.7: 31.4313 mm. With w L^3 / EI = 1e3, and 1e4, the sag and the point at
    /// a quarter of its length are those of the heavy elastica's boundary value
    /// problem, solved to 1e-9 by collocation. The last is a catenary but by its
    /// clamps: 2 a sinh(35 / a) = 100 sags 31.9720 mm.
    #[test]
    fn a_wire_hangs_as_the_elastica_and_the_catenary_do() {
        for (g, bend, sag, quarter, within) in
            [(0., 2., 31.4313, [17.5, -15.7156], 0.03), (1e3, 2., 32.0586, [14.7072, -19.2648], 0.03), (1e4, 1., 32.0432, [13.7211, -20.5114], 0.05)]
        {
            let wire = || level(0., 70., Kind { radius: 0.2, bend, ei: 100., weight: g * 100. / 1e6 / G }, 108.);
            let path = alone(wire(), vec![]).unwrap();
            sound(&wire(), &path);
            let low = dotted(&path, 0.05).iter().map(|p| -p[2]).fold(0., f64::max);
            let q = station(&path, 29.);
            let off = libm::hypot(q[0] - quarter[0], q[2] - quarter[1]);
            println!("w L^3 / EI = {g}: sags {low} for {sag}, a quarter along {off:.4} off");
            assert!((low - sag).abs() < within && !(off > within), "w L^3 / EI = {g}: sags {low}, not {sag}; {off}");
        }
    }

    /// Between level clamps a wire hangs under them, whichever side it is laid
    /// from. It turns about the line between them without bending more, and
    /// weighs little for its stiffness: the softest there is to bring to rest.
    #[test]
    fn a_wire_laid_to_one_side_swings_down() {
        for (y, z) in [(30., 0.), (-30., 10.), (0., 30.), (20., 25.)] {
            let wire = || Loose { stops: vec![Stop::Via([36., y, z])], ..level(0., 72., F24, 100.) };
            let path = alone(wire(), vec![]).unwrap_or_else(|e| panic!("{e:?}"));
            sound(&wire(), &path);
            let dots = dotted(&path, 0.2);
            let [side, low] = [1, 2].map(|i| dots.iter().map(|p| p[i]).sum::<f64>() / dots.len() as f64);
            println!("laid by {y} {z}: {side:.3} aside, {low:.3} up");
            assert!(side.abs() < 0.1 && low < -11., "laid by {y} {z}: {side} aside, {low} up");
        }
        // Nor do two stand on end by leaning on each other.
        let pair = [0., 2.5 * F24.radius].map(|y| Loose { stops: vec![Stop::Via([36., y, 30.])], ..level(y, 72., F24, 100.) });
        let got = settle(&open(vec![]), &pair, &[], DOWN, 0.).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(got.paths.iter().all(|p| dotted(p, 0.2).iter().all(|p| p[2] < 0.1)), "one of two stands on end");
    }

    /// The same shape at any size: a 3 mm jumper's, a hook-up wire's, a mains lead's.
    #[test]
    fn a_wire_rests_alike_at_every_size() {
        // PVC 1.5 mm^2, 2 m between clamps 1.5 m apart; then all of it a hundredth the size and as stiff for its weight.
        let big = Kind { radius: 1.5, bend: 8.7, ei: 4400., weight: 20.2 };
        let small = Kind { radius: 0.015, bend: 0.087, ei: 4400. * 1e-6, weight: 20.2 };
        let at = |s: f64, kind: Kind| {
            let mut w = level(0., 1500. * s, kind, 2000. * s + 8.);
            (w.a.lead, w.b.lead) = (4. * s, 4. * s);
            (w.a.point[0], w.b.point[0], w.length) = (-4. * s, 1504. * s, Cut::To(2008. * s));
            let path = alone(w, vec![]).unwrap();
            dotted(&path, 0.5 * s).iter().map(|p| -p[2]).fold(0., f64::max) / s
        };
        let (b, s) = (at(1., big), at(0.01, small));
        println!("2 m of mains lead sags {b} mm, a hundredth of it {s} hundredths");
        assert!((b - s).abs() < 0.05, "{b} {s}");
        // Exactly as long as it is far, it is straight.
        let jumper = |l: f64| Loose { a: port([0.; 3], [1., 0., 0.], 1.), b: port([3., 0., 0.], [-1., 0., 0.], 1.), length: Cut::To(l), ..level(0., 0., F24, l) };
        assert_eq!(alone(jumper(3.), vec![]).unwrap().len(), 1);
        assert!(matches!(alone(jumper(2.9), vec![]), Err(Trouble::Short(0, ..))));
    }

    /// Wires from a flat pack five wide, round a corner into a plug of two rows.
    fn pack(count: usize, shift: f64) -> Vec<Loose> {
        (0..count)
            .map(|i| Loose {
                a: port([0., 1.35 * (i % 5) as f64, -1.35 * (i / 5) as f64], [1., 0., 0.], 4.),
                b: port([24. + 3. * (i % 2) as f64 + shift, -30., 4. - 3. * (i / 2) as f64], [0., 1., 0.], 4.),
                ..level(0., 0., F24, 74. + (i % 4) as f64)
            })
            .collect()
    }

    /// The bench they lie on, and the corner they go round.
    fn bench() -> Router {
        open(vec![block([-20., -40., -60.], [60., 40., -26.], 1.), block([-20., -40., -60.], [12., -3., 40.], 1.)])
    }

    /// Let go until it is at rest: its energy, N mm.
    fn rest(loom: &mut Loom) -> f64 {
        assert!((0..6).any(|_| loom.settle(STEPS).is_ok()), "it does not come to rest");
        let rests: Vec<Vec<f64>> = loom.strands.iter().map(|s| s.rests(&loom.x)).collect();
        loom.energy(&loom.x, &rests, &loom.rows()).0
    }

    /// The plug pushed over, with all the wires' ends in it.
    fn push(loom: &mut Loom, by: f64) {
        for s in &loom.strands {
            loom.x[s.q..s.to].iter_mut().for_each(|p| p[0] += by);
        }
    }

    fn most(a: &[V3], b: &[V3]) -> f64 {
        a.iter().zip(b).map(|(a, b)| norm(sub(*a, *b))).fold(0., f64::max)
    }

    /// Eighteen wires, four deep: they rest on each other and the parts, none
    /// through another, each its own length.
    #[test]
    fn a_crowded_loom_rests_on_itself() {
        let (router, wires) = (bench(), pack(18, 0.));
        let got = settle(&router, &wires, &[], DOWN, 0.).unwrap_or_else(|e| panic!("{e:?}"));
        for (i, (w, p)) in wires.iter().zip(&got.paths).enumerate() {
            sound(w, p);
            assert!(dotted(p, 0.2).iter().all(|at| router.fields.iter().all(|f| eval_point(f, &router.ctx, *at) > F24.radius - 1e-9)), "wire {i} is in a part");
            assert!(got.paths[i + 1..].iter().all(|q| p.iter().all(|a| q.iter().all(|b| apart(*a, *b, 2. * F24.radius - 1e-6, 0., 30)))), "wire {i} meets another");
        }
    }

    /// A wire alone goes with its plug, and as far.
    #[test]
    fn a_lone_wire_moves_as_its_plug_does() {
        let (router, wires) = (bench(), pack(1, 0.));
        let mut loom = Loom::new(&router, &wires, &[], DOWN, 0., &|| false).unwrap_or_else(|e| panic!("{e:?}"));
        rest(&mut loom);
        let was = loom.x.clone();
        push(&mut loom, 0.1);
        rest(&mut loom);
        let moved = most(&was, &loom.x);
        assert!(moved < 0.15, "{moved}");
    }

    /// A crowded loom has more than one rest, and which it finds turns on how it
    /// is laid: laid with its plug 0.05 mm over and then pushed back, it is not
    /// where it lies when laid with the plug in place. Friction holds each: let go
    /// again it stays, and 0.1 mm more of its plug moves no wire over a few mm.
    #[test]
    #[ignore = "30 s: run by hand for a change to how loose wires come to rest"]
    fn a_crowded_loom_has_several_rests_and_stays_in_each() {
        let (router, straight, over) = (bench(), pack(18, 0.), pack(18, 0.05));
        let new = |wires| Loom::new(&router, wires, &[], DOWN, 0., &|| false).unwrap_or_else(|e| panic!("{e:?}"));
        let mut a = new(&straight);
        let ea = rest(&mut a);
        let mut b = new(&over);
        rest(&mut b);
        push(&mut b, -0.05);
        let eb = rest(&mut b);
        println!("two rests of {ea:.2} and {eb:.2} N mm, {:.2} mm apart", most(&a.x, &b.x));
        assert!(most(&a.x, &b.x) > 1. && (ea - eb).abs() < 0.01 * ea, "{ea} {eb}");
        for loom in [&mut a, &mut b] {
            for (by, within) in [(0., 0.01), (0.1, 4.), (-0.1, 4.)] {
                let was = loom.x.clone();
                push(loom, by);
                let e = rest(loom);
                let moved = most(&was, &loom.x);
                println!("its plug moved {by} mm, no wire moves more than {moved:.3} mm, to {e:.2} N mm");
                assert!(moved < within, "{by} {moved}");
            }
        }
    }

    /// The proof takes nothing from a field but its sign: a foil its lead passes
    /// through stops a wire, and so does a wall however its field is scaled.
    #[test]
    fn no_foil_and_no_scaled_field_is_passed_over() {
        let foil = |t: f64| block([-2. - t, -9., -9.], [-2. + t, 9., 9.], 1.);
        for t in [0.2, 0.01, 0.001] {
            assert!(matches!(alone(level(0., 52., F24, 80.), vec![foil(t)]), Err(Trouble::Part(0, _, 0, _))), "a sheet {} mm thick", 2. * t);
        }
        for times in [1., 100., 0.01] {
            let wall = block([-4., 0.4, -9.], [0., 1., 9.], times);
            assert!(matches!(alone(level(0., 52., F24, 80.), vec![wall]), Err(Trouble::Part(0, _, 0, _))), "times {times}");
            let floor = block([-20., -20., -30.], [80., 20., -10.], times);
            let path = alone(level(0., 52., F24, 80.), vec![floor]).unwrap_or_else(|e| panic!("times {times}: {e:?}"));
            let low = dotted(&path, 0.1).iter().map(|p| p[2]).fold(0., f64::min);
            assert!((-10. + 0.63..-10. + 0.8).contains(&low), "times {times}: it rests at {low}");
        }
        // A cut that ends flush with a block's face leaves a sheet of zeros across the wire's way, and nothing to stop it.
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let (two, five) = (g.constant(2.), g.constant(5.));
        let a = g.un(UnOp::Abs, x);
        let block = g.sub(a, two);
        let (m, seven) = (g.add(x, five), g.constant(7.));
        let a = g.un(UnOp::Abs, m);
        let cut = g.sub(a, seven);
        let out = g.neg(cut);
        let none = g.max(block, out);
        assert!(alone(level(0., 52., F24, 80.), vec![Arc::new(Tape::new(&g, none))]).is_ok(), "a sheet of no thickness");
    }

    /// A clip holds a wire on its line; a tie draws three into a bundle; and
    /// one that cannot is refused, not passed over.
    #[test]
    fn clips_and_ties_hold_or_are_refused() {
        let clip = |p: V3| Loose { stops: vec![Stop::Clip(p, [1., 0., 0.])], ..level(16., 82., F24, 110.) };
        let mut wires: Vec<Loose> = [-8., 0., 8.].iter().map(|&y| level(y, 82., F24, 110.)).collect();
        wires.push(clip([41., 20., 6.]));
        let tie = |at| [Tie { wires: vec![0, 1, 2], at, wide: 2.5 }];
        let got = settle(&open(vec![]), &wires, &tie(Err(55.)), DOWN, 0.).unwrap_or_else(|e| panic!("{e:?}"));
        wires.iter().zip(&got.paths).for_each(|(w, p)| sound(w, p));
        let near = dotted(&got.paths[3], 0.02).iter().map(|p| norm(sub(*p, [41., 20., 6.]))).fold(f64::INFINITY, f64::min);
        assert!(near < 0.1 * F24.radius, "the clip holds it {near} off");
        assert!(got.ties[0].radius < 2.7 * F24.radius, "{:?}", got.ties);
        assert!(matches!(
            settle(&open(vec![]), &wires, &tie(Ok([-100., 0., 0.])), DOWN, 0.),
            Err(Trouble::Free(..) | Trouble::Short(..) | Trouble::Bend(..) | Trouble::Restless(_) | Trouble::Shape(..))
        ));
        assert!(alone(clip([41., 90., 6.]), vec![]).is_err());
        // Held where no wire passes: past both ends, past its end once its length is known, and in the wrong order.
        let straight = |stops| Loose { stops, ..level(0., 72., F24, 80.) };
        let one = |stops, at| settle(&open(vec![]), &[straight(stops), Loose { ..level(1.27, 72., F24, 80.) }], &[Tie { wires: vec![0, 1], at, wide: 2.5 }], DOWN, 0.).map(|_| ());
        assert!(matches!(one(vec![], Ok([40., 0.63, 0.])), Ok(())), "{:?}", one(vec![], Ok([40., 0.63, 0.])));
        assert!(matches!(one(vec![], Ok([76.7, 0.63, 0.])), Err(Trouble::Free(..))));
        let spare = Loose { length: Cut::Spare(10.), ..level(0., 72., F24, 80.) };
        assert!(matches!(settle(&open(vec![]), &[spare], &[Tie { wires: vec![0], at: Err(500.), wide: 2.5 }], DOWN, 0.).map(|_| ()), Err(Trouble::Beyond(0, _))));
        let at = |x| Stop::Clip([x, 0., 0.], [1., 0., 0.]);
        assert!(alone(straight(vec![at(20.), at(60.)]), vec![]).is_ok());
        assert!(matches!(alone(straight(vec![at(60.), at(20.)]), vec![]), Err(Trouble::Free(..))));
    }

    /// What is asked for is bounded before room is made for it: wires far apart
    /// need no more than wires close by, and a wire with no free run to speak of is refused.
    #[test]
    fn far_wires_and_stubs_take_no_room() {
        let floor = block([-20., -20., -30.], [80., 20., -10.], 1.);
        let far = Loose { a: port([1e4, 1e4, 1e4], [1., 0., 0.], 4.), b: port([1e4 + 80., 1e4, 1e4], [-1., 0., 0.], 4.), ..level(0., 0., F24, 90.) };
        let wires = [level(0., 72., F24, 90.), far];
        let router = open(vec![floor]);
        let loom = Loom::new(&router, &wires, &[], DOWN, 0., &|| false).unwrap_or_else(|e| panic!("{e:?}"));
        assert!(loom.cells.near.len() < 5000, "{} cells", loom.cells.near.len());
        assert!(settle(&router, &wires, &[], DOWN, 0.).is_ok());
        let stub = Loose { a: port([0.; 3], [1., 0., 0.], 50.), b: port([100., 0., 0.], [-1., 0., 0.], 50.), ..level(0., 0., F24, 100.000001) };
        assert!(matches!(alone(stub, vec![]), Err(Trouble::Stub(0, _))));
        assert!(matches!(alone(level(0., 1e9, F24, 2e9), vec![]), Err(Trouble::Long(0))));
        let many: Vec<Loose> = (0..400).map(|i| level(3. * i as f64, 1000., F24, 1100.)).collect();
        assert!(matches!(settle(&router, &many, &[], DOWN, 0.).map(|_| ()), Err(Trouble::Many)));
    }

    /// A lead of no length still says which way a taut wire leaves; and what a
    /// wire comes out of may not hold all of it.
    #[test]
    fn a_taut_wire_leaves_as_it_is_told() {
        let taut = |exit| Loose { a: port([0.; 3], exit, 0.), b: port([80., 0., 0.], [-1., 0., 0.], 4.), ..level(0., 0., F24, 80.) };
        assert!(alone(taut([1., 0., 0.]), vec![]).is_ok());
        assert!(matches!(alone(taut([0., 0., 1.]), vec![]), Err(Trouble::Bend(0, ..))));
        let wall = || vec![block([78., -2., -2.], [79., 2., 2.], 1.)];
        for mm in [80., 200.] {
            assert!(matches!(alone(Loose { enters: vec![(0, mm)], ..taut([1., 0., 0.]) }, wall()), Err(Trouble::Buried(0, 0))));
        }
    }
}
