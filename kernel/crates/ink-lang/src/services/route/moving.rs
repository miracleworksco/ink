//! A cable whose ends move is one cable, followed from pose to pose. Each
//! pose is laid out from the last, so its slack stays on the side it was.
//! The poses' joints are then joined by polynomials in what moves it, and
//! between two joints the cable is a pair of tangent arcs: at every moment
//! an unbroken run of arcs from port to port. What the arcs of a still cable
//! have by construction is proven of these over every interval of the
//! motion, never sampled: their length to a hundredth or two of a
//! millimetre, their bend, and their clearance.
use super::slack::{ROUNDS, Rods, SUB, Span, Why, path_length, reach, rolled, twist_from};
use super::*;
use ink_core::eval::span_mid;
use interval::{add_o, div_o, hull, mag, mul_o, sub_o};

/// Each stretch of the motion is a polynomial of this degree.
const DEGREE: usize = 8;
/// How far a drawn conductor may be from the length it is cut to, mm.
pub(super) const OFF: f64 = 0.02;
/// Poses are laid out a little inside the bend limit, which the arcs
/// between them are then held to.
const EASE: f64 = 1.01;
/// The narrowest stretch, as a share of the motion: a cable not smooth over
/// one jumps there.
const NARROW: f64 = 1. / 512.;
const STRETCHES: usize = 96;
/// Motions between these have a rate that is a number, in full, over every
/// stretch of them.
pub(super) const LONG: [f64; 2] = [1e-140, 1e307];
/// A conductor's arcs, the fewest first: each costs the viewer two pieces to
/// draw at every moment, and a cable pressed close to its bend limit or an
/// obstacle can need more to follow it.
const ARCS: [usize; 2] = [12, 24];

/// What moves a cable: t, or the param a viewer sweeps. `at` is where the
/// model loads, `tol` how far about its value obstacles read it, where it is
/// a param with a tolerance: from 0 or less to 0 or more, as they are drawn
/// at the value.
#[derive(Clone)]
pub(super) struct Drive {
    pub(super) var: Var,
    pub(super) lo: f64,
    pub(super) hi: f64,
    pub(super) at: f64,
    pub(super) tol: (f64, f64),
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
pub(super) struct End {
    pub(super) nodes: [[NodeId; 3]; 3],
    pub(super) lead: f64,
    tapes: Vec<Tape>,
}

impl End {
    pub(super) fn new(g: &Graph, nodes: [[NodeId; 3]; 3], lead: f64) -> End {
        End { nodes, lead, tapes: nodes.iter().flatten().map(|&n| Tape::new(g, n)).collect() }
    }

    pub(super) fn port(&self, ctx: &Ctx) -> Port {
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
    if q < 0.02 { 1. - q * (1. / 3. - q * (1. / 5. - q * (1. / 7. - q * (1. / 9. - q * (1. / 11. - q / 13.))))) } else { q.sqrt().atan() / q.sqrt() }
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
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Stretch {
    a: f64,
    b: f64,
    wires: Vec<Vec<[f64; DEGREE + 1]>>,
}

/// A cable that follows its ports, as kept.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Followed {
    pub(super) length: f64,
    /// The most any conductor is off its length, and its tightest bend: proven.
    pub(super) off: f64,
    pub(super) bend: f64,
    /// How fast a lone path's row turns along it, at most, per mm.
    turn: f64,
    stretches: Vec<Stretch>,
}

/// Where the motion is lost, and why.
#[derive(Clone, Copy, Debug)]
pub(super) struct Lost {
    pub(super) at: f64,
    pub(super) why: Loss,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Loss {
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
    why: Loss,
}

/// What holds of an interval: the most a conductor is off its length, its
/// tightest bend, and the most a lone path's row turns per mm.
#[derive(Clone, Copy)]
struct Shown {
    off: f64,
    bend: f64,
    turn: f64,
}

impl Shown {
    const NONE: Shown = Shown { off: 0., bend: f64::INFINITY, turn: 0. };

    fn and(self, o: Shown) -> Shown {
        Shown { off: self.off.max(o.off), bend: self.bend.min(o.bend), turn: self.turn.max(o.turn) }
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
pub(super) struct Follower<'a> {
    pub(super) router: &'a Router,
    pub(super) drive: &'a Drive,
    pub(super) ends: [&'a End; 2],
    pub(super) count: usize,
    pub(super) pitch: f64,
    pub(super) bias: V3,
    pub(super) length: f64,
    /// Which way its slack bows (`Router::loads`), and whether that way
    /// holds still in space: it turns with the span only where it can do so
    /// throughout without spinning about it.
    bow: usize,
    still: Option<V3>,
    round: i32,
    arcs: usize,
}

impl Router {
    /// The obstacles as they are in a scope, their own motion worked out once.
    fn held_all(&self, fields: &[Arc<Tape>]) -> Vec<Arc<Tape>> {
        fields.iter().map(|f| if f.ssa.iter().any(|i| matches!(i.op, crate::tape::Op::Var(Var::T | Var::Param(_)))) { Arc::new(f.held(&self.ctx)) } else { f.clone() }).collect()
    }

    fn held(&self, ctx: Ctx) -> Router {
        let mut r = Router { fields: vec![], ctx, ..*self };
        r.fields = r.held_all(&self.fields);
        r
    }
}

impl<'a> Follower<'a> {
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

    fn load(&self, [a, b]: [Port; 2]) -> V3 {
        self.still.unwrap_or_else(|| self.router.loads(a, b, self.bias)[self.bow])
    }

    /// The pose the motion is followed from, laid out as a still cable is.
    fn first(&self) -> Result<(Pose, i32), Why> {
        let u = self.drive.at;
        let [a, b] = self.ports(u);
        let router = self.router_at(u);
        let corridor = router.route(a, b, self.count, self.pitch, self.bias);
        let guide = router.guided(a, b, corridor.as_deref(), self.count, self.pitch, self.bias);
        let Rods { centre, wires, roll, round, .. } = router.lay(a, b, &guide, self.count, self.pitch, self.length, self.load([a, b]), 0., self.arcs)?;
        let roll = if self.count > 1 { roll } else { rolled(self.span(a, b, 0.).rod.end(&centre).1, b.row, 0.) };
        Ok((Pose { u, centre, wires, roll, twist: 0.5, numbers: vec![] }, round))
    }

    fn span(&self, a: Port, b: Port, offset: f64) -> Span {
        Span::new(a, b, offset, self.lead(), self.length, 0.)
    }

    /// The pose at u, from one near it.
    fn from(&self, u: f64, last: &Pose) -> Result<Pose, Why> {
        use rayon::prelude::*;
        let [a, b] = self.ports(u);
        let router = self.router_at(u);
        let load = self.load([a, b]);
        let centre = self.span(a, b, 0.);
        let spans: Vec<Span> = (0..self.count).map(|i| self.span(a, b, self.offset(i))).collect();
        if spans.iter().chain([&centre]).any(|s| !(s.length > 0.) || !(norm(s.goal.at) < 1. - 1e-9)) {
            return Err(Why::Short);
        }
        let clear = router.radius + router.gap;
        let kc = reach(centre.rod, last.centre.clone(), &centre.goal).ok_or(Why::Reach)?;
        let kc = router.settle(&centre, &kc, self.round, load, clear + self.offset(self.count - 1), None, Some((b.row, last.roll)));
        let walk = centre.rod.walk(&kc);
        let roll = rolled(walk.frames[walk.frames.len() - 1], b.row, last.roll);
        let (ks, twist) = if self.count == 1 {
            (vec![kc.clone()], last.twist)
        } else {
            let (turn, twist) = twist_from(&kc, roll, last.twist);
            let ks: Option<Vec<Vec<f64>>> = (0..self.count)
                .into_par_iter()
                .map(|i| {
                    let place = Router::places(&centre, &walk, &turn, &spans[i], self.offset(i));
                    let k = reach(spans[i].rod, last.wires[i].clone(), &spans[i].goal)?;
                    Some(router.settle(&spans[i], &k, self.round, load, clear, Some(&place), None))
                })
                .collect();
            (ks.ok_or(Why::Reach)?, twist)
        };
        if spans.iter().zip(&ks).any(|(s, k)| !s.goal.met(k, s.rod)) {
            return Err(Why::Reach);
        }
        if spans.iter().zip(&ks).any(|(s, k)| k.chunks(2).any(|c| c[0].hypot(c[1]) > s.limit(router.bend))) {
            return Err(Why::Bend);
        }
        let mut paths: Vec<Vec<Piece>> = Vec::with_capacity(self.count);
        for (s, k) in spans.iter().zip(&ks) {
            let path = s.pieces(k);
            if !router.separated(&path, &paths) {
                return Err(Why::Crowded);
            }
            paths.push(path);
        }
        if router.blocked_in(&paths, &mut Vec::new(), &mut Vec::new()).is_some() {
            return Err(Why::Blocked);
        }
        let numbers = (spans.iter().zip(&ks))
            .map(|(s, k)| {
                let (walk, n) = (s.rod.walk(k), k.len() / 2);
                let mut out = Vec::new();
                for i in 1..n {
                    let [t, x, y] = walk.frames[i * SUB];
                    out.extend(s.world(walk.points[i * SUB]));
                    out.extend(t);
                    if self.count == 1 {
                        let (sin, cos) = (roll * i as f64 / n as f64).sin_cos();
                        out.extend(add(scale(x, cos), scale(y, sin)));
                    }
                }
                out.push(roll);
                out
            })
            .collect();
        Ok(Pose { u, centre: kc, wires: ks, roll, twist, numbers })
    }

    /// The pose at u, stepped to from the nearest known: in short steps, so
    /// that each starts within reach of the last.
    fn pose(&self, u: f64, poses: &mut Vec<Pose>) -> Result<usize, Lost> {
        let whole = self.drive.hi - self.drive.lo;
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
        let Drive { lo, hi, at, .. } = *self.drive;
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
            match self.prove(&stretch) {
                Ok(s) => {
                    shown = shown.and(s);
                    done.push(stretch);
                }
                Err(miss) => {
                    let (m, _, more) = halved(a, b);
                    if !more || b - a <= whole * (2. * NARROW) || done.len() + todo.len() >= STRETCHES {
                        return Err(Lost { at: miss.at, why: miss.why });
                    }
                    todo.extend([(a, m), (m, b)]);
                }
            }
        }
        done.sort_by(|x, y| x.a.total_cmp(&y.a));
        Ok(Followed { length: self.length, off: shown.off, bend: shown.bend, turn: shown.turn, stretches: done })
    }

    /// The polynomials through the poses at a stretch's Chebyshev points.
    fn stretch(&self, a: f64, b: f64, poses: &mut Vec<Pose>) -> Result<Stretch, Lost> {
        let mid = span_mid((a, b));
        let at = |j: usize| match j {
            0 => b,
            DEGREE => a,
            _ => mid + 0.5 * (b - a) * (std::f64::consts::PI * j as f64 / DEGREE as f64).cos(),
        };
        let from = poses.iter().map(|p| p.u).min_by(|x, y| (x - mid).abs().total_cmp(&(y - mid).abs())).expect("the first pose");
        let mut order: Vec<usize> = (0..=DEGREE).collect();
        order.sort_by(|&i, &j| (at(i) - from).abs().total_cmp(&(at(j) - from).abs()));
        let mut found = [0; DEGREE + 1];
        for j in order {
            found[j] = self.pose(at(j), poses)?;
        }
        let wires = (0..self.count)
            .map(|w| {
                (0..poses[found[0]].numbers[w].len())
                    .map(|i| {
                        std::array::from_fn(|k| {
                            let end = |j: usize| if j == 0 || j == DEGREE { 0.5 } else { 1. };
                            let sum: f64 =
                                (0..=DEGREE).map(|j| end(j) * poses[found[j]].numbers[w][i] * (std::f64::consts::PI * (j * k % (2 * DEGREE)) as f64 / DEGREE as f64).cos()).sum();
                            2. / DEGREE as f64 * end(k) * sum
                        })
                    })
                    .collect()
            })
            .collect();
        Ok(Stretch { a, b, wires })
    }

    /// Prove a stretch over every moment of it.
    fn prove(&self, s: &Stretch) -> Result<Shown, Miss> {
        use rayon::prelude::*;
        const CELLS: usize = 16;
        let all = Asked::all(self.count, self.pieces(s));
        let spent = std::sync::atomic::AtomicUsize::new(0);
        let found: Vec<Result<Shown, Miss>> = cells(s.a, s.b, CELLS).into_par_iter().map(|at| self.cell(s, at, all.clone(), &spent)).collect();
        found.into_iter().try_fold(Shown::NONE, |a, b| b.map(|b| a.and(b)))
    }

    /// The pieces of each conductor: a lead, two arcs to a joint, a lead.
    fn pieces(&self, s: &Stretch) -> usize {
        let per = if self.count == 1 { 9 } else { 6 };
        2 * ((s.wires[0].len() - 1) / per + 1) + 2
    }

    fn cell(&self, s: &Stretch, (a, b): (f64, f64), mut asked: Asked, spent: &std::sync::atomic::AtomicUsize) -> Result<Shown, Miss> {
        let (mid, half, more) = halved(a, b);
        let router = Router { ctx: self.drive.around(&self.router.ctx, a, b), fields: vec![], ..*self.router };
        let miss = |why: Loss| Miss { at: mid, why };
        let drawn = self.drawn(s, mid, half, &self.drive.over(&self.router.ctx, a, b));
        let mut shown = Shown::NONE;
        // Its length and bend, of each conductor still asked of.
        asked.lengths.retain(|&w| {
            let o = drawn[w].off;
            shown.off = shown.off.max(if o.v <= OFF { o.v } else { 0. });
            o.v > OFF
        });
        asked.bends.retain(|&w| {
            let k = drawn[w].curve;
            let fits = k.v <= 1. / self.router.bend;
            shown.bend = shown.bend.min(if fits { 1. / k.v } else { f64::INFINITY });
            !fits
        });
        if asked.lengths.iter().any(|&w| drawn[w].off.m > OFF) || asked.bends.iter().any(|&w| drawn[w].curve.m > 1. / self.router.bend) {
            return Err(miss(Loss::Jumps));
        }
        let clear = router.radius + router.gap;
        // Pieces of one conductor closer along it than half a turn at the
        // bend limit cannot meet. Its lengths move a little within the interval.
        let local = std::f64::consts::PI * router.bend * 0.999;
        let apart = |&((w, i), (x, j)): &((usize, usize), (usize, usize))| {
            let (p, q) = (&drawn[w], &drawn[x]);
            let (gap, local) = if w == x { (2. * router.radius, local - (q.starts[j] - p.starts[i + 1])) } else { (2. * router.radius + router.gap, 0.) };
            super::apart(p.pieces[i], q.pieces[j], gap + p.stray[i] + q.stray[j], local, 26)
        };
        asked.pairs.retain(|x| !apart(x));
        if !asked.clear.is_empty() && !self.router.fields.is_empty() {
            let mut slots = Vec::new();
            let mut choices = Vec::new();
            let bounds = (asked.clear.iter())
                .map(|&(w, i)| drawn[w].pieces[i].bounds(clear + drawn[w].stray[i]))
                .reduce(|a, b| std::array::from_fn(|k| hull(a[k], b[k])))
                .expect("a piece asked of");
            let most = asked.clear.iter().map(|&(w, i)| drawn[w].stray[i]).fold(0., f64::max);
            let mut blocked = vec![false; asked.clear.len()];
            for f in &router.held_all(&self.router.fields) {
                choices.clear();
                choices.resize(f.len(), crate::tape::BOTH);
                if eval::eval_interval_plain_in(f, &router.ctx, bounds, Some(choices.as_mut_slice()), &mut slots).lo > clear + most {
                    continue;
                }
                let f = f.simplify(&choices);
                for (&(w, i), blocked) in asked.clear.iter().zip(&mut blocked).filter(|x| !*x.1) {
                    let (piece, reach) = (drawn[w].pieces[i], clear + drawn[w].stray[i]);
                    // Another cable is a hundred pieces, of which a few are near this one.
                    choices.clear();
                    choices.resize(f.len(), crate::tape::BOTH);
                    if eval::eval_interval_plain_in(&f, &router.ctx, piece.bounds(reach), Some(choices.as_mut_slice()), &mut slots).lo > reach {
                        continue;
                    }
                    *blocked = !router.clear(&f.simplify(&choices), piece, reach, 13, &mut slots);
                }
            }
            let mut b = blocked.into_iter();
            asked.clear.retain(|_| b.next().unwrap_or(true));
        } else {
            asked.clear.clear();
        }
        if asked.done() {
            shown.turn = drawn.iter().map(|d| d.turn).fold(0., f64::max);
            return Ok(shown);
        }
        // Too wide an interval, or not so at all: its middle alone says.
        let spent_now = spent.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if !more || half < 2e-3 * (s.b - s.a) || spent_now > 4000 {
            let point = self.router.held(self.drive.around(&self.router.ctx, mid, mid));
            let hits = asked.clear.iter().any(|&(w, i)| point.fields.iter().any(|f| !point.clear(f, drawn[w].pieces[i], clear, 13, &mut Vec::new())));
            let still = |&((w, i), (x, j)): &((usize, usize), (usize, usize))| {
                let (p, q) = (&drawn[w], &drawn[x]);
                let (gap, local) = if w == x { (2. * router.radius, local - (q.starts[j] - p.starts[i + 1])) } else { (2. * router.radius + router.gap, 0.) };
                super::apart(p.pieces[i], q.pieces[j], gap, local, 26)
            };
            if hits {
                return Err(miss(Loss::Pose(Why::Blocked)));
            }
            if !asked.pairs.iter().all(still) {
                return Err(miss(Loss::Pose(Why::Crowded)));
            }
            if !more || half < 1e-5 * (s.b - s.a) || spent_now > 40_000 {
                return Err(miss(match (asked.clear.is_empty(), asked.pairs.is_empty()) {
                    (false, _) => Loss::Pose(Why::Blocked),
                    (_, false) => Loss::Pose(Why::Crowded),
                    _ => Loss::Jumps,
                }));
            }
        }
        let first = self.cell(s, (a, mid), asked.clone(), spent)?;
        Ok(shown.and(first).and(self.cell(s, (mid, b), asked, spent)?))
    }

    /// Each conductor at the middle of an interval, and how far it strays over it.
    fn drawn(&self, s: &Stretch, mid: f64, half: f64, over: &Ctx) -> Vec<Drawn> {
        let x = (((mid - s.a) - (s.b - mid)) / (s.b - s.a)).clamp(-1., 1.);
        // Its rate by half the interval, as a jet's.
        let r = 2. * (half / (s.b - s.a));
        let (mut t, mut d) = ([1.; DEGREE + 1], [0.; DEGREE + 1]);
        (t[1], d[1]) = (x, 1.);
        for j in 2..=DEGREE {
            t[j] = 2. * x * t[j - 1] - t[j - 2];
            d[j] = 2. * t[j - 1] + 2. * x * d[j - 1] - d[j - 2];
        }
        let mut c = Over;
        // T_j'' is at most j^2 (j^2 - 1) / 3 on [-1, 1].
        let jet = |c: &Over, k: &[f64; DEGREE + 1]| {
            let sum = |t: &[f64; DEGREE + 1]| k.iter().zip(t).map(|(k, t)| k * t).sum::<f64>();
            let size: f64 = k.iter().map(|k| k.abs()).sum();
            let second: f64 = k.iter().enumerate().map(|(j, k)| k.abs() * ((j * j) as f64 * ((j * j) as f64 - 1.) / 3.)).sum::<f64>() * r * r;
            let (m, d) = (sum(&t), sum(&d) * r);
            let (e, de) = (1e-14 * size, 1e-12 * size * r + second);
            c.jet(I::ENTIRE, I::new(m - e, m + e), I::new(d - de, d + de))
        };
        let ends = self.ends.map(|e| e.jets(over, half));
        let lead = self.lead();
        let per = if self.count == 1 { 9 } else { 6 };
        (0..self.count)
            .map(|w| {
                let (pin_a, first) = tip(&mut c, ends[0], self.offset(w), lead.0, false);
                let (pin_b, last) = tip(&mut c, ends[1], self.offset(w), lead.1, true);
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
                Drawn::new(&mut c, self.length, lead, (pin_a, pin_b), &joints, &rows)
            })
            .collect()
    }
}

/// A number's size over an interval and at its middle.
#[derive(Clone, Copy)]
struct Size {
    v: f64,
    m: f64,
}

/// A conductor over an interval of the motion.
struct Drawn {
    /// Its pieces at the middle, how far each strays from there, and how far along each starts.
    pieces: Vec<Piece>,
    stray: Vec<f64>,
    starts: Vec<f64>,
    off: Size,
    curve: Size,
    /// The most a lone path's row turns, per mm along its arcs.
    turn: f64,
}

impl Drawn {
    fn new(c: &mut Over, length: f64, lead: (f64, f64), (pin_a, pin_b): ([Jet; 3], [Jet; 3]), joints: &[Joint<Jet>], rows: &[[Jet; 3]]) -> Drawn {
        let mid = |v: [Jet; 3]| v.map(|x| x.m.mid());
        let far = |v: [Jet; 3]| interval::norm(v.map(|x| mag(x.d)));
        let (first, last) = (joints[0].at, joints[joints.len() - 1].at);
        let mut d = Drawn {
            pieces: vec![Piece { a: mid(pin_a), b: mid(first), arc: None }],
            stray: vec![far(pin_a).max(far(first))],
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
                let way = c.less(bow.b, bow.a);
                d.turn = d.turn.max(turned.map_or(0., |w| w / c.dot(way, bow.t).v.lo.max(1e-9)));
                total = c.add(total, bow.length);
                let kk = c.dot(bow.k, bow.k);
                d.curve.v = d.curve.v.max(kk.v.hi.sqrt());
                let (a, b, t, k) = (mid(bow.a), mid(bow.b), mid(bow.t), mid(bow.k));
                let (l, size) = (bow.length.m.mid(), norm(k));
                d.curve.m = d.curve.m.max(size);
                d.pieces.push(if !(size * l > 1e-9) {
                    Piece { a, b, arc: None }
                } else {
                    let n = scale(k, 1. / size);
                    Piece { a, b, arc: Some((add(a, scale(n, 1. / size)), cross(t, n), 1. / size, size * l)) }
                });
                // An arc is the conic its ends and apex control, its weight
                // the cosine of half its turn: it strays no more than they
                // do, and as far as its weight pulls it toward its apex.
                let ends = far(bow.a).max(far(bow.b)).max(far(bow.apex));
                let bulge = norm(sub(mid(bow.apex), scale(add(a, b), 0.5)));
                d.stray.push(ends + 0.5 * mag(bow.lean.d) * (bulge + 2. * ends));
                d.starts.push(d.starts[d.starts.len() - 1] + l);
            }
        }
        d.pieces.push(Piece { a: mid(last), b: mid(pin_b), arc: None });
        d.stray.push(far(pin_b).max(far(last)));
        d.starts.push(d.starts[d.starts.len() - 1] + lead.1);
        let short = c.lit(length);
        let off = c.sub(total, short);
        d.off = Size { v: mag(off.v), m: mag(off.m) };
        d
    }
}

type At = (usize, usize);

/// What is still to be shown of an interval: of conductors, of their
/// pieces, and of pairs of pieces.
#[derive(Clone)]
struct Asked {
    lengths: Vec<usize>,
    bends: Vec<usize>,
    clear: Vec<At>,
    pairs: Vec<(At, At)>,
}

impl Asked {
    fn all(count: usize, pieces: usize) -> Asked {
        let each: Vec<At> = (0..count).flat_map(|w| (0..pieces).map(move |i| (w, i))).collect();
        let pairs = (0..each.len()).flat_map(|i| (i + 1..each.len()).map(move |j| (i, j))).map(|(i, j)| (each[i], each[j])).collect();
        Asked { lengths: (0..count).collect(), bends: (0..count).collect(), clear: each, pairs }
    }

    fn done(&self) -> bool {
        self.lengths.is_empty() && self.bends.is_empty() && self.clear.is_empty() && self.pairs.is_empty()
    }
}

/// Whether the ports stay where they are loaded at every moment looked at:
/// a cable that may as well be still, and is claimed to be.
pub(super) fn holds(drive: &Drive, ends: [&End; 2], still: &Ctx) -> bool {
    let at = |u: f64| ends.map(|e| e.port(&drive.at(still, u)));
    let first = at(drive.at);
    looks(drive).all(|u| at(u).iter().zip(&first).all(|(p, q)| norm(sub(p.point, q.point)).max(norm(sub(p.exit, q.exit))).max(norm(sub(p.row, q.row))) < 1e-9))
}

/// What a cable is followed for: how many wires how far apart, which way
/// its slack bows, and the length it is cut to, if it is.
#[derive(Clone, Copy)]
pub(super) struct Order {
    pub(super) count: usize,
    pub(super) pitch: f64,
    pub(super) bias: V3,
    pub(super) length: Option<f64>,
}

/// Moments a motion is looked at to choose a length or say what is short.
fn looks(d: &Drive) -> impl Iterator<Item = f64> {
    let (lo, hi) = (d.lo, d.hi);
    (0..=16).map(move |i| lo + (hi - lo) * (i as f64 / 16.))
}

/// Follow one cable, cut to `order.length` or to the length its motion
/// asks for, over the whole motion. By the obstacles' value first, then by
/// their solid, as a still cable is; bowing each way in turn.
pub(super) fn follow(routers: [&Router; 2], drive: &Drive, ends: [&End; 2], order: Order) -> Result<Followed, (Lost, Option<(f64, f64)>)> {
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
                    let mut f = Follower { router, drive, ends, count: order.count, pitch: order.pitch, bias: order.bias, length, bow, still, round, arcs };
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

impl Followed {
    /// The cable as formulas of the drive: for each conductor its length and
    /// roll, its pieces as any path's, its bows, and its tightest bend and
    /// how fast its row turns (std's moving-path).
    pub(super) fn values(&self, g: &mut Graph, drive: &Drive, ends: [&End; 2], order: Order, radius: f64) -> Vec<Value> {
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
        let lead = (ends[0].lead.max(radius), ends[1].lead.max(radius));
        let per = if order.count == 1 { 9 } else { 6 };
        let field = |n: NodeId| Value::Field(n, None);
        let point = |p: [NodeId; 3]| Value::list(p.map(field).to_vec());
        (0..order.count)
            .map(|w| {
                let offset = order.pitch * (w as f64 - (order.count - 1) as f64 / 2.);
                let (pin_a, first) = tip(g, ends[0].nodes, offset, lead.0, false);
                let (pin_b, last) = tip(g, ends[1].nodes, offset, lead.1, true);
                let rows = [0, 1].map(|e| g.unit(ends[e].nodes[2]));
                let n = self.stretches[0].wires[w].len() - 1;
                let (mut joints, mut turned) = (vec![first], vec![rows[0]]);
                for k in 0..n / per {
                    let mut three = |i: usize| std::array::from_fn(|x| number(g, w, per * k + i + x));
                    let (at, along) = (three(0), three(3));
                    let row = (per == 9).then(|| three(6));
                    joints.push(Joint { at, along: g.unit(along) });
                    turned.extend(row.map(|r| g.unit(r)));
                }
                joints.push(last);
                turned.push(rows[1]);
                let line = |g: &mut Graph, l: f64, a, b| Value::list(vec![field(g.constant(0.)), field(g.constant(l)), point(a), point(b)]);
                let mut pieces = vec![line(g, lead.0, pin_a, first.at)];
                let mut drawn = Vec::new();
                for (i, j) in joints.windows(2).enumerate() {
                    let half = g.constant(0.5);
                    let row = (per == 9).then(|| {
                        let sum = g.plus(turned[i], turned[i + 1]);
                        [turned[i], g.times(sum, half), turned[i + 1]]
                    });
                    for (e, bow) in bows(g, j[0], j[1]).into_iter().enumerate() {
                        pieces.push(arc(g, &bow));
                        let mut b: Vec<Value> = [bow.a, bow.t, bow.k, bow.b, bow.u].map(point).to_vec();
                        b.extend(row.iter().flat_map(|r| [point(r[e]), point(r[e + 1])]));
                        drawn.push(Value::list(b));
                    }
                }
                pieces.push(line(g, lead.1, last.at, pin_b));
                let (length, roll, bend, turn) = (g.constant(self.length), number(g, w, n), g.constant(self.bend), g.constant(self.turn));
                Value::list(vec![Value::list([length, roll].map(field).to_vec()), Value::list(pieces), Value::list(drawn), Value::list([bend, turn].map(field).to_vec())])
            })
            .collect()
    }
}

/// A bow as a path's arc. One that is straight has no centre: a curve of a
/// thousand kilometres' radius stands in for it, a nanometre off.
fn arc(g: &mut Graph, bow: &Bow<NodeId>) -> Value {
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
    let field = |n: NodeId| Value::Field(n, None);
    let point = |p: [NodeId; 3]| Value::list(p.map(field).to_vec());
    let kind = g.constant(1.);
    Value::list(vec![field(kind), field(bow.length), point(centre), point(axis), field(r), point(from), field(angle), field(r)])
}

#[cfg(test)]
mod tests {
    use super::*;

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
                router: &empty,
                drive: &drive,
                ends: [&ends[0], &ends[1]],
                count: 1,
                pitch: 0.,
                bias: [0., 0., 1.],
                length: 90.,
                bow: 0,
                still: None,
                round: 0,
                arcs: 12,
            };
            let mut poses = vec![f.first().unwrap().0];
            let stretch = f.stretch(0., 0.55, &mut poses).unwrap_or_else(|e| panic!("{e:?}"));
            f.router = &router;
            assert_eq!(f.prove(&stretch).is_ok(), clear, "solid at {}", g.as_const(at).unwrap());
        }
    }
}
