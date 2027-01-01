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
use std::f64::consts::TAU;
use std::sync::atomic::{AtomicUsize, Ordering};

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
/// A wire this much longer than its ends are apart is as long as they are, mm: half of what its length may be off.
const HAIR: f64 = 5e-7;
/// How far about its way a wire is looked for one, in its bend radius.
const ABOUT_BENDS: f64 = 5.;
/// The most of a bend's radius followed straight out of a lead before finding a way.
const OUT: f64 = 1.2;
/// Times they are settled, proven and settled again; the steps of each.
const ROUNDS: usize = 24;
/// Those the first of several cuts has to itself.
const SOON: usize = 2;
/// Rounds in which a wire is as far from lying as it was that are enough to know it will not.
const STUCK: usize = 3;
/// Times a wire that says no length gets as much more as it is short of.
const LONGER: usize = 3;
const STEPS: usize = 300;

// Lengths, in a wire's radius.
/// At rest: no point is farther than this from where its forces would balance.
const REST: f64 = 0.05;
/// Contact begins this far outside the clearance asked.
const SOFT: f64 = 0.15;
/// Most extra separation a repair can ask for, in the thinner radius.
const EXTRA: f64 = 0.3;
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
pub(super) const POINTS: f64 = 1e5;
pub(super) const MAX_WIRES: usize = POINTS as usize / 12;
const CELLS: f64 = 4e6;
const PAIRS: usize = 5_000_000;
/// Points solved for on one thread at a time, at least: waking another costs more than fewer do.
const GRAIN: usize = 1500;

ink_core::saved! {
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Kind {
    pub radius: f64,
    pub bend: f64,
    /// Bending stiffness, N mm^2.
    pub ei: f64,
    /// Weight, g/m.
    pub weight: f64,
}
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
    /// How long it is, laid so far from lead to lead.
    fn cut(&self, total: f64) -> f64 {
        match self.length {
            Cut::To(l) => l,
            Cut::Spare(mm) => (self.a.lead + total + self.b.lead + mm).ceil(),
            Cut::Drawn(mm) => self.a.lead + total + self.b.lead + mm,
        }
    }

    /// Whether as long as this it is not more than the solver draws.
    fn drawable(&self, wire: usize, length: f64) -> Result<(), Trouble> {
        let most = LONGEST * self.kind.bend;
        if length <= most {
            return Ok(());
        }
        let apart = norm(sub(self.b.point, self.a.point));
        let meant = matches!(self.length, Cut::To(_)).then_some(length / 1000.).filter(|&l| l >= apart && l <= most);
        Err(Trouble::Long { wire, length, apart, most, meant })
    }

    /// How far from each end it is in obstacle k, where it comes out of that.
    pub(super) fn socket(&self, k: usize) -> [f64; 2] {
        self.enters.iter().filter(|e| e.0 == k).fold([0.; 2], |[a, b], &(_, mm)| [a.max(mm), b.max(-mm)])
    }

    /// Where its free run starts and ends.
    pub(super) fn ends(&self) -> [V3; 2] {
        [self.a, self.b].map(|p| add(p.point, scale(p.exit, p.lead)))
    }

    /// The points it is laid through, from lead to lead.
    fn through(&self) -> Vec<V3> {
        let [start, end] = self.ends();
        let stops = self.stops.iter().map(|s| match *s {
            Stop::Via(p) | Stop::Clip(p, _) => p,
        });
        std::iter::once(start).chain(stops).chain([end]).collect()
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
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum Trouble {
    /// A live drawing needs a slider absent from this pose.
    Missing(u32),
    /// Longer than the `most` the solver draws at its bend, with its ends this far apart, mm. `meant`: its length, if that was given in meters for mm.
    Long {
        wire: usize,
        length: f64,
        apart: f64,
        most: f64,
        meant: Option<f64>,
    },
    /// The way it is laid through at first is longer than that.
    Far {
        wire: usize,
        way: f64,
        most: f64,
    },
    /// More of them than are settled at once, or too close and too many.
    Many,
    /// Its leads leave it this much free run, too little to bend in.
    Stub(usize, f64),
    /// What it comes out of, by index, may hold all of its free run.
    Buried(usize, usize),
    /// So much longer than the straight way between its ends, which point along that, and no way found to bow by it among the parts.
    Wedged(usize, f64),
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
    /// No curve this long goes from the one end's way to the other's within its bend.
    Turn(usize, f64),
    /// An obstacle stands so near before its first end (0) or its last (1) that it cannot bend clear of it: here, and with
    /// what lead it would be, where that is what it ends on.
    Faced {
        wire: usize,
        end: usize,
        at: V3,
        part: usize,
        lead: Option<f64>,
    },
    /// Nobody waits for it any more: nothing is said of the wires.
    Stopped,
}

/// Why they do not settle, and how they lay when that was given up.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Refusal {
    pub trouble: Trouble,
    /// What the wire at fault lies against, nearest to where that is, and where on it: an obstacle, or one of the wires.
    pub against: Option<(Result<usize, usize>, V3)>,
    /// Each as it lay last: a guess, and never a rest. None where none was laid.
    pub lay: Vec<Vec<V3>>,
    /// The box that holds all the search ever read of the obstacles, from its least corner to its most: one that has
    /// nothing in here changes no step of it. None where it is a proof, which more obstacles only leave standing.
    pub looked: Option<[V3; 2]>,
}

impl From<Trouble> for Refusal {
    fn from(trouble: Trouble) -> Self {
        Self { trouble, against: None, lay: Vec::new(), looked: None }
    }
}

/// What a tie has beside it that settles with it, by its place in the list.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum Beside {
    Wire(usize),
    Tie(usize),
}

/// One independently settled stretch between clamps. Keep the material
/// points as well as the arcs: re-threading from the pins can pick another rest.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Clamped {
    pub ends: [Port; 2],
    pub kind: Kind,
    pub length: f64,
    points: Vec<V3>,
    arcs: Vec<f64>,
    hard: f64,
    squeeze: Option<f64>,
}

impl Clamped {
    pub(super) fn arc_count(&self) -> usize {
        self.arcs.len() / 2
    }
    pub(super) fn rest(&self) -> Rest {
        let contact = Contact { hard: self.hard, squeeze: self.squeeze.map(|x| (0, x)).into_iter().collect(), ..Contact::default() };
        Rest { contact, points: vec![self.points.clone()], arcs: vec![self.arcs.clone()], carry_fit: vec![0], touched: false, copies: false }
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Settled {
    pub clamped: Option<Clamped>,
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
    /// How much longer each segment is held than it is, as a share: what the push along a wire that bows squeezes out of it.
    squeeze: f64,
    /// How far aside what it has to spare bows it, once it is held so.
    bow: f64,
}

impl Strand {
    /// The softest it bends between its ends, a point's share, N/mm.
    fn soft(&self) -> f64 {
        self.kind.ei / self.h.powi(3) * (4.73 / (self.q - self.p).max(1) as f64).powi(4)
    }

    /// A step shorter than this is none: it rests. Of one that bows by a hair of slack that is a share of its bow.
    fn still(&self) -> f64 {
        (REST * self.kind.radius).min(0.05 * self.bow)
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
        // A taut wire has no free segments, including when another
        // wire in the same solve is being tested for a fall.
        if self.p == self.q {
            return Vec::new();
        }
        let k: Vec<f64> = (self.p..=self.q).map(|i| self.bent(i, x).1).collect();
        k.windows(2).map(|k| self.fed * (1. + self.squeeze) * (1. - (0.5 * (k[0] + k[1]) * self.h).powi(2) / 24.)).collect()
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
    // The padded grid in partition order. A lookup into the margin
    // must go through the same boxes as one in the initial runs.
    order: Box<[[i32; 3]]>,
    index: HashMap<[i32; 3], u32>,
    // None until a run asks for the cell. Some(empty) means proven clear.
    near: Vec<Option<Vec<u32>>>,
    /// Last path of each wire proven clear of the parts on this grid.
    cleared: Vec<Vec<Piece>>,
}

/// Cells kept beyond the runs of wire they are gathered for, so that they last while those move.
const ABOUT: i32 = 2;

fn cell_extent(cells: &[[i32; 3]]) -> [(i32, i32); 3] {
    std::array::from_fn(|i| cells.iter().fold((i32::MAX, i32::MIN), |(l, h), c| (l.min(c[i]), h.max(c[i]))))
}

impl Cells {
    /// The region tested for material in these cells, including the reach past their faces.
    fn region(side: f64, reach: f64, span: [(i32, i32); 3]) -> [I; 3] {
        span.map(|(l, h)| I::new(side * l as f64 - reach, side * (h + 1) as f64 + reach))
    }

    fn new(router: &Router, runs: &[[I; 3]], reach: f64) -> Option<Self> {
        let side = 2. * reach;
        let spans: Vec<[(i32, i32); 3]> = runs.iter().map(|b| Self::span(side, *b)).collect::<Option<_>>()?;
        let wide = |(l, h): (i32, i32)| (h - l + 1 + 2 * ABOUT) as f64;
        if spans.iter().map(|s| s.iter().map(|s| wide(*s)).product::<f64>()).sum::<f64>() > CELLS {
            return None;
        }
        let mut cells = Vec::new();
        for span in spans {
            cells.extend(Self::keys(span.map(|(l, h)| (l - ABOUT, h + ABOUT))));
        }
        cells.sort_unstable();
        cells.dedup();
        // Partition once for all obstacles, including the unused margin.
        fn split(cells: &mut [[i32; 3]]) {
            if cells.len() > 1 {
                let ends = cell_extent(cells);
                let k = (0..3).max_by_key(|&i| ends[i].1 - ends[i].0).unwrap();
                let half = cells.len() / 2;
                cells.select_nth_unstable_by_key(half, |c| c[k]);
                let (a, b) = cells.split_at_mut(half);
                split(a);
                split(b);
            }
        }
        if !router.fields.is_empty() {
            split(&mut cells);
        }
        let index = cells.iter().enumerate().map(|(i, &c)| (c, i as u32)).collect();
        let near = vec![None; cells.len()];
        Some(Self { side, reach, order: cells.into_boxed_slice(), index, near, cleared: Vec::new() })
    }

    /// Test only the new cells on each pass. A box that leaves the grid
    /// gets no answer, so stop at its first missing cell.
    fn cover<'a>(&mut self, router: &Router, runs: impl IntoIterator<Item = &'a [I; 3]>) {
        let mut active = Vec::new();
        for b in runs {
            let Some(span) = Self::span(self.side, *b) else { continue };
            for &i in Self::keys(span).map_while(|c| self.index.get(&c)) {
                let i = i as usize;
                if self.near[i].is_none() {
                    self.near[i] = Some(Vec::new());
                    active.push(i);
                }
            }
        }
        if active.is_empty() || router.fields.is_empty() {
            return;
        }
        active.sort_unstable();
        // Split the requests along the original partition. Even an
        // obstacle's plain interval on a parent can decide a lookup.
        let cells = &self.order;
        let whole = cell_extent(cells);
        let hits: Vec<Vec<usize>> = (router.fields.par_iter())
            .map(|f| {
                let (mut out, mut slots) = (Vec::new(), Vec::new());
                let mut open = vec![(0, cells.len(), active.as_slice())];
                while let Some((from, to, wanted)) = open.pop() {
                    if wanted.is_empty() {
                        continue;
                    }
                    let here = &cells[from..to];
                    let ends = if here.len() == cells.len() { whole } else { cell_extent(here) };
                    let at = Self::region(self.side, self.reach, ends);
                    if eval::eval_interval_plain_in(f, &router.ctx, at, None, &mut slots).lo > 0. {
                        continue;
                    }
                    if here.len() == 1 {
                        out.push(from);
                        continue;
                    }
                    let mid = (from + to) / 2;
                    let (a, b) = wanted.split_at(wanted.partition_point(|&i| i < mid));
                    open.extend([(from, mid, a), (mid, to, b)]);
                }
                out
            })
            .collect();
        for (k, cells) in hits.into_iter().enumerate() {
            for c in cells {
                self.near[c].as_mut().unwrap().push(k as u32);
            }
        }
    }

    /// The cells a box lies in, where they can be counted.
    fn span(side: f64, b: [I; 3]) -> Option<[(i32, i32); 3]> {
        let ends = b.map(|b| ((b.lo / side).floor(), (b.hi / side).floor()));
        ends.iter().all(|(l, h)| l.abs() < 1e9 && h.abs() < 1e9).then(|| ends.map(|(l, h)| (l as i32, h as i32)))
    }

    fn keys([x, y, z]: [(i32, i32); 3]) -> impl Iterator<Item = [i32; 3]> {
        (z.0..=z.1).flat_map(move |z| (y.0..=y.1).flat_map(move |y| (x.0..=x.1).map(move |x| [x, y, z])))
    }

    /// The obstacles near a box, in order; none said where it leaves the cells.
    fn about(&self, b: [I; 3], looked: &mut [I; 3]) -> Option<Vec<u32>> {
        let span = Self::span(self.side, b)?;
        let mut out = Vec::new();
        for c in Self::keys(span) {
            out.extend_from_slice(self.near[*self.index.get(&c)? as usize].as_ref()?);
        }
        // A refusal only needs another try if a missing obstacle could have entered a lookup.
        *looked = over(*looked, Self::region(self.side, self.reach, span), 0.);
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
    /// Layers omitted on each side, and how far in the distances are complete.
    trim: usize,
    margin: i64,
    /// How far each node is from material and of which obstacle: the square of the steps, over 16 bits of it.
    clear: Vec<u32>,
    /// Nodes a wire laid before passes.
    used: Vec<bool>,
}

/// The lattice's nodes at most, how far from material they look, in the thickest wire's radius, and how much
/// longer a way is worth taking to not go through a step of it.
const NODES: f64 = 2e7;
const WIDE: f64 = 3.;
const THROUGH: f64 = 2000.;
/// A wire is laid with this much room about it, in its radius, where there is.
const SNUGLY: f64 = 1.4;

/// Only a lookup beyond the window can be retried. A stop ends the search even if asked just once.
#[derive(Debug)]
enum Miss {
    Outside,
    Stopped,
}

impl Space {
    /// None if it was stopped.
    fn new(router: &Router, wires: &[&Loose], room: [I; 3], stop: StopAsked, narrow: bool) -> Option<Self> {
        let (lo, hi) = (room.map(|r| r.lo), room.map(|r| r.hi));
        let size = sub(hi, lo);
        let (thin, thick) = wires.iter().map(|w| w.kind.radius).fold((f64::INFINITY, 0f64), |(a, b), r| (a.min(r), b.max(r)));
        let least = 0.6 * thin;
        let more = libm::cbrt(size[0] * size[1] * size[2] / NODES) / least;
        let step = least * libm::exp2((8. * libm::log2(more.max(1.))).ceil() / 8.);
        // The nodes stand still in space, so that a wire's end moved a little finds the same way.
        let lo = lo.map(|l| (l / step).floor() * step);
        let full: [usize; 3] = std::array::from_fn(|a| ((hi[a] - lo[a]) / step) as usize + 1);
        let wide = ((WIDE * thick / step).round() as i64).clamp(5, 181);
        // A single wire usually looks no farther than the turns out of its leads. Keep that much of the original lattice,
        // with a margin for the distance passes. Split and sample whole blocks exactly as on the full lattice.
        let trim = if narrow { (((ABOUT_BENDS - OUT) * wires[0].kind.bend / step) as usize).saturating_sub(wide as usize) } else { 0 };
        let trim = trim.min((full.into_iter().min().unwrap() - 1) / 2);
        let n = full.map(|s| s - 2 * trim);
        // Obstacle by obstacle, halving the lattice until a block has none or is small.
        let blocks: Vec<Vec<usize>> = (router.fields.par_iter())
            .map(|f| {
                let (mut out, mut slots) = (Vec::new(), Vec::new());
                let mut open = vec![([0; 3], full)];
                while let Some((a, b)) = open.pop() {
                    if stop() {
                        return None;
                    }
                    if (0..3).any(|i| b[i] <= trim || a[i] >= full[i] - trim) {
                        continue;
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
                        out.extend(nodes.into_iter().zip(read).filter_map(|(p, v)| {
                            if !(v < 0.) || (0..3).any(|i| p[i] < trim || p[i] >= full[i] - trim) {
                                return None;
                            }
                            let [x, y, z] = p.map(|i| i - trim);
                            Some(x + n[0] * (y + n[1] * z))
                        }));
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
        let far = ((wide * wide) as u32) << 16 | NONE;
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
                for d in -wide..=wide {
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
        let margin = if trim == 0 { 0 } else { trim as i64 + wide };
        Some(Self { lo, step, n: full, trim, margin, clear, used: vec![false; all] })
    }

    fn node(&self, p: V3) -> [i64; 3] {
        std::array::from_fn(|i| (((p[i] - self.lo[i]) / self.step).round() as i64).clamp(0, self.n[i] as i64 - 1))
    }

    /// A distance reads up to `wide` nodes in each direction, including ties.
    fn index(&self, p: [i64; 3]) -> Result<usize, Miss> {
        if self.trim > 0 && (0..3).any(|i| p[i] < self.margin || p[i] >= self.n[i] as i64 - self.margin) {
            return Err(Miss::Outside);
        }
        let [x, y, z] = p.map(|i| i as usize - self.trim);
        Ok(x + (self.n[0] - 2 * self.trim) * (y + (self.n[1] - 2 * self.trim) * z))
    }

    /// How much room there is about a point for wire w, in its radius: none counts by what it comes out of there.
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
    fn blocks(&self, w: &Loose, a: V3, b: V3, room: f64) -> Result<bool, Miss> {
        let far = norm(sub(b, a));
        let m = (far / self.step).ceil().max(1.) as usize;
        for k in 0..=m {
            let p = add(a, scale(sub(b, a), k as f64 / m as f64));
            if self.room_at(w, self.index(self.node(p))?, || p) < room {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The shortest way from a to b clear for a wire this thick, keeping off
    /// walls where it can and beside, not in, the wires before it.
    fn way(&self, w: &Loose, a: V3, b: V3, stop: StopAsked) -> Result<Vec<V3>, Miss> {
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
                return Err(Miss::Stopped);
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
                let mid = std::array::from_fn(|i| (p[i] + q[i]) / 2);
                let node = self.index(q)?;
                let room = self.room_at(w, node, || place(q)).min(self.room_at(w, self.index(mid)?, || place(mid)));
                // A crack no wider than the wire is no way to lay it, though it would go.
                let price = if room < 1. {
                    THROUGH
                } else if room < SNUGLY {
                    0.01 * THROUGH
                } else {
                    1. + 8. * (2. - room).max(0.).powi(2)
                } + if self.used[node] { 1. } else { 0. };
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
        Ok(way)
    }

    /// A way pulled tight: each stretch as far on as is in plain sight.
    fn taut(&self, w: &Loose, way: Vec<V3>) -> Result<Vec<V3>, Miss> {
        let mut line = vec![way[0]];
        let mut i = 0;
        while i + 1 < way.len() {
            let from = way[i];
            i += 1;
            while i + 1 < way.len() && !self.blocks(w, from, way[i + 1], SNUGLY)? {
                i += 1;
            }
            line.push(way[i]);
        }
        Ok(line)
    }

    /// Note where a wire is laid, for those after it.
    fn use_up(&mut self, line: &[V3], r: f64) {
        let m = (r / self.step).ceil() as i64;
        for p in line.windows(2).flat_map(|s| dotted(&[Piece { a: s[0], b: s[1], arc: None }], r)) {
            let c = self.node(p);
            for d in 0..(2 * m + 1).pow(3) {
                let q = [c[0] + d % (2 * m + 1) - m, c[1] + d / (2 * m + 1) % (2 * m + 1) - m, c[2] + d / (2 * m + 1).pow(2) - m];
                if (0..3).all(|i| (0..self.n[i] as i64).contains(&q[i])) {
                    let i = self.index(q).expect("several wires have the full lattice");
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

// No change of path can separate overlapping fixed ends.
fn ends_apart(a: &Loose, b: &Loose, gap: f64) -> bool {
    let reach = a.kind.radius + b.kind.radius + gap;
    [a.a, a.b].iter().all(|p| [b.a, b.b].iter().all(|q| norm(sub(p.point, q.point)) >= reach))
}

/// Where two chords cross, and a normal they can separate along. Easing
/// the nearest points towards the middles leaves them apart in the plane
/// of the crossing. Pushing along that difference cannot uncross them.
fn crossing(a: V3, b: V3, c: V3, d: V3) -> Option<(f64, f64, V3)> {
    let (u, v, w) = (sub(b, a), sub(d, c), sub(c, a));
    let n = cross(u, v);
    let (l, s, t) = (dot(n, n), dot(cross(w, v), n), dot(cross(w, u), n));
    (s > 0. && s < l && t > 0. && t < l && dot(w, n).abs() <= 1e-9 * l.sqrt()).then(|| (s / l, t / l, unit(n)))
}

/// Two directions square to one, and to each other.
pub(super) fn across(d: V3) -> [V3; 2] {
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

fn first_arcs(free: f64, bend: f64) -> usize {
    ((free / (1.3 * bend)).ceil() as usize).clamp(12, ARCS)
}

fn finer(n: usize) -> usize {
    (n * 8 / 5).min(ARCS)
}

enum Fit<'a> {
    Still,
    Live,
    Drag,
    // A path needs the same number of joints throughout the motion.
    Path(usize, Option<&'a [f64]>),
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
    contact: Contact,
    /// How much of their thickness the wires have yet.
    grown: f64,
    x: Vec<V3>,
    held: Vec<bool>,
    strands: Vec<Strand>,
    cells: Cells,
    closes: Vec<Close>,
    pairs: Vec<(u32, u32)>,
    /// Points of the parts that a wire's proof came on at this pose.
    pins: Vec<(usize, V3)>,
    /// What each segment is pulled with, by the last step, N: under 0, pushed.
    pushed: Vec<f64>,
    /// Wires friction does not hold: those that came too near something, till they are clear.
    slip: Vec<bool>,
    /// Where the points were when neighbours were gathered.
    gathered: Vec<V3>,
    stop: StopAsked<'a>,
    /// Times it is settled, proven and settled again.
    rounds: usize,
    /// Where obstacles were read.
    looked: [I; 3],
}

/// No box at all, and one made to hold another, this much wider.
const NOWHERE: [I; 3] = [I { lo: f64::INFINITY, hi: f64::NEG_INFINITY }; 3];
fn over(all: [I; 3], b: [I; 3], by: f64) -> [I; 3] {
    std::array::from_fn(|i| I { lo: all[i].lo.min(b[i].lo - by), hi: all[i].hi.max(b[i].hi + by) })
}

/// Whether to stop, asked as it goes.
pub(super) type StopAsked<'a> = &'a (dyn Fn() -> bool + Sync);

impl<'a> Loom<'a> {
    fn new(router: &'a Router, wires: &'a [Loose], ties: &'a [Tie], down: V3, gap: f64, stop: StopAsked<'a>) -> Result<Self, Trouble> {
        Self::start(router, wires, ties, down, gap, stop, None)
    }

    fn start(router: &'a Router, wires: &'a [Loose], ties: &'a [Tie], down: V3, gap: f64, stop: StopAsked<'a>, last: Option<&[Vec<V3>]>) -> Result<Self, Trouble> {
        // Only the first pose is threaded and fed in. After that we have the
        // same material points, at full thickness and their full spacing.
        let layout = if last.is_some_and(|runs| runs.iter().all(|p| !p.is_empty())) { vec![vec![]; wires.len()] } else { lay_out(router, wires, down, stop)? };
        Self::threaded(router, wires, ties, down, gap, stop, last, &layout, false)
    }

    fn threaded(
        router: &'a Router,
        wires: &'a [Loose],
        ties: &'a [Tie],
        down: V3,
        gap: f64,
        stop: StopAsked<'a>,
        last: Option<&[Vec<V3>]>,
        layout: &[Vec<V3>],
        moves: bool,
    ) -> Result<Self, Trouble> {
        let mut lengths = Vec::new();
        let (mut x, mut held, mut strands) = (Vec::new(), Vec::new(), Vec::new());
        for (i, (w, line)) in wires.iter().zip(layout).enumerate() {
            let [start, end] = w.ends();
            let line: Vec<Piece> = line.windows(2).map(|s| Piece { a: s[0], b: s[1], arc: None }).filter(|p| p.length() > 1e-12).collect();
            let total = super::slack::path_length(&line);
            let length = w.cut(total);
            lengths.push(length);
            let free = length - w.a.lead - w.b.lead;
            let far = norm(sub(end, start));
            // As long as it is far, it is straight if its leads are: nothing of it moves.
            let straight = (free - far).abs() <= HAIR && norm(sub(w.a.point, w.b.point)) >= length - HAIR;
            // (One that moves keeps its points, which go as its ends do.)
            let taut = straight && !moves;
            if let Some(p) = [w.a, w.b].iter().zip([1., -1.]).find(|(p, way)| straight && dot(p.exit, unit(sub(w.b.point, w.a.point))) * way < 1. - 1e-6).map(|p| p.0.point) {
                return Err(Trouble::Bend(i, p, 0.));
            }
            if !(straight || free > far) {
                return Err(Trouble::Short(i, length - free + far, length));
            }
            w.drawable(i, length)?;
            if !straight && free < LEAST * w.kind.bend {
                return Err(Trouble::Stub(i, free));
            }
            // It is in the open somewhere.
            for &(k, _) in &w.enters {
                let [first, last] = w.socket(k);
                // (A short one that is straight may touch what it ends on all its way, but no part of it is in that. Asked on its
                // skin and middle, for a field may read less than the way there.)
                let short = first.max(last) <= w.a.lead.max(w.b.lead) + 2.5 * w.kind.radius + gap + 1e-9;
                let out = || {
                    let [u, v] = across(unit(sub(w.b.point, w.a.point)));
                    let ring = (0..32).map(|i| libm::sincos(f64::from(i) * TAU / 32.)).map(|(s, c)| scale(add(scale(u, c), scale(v, s)), w.kind.radius));
                    let round: Vec<V3> = ring.chain([[0.; 3]]).collect();
                    let whole = [Piece { a: w.a.point, b: w.b.point, arc: None }];
                    let clear = |p: V3| eval_point(&router.fields[k], &router.ctx, p) > -1e-6;
                    dotted(&whole, 0.1 * w.kind.radius).iter().all(|&p| round.iter().all(|&q| clear(add(p, q))))
                };
                if first + last >= length && !(straight && short && out()) || !straight && (first - w.a.lead).max(0.) + (last - w.b.lead).max(0.) >= free {
                    return Err(Trouble::Buried(i, k));
                }
            }
            if x.len() as f64 + length * FINE / w.kind.bend > POINTS {
                return Err(Trouble::Many);
            }
            let from = x.len();
            let last = last.map(|runs| &runs[i]).filter(|run| !run.is_empty());
            // (One pushed along a line, by little, bows in waves, and in a bore in short ones.)
            let waves = if in_line(w.a, w.b) && bowed_by(free, far) < w.kind.bend { 2. } else { 1. };
            let n = last.map_or((waves * (free / (w.kind.bend / FINE)).ceil().max(12.)) as usize, |run| run.len() - 1);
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
                let laid: Vec<V3> = if let Some(last) = last {
                    // Blend the clamps' displacement down the old rest.
                    // A translation then needs no further adjustment.
                    let mut points = last.clone();
                    let a = sub(start, points[0]);
                    let b = sub(end, points[n]);
                    for (k, p) in points.iter_mut().enumerate() {
                        let t = k as f64 / n as f64;
                        *p = add(*p, add(scale(a, 1. - t), scale(b, t)));
                    }
                    (points[0], points[n]) = (start, end);
                    points
                } else {
                    fed = total / n as f64;
                    (0..=n).map(|k| super::elastic::station(&line, total * k as f64 / n as f64)).collect()
                };
                points.extend(laid.into_iter().enumerate().map(|(k, v)| (v, w.a.lead + k as f64 * h)));
                points.extend(lay(w.b.point, w.b.exit, w.b.lead, length, true));
            }
            let q = if taut { p } else { p + n };
            held.extend((from..from + points.len()).map(|j| taut || j <= p || j >= q));
            let to = from + points.len();
            strands.push(Strand {
                from,
                to,
                p,
                q,
                kind: w.kind,
                along: points.iter().map(|p| p.1).collect(),
                h,
                fed,
                out: w.a.exit,
                into: scale(w.b.exit, -1.),
                stride: 1.,
                squeeze: 0.,
                bow: f64::INFINITY,
            });
            x.extend(points.into_iter().map(|p| p.0));
        }
        if let Some(t) = ties.iter().position(|t| t.at.is_err_and(|mm| mm > lengths[t.wires[0]])) {
            return Err(Trouble::Beyond(t, lengths[ties[t].wires[0]]));
        }
        let widest = strands.iter().map(|s| s.kind.radius).fold(0., f64::max);
        let near = (1. + SOFT + SKIN) * widest + gap;
        let runs = stretches(&strands, &x).1;
        let looked = runs.iter().fold(NOWHERE, |all, b| over(all, *b, near));
        let cells = Cells::new(router, &runs, near).ok_or(Trouble::Many)?;
        Ok(Self {
            pushed: vec![0.; x.len()],
            router,
            wires,
            lengths,
            ties,
            down,
            gap,
            contact: Contact::default(),
            grown: if last.is_some() { 1. } else { THREAD },
            x,
            held,
            strands,
            cells,
            closes: Vec::new(),
            pairs: Vec::new(),
            pins: Vec::new(),
            slip: vec![false; wires.len()],
            gathered: Vec::new(),
            stop,
            rounds: ROUNDS,
            looked,
        })
    }

    fn grain(&self) -> usize {
        self.strands.len().div_ceil(self.x.len() / GRAIN + 1)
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
        let mut about = |cells: &mut Cells| {
            cells.cover(self.router, &boxes);
            boxes.iter().map(|b| cells.about(*b, &mut self.looked)).collect::<Option<Vec<_>>>()
        };
        let near = match about(&mut self.cells) {
            Some(near) => near,
            None => {
                self.cells = Cells::new(self.router, &boxes, self.cells.reach).ok_or(Trouble::Many)?;
                about(&mut self.cells).ok_or(Trouble::Many)?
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
        let pairs = (self.strands.par_iter().with_min_len(self.grain()).enumerate())
            .map(|(w, s)| {
                let mut out = Vec::new();
                for i in s.from..s.to - 1 {
                    if (self.stop)() {
                        return Err(Trouble::Stopped);
                    }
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
                Ok(out)
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.pairs = pairs.into_iter().flatten().collect();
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
            for (j, planes) in c.planes.iter().enumerate().filter(|(_, planes)| !planes.is_empty()) {
                let (i, t) = (c.seg + j / LOOK, (j % LOOK) as f64 / LOOK as f64);
                let at = s.along[i - s.from] * (1. - t) + s.along[i + 1 - s.from] * t;
                let [first, last] = wire.socket(c.field);
                let inside = at < first || at > self.lengths[c.wire] - last;
                for &(n, d) in planes.iter().filter(|_| !(inside || self.held[i] && self.held[i + 1])) {
                    out.push(self.at((i, t)), n, self.grown * ((1. + SOFT) * s.kind.radius + self.gap) + d, s.hard(self.contact.hard) / LOOK as f64, false);
                }
            }
        }
        for &(w, p) in &self.pins {
            let s = &self.strands[w];
            let by = self.passing(w, p);
            let d = sub(self.on(by), p);
            if norm(d) > 1e-6 && norm(d) < 3. * s.kind.radius + self.gap {
                let n = unit(d);
                out.push(self.at(by), n, (1. + SOFT) * s.kind.radius + self.gap + dot(n, p), 5. * s.hard(self.contact.hard), false);
            }
        }
        // The neighbour list lasts several steps. In a crowd most of it
        // is out of reach on this step. The bow off the straight chord
        // in at() scales as t(1-t), so it is largest at the midpoint.
        let mut bounds = Vec::new();
        if self.pairs.len() > self.x.len() {
            bounds.reserve(self.x.len());
            for s in &self.strands {
                for i in s.from..s.to - 1 {
                    let c = mid(self.x[i], self.x[i + 1]);
                    let r = 0.5 * norm(sub(self.x[i + 1], self.x[i])) + norm(sub(self.on((i, 0.5)), c));
                    bounds.push((c, r + (1. + NEAR + SOFT + EXTRA) * s.kind.radius));
                }
                bounds.push(([0.; 3], 0.));
            }
        }
        for &(i, j) in &self.pairs {
            let (i, j) = (i as usize, j as usize);
            if !bounds.is_empty() {
                let ((a, r), (b, t)) = (bounds[i], bounds[j]);
                let d = sub(a, b);
                if dot(d, d) > (r + t + self.gap).powi(2) {
                    continue;
                }
            }
            let (s, t) = nearest(self.x[i], self.x[i + 1], self.x[j], self.x[j + 1]);
            let (v, w) = (self.owner(i), self.owner(j));
            let (a, b) = (&self.strands[v], &self.strands[w]);
            let thin = a.kind.radius.min(b.kind.radius);
            let apart = self.contact.apart.get(&(v, w));
            let reach = self.grown * (a.kind.radius + b.kind.radius + SOFT * thin + self.gap + apart.unwrap_or(&0.));
            let d = sub(self.on((i, s)), self.on((j, t)));
            if norm(d) < reach + 2. * NEAR * thin {
                // Try to uncross a pair whose arcs have collided only
                // while no pin against a solid holds them in place.
                let hit = apart
                    .and_then(|_| crossing(self.x[i], self.x[i + 1], self.x[j], self.x[j + 1]))
                    .filter(|_| !self.pins.iter().any(|&(u, _)| u == v || u == w))
                    .filter(|_| ends_apart(&self.wires[v], &self.wires[w], self.gap));
                let (s, t, n) = hit.unwrap_or_else(|| {
                    let n = if norm(d) > 1e-9 { unit(d) } else { unit(cross(sub(self.x[i + 1], self.x[i]), sub(self.x[j + 1], self.x[j]))) };
                    (s, t, n)
                });
                out.push(self.at((i, s)).into_iter().chain(self.at((j, t)).map(|(k, w)| (k, -w))), n, reach, a.hard(self.contact.hard).min(b.hard(self.contact.hard)), false);
            }
        }
        for (w, wire) in self.wires.iter().enumerate() {
            for (p, d) in wire.held_by() {
                let by = self.passing(w, p);
                for n in across(d) {
                    out.push(self.at(by), n, dot(n, p), 20. * self.strands[w].hard(self.contact.hard), true);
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
                out.push(ends, n, c, 5. * s.hard(self.contact.hard), false);
            }
        }
        out
    }

    fn score(&self, rows: &Rows) -> f64 {
        let rests: Vec<_> = self.strands.iter().map(|s| s.rests(&self.x)).collect();
        self.energy(&self.x, &rests, rows).0
    }

    /// The energy in all, and each wire's own with that of all it presses on.
    fn energy(&self, x: &[V3], rests: &[Vec<f64>], rows: &Rows) -> (f64, Vec<f64>) {
        let mut own: Vec<f64> = (self.strands.par_iter().with_min_len(self.grain()).zip(rests))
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
        let parts: Vec<(Vec<V3>, Band)> = (self.strands.par_iter().with_min_len(self.grain()).zip(rests).zip(exact))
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
                self.support(&mut near, i, ends, r.k * w, Some(r.n));
            }
        }
        (force, bands, near)
    }

    /// Stiffness from contact, along the normal when sliding or in
    /// all three directions when testing a buckle with no slip.
    fn support(&self, bands: &mut [Band], i: usize, ends: &[(u32, f64)], k: f64, normal: Option<V3>) {
        let w = self.owner(i);
        let from = self.strands[w].from;
        for &(j, u) in ends {
            let j = j as usize;
            if !self.held[j] && j <= i && i - j <= 2 && j >= from {
                let mut m = [0.; 9];
                match normal {
                    Some(n) => outer(&mut m, n, n, k * u),
                    None => eye(&mut m, k * u),
                }
                bands[w].add(i - from, j - from, &m);
            }
        }
    }

    /// The step that would balance the forces on the wires that are free to move, the others
    /// standing still: by conjugate gradients, each wire's own stiffness inverted.
    fn descend(&self, force: &[V3], bands: &[Band], near: &[Band], rows: &Rows, free: &[bool]) -> Result<Vec<V3>, Trouble> {
        let on: Vec<(&[(u32, f64)], V3, f64)> = rows.rows.iter().filter(|r| rows.miss(r, &self.x) != 0.).map(|r| (rows.of(r), r.n, r.k)).collect();
        let by_wire = |from: &[V3], to: &mut [V3], f: &(dyn Fn(usize, &[V3], &mut [V3]) + Sync)| {
            let mut parts = Vec::with_capacity(self.strands.len());
            let mut rest = to;
            for (w, s) in self.strands.iter().enumerate() {
                let (a, b) = rest.split_at_mut(s.to - s.from);
                parts.push((w, &from[s.from..s.to], a));
                rest = b;
            }
            if self.x.len() < GRAIN {
                parts.into_iter().for_each(|(w, a, b)| f(w, a, b));
            } else {
                parts.into_par_iter().with_min_len(self.grain()).for_each(|(w, a, b)| f(w, a, b));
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
            // A coupled Newton step can itself take hundreds of
            // iterations. Only a complete step may change the rest.
            if (self.stop)() {
                return Err(Trouble::Stopped);
            }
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
        Ok(d)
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
        self.rubs_at(&self.x, rows, d, alone)
    }
    fn rubs_at(&self, x: &[V3], rows: &Rows, d: &[V3], alone: bool) -> Vec<f64> {
        let mut hold = vec![0f64; self.strands.len()];
        for r in rows.rows.iter().filter(|r| rows.miss(r, x) > 0.) {
            let mut seen = usize::MAX;
            for w in rows.of(r).iter().map(|e| self.owner(e.0 as usize)) {
                if w != seen {
                    let slip = (rows.of(r).iter().filter(|e| !alone || self.owner(e.0 as usize) == w)).fold([0.; 3], |v, &(i, w)| add(v, scale(d[i as usize], w)));
                    let slip = norm(sub(slip, scale(r.n, dot(slip, r.n))));
                    hold[w] += r.k * rows.miss(r, x) * slip;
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
        (self.strands.par_iter().with_min_len(self.grain()).zip(bands).zip(near).zip(open))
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
        let (force, mut bands, contacts) = self.model(&self.x, rests, rows, &vec![true; n]);
        let (e, _) = self.energy(&self.x, rests, rows);
        // Test lifting off, sliding and sticking. Friction can hold back
        // the softest slide while a span between stuck contacts can buckle
        // without sliding at all. The probes only choose directions. Each
        // still has to release more energy than friction would take.
        let loaded = rows.rows.iter().any(|r| rows.miss(r, &self.x) != 0.);
        let stuck = loaded.then(|| {
            let mut stuck = bands.clone();
            for r in rows.rows.iter().filter(|r| rows.miss(r, &self.x) > 0.) {
                let ends = rows.of(r);
                for &(i, w) in ends.iter().filter(|e| !self.held[e.0 as usize]) {
                    self.support(&mut stuck, i as usize, ends, r.k * w, None);
                }
            }
            stuck
        });
        let mut modes = std::iter::once(bands.clone()).chain(loaded.then_some(contacts)).chain(stuck);
        modes.find_map(|mut near| {
            let (gave, _) = self.steady(&mut bands, &mut near, 0., &force, &vec![None; n]);
            (0..n).filter(|&w| gave[w]).find_map(|w| {
                let s = &self.strands[w];
                let mut v = vec![[0.; 3]; self.x.len()];
                v[s.from..s.to].copy_from_slice(&self.weakest(w, &near[w]));
                // (Friction does not keep a wire from the length it has.)
                let rub = if self.slip[w] && s.squeeze > 0. { 0. } else { MU * self.rubs(rows, &v, true)[w] * s.kind.radius };
                // (One that is squeezed may stand in a bore with less room than its radius.)
                let far: &[f64] = if s.squeeze > 0. { &[1., 0.2, 0.04] } else { &[1.] };
                far.iter().flat_map(|far| [*far, -far]).find_map(|way| {
                    let mut to: Vec<V3> = self.x.iter().zip(&v).map(|(x, v)| add(*x, scale(*v, way * s.kind.radius))).collect();
                    (0..8).find_map(|_| {
                        let now = self.pulls(&to, rests);
                        self.mend(&mut to, &near, &now, &self.pushed, |v| v == w);
                        (self.energy(&to, rests, rows).0 + rub < e - 1e-11 * e.abs()).then(|| (w, to.clone()))
                    })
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

    /// A wire can stop partway through a buckle. Test a small sideways
    /// displacement in both directions and let it settle again. Count
    /// only a fall beyond the displacement which pays for all the slip.
    fn settle(&mut self, previous: Option<&Contact>) -> Result<(), Trouble> {
        if let Some(contact) = previous {
            self.contact.clone_from(contact);
            for (&w, &by) in &self.contact.squeeze {
                (self.strands[w].squeeze, self.strands[w].bow) = (by, self.bow(w));
            }
        }
        // Continuing a repaired rest is still a step, not a fresh lay.
        let laid = self.grown < 1. || previous.is_none() && self.contact.hard > HARD;
        let mut buckled = vec![laid; self.strands.len()];
        let start = self.x.clone();
        self.relax(STEPS, &mut buckled, None)?;
        if previous.is_some() {
            for _ in 0..ROUNDS {
                let straight: Vec<bool> = (0..self.strands.len()).map(|w| self.bowed(w) == Some(false)).collect();
                let bowing: Vec<bool> = self.strands.iter().zip(&straight).map(|(s, straight)| !straight && s.squeeze > 0.).collect();
                if !(self.unsqueeze(true, |w| straight[w]) | self.unsqueeze(false, |w| bowing[w])) {
                    break;
                }
                self.relax(STEPS / 3, &mut buckled, None)?;
            }
        }
        for (s, test) in self.strands.iter().zip(&mut buckled) {
            *test &= laid || (s.p..s.q).any(|i| norm(sub(start[i], self.x[i])) > s.kind.radius);
        }
        if !buckled.contains(&true) {
            return Ok(());
        }
        self.release(buckled).map(|_| ())
    }

    fn release(&mut self, mut buckled: Vec<bool>) -> Result<Option<usize>, Trouble> {
        let mut last = None;
        for _ in 0..ROUNDS {
            let before = self.x.clone();
            let rows = self.rows();
            if !rows.rows.iter().any(|r| rows.miss(r, &self.x) > 0.) {
                return Ok(last);
            }
            let e = self.score(&rows);
            let pushed = self.pushed.clone();
            let closes = std::mem::take(&mut self.closes);
            let pairs = std::mem::take(&mut self.pairs);
            let mut fell = false;
            for direction in [1., -1.] {
                let mut kick = vec![[0.; 3]; self.x.len()];
                for (_, s) in self.strands.iter().enumerate().filter(|(w, _)| buckled[*w]) {
                    let axis = unit(sub(self.x[s.q], self.x[s.p]));
                    let side = unit(cross(self.down, axis));
                    for (i, d) in kick.iter_mut().enumerate().take(s.q).skip(s.p + 1) {
                        let u = (i - s.p) as f64 / (s.q - s.p) as f64;
                        *d = scale(side, direction * TRUE * s.kind.radius * libm::sin(std::f64::consts::PI * u).powi(2));
                    }
                }

                let mut work = MU * self.rubs(&rows, &kick, false).iter().sum::<f64>();
                for (x, d) in self.x.iter_mut().zip(kick) {
                    *x = add(*x, d);
                }
                self.pushed.fill(0.);
                self.closes.clear();
                let mut trial = buckled.clone();
                // A fall through a crowd may take several times as long
                // as the first rest. Keep the contact and slip history
                // throughout. An unfinished fall cannot rule out a buckle.
                if let Err(no) = self.relax(4 * STEPS, &mut trial, Some(&mut work)) {
                    // A viewer may carry the interrupted step into its next frame.
                    self.x = before;
                    return Err(no);
                }
                let now = self.score(&self.rows());
                if now + work < e
                    && let Some(w) = self.strands.iter().position(|s| (s.p..s.q).any(|i| norm(sub(self.x[i], before[i])) > 2. * TRUE * s.kind.radius))
                {
                    last = Some(w);
                    buckled = trial;
                    fell = true;
                    break;
                }
                self.x.clone_from(&before);
                self.pushed.clone_from(&pushed);
            }
            if !fell {
                self.closes = closes;
                self.pairs = pairs;
                return Ok(last);
            }
        }
        Err(Trouble::Restless(last.expect("a wire fell each round")))
    }

    /// Feed in what length is left, and step until the forces balance: the
    /// wire farthest from that, if they do not.
    ///
    /// Each step is Newton's, a wire's held to what its planes are good for. They
    /// promise each wire a fall in energy. Where the planes met there take it
    /// back, its contacts swap from face to face: it steps shorter, and longer
    /// again as promises are kept.
    fn relax(&mut self, steps: usize, buckled: &mut [bool], mut work: Option<&mut f64>) -> Result<(), Trouble> {
        // Integrate pressure over the slide. A contact that lifts off
        // cannot keep charging friction for the rest of the fall.
        let rub = |loom: &Self, rows: &Rows, from: &[V3], to: &[V3]| {
            let d: Vec<_> = to.iter().zip(from).map(|(a, b)| sub(*a, *b)).collect();
            MU * loom.rubs_at(from, rows, &d, false).iter().sum::<f64>()
        };
        let mut promised: Option<(Vec<f64>, Vec<f64>)> = None;
        let (mut damp, mut still, mut last) = (DAMP, 0, 0);
        let mut rests = vec![Vec::new(); self.strands.len()];
        // Whether all are close to rest, and stepped by all that softens them.
        let mut close = false;
        let mut sure = false;
        self.gathered.clear();
        self.strands.iter_mut().for_each(|s| s.stride = 1.);
        'steps: for step in 0..steps {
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
            if (self.stop)() {
                return Err(Trouble::Stopped);
            }
            let rows = self.rows();
            if (self.stop)() {
                return Err(Trouble::Stopped);
            }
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
                        // Past the ordinary settling pass, the trial push may still be
                        // bouncing between two contact planes. Let its step shrink below
                        // the usual floor. Balance is still tested on the unclipped step.
                        s.stride = (0.5 * s.stride).max(if step < STEPS { 0.02 } else { 0. });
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
                        free[w] && (cut[w] || moves[w] >= s.still()) && gain > 1e-11 * own[w].abs() && (self.slip[w] || gain > MU * hold[w])
                    };
                    self.strands.iter().enumerate().map(one).collect()
                };
                let mut d = self.descend(&force, &bands, &near, &rows, &free)?;
                if pass == 0 && !feeding {
                    // One that friction holds stands still, and the rest are asked again with it where it is.
                    let narrow = |free: &mut Vec<bool>, d: &mut Vec<V3>| loop {
                        let now = slides(d, free, false);
                        if now == *free || !now.contains(&true) {
                            *free = now;
                            break Ok::<_, Trouble>(());
                        }
                        *free = now;
                        *d = self.descend(&force, &bands, &near, &rows, free)?;
                    };
                    narrow(&mut free, &mut d)?;
                    if !free.contains(&true) {
                        // None do together: then any that would with all the others standing still.
                        let mut one = force.clone();
                        self.strands.iter().zip(&near).for_each(|(s, near)| near.solve(&mut one[s.from..s.to]));
                        let (all, moves) = (vec![true; free.len()], far(&one));
                        free = slides(&one, &all, true);
                        if let Some(most) =
                            (0..free.len()).filter(|&w| free[w]).max_by(|&a, &b| (moves[a] / self.strands[a].kind.radius).total_cmp(&(moves[b] / self.strands[b].kind.radius)))
                        {
                            d = self.descend(&force, &bands, &near, &rows, &free)?;
                            narrow(&mut free, &mut d)?;
                            if !free.contains(&true) {
                                free[most] = true;
                                d = self.descend(&force, &bands, &near, &rows, &free)?;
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
                            let s = &self.strands[w];
                            if let Some(work) = &mut work {
                                **work += rub(self, &rows, &self.x, &to);
                            }
                            buckled[w] |= (s.p..s.q).any(|i| norm(sub(to[i], self.x[i])) >= TRUE * s.kind.radius);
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
                } else if (0..moves.len()).all(|w| moves[w] < 0.2 * self.strands[w].still()) {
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
                if let Some(work) = &mut work {
                    **work += rub(self, &rows, &start, &self.x);
                }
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
    fn arcs(&self, w: usize, fit: Fit<'_>) -> Result<(Vec<Piece>, Option<(V3, f64)>, Vec<f64>), Trouble> {
        let (wire, s) = (&self.wires[w], &self.strands[w]);
        if s.p == s.q {
            return Ok((vec![Piece { a: wire.a.point, b: wire.b.point, arc: None }], None, vec![]));
        }
        let span = Span::new(wire.a, wire.b, 0., (wire.a.lead, wire.b.lead), self.lengths[w], 0.);
        let (k, off) = self.fit(w, &span, fit)?;
        Ok((span.pieces(&k), off, k))
    }

    // Restore the ends, keeping the arcs only if they track this rest.
    // With one arc per material segment we can also correct the chord towards
    // the settled segment. Each shared tangent takes the average of the
    // two turns requested by its neighbours, adding that turn to one
    // arc and subtracting it from the next. Restore the end constraints
    // after each pass. The ordinary fit takes over if this stalls.
    fn restore_fit(&self, w: usize, span: &Span, mut k: Vec<f64>, places: &[Place], corrections: usize) -> Option<Vec<f64>> {
        let s = &self.strands[w];
        let n = s.q - s.p;
        let mut last = f64::INFINITY;
        for pass in 0..=corrections {
            k = super::slack::restore(span.rod, k, &span.goal)?;
            let walk = span.rod.walk(&k);
            let off = walk.points.iter().zip(places).try_fold(0f64, |max, (p, q)| {
                let d = norm(sub(*p, q.at)) * span.length;
                d.is_finite().then_some(max.max(d))
            })?;
            if off < TRUE * s.kind.radius && k.as_chunks::<2>().0.iter().all(|c| libm::hypot(c[0], c[1]) <= span.limit(s.kind.bend)) {
                return Some(k);
            }
            if pass == corrections || off >= last {
                break;
            }
            last = off;
            let error = |i: usize| {
                let chord = unit(sub(walk.points[(i + 1) * SUB], walk.points[i * SUB]));
                let target = unit(sub(self.x[s.p + i + 1], self.x[s.p + i]));
                cross(chord, target)
            };
            let mut before = error(0);
            for i in 1..n {
                let after = error(i);
                let turn = scale(add(before, after), 0.5 * n as f64);
                let [_, x, y] = walk.frames[i * SUB];
                for (j, d) in [(2 * i, dot(turn, y)), (2 * i + 1, -dot(turn, x))] {
                    k[j - 2] += d;
                    k[j] -= d;
                }
                before = after;
            }
        }
        None
    }

    /// Its arcs, and where they lie farthest off the rest and by how much, where that is more than `TRUE`.
    fn fit(&self, w: usize, span: &Span, fit: Fit<'_>) -> Result<(Vec<f64>, Option<(V3, f64)>), Trouble> {
        let (wire, s) = (&self.wires[w], &self.strands[w]);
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
        let initial = match fit {
            Fit::Path(n, _) => n,
            _ => first_arcs(span.length, wire.kind.bend),
        };
        // One arc per material segment usually needs only the five end
        // constraints restored. Fall back to the full fit if it strays.
        let mut quick = matches!(fit, Fit::Live | Fit::Drag) && s.q - s.p <= ARCS;
        let mut n = if quick { s.q - s.p } else { initial };
        let finest = FINER * initial;
        let (mut last, mut stalled) = (f64::INFINITY, 0);
        loop {
            if matches!(fit, Fit::Drag) && (!quick || (self.stop)()) {
                return Err(Trouble::Stopped);
            }
            let next = finer(n);
            let done = matches!(fit, Fit::Path(..)) || n == ARCS || next > finest;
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
            if quick {
                if let Some(k) = self.restore_fit(w, span, k, &places, 8) {
                    return Ok((k, None));
                }
                quick = false;
                n = initial;
                continue;
            }
            if let Fit::Path(_, Some(previous)) = fit
                && let Some(near) = self.restore_fit(w, span, previous.to_vec(), &places, 0)
            {
                return Ok((near, None));
            }
            if let Some(k) = reach(span.rod, k, &span.goal) {
                let k = router.settle(span, &k, 0, [0.; 3], wire.kind.radius, Some(&places), None);
                let walked = span.rod.walk(&k);
                let missed = walked.points.iter().zip(&places).map(|(p, q)| norm(sub(*p, q.at)) * span.length).enumerate();
                let (at, off) = missed.fold((0, 0.), |most, one| if one.1 > most.1 { one } else { most });
                // Where more arcs come no nearer, twice, its shape bends as no wire of its make can. Once says little:
                // from 12 to 19 a plain sag can gain a sixth, and be nearly there. Going on to the finest makes such a
                // refusal 45 s of work instead of one.
                stalled += (off > 0.8 * last) as usize;
                if off < TRUE * wire.kind.radius || done || stalled == 2 {
                    return Ok((k, (off >= TRUE * wire.kind.radius).then(|| (self.point(w, at as f64 / samples as f64), off))));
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
    fn faults(&mut self, paths: &[Vec<Piece>], quick: bool) -> (Vec<Trouble>, Vec<(usize, V3)>) {
        // While the others settle, a wire can keep its exact arcs.
        // Its checks against the parts (and where they looked) still
        // hold on the same grid. Always check the other wires again.
        let reuse = !quick && paths.len() > 1 && !self.router.fields.is_empty();
        if reuse {
            self.cells.cleared.resize_with(paths.len(), Vec::new);
        }
        let bounds: Vec<Vec<[I; 3]>> = paths.iter().map(|p| p.iter().map(|q| q.bounds(0.)).collect()).collect();
        self.cells.cover(self.router, bounds.iter().flatten());
        let mut looked = vec![NOWHERE; paths.len()];
        let found: Vec<(Vec<Trouble>, Vec<(usize, V3)>)> = looked
            .par_iter_mut()
            .enumerate()
            .map(|(w, seen)| {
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
                    if quick && (self.stop)() {
                        return (vec![Trouble::Stopped], pins);
                    }
                    // Touching is clear, to a nanometre.
                    let gap = radius + self.wires[v].kind.radius + self.gap - 1e-6;
                    let near = |b: &[I; 3], c: &[I; 3]| (0..3).all(|i| b[i].lo - c[i].hi <= gap && c[i].lo - b[i].hi <= gap);
                    let meet = path.iter().zip(&bounds[w]).find(|(p, b)| paths[v].iter().zip(&bounds[v]).any(|(q, c)| near(b, c) && !apart(**p, *q, gap, 0., 30)));
                    out.extend(meet.map(|(p, _)| Trouble::Wires(w, v, p.a)));
                }
                if reuse && same_path(path, &self.cells.cleared[w]) {
                    return (out, pins);
                }
                let reach = radius + self.gap;
                let (mut slots, mut choices, mut at) = (Vec::new(), Vec::new(), 0.);
                for (p, &b) in path.iter().zip(&bounds[w]) {
                    // Enough to go on with: it is not at its place yet.
                    if pins.len() >= 12 {
                        break;
                    }
                    if quick && (self.stop)() {
                        return (vec![Trouble::Stopped], pins);
                    }
                    let near = self.cells.about(b, seen).unwrap_or_else(|| (0..self.router.fields.len() as u32).collect());
                    let padded = p.bounds(reach);
                    for k in near.into_iter().map(|k| k as usize) {
                        let field = &*self.router.fields[k];
                        choices.clear();
                        choices.resize(field.len(), tape::BOTH);
                        if eval::eval_interval_plain_in(field, &router.ctx, padded, Some(choices.as_mut_slice()), &mut slots).lo > 0. {
                            continue;
                        }
                        // During a drag, a box we cannot separate at once
                        // keeps the drawing provisional until release.
                        if quick {
                            return (vec![Trouble::Stopped], pins);
                        }
                        let [first, last] = wire.socket(k);
                        if let Some(q) = inside(*p, first - at, self.lengths[w] - last - at) {
                            let field = field.simplify(&choices);
                            // Looked at first, which finds most of what is wrong; proven where that finds nothing.
                            let spots = dotted(&[q], 0.5 * radius);
                            let seen = surfaces(&field, &router.ctx, &spots, 1.2 * reach, radius).0;
                            let least = spots.iter().zip(seen).filter_map(|(p, s)| s.map(|(n, d)| (dot(n, *p) - d, *p, n))).min_by(|a, b| a.0.total_cmp(&b.0));
                            let close = least.filter(|l| l.0 < reach - 1e-3 * radius).map(|(d, p, n)| (sub(p, scale(n, d)), true));
                            let blocked = close.or_else(|| {
                                let by = barred(&router, &field, q, reach)?;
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
        for (w, ((t, p), seen)) in found.into_iter().zip(looked).enumerate() {
            if reuse && p.is_empty() {
                self.cells.cleared[w].clone_from(&paths[w]);
            }
            self.looked = over(self.looked, seen, 0.);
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

    // Two wires of one socket stuck on each other, or one bent round
    // a contact in its first bend out of that socket.
    fn pinched(&self, trouble: Trouble) -> bool {
        let (i, other) = match trouble {
            Trouble::Wires(i, j, _) => (i, Some(j)),
            Trouble::Shape(i, p) => {
                let w = &self.wires[i];
                if !w.ends().iter().any(|q| norm(sub(p, *q)) <= w.kind.bend) || !self.pins.iter().any(|&(j, q)| i == j && norm(sub(p, q)) <= w.kind.bend) {
                    return false;
                }
                (i, None)
            }
            _ => return false,
        };
        let w = &self.wires[i];
        self.wires.iter().enumerate().any(|(j, v)| i != j && other.is_none_or(|k| k == j) && w.enters.iter().any(|&(k, _)| v.socket(k) != [0.; 2]) && ends_apart(w, v, self.gap))
    }

    /// This trouble, with what is seen of it in how the wires lie.
    fn refusal(&self, trouble: Trouble) -> Refusal {
        let (w, at) = match trouble {
            Trouble::Bend(w, p, _) | Trouble::Shape(w, p) => (Some(w), Some(p)),
            Trouble::Short(w, ..) | Trouble::Wedged(w, _) | Trouble::Restless(w) => (Some(w), None),
            _ => (None, None),
        };
        let against = w.and_then(|w| {
            let (wire, s) = (&self.wires[w], &self.strands[w]);
            let reach = wire.kind.radius + self.gap;
            let far = |p: V3| at.map_or(0., |at| norm(sub(p, at)));
            // What it touches, on its free run: past what it comes out of, and within a turn of where it is wrong.
            let mut best: Option<(f64, Result<usize, usize>, V3)> = None;
            for (k, field) in self.router.fields.iter().enumerate() {
                let [first, last] = wire.socket(k);
                let on: Vec<V3> = (s.p..=s.q)
                    .filter(|&i| s.along[i - s.from] > first && s.along[i - s.from] < self.lengths[w] - last)
                    .map(|i| self.x[i])
                    .filter(|p| far(*p) < 3. * wire.kind.bend)
                    .collect();
                if on.is_empty() || eval::eval_interval_plain_in(field, &self.router.ctx, bounds(&on).map(|b| I::new(b.lo - reach, b.hi + reach)), None, &mut Vec::new()).lo > 0. {
                    continue;
                }
                for (p, face) in on.iter().zip(surfaces(field, &self.router.ctx, &on, (1. + SOFT) * reach, wire.kind.radius).0) {
                    let Some((n, c)) = face else { continue };
                    let d = dot(n, *p) - c;
                    if d < (1. + SOFT) * reach && best.is_none_or(|b| far(*p) < b.0) {
                        best = Some((far(*p), Ok(k), sub(*p, scale(n, d))));
                    }
                }
            }
            let own = &self.x[s.p..=s.q];
            for (v, other) in self.strands.iter().enumerate().filter(|(v, _)| *v != w) {
                let touch = reach + other.kind.radius + SOFT * wire.kind.radius;
                for p in own.iter().filter(|p| far(**p) < 3. * wire.kind.bend && best.is_none_or(|b| far(**p) < b.0)).copied().collect::<Vec<_>>() {
                    let nearest = self.x[other.from..other.to].windows(2).map(|q| nearest(p, p, q[0], q[1]).1).map(|t| t.clamp(0., 1.));
                    let on = self.x[other.from..other.to].windows(2).zip(nearest).map(|(q, t)| add(q[0], scale(sub(q[1], q[0]), t)));
                    if let Some(q) = on.min_by(|a, b| norm(sub(*a, p)).total_cmp(&norm(sub(*b, p)))).filter(|q| norm(sub(*q, p)) < touch) {
                        best = best.filter(|b| b.0 <= far(p)).or(Some((far(p), Err(v), q)));
                    }
                }
            }
            best.map(|(_, k, p)| (k, p))
        });
        let lay = self.strands.iter().map(|s| self.x[s.from..s.to].to_vec()).collect();
        Refusal { trouble, against, lay, looked: None }
    }

    /// How far aside it is bowed by all it has to spare.
    fn bow(&self, w: usize) -> f64 {
        let s = &self.strands[w];
        let free = s.h * (s.q - s.p) as f64;
        bowed_by(free, norm(sub(self.x[s.q], self.x[s.p])))
    }

    /// Whether a wire that stands straight is bowed now by all it has to spare, where that is as near its rest as it is drawn.
    /// None where it does not stand straight.
    fn bowed(&mut self, w: usize) -> Option<bool> {
        let s = &self.strands[w];
        if s.p == s.q {
            return None;
        }
        let (a, way) = (self.x[s.p], sub(self.x[s.q], self.x[s.p]));
        let along = unit(way);
        let aside = |p: V3| sub(sub(p, a), scale(along, dot(sub(p, a), along)));
        let bow = self.bow(w);
        let most = if bow > TRUE * s.kind.radius { 1e-3 } else { TRUE } * s.kind.radius;
        if (s.p..=s.q).any(|i| norm(aside(self.x[i])) > most) || [s.out, s.into].iter().any(|d| dot(*d, along) < 1. - 1e-9) {
            return None;
        }
        if bow > TRUE * s.kind.radius {
            return Some(false);
        }
        let side = direction(sub(self.down, scale(along, dot(self.down, along)))).unwrap_or_else(|| across(along)[0]);
        let (p, q) = (s.p, s.q);
        for i in p + 1..q {
            let u = (i - p) as f64 / (q - p) as f64;
            self.x[i] = add(a, add(scale(way, u), scale(side, 0.5 * bow * (1. - libm::cos(2. * std::f64::consts::PI * u)))));
        }
        Some(true)
    }

    /// Holds each of these wires to its length where the push along it squeezes it shorter, or it was held too long for that:
    /// whether any was. A segment gives a little, and a wire a hair longer than its way is squeezed to that and stays straight,
    /// where its own length bows it aside by far more than the hair.
    fn unsqueeze(&mut self, straight: bool, which: impl Fn(usize) -> bool) -> bool {
        let mut any = false;
        for w in (0..self.strands.len()).filter(|&w| which(w)) {
            let s = &self.strands[w];
            if s.p == s.q {
                continue;
            }
            let by = self.stretched(w);
            if by > if straight { -1e-10 } else { -1e-6 } && (s.squeeze == 0. || by < 1e-6) {
                continue;
            }
            // What it is squeezed by where it first bows, clamped at both ends.
            let free = s.h * (s.q - s.p) as f64;
            let bows = (2. * std::f64::consts::PI / free).powi(2) * s.kind.ei / (s.tight() * s.h);
            // (Its points bow a little later than it would.)
            let bows = bows
                * if s.squeeze == 0. {
                    1.
                } else if straight {
                    0.02
                } else {
                    0.
                };
            let bow = self.bow(w);
            let s = &mut self.strands[w];
            (s.squeeze, s.bow) = ((s.squeeze + bows - by).max(0.), bow);
            self.contact.squeeze.insert(w, s.squeeze);
            any = true;
        }
        any
    }

    /// How much longer than its length a wire is held out, as a share.
    fn stretched(&self, w: usize) -> f64 {
        let s = &self.strands[w];
        let long: f64 = (s.p..s.q).map(|i| norm(sub(self.x[i + 1], self.x[i]))).sum();
        long / s.rests(&self.x).iter().sum::<f64>() * (1. + s.squeeze) - 1.
    }
}

/// How far aside a wire this long bows between two clamps this far apart, in one whole wave.
fn bowed_by(long: f64, far: f64) -> f64 {
    2. / std::f64::consts::PI * ((long - far).max(0.) * long).sqrt()
}

/// Whether both its ends point along the straight from one lead to the other.
pub fn in_line(a: Port, b: Port) -> bool {
    let [from, to] = [a, b].map(|p| add(p.point, scale(p.exit, p.lead)));
    let along = sub(to, from);
    // (Leads that meet leave no way between them: the ends face each other then.)
    let along = if norm(along) > HAIR { unit(along) } else { a.exit };
    dot(a.exit, along) >= 1. - 1e-9 && dot(b.exit, along) <= 1e-9 - 1.
}

/// The very same arcs, down to the sign of a zero.
fn same_path(a: &[Piece], b: &[Piece]) -> bool {
    let bits = |&Piece { a, b, arc }: &Piece| {
        let bend = arc.map(|(c, n, r, t)| (c.map(f64::to_bits), n.map(f64::to_bits), r.to_bits(), t.to_bits()));
        (a.map(f64::to_bits), b.map(f64::to_bits), bend)
    };
    a.len() == b.len() && a.iter().map(bits).eq(b.iter().map(bits))
}

/// What stops a piece, of what is not shown to be clear of it. A taut wire is one piece from end to end, and each has only so
/// many cells to be shown clear by: so it is taken in lengths.
fn barred(router: &Router, field: &Tape, p: Piece, reach: f64) -> Option<V3> {
    if p.arc.is_some() {
        return router.blocked_at(field, p, reach);
    }
    let n = (p.length() / (4. * reach)).ceil().max(1.) as usize;
    let at = |k: usize| if k == n { p.b } else { add(p.a, scale(sub(p.b, p.a), k as f64 / n as f64)) };
    (0..n).find_map(|k| router.blocked_at(field, Piece { a: at(k), b: at(k + 1), arc: None }, reach))
}

/// Whether a wire is clear of every part on the straight from lead to lead.
fn goes_straight(router: &Router, w: &Loose) -> bool {
    let [a, b] = w.ends();
    let (p, reach) = (Piece { a, b, arc: None }, w.kind.radius + router.gap);
    router.fields.iter().enumerate().all(|(k, field)| {
        let [first, last] = w.socket(k);
        inside(p, first - w.a.lead, p.length() - (last - w.b.lead)).is_none_or(|p| barred(router, field, p, reach).is_none())
    })
}

/// None is longer than the solver draws, nor the way it is to go.
fn sized(wires: &[Loose]) -> Result<(), Trouble> {
    for (i, w) in wires.iter().enumerate() {
        let way = w.through().windows(2).map(|p| norm(sub(p[1], p[0]))).sum::<f64>();
        // (Its way is looked for in steps as fine as its bend: first, or one of 500 m takes all the memory there is.)
        let (length, most) = (w.cut(way), LONGEST * w.kind.bend);
        w.drawable(i, length)?;
        if !(way <= most) {
            // (It is let go of what it is laid through: only how far its ends are apart shows it to be too short.)
            let [start, end] = w.ends();
            let needs = w.a.lead + norm(sub(end, start)) + w.b.lead;
            return Err(if length < needs { Trouble::Short(i, needs, length) } else { Trouble::Far { wire: i, way, most } });
        }
    }
    Ok(())
}

/// Where each wire is laid before it is let go. The space about them is looked
/// at where they are, wires that come near each other together.
fn lay_out(router: &Router, wires: &[Loose], down: V3, stop: StopAsked) -> Result<Vec<Vec<V3>>, Trouble> {
    sized(wires)?;
    let mut rooms: Vec<(Vec<usize>, [I; 3])> = Vec::new();
    for (i, w) in wires.iter().enumerate() {
        let mut room = (vec![i], bounds(&w.through()).map(|b| I::new(b.lo - ABOUT_BENDS * w.kind.bend, b.hi + ABOUT_BENDS * w.kind.bend)));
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
        let build = |narrow| Space::new(router, &all, room, stop, narrow).ok_or(Trouble::Stopped);
        let mut space = if router.fields.is_empty() { None } else { Some(build(on.len() == 1)?) };
        for w in on {
            let lay = |space: &Option<Space>| laid(&wires[w], down, space.as_ref().map(|space| (router, space)), stop);
            out[w] = loop {
                match lay(&space) {
                    Ok(path) => break path,
                    Err(Miss::Stopped) => return Err(Trouble::Stopped),
                    Err(Miss::Outside) => {
                        drop(space.take());
                        space = Some(build(false)?);
                    }
                }
            };
            if let Some(space) = &mut space {
                let r = wires[w].kind.radius;
                // A detour along a large bend can dwarf the distance between ends.
                if out[w].windows(2).any(|s| norm(sub(s[1], s[0])) / r > POINTS) {
                    return Err(Trouble::Many);
                }
                if all.len() > 1 {
                    space.use_up(&out[w], r);
                }
            }
        }
    }
    Ok(out)
}

/// Where a wire is laid before it is let go: from lead to lead through its
/// stops. With none, one sweep between the leads, bowed a little the way its weight pulls. What of that a part stops goes the
/// shortest way round it.
fn laid(w: &Loose, down: V3, space: Option<(&Router, &Space)>, stop: StopAsked) -> Result<Vec<V3>, Miss> {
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
    if let Some((router, space)) = space {
        if w.stops.is_empty() {
            for s in line.windows(2) {
                if space.blocks(w, s[0], s[1], SNUGLY)? {
                    line = vec![start, end];
                    break;
                }
            }
        }
        // A way is looked for from where the wire has come clear of its lead: its end faces that way.
        let from = |e: V3, d: V3| -> Result<V3, Miss> {
            let mut last = e;
            for k in 1..=4 {
                let p = add(e, scale(d, (OUT / 4.) * k as f64 * w.kind.bend));
                if space.blocks(w, e, p, SNUGLY)? {
                    break;
                }
                last = p;
            }
            Ok(last)
        };
        if w.stops.is_empty() && line.len() == 2 {
            line = vec![start, from(start, w.a.exit)?, from(end, w.b.exit)?, end];
        }
        let mut whole = vec![start];
        for s in line.windows(2) {
            if w.stops.is_empty() && line.len() > 4 || !space.blocks(w, s[0], s[1], SNUGLY)? {
                whole.push(s[1]);
            } else {
                whole.extend(space.taut(w, space.way(w, s[0], s[1], stop)?)?.into_iter().skip(1));
            }
        }
        line = whole;
        // Snug places are kept out of, and a way round one may be longer than the wire is, or than it is to be. Where the
        // straight is clear, it goes there.
        let way = sub(end, start);
        let far = norm(way);
        let long = line.windows(2).map(|s| norm(sub(s[1], s[0]))).sum::<f64>();
        let farther = if let Cut::To(_) = w.length { long > free } else { long > far && in_line(w.a, w.b) };
        if w.stops.is_empty() && farther && goes_straight(router, w) {
            line = vec![start, end];
        }
    }
    Ok(line)
}

/// The part's nearest material by each point, as a plane, and the least it is
/// away. The field gives a face wherever it is read; the nearest place within
/// all the faces met so far is read next, until it is on the part. So at an
/// edge it is the edge, and moves as smoothly as the point does. A field of
/// more than a distance in the air by a part (a cut's overrun) only adds a face.
pub(super) fn surfaces(field: &Tape, ctx: &Ctx, points: &[V3], within: f64, r: f64) -> (Vec<Option<(V3, f64)>>, f64) {
    let (mut out, mut near) = (vec![None; points.len()], vec![false; points.len()]);
    let mut least = f64::INFINITY;
    let mut walks: Vec<(usize, V3, Vec<(V3, f64)>)> = points.iter().enumerate().map(|(i, p)| (i, *p, Vec::new())).collect();
    let mut first = vec![true; points.len()];
    for step in 0..9 {
        if walks.is_empty() {
            break;
        }
        let mut read = eval::eval_grads(field, ctx, &walks.iter().map(|w| w.1).collect::<Vec<_>>()).into_iter();
        walks.retain_mut(|(i, q, faces)| {
            let [d, gx, gy, gz] = read.next().expect("a reading each");
            let (p, size) = (points[*i], norm([gx, gy, gz]));
            if !(size > 0.) || !d.is_finite() {
                // As near one side as another, as on the line down the middle of a bore: it is read just off that. A face
                // may be as near as any that is looked for.
                if step == 0 && d.is_finite() {
                    least = least.min(within);
                    *q = add(p, scale(unit([0.48, 0.6, 0.64]), 1e-3 * r));
                    return true;
                }
                return false;
            }
            let (n, d) = (scale([gx, gy, gz], 1. / size), d / size);
            if std::mem::take(&mut first[*i]) {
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
                [mid - half, mid + half].map(|t| t.rem_euclid(TAU)).into_iter().map(|t| if t > turn + 1e-9 && t > TAU - 1e-9 { 0. } else { t * r }).collect()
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

/// The still solve may stiffen contact or move two wires farther apart
/// to keep their fitted arcs clear. Keep those adjustments as the wires
/// move. Contact points and normals belong to one pose and are found anew.
#[derive(Clone)]
struct Contact {
    hard: f64,
    apart: HashMap<(usize, usize), f64>,
    /// What each strand's segments are longer by, as a share, for the push along it: see [`Loom::unsqueeze`].
    squeeze: HashMap<usize, f64>,
}

impl Default for Contact {
    fn default() -> Self {
        Self { hard: HARD, apart: HashMap::new(), squeeze: HashMap::new() }
    }
}

/// The free points to carry to the next pose and the arcs to draw at this one.
#[derive(Clone)]
pub(super) struct Rest {
    contact: Contact,
    /// Wires whose arcs need following too, after fitting each rest anew made the drawing jump.
    pub carry_fit: Vec<usize>,
    pub touched: bool,
    pub copies: bool,
    pub points: Vec<Vec<V3>>,
    pub arcs: Vec<Vec<f64>>,
}

impl Rest {
    pub(super) fn carried(&self, points: Vec<Vec<V3>>) -> Self {
        Self { points, contact: self.contact.clone(), arcs: self.arcs.clone(), carry_fit: self.carry_fit.clone(), ..*self }
    }
}

/// Include where contact starts and how far the rest may be from its arcs.
pub(super) fn reach_of(radius: f64) -> f64 {
    ((1. + SOFT + TRUE) * radius).next_up()
}

pub(super) const MOVING_PIECES: usize = 4096;
/// Bound the total number of moving pieces before drawing them.
pub(super) fn motion_limit(arcs: usize) -> usize {
    MOVING_PIECES / (2 * arcs + 2)
}

// Bending the loop cannot move either straight lead. Look for actual
// material in reach before trying to settle or rethread the free part.
fn check_leads(router: &Router, wires: &[Loose], stop: StopAsked) -> Result<(), Trouble> {
    for (i, w) in wires.iter().enumerate() {
        for (port, b) in [w.a, w.b].into_iter().zip(w.ends()) {
            let lead = Piece { a: port.point, b, arc: None };
            for (k, field) in router.fields.iter().enumerate() {
                if stop() {
                    return Err(Trouble::Stopped);
                }
                if let Some(p) = super::blockage(field, &router.ctx, lead, w.kind.radius + router.gap, super::SOLID_CELLS, super::Check::Material) {
                    return Err(Trouble::Part(i, p, k, true));
                }
            }
        }
    }
    Ok(())
}

fn moving<'a>(router: &'a Router, wires: &'a [Loose], down: V3, last: Option<&[Vec<V3>]>, stop: StopAsked<'a>) -> Result<Loom<'a>, Trouble> {
    if last.is_none() {
        check_leads(router, wires, stop)?;
    }
    let layout = if last.is_some_and(|runs| runs.iter().all(|p| !p.is_empty())) { vec![vec![]; wires.len()] } else { lay_out(router, wires, down, stop)? };
    Loom::threaded(router, wires, &[], down, router.gap, stop, last, &layout, true)
}

// Clamps translated across a row. Cuts may differ.
// Every support must ignore each axis of the translation. Test at every
// pose, and never assume symmetry again after the wires move apart.
fn aligned(router: &Router, wires: &[Loose], down: V3) -> bool {
    let Some((a, rest)) = wires.split_first() else { return false };
    !rest.is_empty()
        && rest.iter().all(|b| {
            let delta = sub(b.a.point, a.a.point);
            // In a stack a wire can land on another during the settle
            // even when the two final curves would miss one another.
            dot(delta, down) == 0.
                && matches!((a.length, b.length), (Cut::To(_), Cut::To(_)))
                && a.a.lead == b.a.lead
                && a.b.lead == b.b.lead
                && a.a.exit == b.a.exit
                && a.b.exit == b.b.exit
                && a.a.row == b.a.row
                && a.b.row == b.b.row
                && sub(b.b.point, a.b.point) == delta
                && router.fields.iter().all(|field| field.space_read().iter().zip(delta).all(|(read, by)| !read || by == 0.))
        })
}

fn parallel(router: &Router, wires: &[Loose], down: V3) -> bool {
    aligned(router, wires, down) && wires.iter().all(|w| w.kind == wires[0].kind && matches!((w.length, wires[0].length), (Cut::To(u), Cut::To(v)) if u == v))
}

// Only gather wire pairs here. The first wire has already settled
// against the parts. Any contact between wires needs a joint solve.
fn translated<'a>(router: &'a Router, wires: &'a [Loose], down: V3, first: &[V3], stop: StopAsked<'a>) -> Result<Option<Loom<'a>>, Trouble> {
    let points: Vec<Vec<_>> = wires
        .iter()
        .map(|wire| {
            let delta = sub(wire.a.point, wires[0].a.point);
            first.iter().map(|p| add(*p, delta)).collect()
        })
        .collect();
    let mut loom = moving(router, wires, down, Some(&points), stop)?;
    loom.gather()?;
    let rows = loom.rows();
    Ok((!rows.rows.iter().any(|r| rows.miss(r, &loom.x) > 0.)).then_some(loom))
}

#[derive(Default)]
pub(super) struct History {
    contact: Contact,
    pub large_steps: Vec<(usize, f64)>,
    ports: Vec<[Port; 2]>,
    pub points: Vec<Vec<V3>>,
    copies: bool,
}

impl Loom<'_> {
    fn remember(&self, last: &mut History, copies: bool) {
        last.points = self.strands.iter().map(|s| if s.p == s.q { vec![] } else { self.x[s.p..=s.q].to_vec() }).collect();
        last.ports = self.wires.iter().map(|w| [w.a, w.b]).collect();
        last.copies = copies;
        last.contact.clone_from(&self.contact);
    }
}

// Carry the material points with both clamps. Each clamp carries a
// rigid copy in its own frame. Blend the two displacements along
// the length, so a turn of the whole assembly is one rigid turn.
fn carry(w: &Loose, from: [Port; 2], points: &[V3]) -> Vec<V3> {
    let to = [w.a, w.b];
    let at = |p: V3, k: usize| {
        let (a, b) = (from[k], to[k]);
        let d = sub(p, a.point);
        let across = scale(cross(b.exit, b.row), dot(d, cross(a.exit, a.row)));
        add(b.point, add(across, add(scale(b.exit, dot(d, a.exit)), scale(b.row, dot(d, a.row)))))
    };
    let mut out: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(j, &p)| {
            let t = j as f64 / (points.len() - 1) as f64;
            add(scale(at(p, 0), 1. - t), scale(at(p, 1), t))
        })
        .collect();
    if !out.is_empty() {
        let [a, b] = w.ends();
        out[0] = a;
        *out.last_mut().unwrap() = b;
    }
    out
}

// Scale the bow about the chord to draw the cut length even before
// the forces balance. The length is convex in the scale and shortest
// at zero, so bisection has just one branch to follow.
fn provisional(w: &Loose, run: &[V3], down: V3, index: usize) -> Result<Vec<Piece>, Trouble> {
    let Cut::To(length) = w.length else { unreachable!() };
    let free = length - w.a.lead - w.b.lead;
    let [a, b] = w.ends();
    let chord = sub(b, a);
    let far = norm(chord);
    if free < far - 1e-9 * length {
        return Err(Trouble::Short(index, length - free + far, length));
    }
    let mut bow = if run.is_empty() {
        vec![]
    } else {
        let n = (run.len() - 1) as f64;
        run.iter().enumerate().map(|(i, &p)| sub(sub(p, a), scale(chord, i as f64 / n))).collect()
    };
    // A straight wire released by a clamp has no bow to scale yet.
    let variation = |bow: &[V3]| bow.windows(2).map(|q| norm(sub(q[1], q[0]))).sum::<f64>();
    if variation(&bow) <= 1e-10 * length {
        let along = unit(chord);
        let hang = direction(sub(down, scale(along, dot(down, along)))).unwrap_or_else(|| across(along)[0]);
        bow = (0..=32)
            .map(|i| {
                let t = i as f64 / 32.;
                scale(hang, t * (1. - t))
            })
            .collect();
    }
    let n = bow.len() - 1;
    let step = scale(chord, 1. / n as f64);
    let parts: Vec<_> = bow.windows(2).map(|p| sub(p[1], p[0])).collect();
    let long = |k: f64| parts.iter().map(|&p| norm(add(step, scale(p, k)))).sum::<f64>();
    // By the triangle inequality the length is at least k times
    // the variation of the bow, less the chord.
    let (mut lo, mut hi) = (0., (free + far) / variation(&bow));
    for _ in 0..36 {
        let mid = 0.5 * (lo + hi);
        if long(mid) < free {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    for (i, p) in bow.iter_mut().enumerate().take(n).skip(1) {
        *p = add(add(a, scale(step, i as f64)), scale(*p, lo));
    }
    bow[0] = a;
    bow[n] = b;
    bow.insert(0, w.a.point);
    bow.push(w.b.point);
    Ok(bow.windows(2).filter(|p| p[0] != p[1]).map(|p| Piece { a: p[0], b: p[1], arc: None }).collect())
}

pub(super) fn drag(router: &Router, wires: &[Loose], down: V3, last: &mut History, stop: StopAsked) -> Result<(Vec<Vec<Piece>>, bool), Trouble> {
    let carried: Vec<_> = wires.iter().enumerate().map(|(i, w)| last.ports.get(i).map_or_else(Vec::new, |&from| carry(w, from, &last.points[i]))).collect();
    last.large_steps.clear();
    let points = if stop() {
        &carried
    } else {
        // A straight wire has no previous free knots. Start it on
        // the ordinary gravity bow without searching a lattice.
        let layout: Vec<_> =
            carried.iter().zip(wires).map(|(p, w)| if p.is_empty() { laid(w, down, None, stop).expect("no search without a lattice") } else { Vec::new() }).collect();
        let mut loom = Loom::threaded(router, wires, &[], down, router.gap, stop, Some(&carried), &layout, false)?;
        let rest = loom.settle(Some(&last.contact));
        match rest {
            Ok(()) | Err(Trouble::Restless(_) | Trouble::Stopped) => {}
            Err(e) => return Err(e),
        }
        // Even an interrupted step is a starting point for the next
        // frame. Only its drawing is projected to length below.
        loom.remember(last, false);
        if rest.is_ok() {
            let paths: Result<Vec<_>, _> = (0..wires.len()).into_par_iter().map(|i| loom.arcs(i, Fit::Drag).map(|(path, ..)| path)).collect();
            if let Ok(paths) = paths {
                let settled = !stop() && loom.faults(&paths, true).0.is_empty();
                return Ok((paths, settled));
            }
        }
        &last.points
    };
    let paths = wires.iter().zip(points).enumerate().map(|(i, (w, run))| provisional(w, run, down, i)).collect::<Result<_, _>>()?;
    Ok((paths, false))
}

/// A drawing has no fixed joint count. Start with the same repaired
/// rest as a still solve. A failed estimate leaves the history alone.
pub(super) fn estimate(router: &Router, wires: &[Loose], down: V3, last: &mut History, stop: StopAsked) -> Result<Vec<Vec<Piece>>, Refusal> {
    if last.points.is_empty() {
        check_leads(router, wires, stop)?;
    }
    let points = (!last.points.is_empty()).then_some(last.points.as_slice());
    let same = (points.is_none() || last.copies) && parallel(router, wires, down);
    let mut count = if same { 1 } else { wires.len() };
    loop {
        let mut loom = Loom::start(router, &wires[..count], &[], down, router.gap, stop, points)?;
        let mut paths = if points.is_none() {
            finish(&mut loom).map_err(|no| loom.refusal(no))?.paths
        } else {
            loom.settle(Some(&last.contact))?;
            in_order((0..count).into_par_iter().map(|i| match loom.arcs(i, Fit::Live)? {
                (_, Some((at, _)), _) => Err(Trouble::Shape(i, at)),
                (path, None, _) => Ok(path),
            }))?
        };
        let copies = count < wires.len();
        if copies {
            count = wires.len();
            let s = &loom.strands[0];
            if s.p == s.q {
                continue;
            }
            let Some(row) = translated(router, wires, down, &loom.x[s.p..=s.q], stop)? else { continue };
            loom = Loom { contact: loom.contact, ..row };
            for wire in &wires[1..] {
                let d = sub(wire.a.point, wires[0].a.point);
                paths.push(paths[0].iter().map(|p| Piece { a: add(p.a, d), b: add(p.b, d), arc: p.arc.map(|(c, n, r, t)| (add(c, d), n, r, t)) }).collect());
            }
            if points.is_none() && !loom.faults(&paths, false).0.is_empty() {
                continue;
            }
        }
        // Compare material points after the same linear blend of the
        // two clamps' displacements used to start the step. Translating
        // the entire cable contributes nothing to this step.
        last.large_steps.clear();
        for (i, (old, s)) in last.points.iter().zip(&loom.strands).enumerate() {
            if old.is_empty() || s.p == s.q {
                continue;
            }
            let n = s.q - s.p;
            let a = sub(loom.x[s.p], old[0]);
            let b = sub(loom.x[s.q], old[n]);
            let far = old
                .iter()
                .enumerate()
                .map(|(j, &p)| {
                    let t = j as f64 / n as f64;
                    norm(sub(sub(loom.x[s.p + j], p), add(scale(a, 1. - t), scale(b, t))))
                })
                .fold(0., f64::max);
            if far > loom.lengths[i] / 12. {
                last.large_steps.push((i, far));
            }
        }
        // On release only the taut strands need threading afresh.
        loom.remember(last, copies);
        return Ok(paths);
    }
}

/// Repeat the physical step alone. Compare the fitted joints at their
/// shares of the wire, without fitting or proving another set of arcs.
pub(super) fn replay(router: &Router, wires: &[Loose], down: V3, last: &mut Rest, joints: &[Vec<V3>], stop: StopAsked) -> Result<Option<usize>, Trouble> {
    let points = &mut last.points;
    let row = if last.copies && parallel(router, wires, down) {
        let mut one = moving(router, &wires[..1], down, Some(&points[..1]), stop)?;
        one.settle(Some(&last.contact))?;
        let s = &one.strands[0];
        translated(router, wires, down, &one.x[s.p..=s.q], stop)?
    } else {
        None
    };
    last.copies = row.is_some();
    let loom = if let Some(loom) = row {
        loom
    } else {
        let mut loom = moving(router, wires, down, Some(points), stop)?;
        loom.settle(Some(&last.contact))?;
        loom
    };
    for (i, s) in loom.strands.iter().enumerate() {
        points[i].copy_from_slice(&loom.x[s.p..=s.q]);
        let n = (joints[i].len() + 1) as f64;
        if joints[i].iter().enumerate().any(|(k, p)| norm(sub(*p, loom.point(i, (k + 1) as f64 / n))) > s.kind.radius) {
            return Ok(Some(i));
        }
    }
    Ok(None)
}

/// Follow the same run to its new clamps. The arcs are checked by the
/// motion proof, including the intervals between rests.
pub(super) fn follow(router: &Router, wires: &[Loose], down: V3, last: Option<&Rest>, arcs: usize, stop: StopAsked) -> Result<Rest, Trouble> {
    let parallel = parallel(router, wires, down);
    if parallel && last.is_none_or(|s| s.copies) {
        let one = follow(router, &wires[..1], down, last, arcs, stop)?;
        if (one.arcs[0].len() + 2) * wires.len() > MOVING_PIECES {
            return Err(Trouble::Many);
        }
        if let Some(loom) = translated(router, wires, down, &one.points[0], stop)? {
            let points = loom.strands.iter().map(|s| loom.x[s.p..=s.q].to_vec()).collect();
            return Ok(Rest { contact: one.contact, carry_fit: one.carry_fit, points, arcs: vec![one.arcs[0].clone(); wires.len()], touched: one.touched, copies: true });
        }
    }
    let mut loom = moving(router, wires, down, last.map(|s| s.points.as_slice()), stop)?;
    let arcs = if let Some(last) = last {
        loom.settle(Some(&last.contact))?;
        (0..wires.len()).map(|i| last.arcs.get(i).map_or(arcs, |k| k.len() / 2)).collect::<Vec<_>>()
    } else {
        // The same repairs as for a still wire, including a second
        // settle where an arc reveals a contact between material points.
        // Keep at least as many arcs as were needed at this pose.
        let settled = finish(&mut loom)?;
        let arcs: Vec<_> = settled.paths.iter().map(|p| arcs.max(p.len() - 2)).collect();
        if arcs.iter().map(|n| 2 * n + 2).sum::<usize>() > MOVING_PIECES {
            return Err(Trouble::Many);
        }
        arcs
    };
    let points = loom.strands.iter().map(|s| loom.x[s.p..=s.q].to_vec()).collect();
    let carry_fit = last.map_or_else(Vec::new, |r| r.carry_fit.clone());
    let fits: Vec<_> = wires
        .par_iter()
        .enumerate()
        .map(|(i, w)| {
            let span = Span::new(w.a, w.b, 0., (w.a.lead, w.b.lead), loom.lengths[i], 0.);
            // A translated row fits one representative until contact
            // separates it. Keep the original index for that split.
            let previous = last.filter(|r| carry_fit.contains(&i) || r.copies && wires.len() == 1 && !carry_fit.is_empty());
            let previous = previous.and_then(|r| r.arcs.get(i)).map(Vec::as_slice);
            let (k, off) = loom.fit(i, &span, Fit::Path(arcs[i], previous))?;
            if let Some((at, _)) = off {
                return Err(Trouble::Shape(i, at));
            }
            Ok(k)
        })
        .collect();
    // Once contact has broken the symmetry, keep the individual rests.
    let touched = parallel || last.is_some_and(|s| s.touched) || {
        let rows = loom.rows();
        rows.rows.iter().any(|r| rows.miss(r, &loom.x) > 0.)
    };
    Ok(Rest { contact: loom.contact, carry_fit, touched, copies: false, points, arcs: fits.into_iter().collect::<Result<_, _>>()? })
}

/// Let the wires go and find where they rest. There are `rounds` cuts to try, `more` making one of the next: the first
/// they rest in counts. `unsaid`: the wires that may be longer yet, where that is all they lack. `drawn`: they are pulled
/// through between two clamps, and what is wrong is what the tightest cut says: the slack of the rest only bends them more.
#[allow(clippy::too_many_arguments)]
pub(super) fn settle(
    router: &Router,
    wires: &[Loose],
    ties: &[Tie],
    down: V3,
    gap: f64,
    stop: StopAsked,
    rounds: usize,
    more: impl Fn(usize, &mut [Loose]) + Sync,
    unsaid: impl Fn(usize) -> bool,
    drawn: bool,
) -> Result<Settled, Refusal> {
    // Thread once. Only a fixed cut enters the initial bow. Trying
    // more spare changes how much wire is fed into that same route.
    let wires = gathered(wires, ties, gap);
    // The lattice they are laid out on, and the step it may begin past that.
    let on = wires.iter().fold(NOWHERE, |all, w| over(all, bounds(&w.through()), (ABOUT_BENDS + 1.) * w.kind.bend));
    let step = on.iter().map(|b| b.hi - b.lo).fold(0., f64::max) / 200.;
    let looked = std::sync::Mutex::new(over(NOWHERE, on, step));
    let all_looked = |mut no: Refusal| {
        let b = *looked.lock().unwrap_or_else(|e| e.into_inner());
        no.looked = Some([b.map(|b| b.lo), b.map(|b| b.hi)]);
        no
    };
    let no = |trouble: Trouble| all_looked(trouble.into());
    sized(&wires).map_err(no)?;
    // Whether one of a given length can turn is by its ends alone, however it is laid: asked before the space is looked at, which is
    // most of the work. (As far as the first whose length is by its way: of several, the first is told.)
    for (i, w) in wires.iter().enumerate() {
        match w.length {
            Cut::To(long) if !unsaid(i) && !ruled::turns(w, long) => return Err(no(Trouble::Turn(i, long))),
            Cut::To(_) if !unsaid(i) => {}
            _ => break,
        }
    }
    let layout = lay_out(router, &wires, down, stop).map_err(no)?;
    let cut = |round: usize, longer: &[(usize, f64)]| {
        let mut wires = wires.clone();
        if round > 0 {
            more(round, &mut wires);
        }
        for &(i, by) in longer {
            let (Cut::To(mm) | Cut::Spare(mm) | Cut::Drawn(mm)) = &mut wires[i].length;
            *mm += by;
        }
        wires
    };
    let lay = |wires: &[Loose], stop: StopAsked, tries: usize| -> Result<Settled, Refusal> {
        for (i, (w, line)) in wires.iter().zip(&layout).enumerate() {
            let long = w.cut(line.windows(2).map(|s| norm(sub(s[1], s[0]))).sum());
            if !ruled::turns(w, long) {
                return Err(Trouble::Turn(i, long).into());
            }
        }
        let mut loom = Loom::threaded(router, wires, ties, down, gap, stop, None, &layout, false)?;
        loom.rounds = tries;
        let mut laid = finish(&mut loom);
        // A pass through a tight socket can trap one thread under another
        // as they swell. Feed the very same cuts at full thickness once.
        if let Err(no) = laid
            && rounds == 1
            && ties.is_empty()
            && wires.iter().all(|w| w.stops.iter().all(|s| matches!(s, Stop::Via(_))))
            && loom.pinched(no)
        {
            if stop() {
                return Err(Trouble::Stopped.into());
            }
            let mut other = Loom::threaded(router, wires, ties, down, gap, stop, None, &layout, false)?;
            other.rounds = tries;
            other.grown = 1.;
            let next = finish(&mut other);
            loom.looked = over(loom.looked, other.looked, 0.);
            if next.is_ok() || matches!(next, Err(Trouble::Stopped)) {
                laid = next;
            }
        }
        let laid = laid.map_err(|no| loom.refusal(no));
        let mut all = looked.lock().unwrap_or_else(|e| e.into_inner());
        *all = over(*all, loom.looked, 0.);
        laid
    };
    // Most rest at once in the first. Where that takes longer, all are laid side by side, each till a shorter cut rests:
    // it takes as long as the slowest of them, and not as all.
    let first = lay(&cut(0, &[]), stop, if rounds == 1 { ROUNDS } else { SOON });
    if first.is_ok() || rounds == 1 || matches!(&first, Err(no) if matches!(no.trouble, Trouble::Stopped)) {
        return first.map_err(all_looked);
    }
    let found = AtomicUsize::new(usize::MAX);
    let mut tried: Vec<Result<Settled, Refusal>> = (0..rounds)
        .into_par_iter()
        .map(|round| {
            let laid = lay(&cut(round, &[]), &|| stop() || found.load(Ordering::Relaxed) < round, ROUNDS);
            if laid.is_ok() {
                found.fetch_min(round, Ordering::Relaxed);
            }
            laid
        })
        .collect();
    let never = |laid: &Result<Settled, Refusal>| matches!(laid, Err(no) if matches!(no.trouble, Trouble::Turn(..)));
    if tried[0].is_ok() {
        return tried.swap_remove(0);
    }
    let first = tried.remove(0);
    let mut last = first.clone();
    for laid in tried {
        match laid {
            Ok(_) => return laid,
            Err(refusal) if matches!(refusal.trouble, Trouble::Stopped) => return Err(refusal),
            // (One that was laid says more than one that never could be.)
            laid if never(&laid) => {}
            laid => last = laid,
        }
    }
    let told = if drawn && !never(&first) { first } else { last.clone() };
    let mut longer: Vec<(usize, f64)> = Vec::new();
    for _ in 0..LONGER {
        let Err(Refusal { trouble: Trouble::Short(i, need, has), .. }) = last else { break };
        if !unsaid(i) {
            break;
        }
        longer.push((i, 1.2 * (need - has) + 0.5));
        last = lay(&cut(rounds - 1, &longer), stop, ROUNDS);
        if last.is_ok() || matches!(&last, Err(no) if matches!(no.trouble, Trouble::Stopped)) {
            return last;
        }
    }
    told.map_err(all_looked)
}

// Fed together the wires can wedge against each other before any falls
// sideways. Thread them along the thickest wire's rest, then settle all
// of them together with their own weights, stiffnesses and contacts.
fn finish(loom: &mut Loom) -> Result<Settled, Trouble> {
    let wires = loom.wires;
    if loom.router.fields.is_empty()
        || !loom.ties.is_empty()
        || !aligned(loom.router, wires, loom.down)
        || wires.iter().any(|w| !w.enters.is_empty() || !w.stops.is_empty())
        || loom.strands.iter().any(|s| s.p == s.q)
    {
        return fit_rest(loom);
    }
    let first = wires.iter().max_by(|a, b| a.kind.radius.total_cmp(&b.kind.radius)).unwrap();
    let Ok(mut one) = Loom::new(loom.router, std::slice::from_ref(first), &[], loom.down, loom.gap, loom.stop) else { return fit_rest(loom) };
    let alone = fit_rest(&mut one);
    loom.looked = over(loom.looked, one.looked, 0.);
    if alone.is_err() {
        return fit_rest(loom);
    }
    let [a, b] = first.ends();
    let chord = sub(b, a);
    // Scale the bow away from the chord as for two equal straight legs.
    // This is only a start. The rods still settle to their own cut lengths.
    let far = norm(chord);
    let bow = |length: f64| {
        let free = length - first.a.lead - first.b.lead;
        libm::sqrt((free - far) * (free + far))
    };
    let mut start = loom.x.clone();
    let mut slots = Vec::new();
    for ((w, s), &length) in wires.iter().zip(&loom.strands).zip(&loom.lengths) {
        let d = sub(w.a.point, first.a.point);
        let grow = bow(length) / bow(one.lengths[0]);
        let mut last = start[s.p];
        for i in s.p + 1..=s.q {
            let u = (i - s.p) as f64 / (s.q - s.p) as f64;
            let p = one.point(0, u);
            let here = add(d, p);
            if i < s.q {
                start[i] = add(here, scale(sub(p, add(a, scale(chord, u))), grow - 1.));
            }
            // A longer bow could pass right through a thin shelf. Enclose
            // the whole segment as it moves from the original bow to this
            // one. If in doubt, thread the row from scratch.
            if grow != 1. {
                let swept = bounds(&[last, here, start[i - 1], start[i]]);
                if !loom.router.fields.iter().all(|f| eval::eval_interval_plain_in(f, &loom.router.ctx, swept, None, &mut slots).lo > 0.) {
                    return fit_rest(loom);
                }
            }
            last = here;
        }
    }
    loom.x = start;
    for s in &mut loom.strands {
        s.fed = s.h;
    }
    let laid = fit_rest(loom);
    // A whole row can inherit one wire's upright balance on a support.
    // Try feeding it together too, keeping the lower energy rest.
    let side = unit(cross(loom.down, chord));
    let upright = !loom.closes.is_empty() && loom.strands.iter().all(|s| (s.p..s.q).all(|i| dot(side, sub(loom.x[i], loom.x[s.p])).abs() < s.kind.radius));
    if matches!(laid, Err(Trouble::Stopped | Trouble::Many)) || laid.is_ok() && !upright {
        return laid;
    }
    let mut other = Loom::new(loom.router, wires, &[], loom.down, loom.gap, loom.stop)?;
    let fed = fit_rest(&mut other);
    loom.looked = over(loom.looked, other.looked, 0.);
    if matches!(fed, Err(Trouble::Stopped)) {
        return fed;
    }
    if fed.is_ok() && (laid.is_err() || other.score(&other.rows()) < loom.score(&loom.rows())) {
        *loom = other;
        return fed;
    }
    laid
}

/// All of them, or what is wrong with the first of them. (Rayon's own `collect` says what went wrong soonest, and what is said
/// decides which wire is laid first: that must not turn on how fast a machine is.)
fn in_order<T: Send>(of: impl IndexedParallelIterator<Item = Result<T, Trouble>>) -> Result<Vec<T>, Trouble> {
    let mut all = Vec::new();
    of.collect_into_vec(&mut all);
    all.into_iter().collect()
}

fn fit_rest(loom: &mut Loom) -> Result<Settled, Trouble> {
    let (wires, gap) = (loom.wires, loom.gap);
    let (mut trouble, mut lay, mut drawn) = (None, Vec::new(), Vec::new());
    // Each as it lay when it was drawn.
    let mut fitted: Vec<Vec<V3>> = Vec::new();
    // The one farthest off its rest, where, by how much, and for how many rounds that has not been less.
    let mut stuck: Option<(usize, V3, f64, usize)> = None;
    let mut checked: Option<(Vec<Trouble>, Vec<(usize, V3)>)> = None;
    let mut refined = vec![false; wires.len()];
    for round in 0..loom.rounds {
        let rest = loom.relax(if round == 0 { STEPS } else { STEPS / 3 }, &mut vec![false; wires.len()], None);
        if let Err(no @ (Trouble::Many | Trouble::Stopped)) = rest {
            return Err(no);
        }
        // One that stands straight has not begun to bow by what it has to spare: by a hair it is bowed here, and by more it
        // is let bow.
        if let Some(w) = (0..wires.len()).find(|&w| loom.bowed(w) == Some(false))
            && loom.unsqueeze(true, |v| v == w)
        {
            trouble = Some(Trouble::Shape(w, loom.point(w, 0.5)));
            continue;
        }
        // A wire that has not moved since it was drawn is drawn as it was; so is one that has moved less than its arcs lay
        // too far off it: they cannot lie on it yet.
        let runs: Vec<Vec<V3>> = loom.strands.iter().map(|s| loom.x[s.from..s.to].to_vec()).collect();
        let still = |w: usize| {
            let lacks = |off: &Option<(V3, f64)>| off.map_or(0., |(_, by)| by - TRUE * wires[w].kind.radius);
            let moved = |w: usize| fitted[w].iter().zip(&runs[w]).map(|(p, q)| norm(sub(*p, *q))).fold(0., f64::max);
            drawn.get(w).filter(|(_, off, _)| loom.strands[w].squeeze == 0. && moved(w) <= lacks(off)).cloned()
        };
        let fresh: Vec<bool> = (0..wires.len()).map(|w| still(w).is_none()).collect();
        drawn = in_order((0..wires.len()).into_par_iter().map(|w| still(w).map_or_else(|| loom.arcs(w, Fit::Still), Ok)))?;
        // Changing the contact stiffness alone cannot change the
        // clearance of the same arcs against the same parts.
        if lay != runs {
            checked = None;
        }
        // Even a fit within TRUE can round a bend into the socket where
        // the wire leaves it. Once contact is firm and the rods stay put,
        // try one finer fit per wire. Check the new arcs from scratch.
        if loom.contact.hard >= FIRM * HARD
            && let Some((faults, _)) = &checked
        {
            let mut changed = false;
            for (w, (path, off, arcs)) in drawn.iter_mut().enumerate() {
                let wire = &wires[w];
                let n = arcs.len() / 2;
                let next = finer(n);
                let free = loom.lengths[w] - wire.a.lead - wire.b.lead;
                if !refined[w]
                    && !fresh[w]
                    && off.is_none()
                    && next > n
                    && next <= FINER * first_arcs(free, wire.kind.bend)
                    && faults.iter().any(|f| matches!(*f, Trouble::Part(i, _, k, _) if w == i && wire.socket(k) != [0.; 2]))
                {
                    if (loom.stop)() {
                        return Err(Trouble::Stopped);
                    }
                    refined[w] = true;
                    if let Ok((p, None, k)) = loom.arcs(w, Fit::Path(next, None)) {
                        (*path, *arcs) = (p, k);
                        changed = true;
                    }
                }
            }
            if changed {
                checked = None;
            }
        }
        fitted.resize(wires.len(), Vec::new());
        (0..wires.len()).filter(|&w| fresh[w]).for_each(|w| fitted[w].clone_from(&runs[w]));
        let (paths, off): (Vec<Vec<Piece>>, Vec<Option<(V3, f64)>>) = drawn.iter().map(|(p, o, _)| (p.clone(), *o)).unzip();
        let wide = wires.iter().map(|w| w.kind.radius).fold(0., f64::max) + gap;
        loom.looked = paths.iter().flatten().fold(loom.looked, |all, p| over(all, p.bounds(wide), wide));
        lay = runs;
        let (mut faults, pins) = checked.get_or_insert_with(|| loom.faults(&paths, false)).clone();
        let worst = off.iter().enumerate().filter_map(|(w, off)| off.map(|(at, by)| (w, at, by))).max_by(|a, b| a.2.total_cmp(&b.2));
        stuck = worst.map(|(w, at, by)| {
            let same = |s: &(usize, V3, f64, usize)| s.0 == w && norm(sub(s.1, at)) < 0.25 * wires[w].kind.radius && by >= s.2 - 0.1 * TRUE * wires[w].kind.radius;
            (w, at, by, stuck.filter(same).map_or(0, |s| s.3 + 1))
        });
        // (Of one that hangs or goes round something the little it gives is nothing: its bends take that up.)
        let lined = |w: usize| loom.strands[w].squeeze > 0. || in_line(wires[w].a, wires[w].b) && loom.bow(w) < wires[w].kind.bend;
        let astray: Vec<bool> = off.iter().enumerate().map(|(w, off)| off.is_some() && lined(w)).collect();
        let squeezed = loom.unsqueeze(false, |w| astray[w]);
        for (w, (at, _)) in off.into_iter().enumerate().filter_map(|(w, at)| Some((w, at?))) {
            // Held out longer than it is: what it lies on is too far round for it.
            let by = loom.stretched(w);
            faults.insert(0, if by > 2e-3 { Trouble::Short(w, loom.lengths[w] * (1. + by), loom.lengths[w]) } else { Trouble::Shape(w, at) });
        }
        trouble = faults.first().copied().or(rest.err());
        if trouble.is_none() {
            // A wire can be held up by another. Test whether it will
            // slide off only once both fit, so a fall into a neighbour
            // still finding its place cannot wedge them together.
            if let Some(w) = loom.release(vec![true; wires.len()])? {
                // After a slide the new rest needs its own fit.
                refined.fill(false);
                trouble = Some(Trouble::Restless(w));
                continue;
            }
            let clamped = match wires {
                [w] if loom.ties.is_empty() && !drawn[0].2.is_empty() && w.stops.iter().all(|s| matches!(s, Stop::Via(_))) => {
                    let s = &loom.strands[0];
                    Some(Clamped {
                        ends: [w.a, w.b],
                        kind: w.kind,
                        length: loom.lengths[0],
                        points: loom.x[s.p..=s.q].to_vec(),
                        arcs: drawn.remove(0).2,
                        hard: loom.contact.hard,
                        squeeze: loom.contact.squeeze.get(&0).copied(),
                    })
                }
                _ => None,
            };
            return Ok(Settled { clamped, ties: loom.held(&paths)?, paths });
        }
        // What it lies on is only met harder from round to round, so it is bent no less for it.
        if stuck.is_some_and(|s| s.3 >= STUCK) && !squeezed {
            break;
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
                let more = loom.contact.apart.entry((v, w)).or_default();
                *more = (*more + (wires[v].kind.radius + wires[w].kind.radius + gap - far).max(0.03 * thin)).min(EXTRA * thin);
            }
        }
        // Harder, to a point: past it a contact is met or not, and holds all up.
        loom.contact.hard = (1.5 * loom.contact.hard).min(FIRM * HARD);
    }
    let trouble = trouble.expect("a round that ends well returns");
    if let Trouble::Short(w, ..) | Trouble::Shape(w, _) | Trouble::Bend(w, ..) = trouble
        && let (wire, [a, b]) = (&wires[w], wires[w].ends())
        && wire.stops.is_empty()
        && in_line(wire.a, wire.b)
    {
        let more = loom.lengths[w] - wire.a.lead - norm(sub(b, a)) - wire.b.lead;
        let rows = loom.rows();
        // (Its own points pressed by what is no wire's.)
        let pressed = |r| rows.miss(r, &loom.x) > 0. && rows.of(r).iter().all(|&(i, _)| loom.owner(i as usize) == w);
        if more > HAIR && rows.rows.iter().any(pressed) {
            return Err(Trouble::Wedged(w, more));
        }
    }
    Err(trouble)
}

#[cfg(test)]
mod tests {
    use super::super::elastic::station;
    use super::super::slack::path_length;
    use super::*;

    const DOWN: V3 = [0., 0., -1.];

    fn settle(router: &Router, wires: &[Loose], ties: &[Tie], down: V3, gap: f64) -> Result<Settled, Trouble> {
        super::settle(router, wires, ties, down, gap, &|| false, 1, |_, _| (), |_| false, false).map_err(|no| no.trouble)
    }

    /// AWG 24 in FEP, as std works it out, midway in stiffness.
    const F24: Kind = Kind { radius: 0.63, bend: 3.8, ei: 238., weight: 3.97 };

    fn open(fields: Vec<Arc<Tape>>) -> Router {
        Router { fields, ctx: Ctx::new(0., vec![]), radius: 0., gap: 0., bend: 0., by_solid: true }
    }

    #[test]
    fn deferred_cells_give_the_same_obstacles_in_order_even_in_the_margin() {
        let router = open(vec![block([-1.; 3], [1.; 3], 1.), block([4.; 3], [5.; 3], 1.), block([0.; 3], [6.; 3], 1.)]);
        let runs = [[I::new(-1., 1.); 3], [I::new(2., 3.); 3]];
        let mut full = Cells::new(&router, &runs, 1.).unwrap();
        let all: Vec<_> = full.order.iter().map(|c| c.map(|i| I::point(2. * i as f64 + 1.))).collect();
        full.cover(&router, &all);
        let mut cells = Cells::new(&router, &runs, 1.).unwrap();
        cells.cover(&router, &runs);
        let mut seen = NOWHERE;
        for b in runs {
            assert_eq!(cells.about(b, &mut seen), full.about(b, &mut seen));
        }
        let margin = [I::point(4.5); 3];
        assert!(cells.about(margin, &mut seen).is_none());
        let outside = [I::point(-100.); 3];
        cells.cover(&router, &[outside, margin, margin]);
        assert!(cells.about(outside, &mut seen).is_none());
        assert_eq!(cells.about(margin, &mut seen), Some(vec![1, 2]));
        cells.cover(&router, &all);
        assert_eq!(cells.near, full.near);
    }

    #[test]
    fn a_refusal_depends_on_the_cells_read_including_their_reach() {
        // Two cells across zero, each 2 mm wide. The grid also holds unused cells on either side.
        let run = [I::new(-0.1, 0.1), I::point(1.), I::point(1.)];
        let mut seen = NOWHERE;
        let empty = open(vec![]);
        let mut cells = Cells::new(&empty, &[run], 1.).unwrap();
        cells.cover(&empty, &[run]);
        assert!(cells.about(run, &mut seen).unwrap().is_empty());
        // Moving a part into the reach of either cell must invalidate the old search.
        for x in [-3.5, -2.5, 2.5, 3.5] {
            let part = block([x - 0.1, 0., 0.], [x + 0.1, 1., 1.], 1.);
            let router = open(vec![part.clone()]);
            let again = eval::eval_interval_plain_in(&part, &router.ctx, seen, None, &mut Vec::new()).lo <= 0.;
            let mut moved = Cells::new(&router, &[run], 1.).unwrap();
            moved.cover(&router, &[run]);
            assert_eq!(again, !moved.about(run, &mut seen).unwrap().is_empty());
            assert_eq!(again, x.abs() < 3.);
        }
    }

    fn port(point: V3, exit: V3, lead: f64) -> Port {
        Port { point, exit: unit(exit), lead, row: across(unit(exit))[0] }
    }

    /// Between clamps this far apart, facing, level, with leads of 4.
    fn level(y: f64, far: f64, kind: Kind, length: f64) -> Loose {
        Loose { a: port([-4., y, 0.], [1., 0., 0.], 4.), b: port([far + 4., y, 0.], [-1., 0., 0.], 4.), kind, length: Cut::To(length), stops: vec![], enters: vec![] }
    }

    // The top wire swings from hanging clear to crossing the taut one
    // and hitting the wall. The taut wire has not changed at all.
    #[test]
    fn a_wire_clear_of_the_parts_can_still_meet_its_neighbour() {
        let wires = [level(0., 32., F24, 40.), level(3., 32., F24, 43.)];
        let router = open(vec![block([10., -7., -1.], [22., -1., 1.], 1.)]);
        let mut loom = Loom::new(&router, &wires, &[], DOWN, 0., &|| false).unwrap();
        let hang = |down| settle(&open(vec![]), &wires[1..], &[], down, 0.).unwrap().paths.remove(0);
        let mut paths = [alone(wires[0].clone(), vec![]).unwrap(), hang(DOWN)];
        assert!(loom.faults(&paths, false).0.is_empty());
        paths[1] = hang([0., -1., 0.]);
        let (faults, pins) = loom.faults(&paths, false);
        assert!(matches!(faults[..], [Trouble::Wires(0, 1, _), Trouble::Part(1, at, 0, true), ..] if pins[0] == (1, at)), "{faults:?}");
    }

    /// Of two wires that cannot be drawn the first is named, though the other fails sooner: it is the one laid first then.
    #[test]
    fn which_wire_fails_does_not_turn_on_which_fails_soonest() {
        let fails = |w: usize| {
            std::thread::sleep(std::time::Duration::from_millis(if w == 0 { 50 } else { 0 }));
            Err::<(), _>(Trouble::Stub(w, 0.))
        };
        let two = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        assert!(matches!(two.install(|| in_order((0..2).into_par_iter().map(fails))), Err(Trouble::Stub(0, _))));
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

    #[test]
    fn a_loop_whose_sides_press_together_settles_after_a_sideways_push() {
        let kind = Kind { radius: 1.5, bend: 8.7, ei: 4400., weight: 20.2 };
        let a = port([0.; 3], [1., 0., 0.], 0.);
        let b = port([12.727473297795783, -0.7973807963664494, 0.714048411391297], [-1., 0., 0.], 3.418280947812279);
        let wire = Loose { a, b, kind, length: Cut::To(77.), stops: vec![], enters: vec![] };
        let path = alone(wire, vec![]).unwrap();
        assert!((path_length(&path) - 77.).abs() < 1e-6);
    }

    #[test]
    fn wires_still_falling_after_a_push_cannot_count_as_settled() {
        // Four wires of alternating stiffness wedged between walls on a bench.
        let mut g = Graph::new();
        let (y, z) = (g.var(Var::Y), g.var(Var::Z));
        let pitch = 2.55;
        let room = 1.7964741510580833;
        let (lo, hi, deep) = (g.constant(-room), g.constant(pitch * 3. + room), g.constant(13.975188040144172));
        let walls = [g.sub(y, lo), g.sub(hi, y), g.add(z, deep)];
        let router = open(walls.map(|n| Arc::new(Tape::new(&g, n))).to_vec());
        let soft = Kind { radius: 0.85, bend: 4., ei: 60., weight: 6. };
        let stiff = Kind { radius: 0.8, bend: 5., ei: 420., weight: 6. };
        let wires: Vec<_> = [soft, stiff, soft, stiff]
            .into_iter()
            .enumerate()
            .map(|(i, kind)| {
                let port = |x, d| Port { point: [x, i as f64 * pitch, 0.], exit: [d, 0., 0.], lead: 4., row: [0., 1., 0.] };
                let length = Cut::To(if i == 2 { 91.46284459541282 } else { 91. });
                Loose { a: port(0., 1.), b: port(66.19559441060942, -1.), kind, length, stops: vec![], enters: vec![] }
            })
            .collect();
        let mut loom = Loom::new(&router, &wires, &[], DOWN, 0., &|| false).unwrap();
        rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap().install(|| finish(&mut loom)).unwrap();
        // Stopping mid-fall left the wires standing at 484 N mm.
        let energy = loom.score(&loom.rows());
        assert!(energy < 320., "{energy} N mm");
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

    #[test]
    fn a_loop_on_a_bench_stays_put_after_a_sideways_knock() {
        for (length, plugs, depth) in [(130., 98., 25.), (130., 111., 21.), (100., 75., 10.)] {
            let mut g = Graph::new();
            let z = g.var(Var::Z);
            let height = g.constant(depth);
            let bench = g.add(z, height);
            let router = open(vec![Arc::new(Tape::new(&g, bench))]);
            let wires = [level(0., plugs - 8., F24, length)];
            let mut loom = Loom::new(&router, &wires, &[], DOWN, 0., &|| false).unwrap();
            finish(&mut loom).unwrap();
            let was = loom.x.clone();
            assert!(was.iter().any(|p| p[1].abs() > 20.), "stood on edge at {plugs}");
            let s = &loom.strands[0];
            let knock = 0.1 * F24.radius;
            for i in s.p..=s.q {
                let u = (i - s.p) as f64 / (s.q - s.p) as f64;
                loom.x[i][1] += knock * libm::sin(std::f64::consts::PI * u).powi(2);
            }
            rest(&mut loom);
            assert!(most(&was, &loom.x) < 2. * knock);
        }
    }

    #[test]
    fn a_small_change_to_a_loop_need_not_flip_its_arcs() {
        let kind = Kind { radius: 1.83, bend: 5.2, ei: 216., weight: 16.5 };
        let end = |p| port(p, [0., -1., 0.], 4.);
        let (a, b) = (end([0., 4., 0.]), end([30., 4., -14.]));
        let wires = [Loose { a, b, kind, length: Cut::To(81.), stops: vec![], enters: vec![] }];
        let router = open(vec![]);
        let mut loom = moving(&router, &wires, DOWN, None, &|| false).unwrap();
        loom.settle(None).unwrap();
        let span = Span::new(a, b, 0., (4., 4.), 81., 0.);
        let mut press = |by, previous: Option<&[f64]>| {
            let s = &loom.strands[0];
            for i in s.p + 1..s.q {
                let t = (i - s.p) as f64 / (s.q - s.p) as f64;
                loom.x[i][1] += by * libm::sin(t * std::f64::consts::PI);
            }
            let (k, miss) = loom.fit(0, &span, Fit::Path(48, previous)).unwrap();
            assert!(miss.is_none());
            k
        };
        // Independent fits of these two rests differed by 0.21 mm.
        let first = press(0.2, None);
        let next = press(0.0001, Some(&first));
        assert!(most(&span.rod.walk(&first).points, &span.rod.walk(&next).points) * span.length < 0.001);
    }

    #[test]
    fn carrying_one_fit_leaves_the_other_wire_alone() {
        let router = open(vec![]);
        let mut wires = [level(0., 88., F24, 130.), level(12., 88., F24, 126.)];
        let mut first = follow(&router, &wires, DOWN, None, 24, &|| false).unwrap();
        for w in &mut wires {
            w.b.point[0] += 0.2;
        }
        let fresh = follow(&router, &wires, DOWN, Some(&first), 24, &|| false).unwrap();
        first.carry_fit.push(1);
        let next = follow(&router, &wires, DOWN, Some(&first), 24, &|| false).unwrap();
        assert_eq!(next.arcs[0], fresh.arcs[0]);
        assert_ne!(next.arcs[1], fresh.arcs[1]);
    }

    #[test]
    fn two_wires_repaired_over_a_bar_stay_put_at_the_same_pose() {
        let router = open(vec![block([19.12, -200., -14.], [23.12, 200., -10.], 1.)]);
        let wires = [level(0., 64., F24, 130.), level(2.2 * F24.radius, 64., F24, 126.)];
        let first = follow(&router, &wires, DOWN, None, 24, &|| false).unwrap();
        let next = follow(&router, &wires, DOWN, Some(&first), 24, &|| false).unwrap();
        for (p, q) in first.points.iter().zip(&next.points) {
            assert!(most(p, q) < REST * F24.radius, "moved {} mm", most(p, q));
        }
    }

    #[test]
    fn a_wire_over_a_bar_finishes_falling() {
        let kind = Kind { radius: 1.5, bend: 8.7, ei: 4400., weight: 20.2 };
        let length = 34. * kind.bend;
        let mut wire = level(0., 0.74 * length - 8., kind, length);
        wire.a.point[0] = 0.;
        wire.b.point[0] = 0.74 * length;
        let wires = [wire];
        let mut g = Graph::new();
        let x = g.var(Var::X);
        let z = g.var(Var::Z);
        let centre = g.constant(42. * (length / 130.));
        let depth = g.constant(0.12 * length);
        let radius = g.constant(5. * (length / 130.));
        let dx = g.sub(x, centre);
        let dz = g.add(z, depth);
        let x2 = g.un(UnOp::Square, dx);
        let z2 = g.un(UnOp::Square, dz);
        let sum = g.add(x2, z2);
        let distance = g.un(UnOp::Sqrt, sum);
        let bar = g.sub(distance, radius);
        let router = open(vec![Arc::new(Tape::new(&g, bar))]);
        let mut loom = Loom::new(&router, &wires, &[], DOWN, 0., &|| false).unwrap();
        finish(&mut loom).unwrap();
        let s = &loom.strands[0];
        let points = vec![loom.x[s.p..=s.q].to_vec()];
        let mut last = Rest { contact: loom.contact.clone(), carry_fit: vec![], points, copies: false, touched: true, arcs: vec![] };
        let n = last.points[0].len() - 1;
        for (i, v) in last.points[0].iter_mut().enumerate() {
            v[1] += 0.1 * kind.radius * libm::sin(std::f64::consts::PI * i as f64 / n as f64).powi(2);
        }
        replay(&router, &wires, DOWN, &mut last, &[vec![]], &|| false).unwrap();
        assert!(most(&loom.x[s.p..=s.q], &last.points[0]) < kind.radius);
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
        assert!((0..6).any(|_| loom.settle(None).is_ok()), "it does not come to rest");
        let rests: Vec<Vec<f64>> = loom.strands.iter().map(|s| s.rests(&loom.x)).collect();
        loom.energy(&loom.x, &rests, &loom.rows()).0
    }

    #[test]
    fn two_servo_leads_fall_sideways_together() {
        let mut g = Graph::new();
        let z = g.var(Var::Z);
        let h = g.constant(32.);
        let bench = g.add(z, h);
        let router = open(vec![Arc::new(Tape::new(&g, bench))]);
        let servo = Kind { radius: 1.7, bend: 10.2, ei: 900., weight: 19. };
        let wires = [level(0., 144., servo, 200.), level(-4., 144., servo, 200.)];
        let mut loom = Loom::new(&router, &wires, &[], DOWN, 0., &|| false).unwrap();
        let settled = finish(&mut loom).unwrap();
        for (wire, path) in wires.iter().zip(&settled.paths) {
            sound(wire, path);
        }
        // Upright, the two stored over 400 N mm.
        assert!(rest(&mut loom) < 110.);
    }

    /// A thin wire beside it does not put anything in a thick one's way. The lattice, as fine as the thin one asks, looked no
    /// farther than 1.26 of the thick one's radius: with nothing near, it was laid as if it had to squeeze through.
    #[test]
    fn a_thick_wire_beside_a_thin_one_is_laid_through_open_air() {
        let mains = Kind { radius: 1.5, bend: 8.7, ei: 4400., weight: 20.2 };
        let router = open(vec![block([-5., 20., -5.], [35., 25., 5.], 1.)]);
        let wires = [Loose { length: Cut::Drawn(0.02), ..level(0., 28.8, mains, 0.) }, Loose { length: Cut::Drawn(0.02), ..level(2.2, 28.8, F24, 0.) }];
        let lay = |wires: &[Loose]| lay_out(&router, wires, DOWN, &|| false).unwrap().remove(0);
        assert_eq!(lay(&wires), lay(&wires[..1]));
    }

    // Fed together, these used to wedge against each other at 218 N mm.
    #[test]
    fn different_gauges_lie_side_by_side_on_the_bench() {
        let mut g = Graph::new();
        let z = g.var(Var::Z);
        let h = g.constant(28.);
        let bench = g.add(z, h);
        let router = open(vec![Arc::new(Tape::new(&g, bench))]);
        let thick = Kind { radius: 0.8, bend: 5., ei: 420., weight: 6. };
        let wires = std::array::from_fn::<_, 5, _>(|i| level(2.54 * i as f64, 90., if i % 2 == 0 { F24 } else { thick }, 130.));
        let mut loom = Loom::new(&router, &wires, &[], DOWN, 0., &|| false).unwrap();
        let settled = finish(&mut loom).unwrap();
        for (wire, path) in wires.iter().zip(&settled.paths) {
            sound(wire, path);
        }
        assert!(rest(&mut loom) < 150.);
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
        assert!(matches!(alone(level(0., 1e9, F24, 2e9), vec![]), Err(Trouble::Long { wire: 0, .. })));
        // One of 500 m between ends near each other is soon known to be too long: no way is looked for as long as that.
        let meters = [level(0., 72., F24, 5e5)];
        assert!(matches!(lay_out(&router, &meters, DOWN, &|| panic!("a way is looked for")), Err(Trouble::Long { wire: 0, length: 5e5, .. })));
        // Laid through a place far off, it is not said to be too short, nor too long: it is let go of that.
        let through = [Loose { stops: vec![Stop::Via([36., 0., 5e4])], ..level(0., 72., F24, 90.) }];
        assert!(matches!(lay_out(&router, &through, DOWN, &|| panic!("a way is looked for")), Err(Trouble::Far { wire: 0, .. })));
        let apart = [level(0., 5e4, F24, 100.)];
        assert!(matches!(lay_out(&router, &apart, DOWN, &|| panic!("a way is looked for")), Err(Trouble::Short(0, 50008., 100.))));
        let many: Vec<Loose> = (0..400).map(|i| level(3. * i as f64, 1000., F24, 1100.)).collect();
        assert!(matches!(settle(&router, &many, &[], DOWN, 0.).map(|_| ()), Err(Trouble::Many)));
    }

    /// The same obstacle and distance at every node we use, including ties and obstacles in the margin.
    /// A detour beyond those nodes starts again on the full lattice.
    #[test]
    fn a_window_of_the_lattice_gives_the_same_way() {
        let wire = level(0., 20., F24, 44.);
        let room = bounds(&wire.through()).map(|b| I::new(b.lo - ABOUT_BENDS * F24.bend, b.hi + ABOUT_BENDS * F24.bend));
        let router = open(vec![block([9., -8., -8.], [11., 8., 8.], 1.), block([5., 5., -1.], [10., 6., 1.], 1.)]);
        let build = |narrow| Space::new(&router, &[&wire], room, &|| false, narrow).unwrap();
        let (part, full) = (build(true), build(false));
        assert!(part.clear.len() < full.clear.len());
        let [x, y, z] = part.n.map(|n| part.margin..n as i64 - part.margin);
        assert!(part.index(part.node([0.; 3])).is_ok());
        for i in x {
            for j in y.clone() {
                for k in z.clone() {
                    let p = [i, j, k];
                    assert_eq!(part.clear[part.index(p).unwrap()], full.clear[full.index(p).unwrap()]);
                }
            }
        }
        let way = |space| laid(&wire, DOWN, Some((&router, space)), &|| false);
        assert!(matches!(way(&part), Err(Miss::Outside)));
        assert_eq!(lay_out(&router, std::slice::from_ref(&wire), DOWN, &|| false).unwrap()[0], way(&full).unwrap());
    }

    /// One of a given length that no curve within its bend is, among parts: told by its ends, and no way is looked for.
    #[test]
    fn one_that_cannot_turn_looks_for_no_way() {
        let router = open(vec![block([-20., -20., -30.], [80., 20., -10.], 1.)]);
        let aside = |length| Loose { b: port([30., 20., 0.], [-1., 0., 0.], 4.), kind: Kind { bend: 17.5, ..F24 }, ..level(0., 0., F24, length) };
        let refused =
            |wires: &[Loose]| super::settle(&router, wires, &[], DOWN, 0., &|| panic!("a way is looked for"), 1, |_, _| {}, |_| false, false).map(|_| ()).unwrap_err().trouble;
        assert!(matches!(refused(&[aside(45.)]), Trouble::Turn(0, 45.)));
        assert!(matches!(refused(&[level(9., 72., F24, 90.), aside(45.)]), Trouble::Turn(1, 45.)));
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
        // Nor does a short one go through what it ends beside, though it is out of it at both ends.
        let short = |beside: f64| {
            let wire = Loose { a: port([0.; 3], [1., 0., 0.], 1.), b: port([3., 0., 0.], [-1., 0., 0.], 1.), enters: vec![(0, 2.), (0, -2.)], ..level(0., 0., F24, 3.) };
            alone(wire, vec![block([1., beside, -2.], [2., 4., 2.], 1.)])
        };
        assert!(short(F24.radius).is_ok());
        for into in [-2., 0., 0.9 * F24.radius] {
            assert!(matches!(short(into), Err(Trouble::Buried(0, 0))), "{into}");
        }
    }

    /// A plate of this span along x with a round hole on that axis.
    fn bored(hole: f64, x: [f64; 2]) -> Arc<Tape> {
        let mut g = Graph::new();
        let [vx, vy, vz] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let (yy, zz) = (g.mul(vy, vy), g.mul(vz, vz));
        let rr = g.add(yy, zz);
        let r = g.un(UnOp::Sqrt, rr);
        let (hole, lo, hi) = (g.constant(hole), g.constant(x[0]), g.constant(x[1]));
        let (f, a, b) = (g.sub(hole, r), g.sub(lo, vx), g.sub(vx, hi));
        let f = g.max(f, a);
        let f = g.max(f, b);
        Arc::new(Tape::new(&g, f))
    }

    /// On the line down the middle of a bore its wall is as near one side as another, and it is near all the same: a wire with
    /// room to spare stays in it, and one too thick for it is refused.
    #[test]
    fn a_wire_on_the_middle_of_a_bore_meets_its_wall() {
        let line = |radius: f64, slack: f64| Loose {
            a: port([0.; 3], [1., 0., 0.], 4.),
            b: port([100., 0., 0.], [-1., 0., 0.], 4.),
            kind: Kind { radius, ..F24 },
            length: Cut::To(100. + slack),
            stops: vec![],
            enters: vec![],
        };
        for slack in [0., 1e-6, 0.001, 0.1, 1.] {
            let w = line(0.63, slack);
            let path = alone(w.clone(), vec![bored(1.5, [-10., 110.])]).unwrap_or_else(|e| panic!("{slack}: {e:?}"));
            sound(&w, &path);
            assert!(dotted(&path, 0.2).iter().all(|p| libm::hypot(p[1], p[2]) < 1.5 - 0.63 + 1e-3), "{slack}");
        }
        for (radius, slack) in [(1.6, 0.), (1.6, 0.01), (1.505, 0.), (1.505, 1.)] {
            let no = alone(line(radius, slack), vec![bored(1.5, [30., 70.])]);
            assert!(no.is_err(), "{radius} {slack} is in a bore of 1.5");
        }
    }

    /// Straight, or longer by a hair, a wire lies: in the open, along its weight and across it, and through a tube it just
    /// goes into, though the way round that has more room. With more than it can take up in there it is wedged, not too short.
    #[test]
    fn a_wire_as_long_as_its_way_or_a_hair_longer_lies_straight() {
        let kind = Kind { radius: 2.1, bend: 21., ei: 3000., weight: 30. };
        let line = |slack: f64| Loose {
            a: port([0.; 3], [1., 0., 0.], 2.1),
            b: port([100., 0., 0.], [-1., 0., 0.], 2.1),
            kind,
            length: Cut::To(100. + slack),
            stops: vec![],
            enters: vec![],
        };
        for down in [DOWN, [-1., 0., 0.]] {
            for slack in [0., 1e-7, 1e-6, 1e-4, 0.005, 0.02, 0.2] {
                let laid = settle(&open(vec![]), &[line(slack)], &[], down, 0.).unwrap_or_else(|e| panic!("{down:?} {slack}: {e:?}"));
                sound(&line(slack), &laid.paths[0]);
            }
        }
        let mut g = Graph::new();
        let [x, y, z] = [Var::X, Var::Y, Var::Z].map(|v| g.var(v));
        let (yy, zz) = (g.mul(y, y), g.mul(z, z));
        let rr = g.add(yy, zz);
        let r = g.un(UnOp::Sqrt, rr);
        let sides = [(2.8, r), (25., x)].map(|(n, v)| (g.constant(n), v)).map(|(n, v)| g.sub(n, v));
        let far = [(8., r), (90., x)].map(|(n, v)| (g.constant(n), v)).map(|(n, v)| g.sub(v, n));
        let tube = sides.into_iter().chain(far).reduce(|a, b| g.max(a, b)).unwrap();
        let tube = Arc::new(Tape::new(&g, tube));
        for slack in [0., 1e-4, 0.02, 0.2] {
            let path = alone(line(slack), vec![tube.clone()]).unwrap_or_else(|e| panic!("{slack}: {e:?}"));
            assert!(dotted(&path, 0.5).iter().all(|p| libm::hypot(p[1], p[2]) < 3.), "{slack}: it goes round");
        }
        let no = alone(line(4.), vec![tube]);
        assert!(matches!(no, Err(Trouble::Wedged(0, more)) if (more - 4.).abs() < 1e-9), "{no:?}");
    }
}
