//! Inverse dynamics by Kane's method: f_k = sum Jv_k . m (a - g) + Jw_k . (I alpha + omega x I omega);
//! actuators supply B^T tau = f, split by least norm weighted by each one's span of limits.

mod bodies;
mod bounded;
mod build;
mod couplings;
mod drives;
mod forcing;
mod inverse;
mod kinematics;
mod load_clock;
pub(crate) use load_clock::LoadClock;
mod line;
mod moves;
pub(crate) mod own;
mod refusal;
mod sampling;
mod spin;
mod step_key;
mod wire_weight;

pub mod modes;
pub mod springs;

#[cfg(test)]
mod retention_tests;
#[cfg(test)]
mod tests;

pub(crate) use self::bounded::Plan;
pub use self::build::riding;
pub(crate) use self::build::{carried, joint_axis};
pub(crate) use self::couplings::{CLOSES, times_up};
pub use self::couplings::{Friction, Reach, Site, enters, losses, times};
pub use self::drives::shares;
pub(crate) use self::drives::{eigen, pinv};
pub(crate) use self::forcing::{Source, Strays};
pub use self::moves::MassMoves;
pub use self::refusal::PointEffort;
pub(crate) use self::refusal::{arm, eased};
#[cfg(test)]
pub(crate) use self::sampling::CHOSEN;
pub use self::sampling::{OFF_LINE, REACTION_STEPS, STEPS, Serve};
#[cfg(test)]
pub(crate) use self::spin::{known_round as spin_known_round, project_measure as spin_project_measure, radial_shift_error as spin_radial_shift_error};

use self::build::{path_frame, rides};
use self::drives::dot_n;
use self::kinematics::nums;
pub(crate) use self::line::Line;
use self::sampling::Chosen;
pub(crate) use self::sampling::Tracked;
use ink_core::eval::{Ctx, eval_point};
use ink_core::graph::{Graph, NodeId, Var};
use ink_core::interval::I;
use ink_core::tape::Tape;
use ink_core::v3::{add, cross, dot, norm, sub};
use ink_lang::view::ModelView;
use ink_lang::{Doc, InkError};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) enum Num {
    C(f64),
    T(Arc<Tape>),
    S(Arc<Tape>, Arc<Tape>),
}

impl Num {
    pub(crate) fn of(g: &Graph, n: NodeId) -> Num {
        match g.constant_value(n) {
            Some(c) => Num::C(c),
            None => Num::T(Arc::new(Tape::new(g, n))),
        }
    }

    fn timed(d: &mut Doc, n: NodeId) -> Num {
        if !d.solves_read(&[n]).iter().any(|&i| d.solves[i].on_t) {
            return Num::of(&d.g, n);
        }
        let r = d.derivative(n, Var::T);
        Num::sampled(&d.g, n, r)
    }

    /// What a solve on t sets, with its rate: read at moments alone.
    fn sampled(g: &Graph, n: NodeId, rate: NodeId) -> Num {
        Num::S(Arc::new(Tape::new(g, n)), Arc::new(Tape::new(g, rate)))
    }

    pub(crate) fn at(&self, ctx: &Ctx) -> f64 {
        match self {
            Num::C(c) => *c,
            Num::T(t) | Num::S(t, _) => eval_point(t, ctx, [0.0; 3]),
        }
    }

    fn at_points(&self, ctx: &Ctx, pts: &[[f64; 3]], out: &mut Vec<f64>) {
        match self {
            Num::C(c) => {
                out.clear();
                out.resize(pts.len(), *c);
            }
            Num::T(t) | Num::S(t, _) => ink_core::eval::eval_points(t, ctx, pts, out),
        }
    }

    fn over(&self, ctx: &Ctx) -> I {
        match self {
            Num::C(c) => I::point(*c),
            Num::T(t) => ink_core::eval::eval_interval(t, ctx, [I::point(0.0); 3], None),
            Num::S(..) => I::ENTIRE,
        }
    }

    /// `over`, each switch read by cases too: over a join its terms all take one side at once, then the other, and the
    /// bound is the hull of both. So a value the same on each side is bounded there as closely as on either, and one
    /// that jumps keeps both its values. Asked only where the step has no rate, a join in it: elsewhere halving brings
    /// `over` as close, for less.
    fn over_sides(&self, ctx: &Ctx) -> I {
        let origin = [I::point(0.0); 3];
        match self {
            Num::T(t) if crate::steps::rate_in(t, ctx, origin).is_none() => ink_core::interval::meet(self.over(ctx), ink_core::eval::eval_interval_cases(t, ctx, origin)),
            _ => self.over(ctx),
        }
    }
}

type M3 = [[f64; 3]; 3];
type V3 = [f64; 3];

fn mul(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn tr(a: &M3) -> M3 {
    std::array::from_fn(|i| std::array::from_fn(|j| a[j][i]))
}

fn mv(a: &M3, v: &V3) -> V3 {
    std::array::from_fn(|i| (0..3).map(|k| a[i][k] * v[k]).sum())
}

fn vee(w: &M3) -> V3 {
    [0.5 * (w[2][1] - w[1][2]), 0.5 * (w[0][2] - w[2][0]), 0.5 * (w[1][0] - w[0][1])]
}

fn rot(e: &[f64]) -> M3 {
    [[e[0], e[1], e[2]], [e[3], e[4], e[5]], [e[6], e[7], e[8]]]
}

fn split(e: &[f64]) -> (M3, V3) {
    (rot(e), [e[9], e[10], e[11]])
}

fn joint_partial(r: &M3, p: &[f64], axis: V3, origin: V3, turn: bool) -> (M3, V3) {
    if turn {
        let [x, y, z] = axis;
        let w = [[0.0, -z, y], [z, 0.0, -x], [-y, x, 0.0]];
        let arm = std::array::from_fn(|k| p[k] - origin[k]);
        (mul(&w, r), mv(&w, &arm))
    } else {
        ([[0.0; 3]; 3], axis)
    }
}

struct Placement {
    pose: std::sync::OnceLock<Option<Tape>>,
    /// A solve supplies some of the pose at each instant. Its values have no bound between samples.
    reads_time_solve: bool,
    r: [Num; 9],
    dr: [Num; 9],
    p: [Num; 3],
    dp: [Num; 3],
    dt2: [Num; 12],
    dq: Vec<(usize, [Num; 12])>,
}

struct Body {
    label: String,
    mass: f64,
    /// mm, body frame.
    center: V3,
    /// g mm^2 about the centre of mass, body frame.
    inertia: M3,
    at: Placement,
    spin: Option<(usize, (V3, V3))>,
    rest: Option<(Arc<Turn>, M3, V3)>,
    unknown: [f64; 2],
    measure_pivot: Option<V3>,
    measure: Vec<(f64, V3, M3)>,
    /// Enclosure in the body frame, for the moment of a possible contact load.
    reach: [V3; 2],
    of: Vec<usize>,
    apart: bool,
    released: Vec<usize>,
}

struct Applied {
    force: [Num; 3],
    torque: [Num; 3],
    at: [Num; 3],
    on: [Num; 12],
    dq: Vec<(usize, [Num; 12])>,
    of: Vec<usize>,
    apart: bool,
    path: String,
    released: Vec<usize>,
    rest: Option<Arc<Turn>>,
    /// Its point stays where it is as the part moves.
    stays: bool,
    /// The assembly stating it, in whose axes it is.
    within: String,
    /// Of each released joint that carries it: whether its point, and its direction, go with that joint's give.
    leans: Vec<(usize, bool, bool)>,
}

struct Coupled {
    name: String,
    lines: Vec<([Num; 3], [Num; 3], Num, Num)>,
    /// Its lines pass a moment about U alone (a shaft coupling): no force, H = 1 mm, so a tension is its torque in N mm.
    torque: bool,
    /// Its lines push as they pull (a pinned link, a pin: a loop's closure): a tension is a force of either sign, and it loses nothing.
    link: bool,
    /// Its lines' rates over t where the model closes a loop, each (dP/dt, dU/dt, dH/dt): a link's closure's acceleration
    /// reads its own (`link_dt_error`), and the closure's rate over t every line's.
    line_rates: Vec<([Num; 3], [Num; 3], Num)>,
    first: usize,
    pretension: Option<Num>,
    held: bool,
    efficiency: Option<(Num, Num)>,
    share: Option<Num>,
    side: Vec<i8>,
    carries: Vec<[bool; 2]>,
    /// Per reaction and end, whether it carries each joint of the end's `chain`: that joint itself, or what holds it (a bracket).
    holds: Vec<[Vec<bool>; 2]>,
    ends: [End; 2],
}

impl Coupled {
    fn line_range(&self) -> std::ops::Range<usize> {
        self.first..self.first + self.lines.len()
    }

    fn moves(&self, coords: &[usize]) -> bool {
        self.ends.iter().flat_map(End::chain).any(|i| i.along.iter().any(|(k, _)| coords.contains(k)))
    }

    /// Line `i` at this moment: a link's as the line alone (`Line::link`), another's at its own point. `Line::NONE` where a
    /// link's direction is none or its point not finite.
    pub(crate) fn line_at(&self, i: usize, ctx: &Ctx) -> Line {
        let v3 = |n: &[Num; 3]| -> V3 { n.each_ref().map(|e| e.at(ctx)) };
        let (p, raw) = (v3(&self.lines[i].0), v3(&self.lines[i].1));
        let (dp, draw) = self.line_rates.get(i).map_or(([0.0; 3], [0.0; 3]), |(dp, du, _)| (v3(dp), v3(du)));
        if self.link { Line::link(p, raw, dp, draw).unwrap_or(Line::NONE) } else { Line::at(p, raw, dp, draw) }
    }

    /// A joint, not a transmission: a shaft coupling or a loop's closure, which passes its load whole and states no efficiency.
    fn joint(&self) -> bool {
        self.torque || self.link
    }

    pub(crate) fn unsound(&self, ctx: &Ctx) -> Option<String> {
        let eff = self.efficiency.as_ref().map(|(e, b)| (e.at(ctx), b.at(ctx)));
        if let Some(t0) = self.pretension.as_ref().map(|n| n.at(ctx))
            && !(t0 >= 0.0 && t0.is_finite())
        {
            return Some(format!("the pretension of {} is {t0}: it is a tension, at least 0 and finite", self.name));
        }
        let (e, b) = eff.filter(|&(e, b)| !(e > 0.0 && e <= 1.0 && b <= 1.0 && b.is_finite()))?;
        Some(format!("the efficiency of {} is {e} forward and {b} back: forward it is in (0, 1], back a finite number at most 1", self.name))
    }
}

struct End {
    path: String,
    on: [Num; 12],
    dt: [Num; 12],
    /// A link's end's second rate over t (`link_dt_error`).
    dt2: Option<[Num; 12]>,
    dq: Vec<(usize, [Num; 12])>,
    input: Option<Input>,
    /// Frames above and below `input`'s joint motion (for proving no extra placement spin in bounded steps).
    outside: Option<([Num; 12], [Num; 12], bool)>,
    carriers: Vec<Input>,
    /// Per line, where it meets this end, to tell a wheel its lines are wound on from a part they are tied to. None where a
    /// line is no span (a tooth's, a thread's).
    meets: Option<Vec<Meets>>,
}

struct Meets {
    at: [Num; 3],
    /// Per coordinate: the point's partial, and that of the line's own point (B's), which the first is worked out from.
    along: Vec<(usize, [Num; 3], [Num; 3])>,
}

impl End {
    /// Whether its lines are spans clamped or tied to it: they meet it at a point that moves as it does there, along every
    /// coordinate, where a wheel turns under a tangent point that does not go round with it.
    fn tied(&self, ctx: &Ctx) -> bool {
        let Some(lines) = &self.meets else { return false };
        let v3 = |n: &[Num; 3]| -> V3 { n.each_ref().map(|e| e.at(ctx)) };
        let of = |n: &[Num; 12]| split(&n.each_ref().map(|e| e.at(ctx)));
        let (r, o) = of(&self.on);
        lines.iter().all(|m| {
            let arm = sub(v3(&m.at), o);
            let part = |k: usize| -> V3 {
                self.dq.iter().find(|x| x.0 == k).map_or([0.0; 3], |(_, d)| {
                    let (dr, dp) = of(d);
                    add(mv(&mul(&dr, &tr(&r)), &arm), dp)
                })
            };
            let ks = m.along.iter().map(|x| x.0).chain(self.dq.iter().map(|x| x.0).filter(|k| !m.along.iter().any(|x| x.0 == *k)));
            ks.into_iter().all(|k| {
                let (at, near) = m.along.iter().find(|x| x.0 == k).map_or(([0.0; 3], [0.0; 3]), |(_, a, n)| (v3(a), v3(n)));
                let own = part(k);
                norm(sub(at, own)) <= 1e-6 * (norm(at) + norm(own)) + 1e-9 * norm(near)
            })
        })
    }

    fn chain(&self) -> impl Iterator<Item = &Input> {
        self.input.iter().chain(&self.carriers)
    }

    /// Where `joint` is in its `chain`.
    fn at(&self, joint: &str) -> Option<usize> {
        self.chain().position(|i| i.joint == joint)
    }
}

#[derive(Clone)]
struct Input {
    joint: String,
    frame: [Num; 12],
    axis: usize,
    turn: bool,
    rate: Num,
    /// Explicit partial derivative d(drive)/dt holding coordinates fixed (rate - sum_k along[k] * dq[k]).
    partial_t: Num,
    along: Vec<(usize, Num)>,
}

impl Input {
    /// Whether it moves at this moment, or would were some coordinate to: not a joint stopped for now (`max`).
    fn moves(&self, ctx: &Ctx) -> bool {
        self.rate.at(ctx) != 0.0 || self.along.iter().any(|(_, d)| d.at(ctx) != 0.0)
    }
}

struct Balancing {
    reaction: usize,
    axis: usize,
    turn: bool,
    /// Its joint's frame's rate over t, where the model closes a loop (the closure's rate over t reads it).
    rate: Option<[Num; 12]>,
}

pub struct Reaction {
    /// The thread alone can bound a passive guide even when shaft torque stays open.
    guide_thread: Option<Thread>,
    unverified_load: Option<String>,
    pub path: String,
    frame: [Num; 12],
    pub carries: Vec<String>,
    pub without_mass: Vec<String>,
    pub unbounded: Vec<String>,
    pub leaves_out: Vec<String>,
    coords: Vec<usize>,
    pub moves_with: Vec<String>,
    pub moved_by_t: Vec<String>,
    pub belts: Vec<String>,
}

#[derive(Clone)]
pub struct Wrench {
    pub force: V3,
    pub moment: V3,
    pub frame: [f64; 12],
    noise: (f64, f64),
}

impl Wrench {
    pub(crate) fn of(force: V3, moment: V3, frame: [f64; 12]) -> Wrench {
        Wrench { force, moment, frame, noise: (0.0, 0.0) }
    }

    pub fn in_frame(&self, frame: &[f64]) -> (V3, V3) {
        let (r, o) = split(frame);
        let oxf = cross(o, self.force);
        let m: V3 = std::array::from_fn(|k| self.moment[k] - oxf[k]);
        (mv(&tr(&r), &self.force), mv(&tr(&r), &m))
    }

    pub fn local(&self) -> (V3, V3) {
        self.in_frame(&self.frame)
    }

    pub fn in_local(&self, local: &[f64; 12]) -> (V3, V3) {
        let ((rj, tj), (rl, tl)) = (split(&self.frame), split(local));
        let r = mul(&rj, &rl);
        let t = mv(&rj, &tl);
        let mut world = [0.0; 12];
        for i in 0..3 {
            world[3 * i..3 * i + 3].copy_from_slice(&r[i]);
            world[9 + i] = t[i] + tj[i];
        }
        self.in_frame(&world)
    }

    pub(crate) fn rounding(&self) -> (f64, f64) {
        self.noise
    }

    pub(crate) fn float(&self) -> (f64, f64) {
        (self.noise.0 / ROUNDING * FLOAT, self.noise.1 / ROUNDING * FLOAT)
    }
}

pub struct MadeRound {
    pub body: String,
    pub first: f64,
    pub second: f64,
}

#[derive(Clone, Debug)]
pub struct SpinCentre {
    pub body: String,
    pub within: f64,
    pub of: Vec<usize>,
}

struct Strip {
    label: String,
    mass: f64,
    err: f64,
    shift: Num,
    length: Num,
    closed: bool,
    total: Num,
    starts: Vec<Num>,
    lengths: Vec<Num>,
    sweeps: Vec<Option<Num>>,
    pieces: Vec<Point>,
    ends: Vec<[[Num; 3]; 2]>,
    on: Vec<Rides>,
    of: Vec<usize>,
    apart: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Rides {
    Span(usize, usize),
    Wrap(usize, usize, usize),
}

struct Point {
    pos: [Num; 3],
    acc: [Num; 3],
    dq: Vec<(usize, [Num; 3])>,
}

pub struct Coordinate {
    unverified_load: Option<String>,
    pub name: String,
    q: Num,
    dq: Num,
    ddq: Num,
    dddq: Num,
    d4q: Num,
    moves: bool,
}

pub struct Actuator {
    pub(crate) accuracy: Option<f64>,
    pub path: String,
    /// Why its limits have no value: refused, they would be read as 0.
    unavailable: Option<String>,
    pub(crate) unverified_load: Option<String>,
    pub(crate) rms_refusal: Option<String>,
    pub(crate) estimated_join: bool,
    pub(crate) estimated_inputs: Vec<String>,
    pub(crate) estimated_motion: Vec<String>,
    pub turn: bool,
    along: Vec<Num>,
    drive: Num,
    rate: Num,
    lo: Num,
    hi: Num,
    gap: Num,
    coupled: Vec<usize>,
    holding_screw: Option<StaticScrew>,
    pub leaves_out: Vec<String>,
    pub source: String,
    command: Option<Num>,
}

const UNRESOLVED_SCREW: &str = "Static friction in a stationary screw leaves the torque and any intermediate transmission loads open. Bounding them requires known efficiency, constant inputs and a single directly driven screw.";

/// A stationary screw can transmit a range of torques even with a known thrust.
enum StaticScrew {
    Direct(Thread),
    Unresolved(Vec<usize>),
}

#[derive(Clone, Copy)]
struct Thread {
    coupling: usize,
    pitch: f64,
    e: f64,
    eb: f64,
    explicit_reverse: bool,
}

impl step_key::InputKey for StaticScrew {
    fn put(&self, fp: &mut ink_core::graph::Fingerprint) {
        match self {
            Self::Direct(thread) => thread.put(fp.word(0)),
            Self::Unresolved(cs) => cs.put(fp.word(1)),
        }
    }
}

impl Actuator {
    fn locked_screw(&self) -> Option<usize> {
        match self.holding_screw {
            Some(StaticScrew::Direct(Thread { coupling, eb, explicit_reverse: true, .. })) if eb <= 0.0 => Some(coupling),
            _ => None,
        }
    }
}

struct States {
    of: Vec<(usize, Option<(usize, usize)>)>,
    t0: usize,
}

pub struct PathStep {
    pub speed: Option<f64>,
    pub accel: Option<f64>,
    pub jerk: Option<f64>,
    pub rate: I,
    pub acc: I,
}

pub struct Speed {
    pub path: String,
    pub(crate) rate: Num,
    pub(crate) lo: Num,
    pub(crate) hi: Num,
}

struct Turn {
    link: String,
    axis: usize,
    frame: [Num; 12],
    dt: [Num; 12],
    dt2: [Num; 12],
    dq: Vec<(usize, [Num; 12])>,
    angle: Num,
    rate: Num,
    acc: Num,
    along: Vec<(usize, Num)>,
}

struct Group {
    turn: Arc<Turn>,
    members: Vec<(String, usize, M3, V3)>,
    effort: bool,
}

/// A wire that joints are asked to move and no answer counts all of (`Model::wires_note`).
pub(crate) struct WireLeft {
    pub(crate) wire: String,
    /// The joints that part what holds it, whose motion bends it; or of one that is not weighed, those that carry it. And the reactions, by their
    /// place in `Model::reactions`, of what is held so.
    pub(crate) joints: Vec<String>,
    pub(crate) reactions: Vec<usize>,
    /// What those joints read, and what a coupling or a motor joins to that; and those couplings.
    pub(crate) coords: Vec<usize>,
    pub(crate) lines: Vec<usize>,
    pub(crate) weighed: bool,
}

/// Wires whose weight may load this actuator but is missing from its effort.
struct OmittedWires {
    note: String,
    grams: Option<f64>,
    stacked: bool,
}

/// A joint, or a cable chain, whose friction no answer counts, and the coordinates that move it.
pub(crate) struct Rubs {
    pub(crate) what: String,
    pub(crate) coords: Vec<usize>,
}

pub struct Model {
    /// m/s^2.
    pub gravity: [f64; 3],
    pub coords: Vec<Coordinate>,
    pub actuators: Vec<Actuator>,
    bodies: Vec<Body>,
    strips: Vec<Strip>,
    loads: Vec<Applied>,
    pub reactions: Vec<Reaction>,
    couplings: Vec<Coupled>,
    balances: Vec<Balancing>,
    drives: Vec<own::Drives>,
    /// Per actuator: its joint, where it may be read there.
    joints: Vec<Option<own::Joint>>,
    pub unseparated: Vec<String>,
    trains: Vec<usize>,
    tracked: Vec<Tracked>,
    groups: Vec<Group>,
    pub(crate) estimated_inputs: Vec<String>,
    pub reads: Vec<String>,
    pub reads_carried: Vec<String>,
    pub span: Option<(f64, f64)>,
    /// Last checked instant, released joint (if any), and why integration must stop.
    pub(crate) load_stops: Vec<(f64, Option<usize>, String)>,
    params: Vec<f64>,
    pub driven_by_nothing: Vec<String>,
    pub held_by_nothing: Vec<String>,
    pub unlinked: Vec<(String, Vec<String>)>,
    pub made_round: Vec<MadeRound>,
    pub spin_centres: Vec<SpinCentre>,
    pub deforming: Vec<(String, Option<f64>)>,
    /// Bodies with a value that is refused, each with why, where the answer stands without them: those that nothing moves,
    /// and a wire that could not be laid.
    pub left_out: Vec<(String, String)>,
    /// Wires whose pull no answer has in it, or whose weight.
    pub(crate) wires: Vec<WireLeft>,
    wires_off: Vec<Option<OmittedWires>>,
    pub(crate) rubs: Vec<Rubs>,
    pub carried: Vec<(String, f64)>,
    pub measured: usize,
    pub published: usize,
    pub spin_inertia: Vec<String>,
    pub res: (f64, f64),
    pub unsettled: Vec<String>,
    pub unsettled_carried: Vec<String>,
    pub massless: Vec<(String, String, Vec<usize>)>,
    sets: Vec<usize>,
    solves: Vec<usize>,
    follow: Option<Arc<ink_lang::Follow>>,
    states: Option<States>,
    roots: Mutex<HashMap<usize, Vec<f64>>>,
    pub simulated: Vec<(usize, [usize; 6])>,
    leaves: Vec<(String, Vec<usize>)>,
    pub speeds: Vec<Speed>,
    springs: Option<springs::Springs>,
    moments: Mutex<HashMap<(u64, Vec<bool>), Arc<Moment>>>,
    cache_steps: bool,
    chosen: Mutex<HashMap<(u64, u64, Option<usize>, Option<(usize, u64)>), Arc<Chosen>>>,
    swept: Mutex<HashMap<(u64, u64), Option<Arc<bounded::Swept>>>>,
    static_bodies: std::sync::OnceLock<Vec<Option<inverse::StaticBody>>>,
    reads_moment: bool,
    pub twin: Option<(ink_lang::Reload, String, Arc<std::sync::OnceLock<Option<Model>>>)>,
}

#[derive(Clone)]
pub struct Moment {
    pub t: f64,
    pub q: Vec<[f64; 3]>,
    pub f: Vec<f64>,
    pub unpowered: Vec<Option<f64>>,
    pub effort: Vec<f64>,
    pub rate: Vec<f64>,
    pub lo: Vec<f64>,
    pub hi: Vec<f64>,
    pub reflected: Vec<f64>,
    noise_f: Vec<f64>,
    noise: Vec<f64>,
    pm: Vec<Vec<f64>>,
    /// The joints an effort is read from, where motors share a coordinate or stand still (`own`); none where its coordinates' need gives it.
    joints: Vec<own::Joints>,
    pub bound_f: Vec<f64>,
    pub bound: Vec<f64>,
    pub mass: Vec<f64>,
    pub mass_w: MassMoves,
    pub mass_t: Vec<f64>,
    pub loss_bound: Vec<f64>,
    uncovered: Vec<Vec<f64>>,
    pub bound_u: Vec<f64>,
    pub reactions: Vec<Wrench>,
    pub tensions: Vec<f64>,
    pub tension_noise: Vec<f64>,
    pub tension_scale: Vec<f64>,
    pub reach: Vec<couplings::Reach>,
    pub fixed: Vec<bool>,
    pub(super) tension_modes: Vec<Option<usize>>,
    /// Geometry or virtual work failed before the tension solve. Keep this even if a static load forces rollback.
    pub invalid_motion: Option<String>,
    pub rounding_reach: couplings::Reach,
    pub frictions: Vec<Friction>,
    pub coupling: Option<String>,
    /// A refusal reason per coupling for component-scoped failures: set when the coupling's component failed
    /// but other components are healthy, so queries about an independent train stay answerable. A coupling
    /// whose train runs alongside a refused one reads its slot as `None` and settles as if solved on its own.
    pub(crate) coupling_refusals: Vec<Option<String>>,
    /// Per coupling: its refusal (scoped, or `coupling` where every one is) is only how lines in parallel share a tension
    /// every one-way line can take. What its train carries is found all the same, so a train passing power whole
    /// (`Model::passes_whole`) answers its efforts; its tensions and reactions stay refused.
    pub(crate) shared: Vec<bool>,
    pub(crate) joint_errors: Vec<(usize, String)>,
    /// The first dead-point reason seen by any component, preserved across all-refused rollback: a belt
    /// that refuses before a dead-point link is reached would otherwise bury the dead-point diagnostic
    /// behind `m.coupling`'s first-refused reason once `joint_errors` is restored. `modes()` reads this
    /// to ensure the dead point is surfaced regardless of component order.
    pub(crate) dead_point: Option<String>,
    /// Its loops' closure (`couple::Basis::closure`): a simulation's step compares its evaluations' to see a dead point between them.
    pub(crate) closure: crate::couple::Closure,
    pub lossless: Vec<usize>,
    /// Couplings whose loss is not found where it falls, and why: their efforts are given, their trains' tensions and reactions not.
    pub(crate) unplaced: Vec<(usize, String)>,
    /// Couplings whose loss is not known to be charged right, and why: nothing that rests on them is given.
    pub(crate) unsplit: Vec<(usize, String)>,
    pub(crate) idle: Vec<(usize, Vec<(usize, f64)>, f64)>,
    pub f_ideal: Vec<f64>,
    pub apart: Vec<f64>,
    pub worst: Vec<f64>,
    pub bm: Vec<Vec<f64>>,
    pub sites: Vec<Site>,
    /// g mm^2 per unit^2: an effort is 1e-6 of it times the accelerations.
    pub gm: Vec<Vec<f64>>,
    /// A row whose inertia is within ROUNDING of its heft carries none (an idler's centre measured a hair off its axis).
    pub heft: Vec<f64>,
    pub command: Vec<Option<f64>>,
    pub fr: Vec<f64>,
    pub noise_r: Vec<f64>,
    pub springs: Option<Arc<springs::At>>,
    /// `Model::bearings`, once asked.
    bearings: std::sync::OnceLock<Arc<InBearings>>,
    pub unsolved: Option<String>,
}

/// A moment with the losses that may be in their wheels' own bearings there, in lots none of which moves what another rests on.
struct InBearings(Vec<Lot>);

type PowerWays = (std::collections::BTreeSet<Vec<(usize, usize)>>, Vec<std::cmp::Ordering>);

/// A wheel's end, and the share of its loss that is in its own bearing.
type InBearing = ((usize, usize), f64);

/// The most losses that move one another found every way they may fall together, two to that many solves a moment.
const MOST_TOGETHER: usize = 6;

/// Losses that move one another's lines.
struct Lot {
    /// The wheels that lose so, here or with another of them in its bearing.
    hubs: std::collections::BTreeSet<(usize, usize)>,
    /// The lines whose pull they move, and those they are a share of.
    pulled: std::collections::BTreeSet<usize>,
    own: std::collections::BTreeSet<usize>,
    /// The moment as power turns round in a coupling, where it does as one of them moves from arm to bearing: what is read may be
    /// least or most there, as teeth push apart whichever way they drive.
    turns: Vec<Moment>,
    /// The moment with some of them in their bearings, the bits of its place here plus 1 saying which. Not `found`: with one of them,
    /// each in turn, for there are too many, and how far what one moves may go is not known.
    ways: Vec<Moment>,
    found: bool,
}

impl Lot {
    fn meets(&self, other: &Lot) -> bool {
        let pulls = |x: &Lot, y: &Lot| !x.pulled.is_disjoint(&y.pulled) || !x.pulled.is_disjoint(&y.own);
        pulls(self, other) || pulls(other, self)
    }

    /// The most below and above what is read that `by` finds, each with how much further it may be.
    fn ends(&self, noise: f64, by: impl Fn(&Moment) -> (f64, f64)) -> [f64; 2] {
        self.ways.iter().chain(&self.turns).map(by).fold([0.0; 2], |[less, more], (by, wider)| {
            if !by.is_finite() || !self.found && by.abs() > noise {
                return [f64::INFINITY; 2];
            }
            [less.max(wider - by), more.max(wider + by)]
        })
    }

    /// How far each way moves a force and moment past what the losses in it do in smaller lots, and how far they are moved where power
    /// turns round.
    fn apart(&self, by: impl Fn(&Moment) -> (V3, V3)) -> Vec<(V3, V3)> {
        let mut out: Vec<(V3, V3)> = self.ways.iter().map(&by).collect();
        if !self.found {
            let unbounded = |x: V3| x.map(|d| if d == 0.0 { 0.0 } else { f64::INFINITY });
            return out.into_iter().map(|(f, m)| (unbounded(f), unbounded(m))).collect();
        }
        for way in 1..=out.len() {
            for part in (1..way).filter(|part| part & way == *part) {
                let less = out[part - 1];
                let x = &mut out[way - 1];
                *x = (ink_core::v3::sub(x.0, less.0), ink_core::v3::sub(x.1, less.1));
            }
        }
        out.extend(self.turns.iter().map(by));
        out
    }
}

impl Moment {
    /// How many of its couplings' pulls and losses have a reason they are not known.
    fn not_found(&self) -> usize {
        let refused = self.coupling_refusals.iter().flatten().count();
        refused + self.unplaced.len() + self.unsplit.len() + usize::from(self.coupling.is_some()) + usize::from(self.unsolved.is_some())
    }

    /// The parts losses are at, which power enters by, and each one's size: none that is nothing but rounding.
    fn lost_at(&self) -> impl Iterator<Item = (&Vec<(usize, usize)>, f64)> {
        let size = |fr: &couplings::Friction| norm(fr.force) + norm(fr.moment);
        let least = 1e-9 * self.frictions.iter().map(size).chain(self.tensions.iter().map(|t| t.abs())).fold(0.0, f64::max);
        self.frictions.iter().filter(|fr| !fr.on_arm()).map(move |fr| (&fr.on, size(fr))).filter(move |x| x.1 > least)
    }

    /// Those parts, and which way each line pulls.
    fn power_ways(&self) -> PowerWays {
        let pulls = |(l, t): (usize, &f64)| if t.abs() <= self.tension_rounding(l) { std::cmp::Ordering::Equal } else { t.total_cmp(&0.0) };
        (self.lost_at().map(|x| x.0.clone()).collect(), self.tensions.iter().enumerate().map(pulls).collect())
    }

    /// The size of the losses and pulls here that `other` has none of so.
    fn turning(&self, other: &PowerWays) -> f64 {
        let lost = self.lost_at().filter(|x| !other.0.contains(x.0)).map(|x| x.1);
        let pulls = self.power_ways().1.into_iter().zip(&other.1).zip(&self.tensions).filter(|((here, there), _)| here != *there).map(|(_, t)| t.abs());
        lost.chain(pulls).sum()
    }

    fn set_coordinate_band(&mut self, band: Vec<f64>) {
        self.bound = self.pm.iter().map(|p| p.iter().zip(&band).map(|(p, d)| times(p.abs(), *d)).sum()).collect();
        self.bound_u = self.uncovered.iter().map(|q| q.iter().zip(&band).map(|(q, d)| times(*q, *d)).sum()).collect();
        self.bound_f = band;
    }

    pub fn rounding(&self, k: usize) -> f64 {
        self.noise_f[k]
    }

    pub(crate) fn noise(&self, a: usize) -> f64 {
        self.noise[a]
    }

    pub(super) fn fixed_margin_unresolved(&self, a: usize) -> bool {
        self.lo[a] == self.hi[a] && self.margin(a) < 0.0 && -self.margin(a) <= self.noise[a]
    }

    pub fn mass_reach(&self, r: usize, frame: &[f64; 12]) -> [f64; 6] {
        let (rot, o) = split(frame);
        let rt = tr(&rot);
        self.mass_w.of(r).fold([0.0; 6], |mut out, (ref df, ref dm)| {
            // 0 times an unknown change is not 0.
            if !known_change(df, dm) {
                return [f64::INFINITY; 6];
            }
            let odf = cross(o, *df);
            let (f, m) = (mv(&rt, df), mv(&rt, &std::array::from_fn(|k| dm[k] - odf[k])));
            for k in 0..3 {
                out[k] += f[k].abs();
                out[3 + k] += m[k].abs();
            }
            out
        })
    }

    pub fn mass_reach_mapped(&self, r: usize, rows: &[[f64; 6]]) -> Vec<f64> {
        let o = [self.reactions[r].frame[9], self.reactions[r].frame[10], self.reactions[r].frame[11]];
        rows.iter()
            .map(|row| {
                self.mass_w
                    .of(r)
                    .map(|(ref df, ref dm)| {
                        if !known_change(df, dm) {
                            return f64::INFINITY;
                        }
                        let odf = cross(o, *df);
                        (0..3).map(|k| row[k] * df[k] + row[3 + k] * (dm[k] - odf[k])).sum::<f64>().abs()
                    })
                    .sum()
            })
            .collect()
    }

    pub fn tension_rounding(&self, l: usize) -> f64 {
        let get = |v: &[f64]| v.get(l).copied().unwrap_or(f64::INFINITY);
        ink_core::interval::sum_up([self.tension_solve_rounding(l), get(&self.tension_noise), get(&self.rounding_reach.t)].into_iter())
    }

    pub(crate) fn tension_solve_rounding(&self, l: usize) -> f64 {
        match (self.tensions.get(l), self.tension_scale.get(l)) {
            (Some(t), Some(s)) if t.is_finite() && s.is_finite() => couplings::times_up(ROUNDING, t.abs().max(*s)),
            _ => f64::INFINITY,
        }
    }

    /// NaN where either side is (f64::min would take the other).
    pub fn margin(&self, a: usize) -> f64 {
        let (above, below) = (self.effort[a] - self.lo[a], self.hi[a] - self.effort[a]);
        if above.is_nan() || below.is_nan() { f64::NAN } else { above.min(below) }
    }
}

pub(crate) fn known_change(df: &V3, dm: &V3) -> bool {
    df.iter().chain(dm).all(|x| x.is_finite())
}

pub(crate) const ROUNDING: f64 = 1e-9;

/// Zero apart from its own rounding at a moment (`point`, its t_span that moment alone): its enclosure there,
/// widened by its width, holds zero. Unit-free: a value cancelling to 5e-17 is this however small its neighbours.
pub(super) fn rounds_to_zero(tape: &ink_core::tape::Tape, point: &ink_core::eval::Ctx) -> bool {
    let r = ink_core::eval::eval_interval(tape, point, [ink_core::interval::I::point(0.0); 3], None);
    let width = r.hi - r.lo;
    r.is_finite() && r.lo - width <= 0.0 && 0.0 <= r.hi + width
}

/// f64's epsilon over the few thousand operations a reaction and a solve on it pass through.
pub(crate) const FLOAT: f64 = 4096.0 * f64::EPSILON;

pub const NO_MASS: &str = "give each a material or density in the file defining it, or the published mass of an assembly placing it, (attr mass M): \
    an effort rests on every moving body's inertia, so none is guessed";

impl Coordinate {
    pub fn moves(&self) -> bool {
        self.moves
    }
}

struct Sets(Vec<usize>);

impl Sets {
    fn find(&mut self, mut k: usize) -> usize {
        while self.0[k] != k {
            self.0[k] = self.0[self.0[k]];
            k = self.0[k];
        }
        k
    }

    fn join(&mut self, ks: &[usize]) {
        for w in ks.windows(2) {
            let (a, b) = (self.find(w[0]), self.find(w[1]));
            self.0[a] = b;
        }
    }
}
