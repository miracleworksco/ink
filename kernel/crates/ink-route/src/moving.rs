//! A cable whose ends move is one cable, followed from pose to pose. Each
//! pose is laid out from the last, so its slack stays on the side it was.
//! The poses' joints are then joined by polynomials in what moves it, and
//! between two joints the cable is a pair of tangent arcs: at every moment
//! an unbroken run of arcs from port to port. What the arcs of a still cable
//! have by construction is proven of these over every interval of the
//! motion, never sampled: their length to a hundredth or two of a
//! millimetre, their bend, and their clearance.
mod free;
mod series;
mod travel;
use super::slack::{ROUNDS, Rods, SUB, Span, Why, path_length, reach, rolled, twist_from};
use super::*;
pub use free::{Free, Gravity, Live, Portion, Run, RunError, Unproven, Unsettled, cores, follow_groups, follow_runs, live_runs};
use ink_core::eval::span_mid;
use interval::{add_o, add_up, div_o, hull, mag, mul_o, mul_up, sub_o};
use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};
pub use travel::{Reach, Travel};

/// Each stretch of the motion is a polynomial of this degree.
const DEGREE: usize = 8;
/// How far a drawn conductor may be from the length it is cut to, mm.
pub const OFF: f64 = 0.02;
/// Poses are laid out a little inside the bend limit, which the arcs
/// between them are then held to.
const EASE: f64 = 1.01;
/// The narrowest stretch, as a share of the motion: a cable not smooth over
/// one jumps there.
const NARROW: f64 = 1. / 512.;
const STRETCHES: usize = 96;
/// Motions between these have a rate that is a number, in full, over every
/// stretch of them.
pub const LONG: [f64; 2] = [1e-140, 1e307];
/// A conductor's arcs, the fewest first: each costs the viewer two pieces to
/// draw at every moment, and a cable pressed close to its bend limit or an
/// obstacle can need more to follow it.
const ARCS: [usize; 2] = [12, 24];

/// What moves a cable: t, or the param a viewer sweeps. `at` is where the
/// model loads, `tol` how far about its value obstacles read it, where it is
/// a param with a tolerance: from 0 or less to 0 or more, as they are drawn
/// at the value.
#[derive(Clone, Debug)]
pub struct Drive {
    pub var: Var,
    pub lo: f64,
    pub hi: f64,
    pub at: f64,
    pub tol: (f64, f64),
}

impl Drive {
    fn at(&self, still: &Ctx, u: f64) -> Ctx {
        let mut c = still.clone();
        match self.var {
            Var::Param(k) => c.params[k as usize] = u,
            _ => c.t = u,
        }
        c
    }

    /// Over [a, b], what else `still` ranges over ranged still.
    fn over(&self, still: &Ctx, a: f64, b: f64) -> Ctx {
        match self.var {
            Var::Param(k) => still.with_band(k, (a, b)),
            _ => Ctx { t_span: Some((a, b)), ..self.at(still, span_mid((a, b))) },
        }
    }

    /// Where the obstacles may be while it is in [a, b].
    fn around(&self, still: &Ctx, a: f64, b: f64) -> Ctx {
        let (a, b) = if self.tol == (0., 0.) { (a, b) } else { (interval::add_dir(a, self.tol.0, false), interval::add_dir(b, self.tol.1, true)) };
        if a == b { self.at(still, a) } else { self.over(still, a, b) }
    }
}

/// The middle of [a, b], no less than how far its ends are from it, and
/// whether a number lies between them to halve it at.
fn halved(a: f64, b: f64) -> (f64, f64, bool) {
    let mid = span_mid((a, b));
    (mid, (b - mid).max(mid - a).next_up(), a < mid && mid < b)
}

/// The most the row of a port may lean off square to its exit as it moves,
/// as the cosine between them: a ribbon's edge is then 1e-11 mm out.
const SQUARE: f64 = 1e-6;

/// Where in the motion a port is not shown to keep its row square to its
/// exit, if anywhere, and what is wrong there.
fn leans(end: &End, which: usize, drive: &Drive, still: &Ctx) -> Option<Lost> {
    use rayon::prelude::*;
    fn within(end: &End, which: usize, drive: &Drive, still: &Ctx, a: f64, b: f64) -> Option<Lost> {
        let (mid, half, more) = halved(a, b);
        let mut c = Over;
        let [_, exit, row] = end.jets(&drive.over(still, a, b), half).map(|v| v.map(|x| c.jet(x.v, x.m, x.d)));
        let (exit, row) = (c.unit(exit), c.unit(row));
        let lean = c.dot(exit, row);
        if mag(lean.v) <= SQUARE {
            None
        } else if lean.m.lo > SQUARE || lean.m.hi < -SQUARE {
            Some(Lost { at: mid, why: Loss::Leans(which) })
        } else if !more || half < 1e-10 * (drive.hi - drive.lo) {
            Some(Lost { at: mid, why: Loss::Jumps })
        } else {
            within(end, which, drive, still, a, mid).or_else(|| within(end, which, drive, still, mid, b))
        }
    }
    cells(drive.lo, drive.hi, 64).into_par_iter().find_map_first(|(a, b)| within(end, which, drive, still, a, b))
}

/// [a, b] in `n` intervals. Each ends on the very number the next starts on:
/// every moment is in one.
fn cells(a: f64, b: f64, n: usize) -> Vec<(f64, f64)> {
    let edge = |i: usize| if i == n { b } else { (a + (b - a) * (i as f64 / n as f64)).min(b) };
    (0..n).map(|i| (edge(i), edge(i + 1))).collect()
}

/// A cable's port as formulas of the drive: point, exit, row.
#[derive(Clone)]
pub struct End {
    pub nodes: [[NodeId; 3]; 3],
    pub lead: f64,
    tapes: Vec<Tape>,
}

impl End {
    pub fn new(g: &Graph, nodes: [[NodeId; 3]; 3], lead: f64) -> End {
        End { nodes, lead, tapes: nodes.iter().flatten().map(|&n| Tape::new(g, n)).collect() }
    }

    pub fn port(&self, ctx: &Ctx) -> Port {
        let [point, exit, row] = std::array::from_fn(|i| std::array::from_fn(|j| eval_point(&self.tapes[3 * i + j], ctx, [0.0; 3])));
        Port { point, exit: unit(exit), lead: self.lead, row: unit(row) }
    }

    /// Its numbers over an interval of the drive, `half` from its middle to its ends.
    fn jets(&self, over: &Ctx, half: f64) -> [[Jet; 3]; 3] {
        let mid = over.point();
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let t = &self.tapes[3 * i + j];
                let inputs = ink_core::eval::Inputs::of([t], over);
                let here = [I::point(0.0); 3];
                let (v, d) = ink_core::eval::eval_interval_rates(t, over, here, &inputs);
                Jet { v, m: eval::eval_interval(t, &mid, here, None), d: d.first().map_or(I::point(0.0), |&d| mul_o(d, I::point(half))) }
            })
        })
    }
}

/// Arithmetic a cable's arcs are made of: of intervals of the motion with
/// their rates, and of formulas. One text gives both, so what is proven is
/// what is drawn.
trait Calc {
    type N: Copy;
    fn lit(&mut self, x: f64) -> Self::N;
    fn add(&mut self, a: Self::N, b: Self::N) -> Self::N;
    fn sub(&mut self, a: Self::N, b: Self::N) -> Self::N;
    fn mul(&mut self, a: Self::N, b: Self::N) -> Self::N;
    fn div(&mut self, a: Self::N, b: Self::N) -> Self::N;
    fn sqrt(&mut self, a: Self::N) -> Self::N;
    /// atan(sqrt q) / sqrt q: half an arc's turn by its tangent.
    fn slew(&mut self, q: Self::N) -> Self::N;

    fn plus(&mut self, a: [Self::N; 3], b: [Self::N; 3]) -> [Self::N; 3] {
        std::array::from_fn(|i| self.add(a[i], b[i]))
    }
    fn less(&mut self, a: [Self::N; 3], b: [Self::N; 3]) -> [Self::N; 3] {
        std::array::from_fn(|i| self.sub(a[i], b[i]))
    }
    fn times(&mut self, a: [Self::N; 3], s: Self::N) -> [Self::N; 3] {
        a.map(|x| self.mul(x, s))
    }
    fn dot(&mut self, a: [Self::N; 3], b: [Self::N; 3]) -> Self::N {
        let [x, y, z] = std::array::from_fn(|i| self.mul(a[i], b[i]));
        let s = self.add(x, y);
        self.add(s, z)
    }
    fn unit(&mut self, a: [Self::N; 3]) -> [Self::N; 3] {
        let s = self.dot(a, a);
        let n = self.sqrt(s);
        a.map(|x| self.div(x, n))
    }
}

fn slew(q: f64) -> f64 {
    if q < 0.02 { 1. - q * (1. / 3. - q * (1. / 5. - q * (1. / 7. - q * (1. / 9. - q * (1. / 11. - q / 13.))))) } else { libm::atan(q.sqrt()) / q.sqrt() }
}

fn slew_rate(q: f64) -> f64 {
    if q < 0.02 { -1. / 3. + q * (2. / 5. - q * (3. / 7. - q * (4. / 9. - q * (5. / 11. - q * 6. / 13.)))) } else { (1. / (1. + q) - slew(q)) / (2. * q) }
}

/// A number over an interval of the motion: all it takes, what it is at the
/// middle, and all its rate takes, by half the interval. By the drive's own
/// unit a rate can be too small or large to square: 1e-178 mm a second over
/// 1e180 s is a long way.
#[derive(Clone, Copy, Debug)]
struct Jet {
    v: I,
    m: I,
    d: I,
}

struct Over;

impl Over {
    /// Met with the mean value form: no further from the middle than the rate goes.
    fn jet(&self, v: I, m: I, d: I) -> Jet {
        let far = mul_o(d, I::new(-1., 1.));
        Jet { v: interval::meet(v, add_o(m, far)), m, d }
    }
}

impl Calc for Over {
    type N = Jet;
    fn lit(&mut self, x: f64) -> Jet {
        Jet { v: I::point(x), m: I::point(x), d: I::point(0.) }
    }
    fn add(&mut self, a: Jet, b: Jet) -> Jet {
        self.jet(add_o(a.v, b.v), add_o(a.m, b.m), add_o(a.d, b.d))
    }
    fn sub(&mut self, a: Jet, b: Jet) -> Jet {
        self.jet(sub_o(a.v, b.v), sub_o(a.m, b.m), sub_o(a.d, b.d))
    }
    fn mul(&mut self, a: Jet, b: Jet) -> Jet {
        self.jet(mul_o(a.v, b.v), mul_o(a.m, b.m), add_o(mul_o(a.d, b.v), mul_o(a.v, b.d)))
    }
    fn div(&mut self, a: Jet, b: Jet) -> Jet {
        let q = div_o(a.v, b.v);
        if b.v.lo <= 0. && b.v.hi >= 0. {
            return Jet { v: I::ENTIRE, m: I::ENTIRE, d: I::ENTIRE };
        }
        self.jet(q, div_o(a.m, b.m), div_o(sub_o(a.d, mul_o(q, b.d)), b.v))
    }
    fn sqrt(&mut self, a: Jet) -> Jet {
        if !(a.v.lo > 0.) {
            return Jet { v: I::ENTIRE, m: I::ENTIRE, d: I::ENTIRE };
        }
        let v = interval::un(UnOp::Sqrt, a.v);
        self.jet(v, interval::un(UnOp::Sqrt, a.m), div_o(a.d, mul_o(I::point(2.), v)))
    }
    fn slew(&mut self, q: Jet) -> Jet {
        // It falls from 1 as q grows, ever slower. The pad is over its rounding.
        let of = |q: I| I::new(slew(q.hi.max(0.)) - 1e-13, slew(q.lo.max(0.)) + 1e-13);
        let rate = I::new(slew_rate(q.v.lo.max(0.)) - 1e-12, slew_rate(q.v.hi.max(0.)) + 1e-12);
        if !q.v.is_finite() {
            return Jet { v: I::new(0., 1.), m: I::new(0., 1.), d: I::ENTIRE };
        }
        self.jet(of(q.v), of(q.m), mul_o(q.d, rate))
    }
}

impl Calc for Graph {
    type N = NodeId;
    fn lit(&mut self, x: f64) -> NodeId {
        self.constant(x)
    }
    fn add(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.bin(BinOp::Add, a, b)
    }
    fn sub(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.bin(BinOp::Sub, a, b)
    }
    fn mul(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.bin(BinOp::Mul, a, b)
    }
    fn div(&mut self, a: NodeId, b: NodeId) -> NodeId {
        self.bin(BinOp::Div, a, b)
    }
    fn sqrt(&mut self, a: NodeId) -> NodeId {
        self.un(UnOp::Sqrt, a)
    }
    fn slew(&mut self, q: NodeId) -> NodeId {
        // 1e-18 under the root keeps a straight arc's from 0 / 0, moving it 3e-19.
        let (least, one) = (self.constant(1e-18), self.constant(1.));
        let q = self.bin(BinOp::Add, q, least);
        let s = self.un(UnOp::Sqrt, q);
        let a = self.bin(BinOp::Atan2, s, one);
        self.bin(BinOp::Div, a, s)
    }
}

/// A joint of a conductor: where it is and its unit tangent.
#[derive(Clone, Copy)]
struct Joint<N> {
    at: [N; 3],
    along: [N; 3],
}

/// An arc from a, along the unit t and curving by k (1 / radius long,
/// toward the centre), to b along u. `apex` is where its end tangents meet,
/// `lean` the squared tangent of half its turn. Straight where k is 0.
#[derive(Clone, Copy)]
struct Bow<N> {
    a: [N; 3],
    t: [N; 3],
    k: [N; 3],
    b: [N; 3],
    u: [N; 3],
    apex: [N; 3],
    lean: N,
    length: N,
}

/// The two arcs with tangents of one length that join two joints smoothly.
fn bows<C: Calc>(c: &mut C, p: Joint<C::N>, q: Joint<C::N>) -> [Bow<C::N>; 2] {
    let v = c.less(q.at, p.at);
    let (s, w) = (c.plus(p.along, q.along), c.less(p.along, q.along));
    let (vs, vv, ww) = (c.dot(v, s), c.dot(v, v), c.dot(w, w));
    // |v - e (t0 + t1)| = 2 e: the tangent length e that lets the arcs meet.
    let (vs2, more) = (c.mul(vs, vs), c.mul(ww, vv));
    let root = c.add(vs2, more);
    let root = c.sqrt(root);
    let root = c.add(vs, root);
    let e = c.div(vv, root);
    let (out, back) = (c.times(p.along, e), c.times(q.along, e));
    let (c0, c1) = (c.plus(p.at, out), c.less(q.at, back));
    let half = c.lit(0.5);
    let sum = c.plus(c0, c1);
    let j = c.times(sum, half);
    let way = c.less(c1, c0);
    let per = c.div(half, e);
    let tj = c.times(way, per);
    let mut bow = |a: [C::N; 3], t: [C::N; 3], b: [C::N; 3], u: [C::N; 3], apex: [C::N; 3]| {
        let v = c.less(b, a);
        let (vv, vt) = (c.dot(v, v), c.dot(v, t));
        let two = c.lit(2.);
        let per = c.div(two, vv);
        let fore = c.times(t, vt);
        let off = c.less(v, fore);
        let k = c.times(off, per);
        let (d, s) = (c.less(t, u), c.plus(t, u));
        let (dd, ss) = (c.dot(d, d), c.dot(s, s));
        let lean = c.div(dd, ss);
        let turn = c.slew(lean);
        let e2 = c.mul(e, two);
        let length = c.mul(e2, turn);
        Bow { a, t, k, b, u, apex, lean, length }
    };
    [bow(p.at, p.along, j, tj, c0), bow(j, tj, q.at, q.along, c1)]
}

/// Where a conductor leaves its port: its pin, and the joint its lead ends on.
fn tip<C: Calc>(c: &mut C, [point, exit, row]: [[C::N; 3]; 3], offset: f64, lead: f64, far: bool) -> ([C::N; 3], Joint<C::N>) {
    let (exit, row) = (c.unit(exit), c.unit(row));
    let (offset, lead) = (c.lit(offset), c.lit(lead));
    let (aside, out) = (c.times(row, offset), c.times(exit, lead));
    let pin = c.plus(point, aside);
    let at = c.plus(pin, out);
    let back = c.lit(-1.);
    (pin, Joint { at, along: if far { c.times(exit, back) } else { exit } })
}

/// A stretch of the motion: each conductor's joints between its leads,
/// their numbers' Chebyshev coefficients in turn. A joint is its place and
/// tangent and, for a lone path, its row; then comes the whole roll.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Stretch {
    a: f64,
    b: f64,
    wires: Vec<Vec<[f64; DEGREE + 1]>>,
}

/// A cable that follows its ports, as kept.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Followed {
    /// Pose from which each direction was followed. This answer is
    /// conditional on that history: friction can keep a different rest
    /// or allow a jump when the same travel starts somewhere else.
    pub loaded_at: f64,
    pub length: f64,
    /// The most any conductor is off its length, and its tightest bend: proven.
    pub off: f64,
    pub bend: f64,
    /// How fast a lone path's row turns along it, at most, per mm.
    pub turn: f64,
    stretches: Vec<Stretch>,
}

/// Where the motion is lost, and why.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Lost {
    pub at: f64,
    pub why: Loss,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Loss {
    /// No layout there.
    Pose(Why),
    /// It has one just before and just after, but goes from one to the
    /// other faster than any smooth motion.
    Jumps,
    /// The row of its port there, the first or the second, is not square to
    /// its exit.
    Leans(usize),
}

/// What does not hold of a stretch at one moment: narrower ones may.
struct Miss {
    at: f64,
    what: Unproven,
}

/// What holds of an interval: the most a conductor is off its length, its
/// tightest bend, and the most a lone path's row turns per mm.
#[derive(Clone, Copy)]
struct Shown {
    room: [I; 3],
    off: f64,
    bend: f64,
    turn: f64,
}

impl Shown {
    const NONE: Shown = Shown { room: [I { lo: f64::INFINITY, hi: f64::NEG_INFINITY }; 3], off: 0., bend: f64::INFINITY, turn: 0. };

    fn and(self, o: Shown) -> Shown {
        Shown { room: std::array::from_fn(|k| hull(self.room[k], o.room[k])), off: self.off.max(o.off), bend: self.bend.min(o.bend), turn: self.turn.max(o.turn) }
    }
}

struct Pose {
    u: f64,
    centre: Vec<f64>,
    wires: Vec<Vec<f64>>,
    roll: f64,
    twist: f64,
    /// Each conductor's numbers, as a `Stretch` lists their coefficients.
    numbers: Vec<Vec<f64>>,
}

/// A cable to follow: what it is, what moves it, and the way it was cut.
struct Motion<'a> {
    router: &'a Router,
    drive: &'a Drive,
    ends: [&'a End; 2],
    count: usize,
    pitch: f64,
    length: f64,
}

struct Follower<'a> {
    motion: Motion<'a>,
    bias: V3,
    /// Which way its slack bows (`Router::loads`), and whether that way
    /// holds still in space: it turns with the span only where it can do so
    /// throughout without spinning about it.
    bow: usize,
    still: Option<V3>,
    round: i32,
    arcs: usize,
}

impl Router {
    /// An obstacle in this scope, its own motion worked out once.
    fn held_field(&self, f: &Arc<Tape>) -> Arc<Tape> {
        if f.ssa.iter().any(|i| matches!(i.op, tape::Op::Var(Var::T | Var::Param(_)))) { Arc::new(f.held(&self.ctx)) } else { f.clone() }
    }

    /// At the middle we have the whole part again. Only its sign
    /// within reach of this piece matters to the solid test. Keep
    /// the original field for the endpoint and distance tests.
    fn clear_at(&self, field: &Tape, piece: Piece, reach: f64, slots: &mut Vec<I>) -> bool {
        if self.by_solid && eval_point(field, &self.ctx, piece.a) > 0. && eval_point(field, &self.ctx, piece.b) > 0. {
            let values = eval::eval_interval_every(field, &self.ctx, piece.bounds(reach));
            let mut choices = vec![tape::BOTH; field.len()];
            if field.sign_choices(&values, &mut choices) && blockage(&field.simplify(&choices), &self.ctx, piece, reach, SOLID_CELLS, Check::Refine(0.)).is_none() {
                return true;
            }
        }
        self.clear(field, piece, reach, 0., slots)
    }

    fn held(&self, ctx: Ctx) -> Router {
        let mut r = Router { fields: vec![], ctx, ..*self };
        r.fields = self.fields.iter().map(|f| r.held_field(f)).collect();
        r
    }
}

impl Motion<'_> {
    fn ports(&self, u: f64) -> [Port; 2] {
        let ctx = self.drive.at(&self.router.ctx, u);
        self.ends.map(|e| e.port(&ctx))
    }

    fn router_at(&self, u: f64) -> Router {
        Router { bend: self.router.bend * EASE, ..self.router.held(self.drive.around(&self.router.ctx, u, u)) }
    }

    fn lead(&self) -> (f64, f64) {
        (self.ends[0].lead.max(self.router.radius), self.ends[1].lead.max(self.router.radius))
    }

    fn offset(&self, i: usize) -> f64 {
        self.pitch * (i as f64 - (self.count - 1) as f64 / 2.)
    }

    fn span(&self, a: Port, b: Port, offset: f64) -> Span {
        Span::new(a, b, offset, self.lead(), self.length, 0.)
    }

    fn prove(&self, s: &Stretch) -> Result<Shown, Miss> {
        let lines = (0..self.count).map(|w| Line { ends: self.ends, offset: self.offset(w), radius: self.router.radius, bend: self.router.bend, length: self.length }).collect();
        Proof { drive: self.drive, router: self.router, lines, rows: self.count == 1 }.prove(s)
    }
}

fn numbers(s: &Span, k: &[f64], roll: f64, rows: bool) -> Vec<f64> {
    let (walk, n) = (s.rod.walk(k), k.len() / 2);
    let mut out = Vec::new();
    for i in 1..n {
        let [t, x, y] = walk.frames[i * SUB];
        out.extend(s.world(walk.points[i * SUB]));
        out.extend(t);
        if rows {
            let (sin, cos) = libm::sincos(roll * i as f64 / n as f64);
            out.extend(add(scale(x, cos), scale(y, sin)));
        }
    }
    out.push(roll);
    out
}

impl Follower<'_> {
    fn load(&self, [a, b]: [Port; 2]) -> V3 {
        self.still.unwrap_or_else(|| self.motion.router.loads(a, b, self.bias)[self.bow])
    }

    /// The pose the motion is followed from, laid out as a still cable is.
    fn first(&self) -> Result<(Pose, i32), Why> {
        let u = self.motion.drive.at;
        let [a, b] = self.motion.ports(u);
        let router = self.motion.router_at(u);
        let corridor = router.route(a, b, self.motion.count, self.motion.pitch, self.bias);
        let guide = router.guided(a, b, corridor.as_deref(), self.motion.count, self.motion.pitch, self.bias);
        let Rods { centre, wires, roll, round, .. } = router.lay(a, b, &guide, self.motion.count, self.motion.pitch, self.motion.length, self.load([a, b]), 0., self.arcs)?;
        let roll = if self.motion.count > 1 { roll } else { rolled(self.motion.span(a, b, 0.).rod.end(&centre).1, b.row, 0.) };
        Ok((Pose { u, centre, wires, roll, twist: 0.5, numbers: vec![] }, round))
    }

    /// The pose at u, from one near it.
    fn from(&self, u: f64, last: &Pose) -> Result<Pose, Why> {
        use rayon::prelude::*;
        let [a, b] = self.motion.ports(u);
        let router = self.motion.router_at(u);
        let load = self.load([a, b]);
        let centre = self.motion.span(a, b, 0.);
        let spans: Vec<Span> = (0..self.motion.count).map(|i| self.motion.span(a, b, self.motion.offset(i))).collect();
        if spans.iter().chain([&centre]).any(|s| !(s.length > 0.) || !(norm(s.goal.at) < 1. - 1e-9)) {
            return Err(Why::Short);
        }
        let clear = router.radius + router.gap;
        let kc = reach(centre.rod, last.centre.clone(), &centre.goal).ok_or(Why::Reach)?;
        let kc = router.settle(&centre, &kc, self.round, load, clear + self.motion.offset(self.motion.count - 1), None, Some((b.row, last.roll)));
        let walk = centre.rod.walk(&kc);
        let roll = rolled(walk.frames[walk.frames.len() - 1], b.row, last.roll);
        let (ks, twist) = if self.motion.count == 1 {
            (vec![kc.clone()], last.twist)
        } else {
            let (turn, twist) = twist_from(&kc, roll, last.twist);
            let ks: Option<Vec<Vec<f64>>> = (0..self.motion.count)
                .into_par_iter()
                .map(|i| {
                    let place = Router::places(&centre, &walk, &turn, &spans[i], self.motion.offset(i));
                    let k = reach(spans[i].rod, last.wires[i].clone(), &spans[i].goal)?;
                    Some(router.settle(&spans[i], &k, self.round, load, clear, Some(&place), None))
                })
                .collect();
            (ks.ok_or(Why::Reach)?, twist)
        };
        let paths: Vec<Vec<Piece>> = spans.iter().zip(&ks).map(|(s, k)| s.pieces(k)).collect();
        router.checked(&paths, a, b, self.motion.pitch, Some(self.motion.length))?;
        let numbers = spans.iter().zip(&ks).map(|(s, k)| numbers(s, k, roll, self.motion.count == 1)).collect();
        Ok(Pose { u, centre: kc, wires: ks, roll, twist, numbers })
    }

    /// The pose at u, stepped to from the nearest known: in short steps, so
    /// that each starts within reach of the last.
    fn pose(&self, u: f64, poses: &mut Vec<Pose>) -> Result<usize, Lost> {
        let whole = self.motion.drive.hi - self.motion.drive.lo;
        let mut stride = whole / 24.;
        loop {
            let near = (0..poses.len()).min_by(|&i, &j| (poses[i].u - u).abs().total_cmp(&(poses[j].u - u).abs())).expect("the first pose");
            let from = &poses[near];
            if from.u == u && !from.numbers.is_empty() {
                return Ok(near);
            }
            // The motion may be so short that a step along it rounds to none.
            let next = from.u + stride.copysign(u - from.u);
            let to = if (u - from.u).abs() <= stride * 1.0001 || next == from.u { u } else { next };
            match self.from(to, from) {
                Ok(p) if from.u == to => poses[near] = p,
                Ok(p) => poses.push(p),
                Err(_) if stride.min((to - from.u).abs()) > whole * NARROW => stride = 0.5 * stride.min((to - from.u).abs()),
                Err(why) => return Err(Lost { at: to, why: Loss::Pose(why) }),
            }
        }
    }

    /// Follow the whole motion, or say where it is lost.
    fn follow(&self, first: Pose) -> Result<Followed, Lost> {
        let Drive { lo, hi, at, .. } = *self.motion.drive;
        let whole = hi - lo;
        let mut cuts = vec![lo, hi];
        if at - lo > 0.1 * whole && hi - at > 0.1 * whole {
            cuts.insert(1, at);
        }
        let mut todo: Vec<(f64, f64)> = (cuts.windows(2))
            .flat_map(|w| match halved(w[0], w[1]) {
                (m, _, true) if w[1] - w[0] > 0.6 * whole => vec![(w[0], m), (m, w[1])],
                _ => vec![(w[0], w[1])],
            })
            .collect();
        let (mut poses, mut done) = (vec![first], Vec::new());
        self.pose(at, &mut poses)?;
        // A shape may stand there by symmetry alone, as a bow square against
        // a wall does until it is nudged. Step off and back, and it has slid
        // to the side the motion takes it.
        let aside = if hi - at > at - lo { at + whole / 48. } else { at - whole / 48. };
        if let Ok(off) = self.from(aside, &poses[0])
            && let Ok(back) = self.from(at, &off)
        {
            poses = vec![back];
        }
        let mut shown = Shown::NONE;
        let away = |s: &(f64, f64)| (s.0 - at).max(at - s.1).max(0.);
        while !todo.is_empty() {
            // The nearest to where it loads first: each is stepped to from the last.
            let next = (0..todo.len()).min_by(|&i, &j| away(&todo[i]).total_cmp(&away(&todo[j]))).expect("one to do");
            let (a, b) = todo.swap_remove(next);
            let stretch = self.stretch(a, b, &mut poses)?;
            match self.motion.prove(&stretch) {
                Ok(s) => {
                    shown = shown.and(s);
                    done.push(stretch);
                }
                Err(miss) => {
                    let (m, _, more) = halved(a, b);
                    if !more || b - a <= whole * (2. * NARROW) || done.len() + todo.len() >= STRETCHES {
                        let why = match miss.what {
                            Unproven::Part { .. } => Loss::Pose(Why::Blocked),
                            Unproven::Wires => Loss::Pose(Why::Crowded),
                            _ => Loss::Jumps,
                        };
                        return Err(Lost { at: miss.at, why });
                    }
                    todo.extend([(a, m), (m, b)]);
                }
            }
        }
        done.sort_by(|x, y| x.a.total_cmp(&y.a));
        Ok(Followed { loaded_at: at, length: self.motion.length, off: shown.off, bend: shown.bend, turn: shown.turn, stretches: done })
    }

    /// The polynomials through the poses at a stretch's Chebyshev points.
    fn stretch(&self, a: f64, b: f64, poses: &mut Vec<Pose>) -> Result<Stretch, Lost> {
        let mid = span_mid((a, b));
        let at = |j| Stretch::node(a, b, j);
        let from = poses.iter().map(|p| p.u).min_by(|x, y| (x - mid).abs().total_cmp(&(y - mid).abs())).expect("the first pose");
        let mut order: Vec<usize> = (0..=DEGREE).collect();
        order.sort_by(|&i, &j| (at(i) - from).abs().total_cmp(&(at(j) - from).abs()));
        let mut found = [0; DEGREE + 1];
        for j in order {
            found[j] = self.pose(at(j), poses)?;
        }
        Ok(Stretch::fit(a, b, found.map(|i| poses[i].numbers.as_slice())))
    }
}

impl Stretch {
    /// Where a moment is in it, from -1 to 1.
    fn share(&self, at: f64) -> f64 {
        (((at - self.a) - (self.b - at)) / (self.b - self.a)).clamp(-1., 1.)
    }

    fn basis(&self, mid: f64) -> ([f64; DEGREE + 1], [f64; DEGREE + 1]) {
        let x = self.share(mid);
        let (mut t, mut d) = ([1.; DEGREE + 1], [0.; DEGREE + 1]);
        (t[1], d[1]) = (x, 1.);
        for j in 2..=DEGREE {
            t[j] = 2. * x * t[j - 1] - t[j - 2];
            d[j] = 2. * t[j - 1] + 2. * x * d[j - 1] - d[j - 2];
        }
        (t, d)
    }

    fn node(a: f64, b: f64, j: usize) -> f64 {
        let mid = span_mid((a, b));
        match j {
            0 => b,
            DEGREE => a,
            _ => mid + 0.5 * (b - a) * libm::cos(std::f64::consts::PI * j as f64 / DEGREE as f64),
        }
    }

    fn fit(a: f64, b: f64, poses: [&[Vec<f64>]; DEGREE + 1]) -> Self {
        let wires = (0..poses[0].len())
            .map(|w| {
                (0..poses[0][w].len())
                    .map(|i| {
                        std::array::from_fn(|k| {
                            let end = |j: usize| if j == 0 || j == DEGREE { 0.5 } else { 1. };
                            let sum: f64 = (0..=DEGREE).map(|j| end(j) * poses[j][w][i] * libm::cos(std::f64::consts::PI * (j * k % (2 * DEGREE)) as f64 / DEGREE as f64)).sum();
                            2. / DEGREE as f64 * end(k) * sum
                        })
                    })
                    .collect()
            })
            .collect();
        Stretch { a, b, wires }
    }
}

struct Line<'a> {
    ends: [&'a End; 2],
    offset: f64,
    length: f64,
    radius: f64,
    bend: f64,
}

impl Line<'_> {
    fn lead(&self) -> (f64, f64) {
        (self.ends[0].lead.max(self.radius), self.ends[1].lead.max(self.radius))
    }
}

struct Proof<'a> {
    router: &'a Router,
    drive: &'a Drive,
    lines: Vec<Line<'a>>,
    rows: bool,
}

struct Translation {
    shift: [I; 3],
    origin: V3,
    error: f64,
    obstacle: Tape,
}

impl Translation {
    /// The same distance in this frame. Allow for both the origin's
    /// uncertainty at the middle and the rounding of the subtraction.
    fn clear(&self, router: &Router, piece: Piece, gap: f64, stray: f64, reach: f64, slots: &mut Vec<I>) -> bool {
        let round = ROUND * (1. + norm(self.origin) + norm(piece.a) + norm(piece.b) + piece.length());
        let pad = add_o(I::point(self.error), I::point(round));
        let need = add_o(I::point(gap), add_o(I::point(stray), pad)).hi;
        if !(need < reach) {
            return false;
        }
        let local = Piece { a: sub(piece.a, self.origin), b: sub(piece.b, self.origin), arc: piece.arc.map(|(c, a, r, t)| (sub(c, self.origin), a, r, t)) };
        let mut choices = vec![tape::BOTH; self.obstacle.len()];
        eval::eval_interval_plain_in(&self.obstacle, &router.ctx, local.bounds(need), Some(&mut choices), slots).lo > need
            || router.clear(&self.obstacle.simplify(&choices), local, need, stray, slots)
    }
}

/// A moving origin may replace an axis only if *every* read of it,
/// including in a Lipschitz frame, has the form x - X(t). Hold the
/// remaining motion (such as a turn about this origin) over the whole cell.
fn translation(field: &Tape, over: &Ctx, half: f64) -> Option<Translation> {
    use tape::Op;
    if !over.p_spans.is_empty()
        || over.p_spans.has_derivations()
        || !field.forms.is_empty()
        || !field.jumps.is_empty()
        || !field.ssa.iter().any(|i| matches!(i.op, Op::Var(Var::T)))
    {
        return None;
    }
    // The low three bits track uses of unshifted world coordinates.
    // A translated coordinate cannot itself be another axis's offset.
    const TIME: u8 = 8;
    const LOCAL: u8 = 16;
    let mut offsets = [None; 3];
    let mut local = Vec::new();
    let mut reads = Vec::with_capacity(field.len());
    for ins in &field.ssa {
        let (args, n) = ins.args();
        let deps = args[..n].iter().fold(0, |bits, &a| bits | reads[a as usize]);
        reads.push(match ins.op {
            Op::Var(Var::T) => TIME,
            Op::Var(Var::Param(_)) | Op::Const(_) => 0,
            Op::Var(v) => 1 << v.axis()?,
            Op::Bin(BinOp::Sub)
                if reads[ins.b as usize] == TIME
                    && let Op::Var(v) = field.ssa[ins.a as usize].op
                    && let Some(axis) = v.axis() =>
            {
                if offsets[axis].replace(ins.b).is_some_and(|old| old != ins.b) {
                    return None;
                }
                local.push((reads.len(), v));
                LOCAL
            }
            Op::Within(_) if deps != 0 => return None,
            Op::Read | Op::Deriv(_) | Op::CornerReach(..) | Op::Grid(..) => return None,
            _ => deps,
        });
    }
    let root = *reads.last()?;
    if root & LOCAL == 0 {
        return None;
    }
    let mut shift = [I::point(0.); 3];
    let mut centre = [0.; 3];
    let mut error = [0.; 3];
    for (k, offset) in offsets.into_iter().enumerate() {
        let Some(id) = offset else { continue };
        if root & (1 << k) != 0 {
            return None;
        }
        let cone = field.cone(id as usize);
        let inputs = eval::Inputs::of([&cone], over);
        let (value, rate) = eval::eval_interval_rates(&cone, over, [I::point(0.); 3], &inputs);
        shift[k] = mul_o(*rate.first()?, I::point(half));
        let here = eval::eval_interval(&cone, &over.point(), [I::point(0.); 3], None);
        centre[k] = here.mid();
        error[k] = mag(sub_o(here, I::point(centre[k])));
        if !value.is_finite() || !shift[k].is_finite() || !error[k].is_finite() {
            return None;
        }
    }
    // In local coordinates x - X(t) is just x.
    let obstacle = field.with_vars(&local).held(over);
    Some(Translation { shift, origin: centre, error: interval::norm(error), obstacle })
}

impl Proof<'_> {
    const CELLS: usize = 16;

    // A single obstacle's clearance here needs only that field.
    // The halves together need the original fields of every pair
    // still open. The fit and moving ends determine the lengths,
    // bends and pairs of wires, including which were settled here.
    // None of this says how to lay or fit the wire.
    fn remaining_key(&self, s: &Stretch, a: f64, b: f64, clear: &[(usize, Arc<[At]>)]) -> Option<u128> {
        let Proof { router, drive, lines, rows } = self;
        let Router { fields, ctx, radius, gap, bend, by_solid } = router;
        let Drive { var, lo, hi, at, tol } = drive;
        if *var != Var::T || !ctx.p_spans.is_empty() || ctx.p_spans.has_derivations() || ctx.t_span.is_some() || clear.len() == fields.len() {
            return None;
        }
        let mut fp = ink_core::graph::Fingerprint::default();
        let Stretch { a: start, b: end, wires } = s;
        fp.f64(a).f64(b).f64(*start).f64(*end).word(wires.len() as u64);
        for wire in wires {
            fp.word(wire.len() as u64);
            for &v in wire.iter().flatten() {
                fp.f64(v);
            }
        }
        fp.f64(*lo).f64(*hi).f64(*at).f64(tol.0).f64(tol.1);
        fp.f64(*radius).f64(*gap).f64(*bend).word(*by_solid as u64).word(*rows as u64);
        let mut tapes = Vec::new();
        fp.word(lines.len() as u64);
        for Line { ends, offset, length, radius, bend } in lines {
            fp.f64(*offset).f64(*length).f64(*radius).f64(*bend);
            for end in ends {
                fp.f64(end.lead);
                tapes.extend(&end.tapes);
            }
        }
        fp.word(fields.len() as u64).word(clear.len() as u64);
        for (k, arcs) in clear {
            fp.word(*k as u64).word(arcs.len() as u64);
            for &(w, i) in arcs.iter() {
                fp.word(w as u64).word(i as u64);
            }
            tapes.push(fields[*k].as_ref());
        }
        let names = tape::Names::of(&tapes, ctx);
        names.raw(&mut fp);
        for t in tapes {
            t.fingerprint(&mut fp, &names);
        }
        ctx.fingerprint(&mut fp, &names).then_some(fp.value())
    }

    /// The fit often misses its length or bend as it leaves or reaches
    /// a pose. Use the same tightened bounds and midpoints as in cell.
    fn missed_end(&self, s: &Stretch) -> Option<Miss> {
        let parts = cells(s.a, s.b, Self::CELLS);
        for (a, b) in [parts[Self::CELLS - 1], parts[0]] {
            let (mid, half, _) = halved(a, b);
            let over = self.drive.over(&self.router.ctx, a, b);
            let mut drawn = self.drawing(s, mid, half, &over, |_| true).zip(&self.lines);
            if let Some(w) = drawn.position(|(d, line)| {
                let limit = 1. / line.bend;
                d.off.v > OFF && d.off.m > OFF || d.curve.v > limit && d.curve.m > limit
            }) {
                return Some(Miss { at: mid, what: Unproven::Fit(Some(w)) });
            }
        }
        None
    }

    /// Prove a stretch over every moment of it.
    fn prove(&self, s: &Stretch) -> Result<Shown, Miss> {
        use rayon::prelude::*;
        // Each has its own steps to spend: of one purse, who came first would say what is proven.
        let found: Vec<Result<Shown, Miss>> = cells(s.a, s.b, Self::CELLS).into_par_iter().map(|at| self.cell(s, at, None, &mut 0)).collect();
        found.into_iter().try_fold(Shown::NONE, |a, b| b.map(|b| a.and(b)))
    }

    fn cell(&self, s: &Stretch, (a, b): (f64, f64), asked: Option<Asked>, spent: &mut usize) -> Result<Shown, Miss> {
        let initial = *spent == 0;
        let (mid, half, more) = halved(a, b);
        let router = Router { ctx: self.drive.around(&self.router.ctx, a, b), fields: vec![], ..*self.router };
        let miss = |what| Miss { at: mid, what };
        let fit = |wire| miss(Unproven::Fit(Some(wire)));
        // A length or a bend that is still open is asked by series, and how a row turns once.
        let tell = |w: usize| asked.as_ref().is_none_or(|a| a.lengths.contains(&w) || a.bends.contains(&w));
        let mut drawn: Vec<Drawn> = self.drawing(s, mid, half, &self.drive.over(&self.router.ctx, a, b), tell).collect();
        if let Some(asked) = &asked {
            drawn.iter_mut().zip(&asked.turns).for_each(|(d, turn)| d.turn = d.turn.min(*turn));
        }
        // A wide bound can include a zero chord or tangent even when
        // every arc exists. That loses its midpoint too. On the finest
        // fit, divide the proof before taking that for a failed fit.
        let last = !more || half < 1e-5 * (s.b - s.a) || *spent >= 40_000;
        if s.b - s.a <= 2. * NARROW * (self.drive.hi - self.drive.lo)
            && let Some(w) = drawn.iter().position(|d| !d.off.v.is_finite() || !d.curve.v.is_finite() || d.stray.iter().any(|r| !r.is_finite()))
        {
            if last {
                return Err(fit(w));
            }
            *spent += 1;
            let first = self.cell(s, (a, mid), asked.clone(), spent)?;
            return Ok(first.and(self.cell(s, (mid, b), asked, spent)?));
        }
        let mut asked = match asked {
            Some(a) => a,
            None => Asked::near(&drawn, &self.lines, router.gap, self.router.fields.len()).ok_or_else(|| miss(Unproven::Fit(None)))?,
        };
        asked.turns.iter_mut().zip(&drawn).for_each(|(turn, d)| *turn = d.turn);
        let mut shown = Shown::NONE;
        // Its length and bend, of each conductor still asked of.
        asked.lengths.retain(|&w| {
            let o = drawn[w].off;
            shown.off = shown.off.max(if o.v <= OFF { o.v } else { 0. });
            o.v > OFF
        });
        asked.bends.retain(|&w| {
            let k = drawn[w].curve;
            let fits = k.v <= 1. / self.lines[w].bend;
            shown.bend = shown.bend.min(if fits { 1. / k.v } else { f64::INFINITY });
            !fits
        });
        if let Some(w) = asked.lengths.iter().copied().find(|&w| drawn[w].off.m > OFF).or_else(|| asked.bends.iter().copied().find(|&w| drawn[w].curve.m > 1. / self.lines[w].bend))
        {
            return Err(fit(w));
        }
        let clear = |w: usize| self.lines[w].radius + router.gap;
        // Pieces less than half a turn apart along one wire cannot meet.
        let apart = |&((w, i), (x, j)): &(At, At), moving: bool| {
            let (p, q) = (&drawn[w], &drawn[x]);
            let local = if w == x { std::f64::consts::PI * self.lines[w].bend * 0.999 - (q.starts[j] - p.starts[i + 1]) } else { 0. };
            let gap = self.lines[w].radius + self.lines[x].radius + if w == x { 0. } else { router.gap };
            // What the two do alike brings neither nearer the other.
            let stray = || {
                let shared = Swing::shared(&p.swings[i], &q.swings[j]);
                add_up(p.swings[i].stray(shared), q.swings[j].stray(shared))
            };
            let reach = if moving { add_up(gap, add_up(p.stray[i], q.stray[j]).min(stray())) } else { gap };
            super::parted(p.pieces[i], q.pieces[j], reach, local, 26, true)
        };
        asked.pairs.retain(|x| !apart(x, true));
        let mut slots = Vec::new();
        let mut choices = Vec::new();
        // At the start all fields share the same list of arcs. Later
        // lists only shrink, in order. Enclose the whole list just once.
        let count = drawn.iter().map(|d| d.pieces.len()).sum::<usize>();
        let mut whole = None;
        asked.clear.retain_mut(|(field, arcs)| {
            let enclose = || {
                let bounds = arcs
                    .iter()
                    .map(|&(w, i)| drawn[w].pieces[i].bounds(clear(w) + drawn[w].stray[i]))
                    .reduce(|a, b| std::array::from_fn(|k| hull(a[k], b[k])))
                    .expect("a piece asked of");
                let most = arcs.iter().map(|&(w, i)| clear(w) + drawn[w].stray[i]).fold(0., f64::max);
                (bounds, most)
            };
            let (bounds, most) = if arcs.len() == count { *whole.get_or_insert_with(enclose) } else { enclose() };
            // Only the proven pairs carry over. Hold the original field
            // again on this interval before simplifying it over these arcs.
            // Bound the part by its rates over the interval before checking
            // the arcs. Otherwise a shared rotation can move distant parts
            // into the box just by counting the same motion several times.
            let original = &self.router.fields[*field];
            let f = if router.ctx.t_span.is_some() && !original.stands(&router.ctx) { Arc::new(original.held_in(&router.ctx)) } else { router.held_field(original) };
            choices.clear();
            choices.resize(f.len(), tape::BOTH);
            if eval::eval_interval_plain_in(&f, &router.ctx, bounds, Some(choices.as_mut_slice()), &mut slots).lo > most {
                return false;
            }
            // When one obstacle changes, the others may still face
            // exactly the same fit. Keep only the list this one field
            // leaves open. The time subdivision and its budget are shared
            // across all fields and must still run in order. At most
            // 32,768 lists of 64 pairs hold 32 MiB of indices.
            static LEFT: LazyLock<Mutex<HashMap<u128, Arc<[At]>>>> = LazyLock::new(Default::default);
            let kept = || LEFT.lock().unwrap_or_else(|e| e.into_inner());
            let mut key = None;
            let f = f.simplify(&choices);
            let mut frame = None;
            let mut left = Vec::new();
            for &(w, i) in arcs.iter() {
                let (piece, reach) = (drawn[w].pieces[i], clear(w) + drawn[w].stray[i]);
                choices.clear();
                choices.resize(f.len(), tape::BOTH);
                if eval::eval_interval_plain_in(&f, &router.ctx, piece.bounds(reach), Some(choices.as_mut_slice()), &mut slots).lo > reach {
                    continue;
                }
                // Most broad boxes need no individual clearance proof.
                if initial && count <= 64 && key.is_none() {
                    key = self.remaining_key(s, a, b, &[(*field, arcs.clone())]);
                    if let Some(key) = key
                        && let Some(found) = kept().get(&key)
                    {
                        *arcs = found.clone();
                        return !arcs.is_empty();
                    }
                }
                // After the first pass has reduced the list, try to prove
                // clearance from the moving origin of the obstacle. Its
                // rotation and any other motion still have to clear it.
                // Only the distance to this part changes frame.
                if !last
                    && arcs.len() < count
                    && self.drive.var == Var::T
                    && self.drive.tol == (0., 0.)
                    && let Some(local) = frame.get_or_insert_with(|| translation(&self.router.fields[*field], &router.ctx, half))
                {
                    let stray = drawn[w].swings[i].stray(local.shift);
                    if local.clear(&router, piece, clear(w), stray, reach, &mut slots) {
                        continue;
                    }
                }
                // At the last subdivision try the full clearance proof, including flush cuts.
                let motion = if last { 0. } else { drawn[w].stray[i] };
                if !router.clear(&f.simplify(&choices), piece, reach, motion, &mut slots) {
                    left.push((w, i));
                }
            }
            if left.len() != arcs.len() {
                *arcs = left.into();
            }
            if let Some(key) = key {
                let mut lists = kept();
                if lists.len() >= 32_768 {
                    lists.clear();
                }
                lists.insert(key, arcs.clone());
            }
            !arcs.is_empty()
        });
        if asked.done() {
            for (d, line) in drawn.iter().zip(&self.lines) {
                let r = add_o(I::point(loose::reach_of(line.radius)), I::point(router.gap)).hi;
                for (axis, x) in shown.room.iter_mut().zip(d.room) {
                    *axis = hull(*axis, add_o(x, I::new(-r, r)));
                }
            }
            shown.turn = drawn.iter().map(|d| d.turn).fold(0., f64::max);
            return Ok(shown);
        }
        // Too wide an interval, or not so at all: its middle alone says.
        *spent += 1;
        if !more || half < 2e-3 * (s.b - s.a) || *spent > 4000 {
            if !asked.clear.is_empty() {
                let point = Router { ctx: self.drive.around(&self.router.ctx, mid, mid), fields: vec![], ..*self.router };
                for (part, arcs) in &asked.clear {
                    let f = point.held_field(&self.router.fields[*part]);
                    for &(wire, i) in arcs.iter() {
                        if !point.clear_at(&f, drawn[wire].pieces[i], clear(wire), &mut slots) {
                            return Err(miss(Unproven::Part { wire, part: *part }));
                        }
                    }
                }
            }
            if !asked.pairs.iter().all(|x| apart(x, false)) {
                return Err(miss(Unproven::Wires));
            }
            if last {
                return Err(match (asked.clear.first(), asked.pairs.is_empty()) {
                    (Some((part, arcs)), _) => miss(Unproven::Part { wire: arcs[0].0, part: *part }),
                    (_, false) => miss(Unproven::Wires),
                    _ => fit(*asked.lengths.first().or(asked.bends.first()).expect("an open length or bend")),
                });
            }
        }
        // Only an initial cell has its own budget. Reusing a half would
        // leave more steps for its sibling and could turn a miss into a pass.
        let key = if initial { self.remaining_key(s, a, b, &asked.clear) } else { None };
        static SHOWN: Mutex<VecDeque<(u128, Shown)>> = Mutex::new(VecDeque::new());
        let kept = || SHOWN.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = key
            && let Some((_, found)) = kept().iter().find(|(k, _)| *k == key)
        {
            return Ok(*found);
        }
        let first = self.cell(s, (a, mid), Some(asked.clone()), spent)?;
        let result = shown.and(first).and(self.cell(s, (mid, b), Some(asked), spent)?);
        if let Some(key) = key {
            let mut cells = kept();
            if cells.len() >= STRETCHES * Self::CELLS {
                cells.pop_front();
            }
            cells.push_back((key, result));
        }
        Ok(result)
    }

    /// Each conductor at the middle of an interval, and how far it strays over it.
    fn drawn(&self, s: &Stretch, mid: f64, half: f64, over: &Ctx) -> Vec<Drawn> {
        self.drawing(s, mid, half, over, |_| false).collect()
    }

    fn drawing(&self, s: &Stretch, mid: f64, half: f64, over: &Ctx, tell: impl Fn(usize) -> bool) -> impl Iterator<Item = Drawn> {
        let (t, d) = s.basis(mid);
        // Its rate by half the interval, as a jet's.
        let r = 2. * (half / (s.b - s.a));
        let mut c = Over;
        // T_j'' is at most j^2 (j^2 - 1) / 3 on [-1, 1].
        let jet = move |c: &Over, k: &[f64; DEGREE + 1]| {
            let sum = |t: &[f64; DEGREE + 1]| k.iter().zip(t).map(|(k, t)| k * t).sum::<f64>();
            let size: f64 = k.iter().map(|k| k.abs()).sum();
            let second: f64 = k.iter().enumerate().map(|(j, k)| k.abs() * ((j * j) as f64 * ((j * j) as f64 - 1.) / 3.)).sum::<f64>() * r * r;
            let (m, d) = (sum(&t), sum(&d) * r);
            let (e, de) = (1e-14 * size, 1e-12 * size * r + second);
            c.jet(I::ENTIRE, I::new(m - e, m + e), I::new(d - de, d + de))
        };
        let per = if self.rows { 9 } else { 6 };
        self.lines.iter().enumerate().map(move |(w, line)| {
            let ends = line.ends.map(|e| e.jets(over, half));
            let lead = line.lead();
            let (pin_a, first) = tip(&mut c, ends[0], line.offset, lead.0, false);
            let (pin_b, last) = tip(&mut c, ends[1], line.offset, lead.1, true);
            let numbers = &s.wires[w];
            let (mut joints, mut rows) = (vec![first], vec![c.unit(ends[0][2])]);
            for k in numbers[..numbers.len() - 1].chunks(per) {
                let three = |i: usize| std::array::from_fn(|x| jet(&c, &k[i + x]));
                let (at, along) = (three(0), three(3));
                let row = (per == 9).then(|| three(6));
                joints.push(Joint { at, along: c.unit(along) });
                rows.extend(row.map(|r| c.unit(r)));
            }
            joints.push(last);
            rows.push(c.unit(ends[1][2]));
            let mut drawn = Drawn::new(&mut c, line.length, lead, (pin_a, pin_b), &joints, &rows);
            if tell(w) {
                drawn.tighten(line, &ends, numbers, &series::Basis::new(s, mid, half), self.rows);
            }
            drawn
        })
    }
}

/// A number's size over an interval and at its middle.
#[derive(Clone, Copy)]
struct Size {
    v: f64,
    m: f64,
}

/// The motion of a piece's control points and the part of its excursion
/// independent of the frame (rounding and change of conic weight).
struct Swing {
    rates: [[I; 3]; 3],
    error: f64,
}

impl Swing {
    /// After removing a common translation, each point on the conic
    /// moves by a convex combination of the three displacements, plus
    /// what changing the weight alone moves it on the middle triangle.
    fn stray(&self, along: [I; 3]) -> f64 {
        let far = |v: &[I; 3]| interval::norm(std::array::from_fn(|k| mag(sub_o(v[k], along[k]))));
        let ends = self.rates.iter().map(far).fold(0., f64::max);
        if self.error.is_finite() { add_up(ends, self.error) } else { f64::INFINITY }
    }

    /// The middle of all that two pieces' rates take.
    fn shared(a: &Self, b: &Self) -> [I; 3] {
        std::array::from_fn(|k| I::point(a.rates.iter().chain(&b.rates).map(|r| r[k]).reduce(hull).expect("six points").mid()))
    }
}

/// A conductor over an interval of the motion.
struct Drawn {
    room: [I; 3],
    /// Its pieces at the middle, how far each strays from there, and how far along each starts.
    pieces: Vec<Piece>,
    stray: Vec<f64>,
    swings: Vec<Swing>,
    starts: Vec<f64>,
    off: Size,
    curve: Size,
    /// The most a lone path's row turns, per mm along its arcs.
    turn: f64,
}

impl Drawn {
    fn new(c: &mut Over, length: f64, lead: (f64, f64), (pin_a, pin_b): ([Jet; 3], [Jet; 3]), joints: &[Joint<Jet>], rows: &[[Jet; 3]]) -> Drawn {
        let mid = |v: [Jet; 3]| v.map(|x| x.m.mid());
        let rate = |v: [Jet; 3]| v.map(|x| x.d);
        let radius = |v: [Jet; 3]| interval::norm(v.map(|x| mag(sub_o(x.m, I::point(x.m.mid())))));
        let lead_swing = |a: [Jet; 3], b: [Jet; 3]| Swing { rates: [rate(a), rate(b), rate(b)], error: radius(a).max(radius(b)) };
        let (first, last) = (joints[0].at, joints[joints.len() - 1].at);
        let mut d = Drawn {
            room: std::array::from_fn(|k| hull(pin_a[k].v, pin_b[k].v)),
            pieces: vec![Piece { a: mid(pin_a), b: mid(first), arc: None }],
            stray: vec![],
            swings: vec![lead_swing(pin_a, first)],
            starts: vec![0., lead.0],
            off: Size { v: f64::INFINITY, m: f64::INFINITY },
            curve: Size { v: 0., m: 0. },
            turn: 0.,
        };
        let mut total = c.lit(lead.0 + lead.1);
        for (i, j) in joints.windows(2).enumerate() {
            // Half of a joint's turn on each of its bows.
            let turned = (rows.len() == joints.len()).then(|| {
                let w = c.less(rows[i + 1], rows[i]);
                0.5 * interval::norm(w.map(|x| mag(x.v)))
            });
            for bow in bows(c, j[0], j[1]) {
                // A positive-weight conic stays in the hull of its two
                // ends and apex, even as all three move.
                for p in [bow.a, bow.apex, bow.b] {
                    for (axis, x) in d.room.iter_mut().zip(p) {
                        *axis = hull(*axis, x.v);
                    }
                }
                let way = c.less(bow.b, bow.a);
                d.turn = d.turn.max(turned.map_or(0., |w| w / c.dot(way, bow.t).v.lo.max(1e-9)));
                total = c.add(total, bow.length);
                let kk = c.dot(bow.k, bow.k);
                d.curve.v = d.curve.v.max(kk.v.hi.sqrt());
                let (a, b, t, k) = (mid(bow.a), mid(bow.b), mid(bow.t), mid(bow.k));
                let (l, size) = (bow.length.m.mid(), norm(k));
                d.curve.m = d.curve.m.max(size);
                // At fixed conic parameter the apex has share r w/(1+r w)
                // for 0 <= r <= 1 and w = (1+lean)^(-1/2). Its derivative
                // in lean has magnitude r w³/(2(1+r w)²) <= 1/8. The rest
                // is a point on the chord, at most one tangent length away.
                let tangent = interval::norm(std::array::from_fn(|k| mag(sub_o(bow.apex[k].m, bow.a[k].m))));
                let change = add_up(mag(bow.lean.d), mag(sub_o(bow.lean.m, I::point(bow.lean.m.mid()))));
                let mut error = add_up(radius(bow.a).max(radius(bow.b)).max(radius(bow.apex)), mul_up(mul_up(0.125, change), tangent));
                d.pieces.push(if !(size * l > 1e-9) {
                    // Replacing the arc by its chord loses the sagitta.
                    // The apex's share at the middle is at most one half.
                    let height = interval::norm(std::array::from_fn(|k| mag(sub_o(bow.apex[k].m, mul_o(I::point(0.5), add_o(bow.a[k].m, bow.b[k].m))))));
                    error = add_up(error, mul_up(0.5, height));
                    Piece { a, b, arc: None }
                } else {
                    let n = scale(k, 1. / size);
                    Piece { a, b, arc: Some((add(a, scale(n, 1. / size)), cross(t, n), 1. / size, size * l)) }
                });
                d.swings.push(Swing { rates: [rate(bow.a), rate(bow.b), rate(bow.apex)], error });
                d.starts.push(d.starts[d.starts.len() - 1] + l);
            }
        }
        d.pieces.push(Piece { a: mid(last), b: mid(pin_b), arc: None });
        d.swings.push(lead_swing(last, pin_b));
        d.stray = d.swings.iter().map(|s| s.stray([I::point(0.); 3])).collect();
        d.starts.push(d.starts[d.starts.len() - 1] + lead.1);
        let short = c.lit(length);
        let off = c.sub(total, short);
        d.off = Size { v: mag(off.v), m: mag(off.m) };
        d
    }

    /// The same arcs by series: how far off its length it is, how tightly it bends, how its row turns and where it is,
    /// over all the interval, where that says more.
    fn tighten(&mut self, line: &Line, ends: &[[[Jet; 3]; 3]; 2], numbers: &[[f64; DEGREE + 1]], basis: &series::Basis, rows: bool) {
        let c = &mut series::Terms;
        let ends = ends.map(|e| e.map(|v| v.map(series::Series::of)));
        let lead = line.lead();
        let (pin_a, mut last) = tip(c, ends[0], line.offset, lead.0, false);
        let (pin_b, end) = tip(c, ends[1], line.offset, lead.1, true);
        let mut row = c.unit(ends[0][2]);
        let mut room: [I; 3] = std::array::from_fn(|k| hull(pin_a[k].range(), pin_b[k].range()));
        let (mut total, mut curve, mut turn) = (c.lit(lead.0 + lead.1), 0f64, 0f64);
        let joints = numbers[..numbers.len() - 1].chunks_exact(if rows { 9 } else { 6 }).map(Some).chain([None]);
        for k in joints {
            let three = |i: usize| k.map(|k| std::array::from_fn(|x| basis.sum(&k[i + x])));
            let next = three(0).zip(three(3)).map_or(end, |(at, along)| Joint { at, along: c.unit(along) });
            let turned = rows.then(|| {
                let next = c.unit(three(6).unwrap_or(ends[1][2]));
                let w = c.less(next, row);
                row = next;
                c.dot(w, w)
            });
            for bow in bows(c, last, next) {
                for p in [bow.a, bow.apex, bow.b] {
                    for (axis, x) in room.iter_mut().zip(p) {
                        *axis = hull(*axis, x.range());
                    }
                }
                if let Some(turned) = &turned {
                    let way = c.less(bow.b, bow.a);
                    turn = turn.max(series::rate(turned, &c.dot(way, bow.t)));
                }
                total = c.add(total, bow.length);
                curve = curve.max(series::root(&c.dot(bow.k, bow.k)));
            }
            last = next;
        }
        let short = c.lit(line.length);
        self.off.v = self.off.v.min(mag(c.sub(total, short).range()));
        self.curve.v = self.curve.v.min(curve);
        if rows {
            self.turn = self.turn.min(turn);
        }
        self.room = std::array::from_fn(|k| interval::meet(self.room[k], room[k]));
    }
}

type At = (usize, usize);

/// What is still to be shown of an interval: of conductors, of their
/// pieces, and of pairs of pieces.
#[derive(Clone)]
struct Asked {
    lengths: Vec<usize>,
    bends: Vec<usize>,
    // How fast each row turns at most, as shown so far.
    turns: Vec<f64>,
    // Only these arcs still need proving against each field. Shared on
    // entry to a cell and when the same fit is bisected. A new stretch
    // starts with every pair again.
    clear: Vec<(usize, Arc<[At]>)>,
    pairs: Vec<(At, At)>,
}

impl Asked {
    // Sweep once over the boxes of the arcs throughout this cell.
    // Keep only pairs that can meet. A wide cell can still put every
    // piece by every other: subdivide before the list gets that big.
    fn near(drawn: &[Drawn], lines: &[Line], gap: f64, fields: usize) -> Option<Self> {
        let clear: Vec<At> = drawn.iter().enumerate().flat_map(|(w, d)| (0..d.pieces.len()).map(move |i| (w, i))).collect();
        let mut boxes: Vec<_> = clear
            .iter()
            .map(|&(w, i)| {
                let p = &drawn[w];
                ((w, i), p.pieces[i].bounds(p.stray[i] + lines[w].radius + gap))
            })
            .collect();
        let axis = (0..3)
            .max_by(|&a, &b| {
                let width = |k: usize| {
                    let x = boxes.iter().map(|(_, b)| b[k]).reduce(hull).unwrap();
                    x.hi - x.lo
                };
                width(a).total_cmp(&width(b))
            })
            .unwrap();
        boxes.sort_unstable_by(|a, b| a.1[axis].lo.total_cmp(&b.1[axis].lo));
        let mut pairs = vec![];
        for (j, &(a, x)) in boxes.iter().enumerate() {
            for &(b, y) in &boxes[j + 1..] {
                if y[axis].lo > x[axis].hi {
                    break;
                }
                if (0..3).any(|k| x[k].hi < y[k].lo || y[k].hi < x[k].lo) {
                    continue;
                }
                if pairs.len() == 1 << 19 {
                    return None;
                }
                pairs.push((a.min(b), a.max(b)));
            }
        }
        let arcs: Arc<[At]> = clear.into();
        let clear = (0..fields).map(|part| (part, arcs.clone())).collect();
        Some(Asked { lengths: (0..lines.len()).collect(), bends: (0..lines.len()).collect(), turns: vec![f64::INFINITY; lines.len()], clear, pairs })
    }

    fn done(&self) -> bool {
        self.lengths.is_empty() && self.bends.is_empty() && self.clear.is_empty() && self.pairs.is_empty()
    }
}

/// Whether the ports stay where they are loaded at every moment looked at:
/// a cable that may as well be still, and is claimed to be.
pub fn holds(drive: &Drive, ends: [&End; 2], still: &Ctx) -> bool {
    let at = |u: f64| ends.map(|e| e.port(&drive.at(still, u)));
    let first = at(drive.at);
    looks(drive).all(|u| at(u).iter().zip(&first).all(|(p, q)| norm(sub(p.point, q.point)).max(norm(sub(p.exit, q.exit))).max(norm(sub(p.row, q.row))) < 1e-9))
}

/// Moments a motion is looked at to choose a length or say what is short.
fn looks(d: &Drive) -> impl Iterator<Item = f64> {
    let (lo, hi) = (d.lo, d.hi);
    (0..=16).map(move |i| lo + (hi - lo) * (i as f64 / 16.))
}

/// Follow one cable, cut to `order.length` or to the length its motion
/// asks for, over the whole motion. By the obstacles' value first, then by
/// their solid, as a still cable is; bowing each way in turn.
pub(super) fn follow(routers: [&Router; 2], drive: &Drive, ends: [&End; 2], order: Cable) -> Result<Followed, (Lost, Option<(f64, f64)>)> {
    use rayon::prelude::*;
    if let Some(lost) = (0..2).find_map(|i| leans(ends[i], i, drive, &routers[0].ctx)) {
        return Err((lost, None));
    }
    let looks: Vec<f64> = looks(drive).collect();
    let ports = |u: f64| {
        let ctx = drive.at(&routers[0].ctx, u);
        ends.map(|e| e.port(&ctx))
    };
    let steady = looks.iter().all(|&u| {
        let [a, b] = ports(u);
        norm(cross(unit(sub(b.point, a.point)), order.bias)) > 0.2
    });
    let [a0, b0] = ports(drive.at);
    let loads = routers[0].loads(a0, b0, order.bias);
    // Where a lead meets an obstacle no length or way to bow helps.
    let led = routers.map(|r| {
        looks.par_iter().copied().find_first(|&u| {
            let [a, b] = ports(u);
            r.held(drive.around(&r.ctx, u, u)).leads_blocked(a, b, order.count, order.pitch)
        })
    });
    let tried = |length: f64, bows: usize| -> Result<Followed, Lost> {
        let mut first = None;
        for (router, led) in routers.into_iter().zip(led) {
            // By their solid only where there are any.
            if router.by_solid && router.fields.is_empty() {
                break;
            }
            if let Some(at) = led {
                first.get_or_insert(Lost { at, why: Loss::Pose(Why::Leads) });
                continue;
            }
            // More arcs before another side: the first is the side asked for.
            for (bow, arcs) in (0..bows).flat_map(|b| ARCS.map(|n| (b, n))) {
                let mut round = 0;
                while round < ROUNDS {
                    let still = (!steady).then_some(loads[bow]);
                    let mut f = Follower { motion: Motion { router, drive, ends, count: order.count, pitch: order.pitch, length }, bias: order.bias, bow, still, round, arcs };
                    let lost = match f.first() {
                        Ok((pose, at)) => {
                            round = round.max(at);
                            f.round = round;
                            match f.follow(pose) {
                                Ok(found) => return Ok(found),
                                Err(lost) => lost,
                            }
                        }
                        Err(why) => Lost { at: drive.at, why: Loss::Pose(why) },
                    };
                    first.get_or_insert(lost);
                    match lost.why {
                        Loss::Pose(Why::Blocked) if lost.at != drive.at || round > 0 => round += 1,
                        // No other way to bow makes it longer.
                        Loss::Pose(Why::Short | Why::Long) => return Err(lost),
                        _ => break,
                    }
                }
            }
        }
        Err(first.expect("a way to bow"))
    };
    if let Some(length) = order.length {
        let lost = match tried(length, loads.len()) {
            Ok(found) => return Ok(found),
            Err(lost) => lost,
        };
        // What else is wrong with it no more length mends.
        let taut = || {
            let r = routers[0].held(drive.around(&routers[0].ctx, lost.at, lost.at));
            let [a, b] = ports(lost.at);
            r.route(a, b, order.count, order.pitch, order.bias).is_some_and(|c| length < 1.1 * c.iter().map(|p| path_length(p)).fold(0., f64::max))
        };
        if !(lost.why == Loss::Pose(Why::Short) || matches!(lost.why, Loss::Pose(Why::Reach | Why::Bend | Why::Crowded) | Loss::Jumps) && taut()) {
            return Err((lost, None));
        }
        // Whether a longer one follows: the shortest that lays out where the
        // ports are farthest apart, then a little more until one does.
        let apart = |u: f64| {
            let [a, b] = ports(u);
            norm(sub(add(a.point, scale(a.exit, a.lead)), add(b.point, scale(b.exit, b.lead))))
        };
        let mut far: Vec<f64> = looks.iter().copied().chain([lost.at]).collect();
        far.sort_by(|&x, &y| apart(y).total_cmp(&apart(x)));
        far.truncate(4);
        let needs: Vec<(f64, f64)> = far
            .par_iter()
            .filter_map(|&u| {
                let [a, b] = ports(u);
                routers.iter().find_map(|r| {
                    let r = r.held(drive.around(&r.ctx, u, u));
                    let corridor = r.route(a, b, order.count, order.pitch, order.bias);
                    match r.fixed(a, b, corridor.as_deref(), order.count, order.pitch, order.bias, length) {
                        Err((Why::Short, Some(need))) => Some((need, u)),
                        _ => None,
                    }
                })
            })
            .collect();
        let Some(&(mut need, at)) = needs.iter().max_by(|x, y| x.0.total_cmp(&y.0)) else { return Err((lost, None)) };
        for _ in 0..12 {
            if tried(need, 1).is_ok() {
                return Err((lost, Some((need, at))));
            }
            need = need * 1.004 + 0.1;
        }
        return Err((lost, None));
    }
    // One cable for the whole motion: as long as its longest route over it.
    let routes: Vec<f64> = looks
        .par_iter()
        .filter_map(|&u| {
            let [a, b] = ports(u);
            routers.iter().find_map(|r| {
                let r = r.held(drive.around(&r.ctx, u, u));
                r.route(a, b, order.count, order.pitch, order.bias)
            })
        })
        .map(|paths| paths.iter().map(|p| path_length(p)).fold(0., f64::max))
        .collect();
    let most = routes.into_iter().fold(0., f64::max);
    if most == 0. {
        return Err((Lost { at: drive.at, why: Loss::Pose(Why::Blocked) }, None));
    }
    let mut lost = None;
    for more in [1.03, 1.08, 1.15, 1.3, 1.5] {
        // To a millimetre: a length to cut.
        match tried((most * more).ceil(), loads.len()) {
            Ok(found) => return Ok(found),
            Err(e) => lost = Some(e),
        }
    }
    Err((lost.expect("a length tried"), None))
}

/// A bow as formulas of the drive: as the arc it is, its ends with their tangents and its curvature, and a lone
/// path's row where it begins, in its middle and where it ends.
pub struct Bowed {
    pub arc: Arced,
    pub ends: [[[NodeId; 3]; 2]; 2],
    pub curve: [NodeId; 3],
    pub row: Option<[[NodeId; 3]; 2]>,
}

pub struct Arced {
    pub length: NodeId,
    pub centre: [NodeId; 3],
    pub axis: [NodeId; 3],
    pub radius: NodeId,
    /// To where it begins.
    pub from: [NodeId; 3],
    pub angle: NodeId,
}

/// A conductor as formulas of the drive: its leads, end to end, with its bows between them.
pub struct Conductor {
    pub leads: [(f64, [[NodeId; 3]; 2]); 2],
    pub bows: Vec<Bowed>,
    pub roll: NodeId,
    pub strung: Strung,
}

impl Followed {
    /// Its length, its tightest bend, and how fast its row turns.
    pub fn fit(&self) -> [f64; 3] {
        [self.length, self.bend, self.turn]
    }

    /// The cable as formulas of the drive, each conductor in turn.
    pub fn drawn(&self, g: &mut Graph, drive: &Drive, ends: [&End; 2], order: Cable) -> Vec<Conductor> {
        self.conductors(g, drive, ends, order.radius, order.count, order.pitch)
    }

    fn conductors(&self, g: &mut Graph, drive: &Drive, ends: [&End; 2], radius: f64, count: usize, pitch: f64) -> Vec<Conductor> {
        let u = g.var(drive.var);
        // Each stretch's own coordinate, held at its ends past them: a
        // number is the first's plus what each later one adds, so it never jumps.
        let basis: Vec<[NodeId; DEGREE + 1]> = (self.stretches.iter())
            .map(|s| {
                let (one, low, two) = (g.constant(1.), g.constant(-1.), g.constant(2.));
                // From its two ends, not its middle: that is rounded, by much where a stretch is few numbers long.
                let (rate, a, b) = (g.constant(1. / (s.b - s.a)), g.constant(s.a), g.constant(s.b));
                let (past, left) = (g.sub(u, a), g.sub(b, u));
                let x = g.sub(past, left);
                let x = g.mul(x, rate);
                let x = g.max(x, low);
                let x = g.min(x, one);
                let mut t = [one; DEGREE + 1];
                t[1] = x;
                for j in 2..=DEGREE {
                    // T_2i = 2 T_i^2 - 1, T_2i+1 = 2 T_i T_i+1 - x.
                    let (i, rest) = (j / 2, if j % 2 == 0 { one } else { x });
                    let p = if j % 2 == 0 { g.un(UnOp::Square, t[i]) } else { g.mul(t[i], t[i + 1]) };
                    let p = g.mul(two, p);
                    t[j] = g.sub(p, rest);
                }
                t
            })
            .collect();
        let number = |g: &mut Graph, w: usize, i: usize| {
            let own = |s: usize| &self.stretches[s].wires[w][i];
            let low = |c: &[f64; DEGREE + 1]| (1..=DEGREE).map(|j| if j % 2 == 0 { c[j] } else { -c[j] }).sum::<f64>();
            let base = own(0)[0] - (1..self.stretches.len()).map(|s| low(own(s))).sum::<f64>();
            let mut sum = g.constant(base);
            for (s, t) in basis.iter().enumerate() {
                for j in 1..=DEGREE {
                    if own(s)[j].abs() > 1e-10 {
                        let k = g.constant(own(s)[j]);
                        let term = g.mul(k, t[j]);
                        sum = g.add(sum, term);
                    }
                }
            }
            sum
        };
        let per = if count == 1 { 9 } else { 6 };
        (0..count)
            .map(|w| {
                let n = self.stretches[0].wires[w].len() - 1;
                let (mut joints, mut rows) = (Vec::new(), (per == 9).then(Vec::new));
                for k in 0..n / per {
                    let mut three = |i: usize| std::array::from_fn(|x| number(g, w, per * k + i + x));
                    joints.push([three(0), three(3)]);
                    rows.iter_mut().for_each(|r| r.push(three(6)));
                }
                let offset = pitch * (w as f64 - (count - 1) as f64 / 2.);
                Strung { ends: ends.map(|e| (e.nodes, e.lead.max(radius))), offset, joints, rows, roll: number(g, w, n) }.drawn(g)
            })
            .collect()
    }
}

ink_core::saved! {
/// All a conductor is drawn from, as formulas of the drive.
#[derive(Clone, Debug)]
pub struct Strung {
    /// The point, exit and row of its ports, and how long its lead is there.
    ends: [([[NodeId; 3]; 3], f64); 2],
    /// How far beside them it runs.
    offset: f64,
    /// Where each joint between its leads is, and which way it goes there.
    joints: Vec<[[NodeId; 3]; 2]>,
    /// A lone path's row at each.
    rows: Option<Vec<[NodeId; 3]>>,
    roll: NodeId,
}
}

impl Strung {
    /// It as it is seen from elsewhere: `end` and `along` say where a point (told so) or a direction is there, of a port and of
    /// a joint. Every length and angle it is drawn by is the same there, so it is the same wire.
    pub fn seen(&self, g: &mut Graph, end: impl Fn(&mut Graph, [NodeId; 3], bool) -> [NodeId; 3], along: impl Fn(&mut Graph, [NodeId; 3], bool) -> [NodeId; 3]) -> Strung {
        Strung {
            ends: self.ends.map(|([point, exit, row], lead)| ([end(g, point, true), end(g, exit, false), end(g, row, false)], lead)),
            joints: self.joints.iter().map(|&[at, way]| [along(g, at, true), along(g, way, false)]).collect(),
            rows: self.rows.as_ref().map(|r| r.iter().map(|&r| along(g, r, false)).collect()),
            ..*self
        }
    }

    /// The row of the port it starts at.
    pub fn row(&self) -> [NodeId; 3] {
        self.ends[0].0[2]
    }

    pub fn drawn(self, g: &mut Graph) -> Conductor {
        let [(a, lead_a), (b, lead_b)] = self.ends;
        let (pin_a, first) = tip(g, a, self.offset, lead_a, false);
        let (pin_b, last) = tip(g, b, self.offset, lead_b, true);
        let rows = [a, b].map(|e| g.unit(e[2]));
        let mut joints = vec![first];
        joints.extend(self.joints.iter().map(|&[at, along]| Joint { at, along: g.unit(along) }));
        joints.push(last);
        let turned = self.rows.as_ref().map(|r| {
            let mut turned = vec![rows[0]];
            turned.extend(r.iter().map(|&r| g.unit(r)));
            turned.push(rows[1]);
            turned
        });
        let mut drawn = Vec::new();
        for (i, j) in joints.windows(2).enumerate() {
            let half = g.constant(0.5);
            let row = turned.as_ref().map(|turned| {
                let sum = g.plus(turned[i], turned[i + 1]);
                [turned[i], g.times(sum, half), turned[i + 1]]
            });
            for (e, bow) in bows(g, j[0], j[1]).into_iter().enumerate() {
                let arc = arc(g, &bow);
                drawn.push(Bowed { arc, ends: [[bow.a, bow.t], [bow.b, bow.u]], curve: bow.k, row: row.map(|r| [r[e], r[e + 1]]) });
            }
        }
        Conductor { leads: [(lead_a, [pin_a, first.at]), (lead_b, [last.at, pin_b])], bows: drawn, roll: self.roll, strung: self }
    }
}

/// A bow as a path's arc. One that is straight has no centre: a curve of a
/// thousand kilometres' radius stands in for it, a nanometre off.
fn arc(g: &mut Graph, bow: &Bow<NodeId>) -> Arced {
    let one = g.constant(1.);
    let any = [0.36, 0.48, 0.8].map(|x| g.constant(x));
    let along = g.dot(bow.t, any);
    let along = g.times(bow.t, along);
    let aside = g.less(along, any);
    let least = g.constant(1e-9);
    let aside = g.times(aside, least);
    let k = g.plus(bow.k, aside);
    let kk = g.dot(k, k);
    let size = g.sqrt(kk);
    let r = g.div(one, size);
    let n = g.times(k, r);
    let out = g.times(n, r);
    let centre = g.plus(bow.a, out);
    let axis: [NodeId; 3] = std::array::from_fn(|i| {
        let (j, k) = ((i + 1) % 3, (i + 2) % 3);
        let (p, q) = (g.mul(bow.t[j], n[k]), g.mul(bow.t[k], n[j]));
        g.sub(p, q)
    });
    let from = n.map(|x| g.neg(x));
    let angle = g.mul(bow.length, size);
    Arced { length: bow.length, centre, axis, radius: r, from, angle }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flush_cut_at_mid_motion_is_neither_a_gap_nor_material() {
        let mut g = Graph::new();
        let (y, z, far, thin) = (g.var(Var::Y), g.var(Var::Z), g.constant(5.), g.constant(1e-6));
        let side = g.add(z, far);
        let back = g.neg(y);
        let deeper = g.sub(back, thin);
        let [flush, sliver] = [back, deeper].map(|face| {
            let sheet = g.max(y, face);
            let part = g.min(sheet, side);
            Tape::new(&g, part)
        });
        let clear = |field, y, by_solid| {
            let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0.2, gap: 0., bend: 1., by_solid };
            let wire = Piece { a: [0., y, 0.], b: [1., y, 0.], arc: None };
            router.clear_at(field, wire, router.radius, &mut Vec::new())
        };
        assert!(clear(&flush, 0.1, true));
        assert!(!clear(&sliver, 0.1, true));
        assert!(!clear(&flush, 0.1, false));
        assert!(!clear(&flush, 0., true));
    }

    #[test]
    fn a_part_that_was_cleared_can_move_into_the_same_fit() {
        let mut g = Graph::new();
        let (t, x, rate) = (g.var(Var::T), g.var(Var::X), g.var(Var::Param(0)));
        let [zero, one, back, length, speed, aside] = [0., 1., -1., 100., 50., 1.2].map(|v| g.constant(v));
        let slide = g.mul(t, speed);
        let ends = [(zero, one), (length, back)].map(|(z, d)| End::new(&g, [[slide, zero, z], [zero, zero, d], [one, zero, zero]], 5.));
        let drift = g.mul(t, rate);
        let at = g.add(aside, drift);
        let wall = g.add(slide, at);
        let wall = g.sub(wall, x);
        let far = g.constant(1e6);
        let entering = g.sub(wall, t);
        let y = g.var(Var::Y);
        let [slope, off, shut] = [std::f64::consts::FRAC_1_SQRT_2, 5., 6.].map(|v| g.constant(v));
        let slant = g.sub(x, slide);
        let slant = g.add(slant, y);
        let slant = g.mul(slant, slope);
        let slant = g.add(slant, off);
        let shut = g.mul(t, shut);
        let closing = g.sub(slant, shut);
        // A stop steps into the path between the initial cell midpoints.
        // Its rate on either side of a step is zero.
        let (at, width) = (g.constant(0.37), g.constant(0.0005));
        let offset = g.sub(t, at);
        let distance = g.un(UnOp::Abs, offset);
        let outside = g.sub(distance, width);
        let stop = g.select(outside, back, far);
        let drive = Drive { var: Var::T, lo: 0., hi: 1., at: 0., tol: (0., 0.) };
        let stretch = Stretch { a: 0., b: 1., wires: vec![vec![[0.; DEGREE + 1]]] };
        let with = |first, rate, gap| {
            let fields = [first, wall].map(|n| Arc::new(Tape::new(&g, n))).to_vec();
            let router = Router { fields, ctx: Ctx::new(0., vec![rate]), radius: 0.6, gap, bend: 8., by_solid: true };
            Motion { router: &router, drive: &drive, ends: ends.each_ref(), count: 1, pitch: 0., length: 100. }.prove(&stretch)
        };
        let prove = |rate, gap| with(far, rate, gap);
        // A wall travels with the wire or closes on it. Both start in
        // the same place. The first interval cannot prove them apart.
        assert!(prove(0., 0.).is_ok());
        for miss in [prove(-1., 0.), prove(0., 0.7)] {
            assert!(matches!(miss, Err(Miss { what: Unproven::Part { wire: 0, part: 1 }, .. })));
        }
        // Its box reaches this slanted wall but the wire does not, so the
        // list kept is empty. Closing, the wall must be checked again.
        assert!(with(slant, 0., 0.).is_ok());
        assert!(matches!(with(closing, 0., 0.), Err(Miss { what: Unproven::Part { wire: 0, part: 0 }, .. })));
        // Change just the first field while the second keeps its list.
        assert!(with(wall, 0., 0.).is_ok());
        assert!(matches!(with(entering, 0., 0.), Err(Miss { what: Unproven::Part { wire: 0, part: 0 }, .. })));
        assert!(matches!(with(stop, 0., 0.), Err(Miss { what: Unproven::Part { wire: 0, part: 0 }, at }) if (0.369..0.371).contains(&at)));
        assert!(prove(0., 0.).is_ok());
    }

    #[test]
    fn a_bow_too_shallow_to_draw_still_needs_its_sagitta() {
        let mut c = Over;
        let joint = |x, y| Joint { at: [x, 0., 0.].map(|v| Over.lit(v)), along: [1., y, 0.].map(|v| Over.lit(v)) };
        let joints = [joint(0., -9.9e-10), joint(200., 9.9e-10)];
        let d = Drawn::new(&mut c, 200., (0., 0.), (joints[0].at, joints[1].at), &joints, &[]);
        // Both hundred-mm arcs turn through 9.9e-10 radians.
        assert!(d.pieces[1].sagitta() + d.stray[1] >= 1.23e-8);
    }

    /// Two wires that swing about together stay as far apart as they were: how far they both go is no reason to ask again.
    #[test]
    fn wires_that_go_together_are_shown_apart_at_once() {
        let mut g = Graph::new();
        let (t, y0) = (g.var(Var::T), g.constant(0.));
        let [zero, one, back, far, speed, beside] = [0., 1., -1., 100., 40., 1.45].map(|v| g.constant(v));
        let y1 = g.add(y0, beside);
        let slide = g.mul(t, speed);
        let wire = |y: NodeId| [(zero, one), (far, back)].map(|(x, d)| End::new(&g, [[x, y, slide], [d, zero, zero], [zero, one, zero]], 5.));
        let ends = [wire(y0), wire(y1)];
        let drive = Drive { var: Var::T, lo: 0., hi: 1., at: 0., tol: (0., 0.) };
        let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0., gap: 0., bend: 0., by_solid: true };
        let lines = |radius: f64| ends.iter().map(|e| Line { ends: e.each_ref(), offset: 0., length: 100., radius, bend: 8. }).collect();
        let stretch = Stretch { a: 0., b: 1., wires: vec![vec![[0.; DEGREE + 1]]; 2] };
        let ask = |radius: f64| {
            let mut spent = 0;
            let ok = Proof { router: &router, drive: &drive, lines: lines(radius), rows: true }.cell(&stretch, (0., 1.), None, &mut spent).is_ok();
            (ok, spent)
        };
        // Without a speed bound even a straight lead must keep an unbounded excursion.
        let lead = Swing { rates: [[I::ENTIRE; 3]; 3], error: 0. };
        assert_eq!(lead.stray([I::point(0.); 3]), f64::INFINITY);
        let fast = Swing { rates: [[I::point(6e307); 3]; 3], ..lead };
        assert!(fast.stray([I::point(0.); 3]) >= 1e308);
        assert_eq!(ask(0.72), (true, 0));
        assert!(!ask(0.73).0);
    }

    #[test]
    fn a_shared_translation_leaves_the_rotation_about_the_carriage() {
        let mut g = Graph::new();
        let (t, x, y) = (g.var(Var::T), g.var(Var::X), g.var(Var::Y));
        let [zero, one, back, speed, radius, width, length, rate, crossing] = [0., 1., -1., 50., 3., 0.2, 100., std::f64::consts::PI, 0.23].map(|v| g.constant(v));
        let carriage = g.mul(speed, t);
        let local = g.sub(x, carriage);
        // A square post on the carriage, three mm from the axis.
        let at = g.sub(local, radius);
        let (dx, dy) = (g.un(UnOp::Abs, at), g.un(UnOp::Abs, y));
        let square = g.max(dx, dy);
        let post = g.sub(square, width);
        let drive = Drive { var: Var::T, lo: 0., hi: 1., at: 0., tol: (0., 0.) };
        let router = Router { fields: vec![Arc::new(Tape::new(&g, post))], ctx: Ctx::new(0., vec![]), radius: 0.2, gap: 0., bend: 1., by_solid: true };
        let over = drive.over(&router.ctx, 0., 1.);
        assert_eq!(translation(&router.fields[0], &over, 0.5).unwrap().shift[0], I::point(25.));
        // The same post together with a stationary wall has no such frame.
        let mixed = g.min(post, x);
        assert!(translation(&Tape::new(&g, mixed), &over, 0.5).is_none());
        let world_frame = g.lipschitz(post, one);
        assert!(translation(&Tape::new(&g, world_frame), &over, 0.5).is_none());
        // A vertical wire swings into the post and out again, clear at
        // both ends of the motion. Only the carriage motion cancels.
        let time = g.sub(t, crossing);
        let theta = g.mul(rate, time);
        let (c, s) = (g.un(UnOp::Cos, theta), g.un(UnOp::Sin, theta));
        let (dx, y) = (g.mul(radius, c), g.mul(radius, s));
        let x = g.add(carriage, dx);
        let ends = [(zero, one), (length, back)].map(|(z, d)| End::new(&g, [[x, y, z], [zero, zero, d], [one, zero, zero]], 5.));
        let motion = Motion { router: &router, drive: &drive, ends: ends.each_ref(), count: 1, pitch: 0., length: 100. };
        let stretch = Stretch { a: 0., b: 1., wires: vec![vec![[0.; DEGREE + 1]]] };
        assert!(matches!(motion.prove(&stretch), Err(Miss { what: Unproven::Part { .. }, .. })));
    }

    #[test]
    fn a_turn_about_the_moving_origin_can_still_hit_the_wire() {
        let mut g = Graph::new();
        let (x, y, t) = (g.var(Var::X), g.var(Var::Y), g.var(Var::T));
        let [speed, rate, width] = [100., std::f64::consts::TAU, 0.25].map(|v| g.constant(v));
        let travel = g.mul(speed, t);
        let local = g.sub(x, travel);
        let angle = g.mul(rate, t);
        let (c, s) = (g.un(UnOp::Cos, angle), g.un(UnOp::Sin, angle));
        let (a, b) = (g.mul(c, local), g.mul(s, y));
        let normal = g.add(a, b);
        let slab = g.un(UnOp::Abs, normal);
        let field = g.sub(slab, width);
        let field = Tape::new(&g, field);
        // A vertical wire travels 2 mm off the axis. The slab is clear at
        // both ends and halfway through, but turns across it twice.
        let piece = Piece { a: [52., 0., 0.], b: [52., 0., 2.], arc: None };
        let check = |half: f64| {
            let ctx = Ctx { t_span: Some((0.5 - half, 0.5 + half)), ..Ctx::new(0.5, vec![]) };
            let local = translation(&field, &ctx, half).unwrap();
            let router = Router { fields: vec![], ctx, radius: 0.2, gap: 0., bend: 1., by_solid: true };
            local.clear(&router, piece, 0.2, 0., 0.2 + 100. * half, &mut Vec::new())
        };
        assert!(!check(0.5));
        assert!(check(0.05));
    }

    // A rapid translation of both plugs leaves the straight span
    // unchanged. Over a wide cell the chord's enclosure includes
    // zero. The two half cells can still prove the same drawing.
    #[test]
    fn an_arc_lost_to_a_wide_bound_is_checked_on_both_halves() {
        let mut g = Graph::new();
        let (t, scale, length) = (g.var(Var::T), g.constant(32768.), g.constant(100.));
        let square = g.mul(t, t);
        let x = g.mul(scale, square);
        let y = g.add(x, length);
        let [zero, one, back] = [0., 1., -1.].map(|v| g.constant(v));
        let ends = [(x, one), (y, back)].map(|(x, z)| End::new(&g, [[x, zero, zero], [z, zero, zero], [zero, one, zero]], 5.));
        let drive = Drive { var: Var::T, lo: 0., hi: 256., at: 0., tol: (0., 0.) };
        let router = Router { fields: vec![], ctx: Ctx::new(0., vec![]), radius: 0.6, gap: 0., bend: 8., by_solid: true };
        let motion = Motion { router: &router, drive: &drive, ends: ends.each_ref(), count: 1, pitch: 0., length: 100. };
        let stretch = Stretch { a: 0., b: 1., wires: vec![vec![[0.; DEGREE + 1]]] };
        assert!(motion.prove(&stretch).is_ok());
    }

    /// Space is solid at one representable moment alone: between the numbers two intervals ended on when each was
    /// worked out from its own middle, and at the ends of one.
    #[test]
    fn intervals_that_cover_a_stretch_leave_no_moment_out() {
        let mut g = Graph::new();
        let u = g.var(Var::T);
        let still = |g: &mut Graph, v: V3| v.map(|x| g.constant(x));
        let home = [still(&mut g, [0.; 3]), still(&mut g, [1., 0., 0.]), still(&mut g, [0., 1., 0.])];
        let sixty = g.constant(60.);
        let x = g.add(sixty, u);
        let mut there = [still(&mut g, [0.; 3]), still(&mut g, [-1., 0., 0.]), home[2]];
        there[0][0] = x;
        let ends = [home, there].map(|n| End::new(&g, n, 4.));
        let drive = Drive { var: Var::T, lo: 0., hi: 1.1, at: 0., tol: (0., 0.) };
        for (at, clear) in [(0.10312500000000001, false), (0.103125, false), (0.55, false), (0., false), (0.6, true)] {
            let at = g.constant(at);
            let off = g.sub(u, at);
            let off = g.un(UnOp::Abs, off);
            let (off, air, solid) = (g.neg(off), g.constant(1000.), g.constant(-1.));
            let wall = g.select(off, air, solid);
            let router = Router { fields: vec![Arc::new(Tape::new(&g, wall))], ctx: Ctx::new(0., vec![]), radius: 0.6, gap: 0.3, bend: 8., by_solid: false };
            let empty = Router { fields: vec![], ctx: Ctx::new(0., vec![]), ..router };
            let mut f = Follower {
                motion: Motion { router: &empty, drive: &drive, ends: [&ends[0], &ends[1]], count: 1, pitch: 0., length: 90. },
                bias: [0., 0., 1.],
                bow: 0,
                still: None,
                round: 0,
                arcs: 12,
            };
            let mut poses = vec![f.first().unwrap().0];
            let stretch = f.stretch(0., 0.55, &mut poses).unwrap_or_else(|e| panic!("{e:?}"));
            f.motion.router = &router;
            assert_eq!(f.motion.prove(&stretch).is_ok(), clear, "solid at {}", g.as_const(at).unwrap());
        }
    }
}
