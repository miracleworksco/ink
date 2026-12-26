//! A flat ribbon that never twists. It bends only about its own width, and
//! turns in its own plane by folding flat over a crease at 45 degrees: half
//! a turn round a cylinder along the crease, which leaves it a quarter turn
//! to the side, two radii up, its other face out. Its centreline is a helix
//! there, so every length is exact.
//!
//! The two rows say how many folds: parallel and in line, none; square, one;
//! parallel and set apart across the ribbon, two. Where each fold sits and
//! how the runs between them bend is searched, shortest first. What is
//! checked is the strip itself, its width and thickness, not a tube about
//! its centreline: against the obstacles by their solid, and against itself.
use super::*;
use ink_core::eval::Region;
use std::collections::HashMap;
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI, SQRT_2, TAU};
use std::rc::Rc;

/// Rows this close to parallel or square are taken as so, and ports this
/// close to one plane as in it (radians, mm).
const TRUE: f64 = 1e-7;
/// No bend turns further in one piece: a piece's bounds need under pi.
const MOST_TURN: f64 = 2.5;
/// Cells one strip's clearance of one obstacle may take before it counts as
/// blocked: this can refuse a clear strip, never pass a blocked one.
const CELLS: usize = 1 << 15;
/// Runs one search may check against the obstacles: most fall to the first
/// few patches. A flat ribbon over a heatsink and ten wires took 11 000.
const CHECKS: usize = 60_000;
/// The most waves the slack of a bought length is laid in.
const WAVES: usize = 6;

/// A run of the ribbon: flat, or turning about an axis. A bend turns about
/// the ribbon's width; a fold about its crease, climbing along it.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Part {
    pub a: V3,
    /// Travel and pin row where the run starts.
    t: V3,
    w: V3,
    pub length: f64,
    pub turn: Option<Turn>,
    /// A flat run's ends beside a fold are cut along the crease: at y across
    /// the row they stand `cut * y` further along.
    cut: [f64; 2],
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Turn {
    pub centre: V3,
    pub axis: V3,
    pub radius: f64,
    pub angle: f64,
    /// mm along the axis per radian: 0 for a bend.
    pub climb: f64,
}

fn turned(v: V3, axis: V3, angle: f64) -> V3 {
    let (s, c) = libm::sincos(angle);
    add(add(scale(v, c), scale(cross(axis, v), s)), scale(axis, dot(axis, v) * (1. - c)))
}

impl Part {
    /// Flat and straight from one place to another, its pins as nearly along `row` as that lets them.
    pub fn straight(a: V3, b: V3, row: V3) -> Part {
        let t = direction(sub(b, a)).unwrap_or([1., 0., 0.]);
        let w = direction(sub(row, scale(t, dot(row, t)))).unwrap_or_else(|| unit(cross(t, if t[0].abs() < 0.5 { [1., 0., 0.] } else { [0., 1., 0.] })));
        Part { a, t, w, length: norm(sub(b, a)), turn: None, cut: [0.; 2] }
    }

    /// The centreline, travel and pin row where the run ends.
    pub fn end(&self) -> (V3, V3, V3) {
        match self.turn {
            None => (add(self.a, scale(self.t, self.length)), self.t, self.w),
            Some(k) => {
                let p = add(add(k.centre, scale(k.axis, k.climb * k.angle)), turned(sub(self.a, k.centre), k.axis, k.angle));
                (p, turned(self.t, k.axis, k.angle), turned(self.w, k.axis, k.angle))
            }
        }
    }

    /// The same strip run from its other end.
    fn back(&self) -> Part {
        let (a, t, w) = self.end();
        Part { a, t: scale(t, -1.), w, turn: self.turn.map(|k| Turn { axis: scale(k.axis, -1.), ..k }), cut: [-self.cut[1], -self.cut[0]], ..*self }
    }

    /// All that says how it starts, in steps of `step` or to the last bit.
    fn start(&self, step: Option<f64>) -> [u64; START] {
        let (axis, radius) = self.turn.map_or(([0.; 3], 0.), |k| (k.axis, k.radius));
        let mut all = [self.a, self.t, self.w, axis].concat();
        all.extend([radius, self.cut[0]]);
        std::array::from_fn(|i| (step.map_or(all[i], |s| (all[i] / s).round()) + 0.).to_bits())
    }

    fn fold(&self) -> bool {
        self.turn.is_some_and(|k| k.climb != 0.)
    }
}

/// How many numbers say how a run starts.
const START: usize = 14;

/// A patch of a run's strip: `u` along it (mm of a flat, radians of a turn),
/// `v` across it (mm along the pin row, or along the turn's axis).
#[derive(Clone, Copy)]
struct Patch {
    u: [f64; 2],
    v: [f64; 2],
}

/// A box about a patch, thickness and all.
struct Block {
    centre: V3,
    axes: [V3; 3],
    half: V3,
}

impl Block {
    fn reach(&self, d: V3) -> f64 {
        (0..3).map(|i| self.half[i] * dot(self.axes[i], d).abs()).sum()
    }

    /// Whether a plane passes between the two boxes.
    fn apart(&self, other: &Block) -> bool {
        let d = sub(other.centre, self.centre);
        let between = |n: V3| {
            let l = norm(n);
            l > 1e-9 && dot(d, n).abs() > self.reach(n) + other.reach(n) + 1e-9 * l
        };
        self.axes.iter().chain(&other.axes).any(|&n| between(n)) || self.axes.iter().any(|&p| other.axes.iter().any(|&q| between(cross(p, q))))
    }

    /// The box in space about it, grown by pad.
    fn bounds(&self, pad: f64) -> [I; 3] {
        std::array::from_fn(|i| {
            let h = (0..3).map(|k| self.half[k] * self.axes[k][i].abs()).sum::<f64>() + pad;
            let e = 1e-10 * (1. + self.centre[i].abs() + h);
            I::new(self.centre[i] - h - e, self.centre[i] + h + e)
        })
    }

    /// Whether it lies along the axes: so the box in space about it is it.
    fn square(&self) -> bool {
        self.axes.iter().all(|a| a.iter().any(|x| x.abs() > 1. - 1e-12))
    }

    /// The box itself, grown by pad to every side of its own. In a slot turned as it is, only this fits.
    fn grown(&self, pad: f64) -> Region {
        Region::Turned { c: self.centre, axes: self.axes, half: self.half.map(|h| (h + pad) * (1. + 1e-10)) }
    }
}

/// Which obstacles may be in each cube of space, worked out as it is asked and kept: the many routes of a search
/// go through the same few places, past the same few of a machine's parts.
#[derive(Default)]
struct Near {
    /// By the cube's side, 2 to this, mm, and its place in cubes from the origin.
    cubes: HashMap<(i32, [i32; 3]), Rc<[u32]>>,
    /// How far a run goes on clear, and where it is met, by how it starts: many begin alike, at a port or a fold.
    clear: HashMap<[u64; START], f64>,
    met: HashMap<[u64; START], (f64, V3)>,
    slots: Vec<I>,
}

/// The smallest and largest cubes kept, as powers of 2, mm.
const CUBES: [i32; 2] = [0, 8];

/// Where a fold sits: the ribbon travelling `along` turns to `across` at the
/// corner its two centrelines would share, and leaves two radii `up`.
#[derive(Clone, Copy)]
struct Fold {
    corner: V3,
    along: V3,
    across: V3,
    up: V3,
}

/// Which folds, and the numbers that place them.
#[derive(Clone, Copy, Debug)]
enum Plan {
    /// The rows are in one plane: none.
    Flat,
    /// The rows are square: one, along the far row (`sense` 1 or -1), turning
    /// toward the near one, `at` mm along the normal of both.
    One { sense: f64, side: f64, at: f64 },
    /// Parallel rows set apart: from `along` across to the far row's plane
    /// and back, the first corner `x` along and `y` up from the near port.
    Two { along: V3, sides: [f64; 2], x: f64, y: f64 },
}

/// How a run bends between two poses in its plane.
#[derive(Clone, Copy, Debug)]
enum Shape {
    /// Turn, straight, turn: each turn left or right, after `wait` mm more
    /// straight at the start and end.
    Direct { ways: [f64; 2], wait: [f64; 2] },
    /// Up to a height to one side of the straight line, along, and back.
    Over { side: f64, height: f64, ramp: f64 },
}

/// A run to lay: from a pose to a pose, straight for a while at each.
#[derive(Clone, Copy)]
struct Hop {
    from: (V3, V3, f64),
    to: (V3, V3, f64),
    w: V3,
}

/// A move of a planar run: straight on, or a turn at the bend radius (or a
/// slack bow's larger one), left positive about the pin row.
#[derive(Clone, Copy, Debug)]
enum Move {
    Go(f64),
    Turn(f64, f64),
}

/// A route found: its plan, its runs' shapes and its parts.
#[derive(Clone)]
struct Laid {
    plan: Plan,
    shapes: Vec<Shape>,
    parts: Vec<Part>,
    length: f64,
}

/// Why no folded route.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub enum No {
    /// The ports' rows are this many degrees apart, neither parallel nor square.
    Askew(f64),
    /// They run opposite ways in one plane.
    Opposed,
    /// The far port is this far across the ribbon, and two folds need so much.
    Aside(f64, f64),
    /// None is clear: the shortest meets material here, if that is known.
    Blocked(Option<V3>),
    /// Cut too short: this lays out.
    Short(f64),
    /// Cut too short to reach at all: the shortest clear one.
    Far(f64),
    /// Its slack lies nowhere: the shortest clear one.
    Slack(f64),
}

/// A ribbon to fold from port to port: all that is asked of it but what is in its way.
#[derive(Clone, Copy, Debug)]
pub struct Ribbon {
    pub ends: [Port; 2],
    pub width: f64,
    pub thickness: f64,
    pub gap: f64,
    pub bend: f64,
    /// The radius a fold rolls at.
    pub crease: f64,
    pub bias: V3,
    /// Cut to this, where it is bought.
    pub length: Option<f64>,
}

impl Ribbon {
    pub fn route(&self, mut fields: Vec<Arc<Tape>>, ctx: &Ctx) -> Result<Vec<Part>, No> {
        fields.sort_by_key(|t| t.len());
        let Ribbon { ends: [a, b], width, thickness, gap, bend, crease, bias, length } = *self;
        Folder { fields, ctx: ctx.clone(), width, thickness, gap, bend, crease, bias }.route(a, b, length)
    }
}

struct Folder {
    fields: Vec<Arc<Tape>>,
    ctx: Ctx,
    width: f64,
    thickness: f64,
    gap: f64,
    bend: f64,
    /// The radius a fold rolls at.
    crease: f64,
    bias: V3,
}

fn length(parts: &[Part]) -> f64 {
    parts.iter().map(|p| p.length).sum()
}

/// Turn, straight, turn at radius r from the origin along x to `to` at
/// heading `end`, as the first turn, the straight and the last turn.
fn turns(to: [f64; 2], end: f64, r: f64, [first, last]: [f64; 2]) -> Option<(f64, f64, f64)> {
    let (s, c) = libm::sincos(end);
    // The two turning circles' centres, and the line tangent to both.
    let d = [to[0] - last * r * s, to[1] + last * r * c - first * r];
    let apart = libm::hypot(d[0], d[1]);
    let (heading, run) = if first == last {
        (if apart < 1e-9 { 0. } else { libm::atan2(d[1], d[0]) }, apart)
    } else {
        let lean = 2. * r / apart;
        if !(lean <= 1.) {
            return None;
        }
        (libm::atan2(d[1], d[0]) + first * libm::asin(lean), (apart * apart - 4. * r * r).max(0.).sqrt())
    };
    // A turn a rounding short of a whole one is none.
    let wrap = |a: f64| {
        let a = a.rem_euclid(TAU);
        if a > TAU - 1e-9 { 0. } else { a }
    };
    Some((first * wrap(first * heading), run, last * wrap(last * (end - heading))))
}

impl Folder {
    /// Straight ribbon a fold needs either side: the crease crosses it at 45
    /// degrees, so its corner reaches back half a width.
    fn flat(&self) -> f64 {
        0.5 * (self.width + self.thickness)
    }

    /// How far from its corner a fold starts and ends.
    fn setback(&self) -> f64 {
        PI * self.crease * FRAC_1_SQRT_2
    }

    fn fold(&self, f: Fold, w: V3) -> Part {
        let r = self.crease;
        let a = sub(f.corner, scale(f.along, self.setback()));
        let centre = add(a, scale(f.up, r));
        let axis = scale(add(f.along, f.across), FRAC_1_SQRT_2);
        let side = scale(sub(f.along, f.across), FRAC_1_SQRT_2);
        // Right-handed about the crease, whichever way along it that points.
        let sense = dot(cross(axis, scale(f.up, -1.)), side).signum();
        let turn = Turn { centre, axis: scale(axis, sense), radius: r, angle: PI, climb: sense * r };
        Part { a, t: f.along, w, length: PI * SQRT_2 * r, turn: Some(turn), cut: [0.; 2] }
    }

    // ---- the strip, checked

    fn root(&self, p: &Part) -> Patch {
        let hw = 0.5 * self.width;
        match p.turn {
            None => Patch { u: [-p.cut[0].abs() * hw, p.length + p.cut[1].abs() * hw], v: [-hw, hw] },
            Some(k) => {
                let (reach, end) = (self.across(&k), k.climb * k.angle);
                Patch { u: [0., k.angle], v: [end.min(0.) - reach, end.max(0.) + reach] }
            }
        }
    }

    /// Half the strip's extent along a turn's axis: its width there for a
    /// bend, the crease's length for a fold.
    fn across(&self, k: &Turn) -> f64 {
        0.5 * self.width * if k.climb == 0. { 1. } else { SQRT_2 }
    }

    /// The patch holds none of the strip: past a cut end, or past the edge
    /// of a fold.
    fn empty(&self, p: &Part, c: &Patch) -> bool {
        // The least and most of u - k v over the patch.
        let range = |k: f64| (c.u[0] - (k * c.v[0]).max(k * c.v[1]), c.u[1] - (k * c.v[0]).min(k * c.v[1]));
        match p.turn {
            None => range(p.cut[0]).1 < 0. || range(p.cut[1]).0 > p.length,
            Some(k) => {
                let climb = [k.climb * c.u[0], k.climb * c.u[1]];
                let reach = self.across(&k);
                c.v[0] - climb[0].max(climb[1]) > reach || c.v[1] - climb[0].min(climb[1]) < -reach
            }
        }
    }

    fn block(&self, p: &Part, c: &Patch) -> Block {
        let ht = 0.5 * self.thickness;
        let (u, v) = (0.5 * (c.u[0] + c.u[1]), 0.5 * (c.v[0] + c.v[1]));
        let (hu, hv) = (0.5 * (c.u[1] - c.u[0]), 0.5 * (c.v[1] - c.v[0]));
        match p.turn {
            None => Block { centre: add(p.a, add(scale(p.t, u), scale(p.w, v))), axes: [p.t, p.w, cross(p.t, p.w)], half: [hu, hv, ht] },
            Some(k) => {
                let out = turned(scale(sub(p.a, k.centre), 1. / k.radius), k.axis, u);
                let (near, far) = ((k.radius - ht) * libm::cos(hu), k.radius + ht);
                Block {
                    centre: add(add(k.centre, scale(k.axis, v)), scale(out, 0.5 * (near + far))),
                    axes: [cross(k.axis, out), k.axis, out],
                    half: [far * libm::sin(hu), hv, 0.5 * (far - near)],
                }
            }
        }
    }

    /// A patch's length and width in mm.
    fn size(p: &Part, c: &Patch) -> [f64; 2] {
        [(c.u[1] - c.u[0]) * p.turn.map_or(1., |k| k.radius), c.v[1] - c.v[0]]
    }

    /// Its halves, cut along or across.
    fn halves(c: &Patch, along: bool) -> [Patch; 2] {
        let half = |[lo, hi]: [f64; 2]| [[lo, 0.5 * (lo + hi)], [0.5 * (lo + hi), hi]];
        if along { half(c.u).map(|u| Patch { u, ..*c }) } else { half(c.v).map(|v| Patch { v, ..*c }) }
    }

    /// The least an obstacle's field may be in a box: over 0, none of it is there.
    fn least(&self, f: u32, b: [I; 3], slots: &mut Vec<I>) -> f64 {
        let f = &self.fields[f as usize];
        let plain = eval::eval_interval_plain_in(f, &self.ctx, b, None, slots).lo;
        if plain > 0. { plain } else { plain.max(eval::eval_interval(f, &self.ctx, b, None).lo) }
    }

    /// The obstacles that may be in a cube: of those in the one twice its side, the ones not shown to be out of it.
    fn in_cube(&self, side: i32, at: [i32; 3], near: &mut Near) -> Rc<[u32]> {
        if let Some(known) = near.cubes.get(&(side, at)) {
            return known.clone();
        }
        let mm = libm::exp2(side.into());
        let b = at.map(|i| I::new(f64::from(i) * mm, (f64::from(i) + 1.) * mm));
        let all: Rc<[u32]> = if side < CUBES[1] { self.in_cube(side + 1, at.map(|i| i.div_euclid(2)), near) } else { (0..self.fields.len() as u32).collect() };
        let found: Rc<[u32]> = all.iter().copied().filter(|&f| !(self.least(f, b, &mut near.slots) > 0.)).collect();
        near.cubes.insert((side, at), found.clone());
        found
    }

    /// The obstacles that may be in a box, by the cubes about it.
    fn in_box(&self, b: [I; 3], near: &mut Near) -> Vec<u32> {
        let long = b.iter().map(|i| i.hi - i.lo).fold(0., f64::max);
        let side = (libm::ceil(libm::log2(long)) as i32).clamp(CUBES[0], CUBES[1]);
        let [x, y, z] = b.map(|i| [i.lo, i.hi].map(|v| libm::floor(v * libm::exp2(-f64::from(side))) as i32));
        let mut found = Vec::new();
        for i in x[0]..=x[1] {
            for j in y[0]..=y[1] {
                for k in z[0]..=z[1] {
                    found.extend_from_slice(&self.in_cube(side, [i, j, k], near));
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }

    /// Where an obstacle comes within the gap of the strip, if it does: the
    /// strip is cut into patches until the fields show no material in each
    /// one's box grown by the gap. Its two ends first, and each half from its own
    /// end, so that what is known of one that starts alike says it.
    fn blocked(&self, parts: &[Part], near: &mut Near) -> Option<V3> {
        let n = parts.len();
        (0..n).map(|k| if k % 2 == 0 { parts[k / 2] } else { parts[n - 1 - k / 2].back() }).find_map(|p| {
            // (A fold is one size, and a flat's cut end is no end like another's.)
            if p.fold() || p.cut[1] != 0. {
                return self.met(&p, near).map(|m| m.1);
            }
            let (same, like) = (p.start(None), p.start(Some(1e-6)));
            if near.clear.get(&same).is_some_and(|far| p.length <= *far) {
                return None;
            }
            if let Some(&(far, at)) = near.met.get(&like)
                && far <= p.length
            {
                return Some(at);
            }
            let met = self.met(&p, near);
            if let Some((far, at)) = met {
                near.met
                    .entry(like)
                    .and_modify(|m| {
                        if far < m.0 {
                            *m = (far, at)
                        }
                    })
                    .or_insert((far, at));
            } else {
                near.clear.entry(same).and_modify(|m| *m = m.max(p.length)).or_insert(p.length);
            }
            met.map(|m| m.1)
        })
    }

    /// Where one part is blocked, and how far along it.
    fn met(&self, p: &Part, near: &mut Near) -> Option<(f64, V3)> {
        let root = self.root(p);
        let about = self.in_box(self.block(p, &root).bounds(self.gap), near);
        // A run that leans is not much like the box in space about it. What looks at its own box costs far more, and few
        // need it: so only once the other cannot tell.
        let leans = p.turn.is_none() && !self.block(p, &root).square();
        match self.met_by(p, &about, false, near) {
            Some((of, c, sure)) if leans && !sure && self.left(p, &c, &of, true, near).1.is_empty() => self.met_by(p, &about, true, near),
            met => met,
        }
        .map(|(_, c, _)| (c.u[1] * p.turn.map_or(1., |k| k.radius), self.block(p, &c).centre))
    }

    /// Of these obstacles, those not shown clear of a patch, and by how much the least clear of them fails to be: by the
    /// box in space about it, or the patch's own.
    fn left(&self, p: &Part, c: &Patch, of: &[u32], own: bool, near: &mut Near) -> (f64, Vec<u32>) {
        let (mut worst, mut kept) = (f64::INFINITY, vec![]);
        if self.empty(p, c) {
            return (worst, kept);
        }
        let b = self.block(p, c);
        let (bounds, grown) = (b.bounds(self.gap), b.grown(self.gap));
        for &f in of {
            let mut lo = self.least(f, bounds, &mut near.slots);
            if own && !(lo > 0.) {
                lo = lo.max(eval::eval_interval_linear(&self.fields[f as usize], &self.ctx, &grown, None).lo);
            }
            if !(lo > 0.) {
                kept.push(f);
                worst = worst.min(lo);
            }
        }
        (worst, kept)
    }

    /// The patch of one part where an obstacle is not shown clear of it, which one, and whether it surely is not.
    fn met_by(&self, p: &Part, about: &[u32], own: bool, near: &mut Near) -> Option<(Vec<u32>, Patch, bool)> {
        let floor = ((self.gap + self.thickness) / 16.).max(0.01);
        let mut spent = 0;
        let root = self.root(p);
        let mut todo = vec![(root, self.left(p, &root, about, own, near).1)];
        while let Some((c, of)) = todo.pop() {
            if of.is_empty() {
                continue;
            }
            spent += 1;
            let [l, w] = Self::size(p, &c);
            let within = |&f: &u32| eval_point(&self.fields[f as usize], &self.ctx, self.block(p, &c).centre) <= 0.;
            let sure = l.max(w) < self.width && self.holds(p, &c) && of.iter().any(within);
            if sure || l.max(w) < floor || spent > CELLS {
                return Some((of, c, sure));
            }
            // Cut the way that tells more: along a wall, cuts the one way tell nothing. The least clear half
            // first: what is blocked is soon seen to be.
            let mut cut = |along: bool| {
                let mut two = Self::halves(&c, along).map(|h| (self.left(p, &h, &of, own, near), h));
                if two[0].0.0 < two[1].0.0 {
                    two.swap(0, 1);
                }
                two
            };
            let mut two = cut(l > w);
            if l.min(w) >= floor && two[1].0.0 < f64::INFINITY {
                let other = cut(l <= w);
                if other[1].0.0 > two[1].0.0 {
                    two = other;
                }
            }
            todo.extend(two.map(|((_, of), h)| (h, of)));
        }
        None
    }

    /// Whether the patch's own middle is on the strip.
    fn holds(&self, p: &Part, c: &Patch) -> bool {
        let m = |x: [f64; 2]| [0.5 * (x[0] + x[1]); 2];
        !self.empty(p, &Patch { u: m(c.u), v: m(c.v) })
    }

    /// The strip nowhere touches itself. Runs that meet are apart by their
    /// shape, as are a bend and a fold with a flat between; within half a
    /// bend's circumference with no fold between, by their curvature.
    fn untangled(&self, parts: &[Part]) -> bool {
        let floor = (0.25 * self.thickness).max(0.01);
        let mut start = vec![0.; parts.len()];
        let mut leg = vec![0; parts.len()];
        for i in 1..parts.len() {
            start[i] = start[i - 1] + parts[i - 1].length;
            leg[i] = leg[i - 1] + usize::from(parts[i].fold() || parts[i - 1].fold());
        }
        let span = |i: usize, c: &Patch| {
            let r = parts[i].turn.map_or(1., |k| k.radius);
            [start[i] + r * c.u[0], start[i] + r * c.u[1]]
        };
        for j in 2..parts.len() {
            for i in 0..j - 1 {
                let bend = |k: usize| parts[k].turn.is_some_and(|t| t.climb == 0.);
                if j == i + 2 && ((parts[i].fold() && bend(j)) || (bend(i) && parts[j].fold())) {
                    continue;
                }
                let mut todo = vec![(self.root(&parts[i]), self.root(&parts[j]))];
                let mut spent = 0;
                while let Some((x, y)) = todo.pop() {
                    let beside = leg[i] == leg[j] && span(j, &y)[1] - span(i, &x)[0] < PI * self.bend;
                    if beside || self.empty(&parts[i], &x) || self.empty(&parts[j], &y) || self.block(&parts[i], &x).apart(&self.block(&parts[j], &y)) {
                        continue;
                    }
                    let (sx, sy) = (Self::size(&parts[i], &x), Self::size(&parts[j], &y));
                    let (mx, my) = (sx[0].max(sx[1]), sy[0].max(sy[1]));
                    spent += 1;
                    if mx.max(my) < floor || spent > CELLS {
                        return false;
                    }
                    if mx > my {
                        todo.extend(Self::halves(&x, sx[0] > sx[1]).map(|h| (h, y)));
                    } else {
                        todo.extend(Self::halves(&y, sy[0] > sy[1]).map(|h| (x, h)));
                    }
                }
            }
        }
        true
    }

    // ---- a run between two poses

    /// The parts of moves from a pose, long turns cut.
    fn walk(&self, (mut at, mut t): (V3, V3), w: V3, moves: &[Move]) -> Vec<Part> {
        let mut parts: Vec<Part> = Vec::new();
        for m in moves {
            let n = if let Move::Turn(angle, _) = m { (angle.abs() / MOST_TURN).ceil() } else { 1. };
            for _ in 0..n as usize {
                let (length, turn) = match *m {
                    Move::Go(l) => (l, None),
                    Move::Turn(angle, radius) => {
                        let axis = scale(w, angle.signum());
                        let angle = angle.abs() / n;
                        (radius * angle, Some(Turn { centre: add(at, scale(cross(axis, t), radius)), axis, radius, angle, climb: 0. }))
                    }
                };
                let p = Part { a: at, t, w, length, turn, cut: [0.; 2] };
                (at, t, _) = p.end();
                parts.push(p);
            }
        }
        parts
    }

    /// A pose as seen from another, in the plane square to the row.
    fn seen(&self, (p, t): (V3, V3), (q, u): (V3, V3), w: V3) -> ([f64; 2], f64) {
        let up = cross(w, t);
        let d = sub(q, p);
        ([dot(d, t), dot(d, up)], libm::atan2(dot(u, up), dot(u, t)))
    }

    /// The moves from one pose to another by the shortest turn, straight,
    /// turn, or by the ways given.
    fn direct(&self, from: (V3, V3), to: (V3, V3), w: V3, ways: Option<[f64; 2]>) -> Option<Vec<Move>> {
        let (d, end) = self.seen(from, to, w);
        let all = [[1., 1.], [-1., -1.], [1., -1.], [-1., 1.]];
        let r = self.bend;
        let cost = |&(a, s, b): &(f64, f64, f64)| r * (a.abs() + b.abs()) + s;
        let (a, s, b) = all.into_iter().filter(|w| ways.is_none_or(|x| x == *w)).filter_map(|w| turns(d, end, r, w)).min_by(|x, y| cost(x).total_cmp(&cost(y)))?;
        Some(vec![Move::Turn(a, r), Move::Go(s), Move::Turn(b, r)])
    }

    fn moves(&self, hop: &Hop, shape: Shape) -> Option<Vec<Move>> {
        let wait = if let Shape::Direct { wait, .. } = shape { wait } else { [0.; 2] };
        let ((p, t, i), (q, u, j)) = (hop.from, hop.to);
        let from = (add(p, scale(t, i + wait[0])), t);
        let to = (sub(q, scale(u, j + wait[1])), u);
        let mut moves = vec![Move::Go(i + wait[0])];
        match shape {
            Shape::Direct { ways, .. } => moves.extend(self.direct(from, to, hop.w, Some(ways))?),
            Shape::Over { side, height, ramp } => {
                let chord = sub(to.0, from.0);
                let along = direction(chord).unwrap_or(t);
                let up = scale(cross(hop.w, along), side * height);
                let stop = |f: f64| (add(add(from.0, scale(chord, f)), up), along);
                let (one, two) = (stop(ramp), stop(1. - ramp));
                moves.extend(self.direct(from, one, hop.w, None)?);
                moves.push(Move::Go(norm(chord) * (1. - 2. * ramp)));
                moves.extend(self.direct(two, to, hop.w, None)?);
            }
        }
        moves.push(Move::Go(j + wait[1]));
        Some(Self::joined(moves))
    }

    /// Straights that follow each other as one, and nothing of no length.
    fn joined(moves: Vec<Move>) -> Vec<Move> {
        let mut out: Vec<Move> = Vec::new();
        for m in moves {
            match (out.last_mut(), m) {
                (_, Move::Turn(a, _)) if a.abs() <= 1e-9 => {}
                (Some(Move::Go(l)), Move::Go(more)) => *l += more,
                _ => out.push(m),
            }
        }
        out.retain(|m| !matches!(m, Move::Go(l) if *l <= 1e-9));
        out
    }

    fn cost(moves: &[Move]) -> f64 {
        moves
            .iter()
            .map(|m| {
                if let Move::Turn(a, r) = m {
                    a.abs() * r
                } else if let Move::Go(l) = m {
                    *l
                } else {
                    0.
                }
            })
            .sum()
    }

    /// Every shape tried for a run, shortest first.
    fn shapes(&self, hop: &Hop) -> Vec<(f64, Shape)> {
        let span = norm(sub(hop.to.0, hop.from.0)).max(4. * self.bend);
        let ways = [[1., 1.], [-1., -1.], [1., -1.], [-1., 1.]];
        let mut all: Vec<Shape> = Vec::new();
        for w in ways {
            // (By a few bends to be past what a port stands on, by a share of the way to be past what that stands on.)
            all.push(Shape::Direct { ways: w, wait: [0.; 2] });
            for mm in [0.12 * span, 0.3 * span, 0.6 * span] {
                all.extend([[mm, 0.], [0., mm]].map(|wait| Shape::Direct { ways: w, wait }));
            }
        }
        // Toward the bias first, where two sides cost the same.
        let along = direction(sub(hop.to.0, hop.from.0)).unwrap_or(hop.from.1);
        let toward = if dot(cross(hop.w, along), self.bias) < -1e-9 { -1. } else { 1. };
        for side in [toward, -toward] {
            for height in [0.06, 0.1, 0.17, 0.25, 0.36, 0.5, 0.75, 1., 1.5, 2.2] {
                for ramp in [0.24, 0.1, 0.4] {
                    all.push(Shape::Over { side, height: height * span, ramp });
                }
            }
        }
        let mut out: Vec<(f64, Shape)> = all.into_iter().filter_map(|s| Some((Self::cost(&self.moves(hop, s)?), s))).collect();
        out.sort_by(|a, b| (a.0 / 1e-6).round().total_cmp(&(b.0 / 1e-6).round()));
        out
    }

    // ---- a plan's folds and the runs between them

    fn folds(&self, a: Port, b: Port, plan: Plan) -> Vec<Fold> {
        match plan {
            Plan::Flat => vec![],
            Plan::One { sense, side, at } => {
                let (wa, wb, m) = self.square(a, b);
                let corner = add(add(scale(wa, dot(a.point, wa)), scale(wb, dot(b.point, wb))), scale(m, at));
                vec![Fold { corner, along: scale(wb, sense), across: scale(wa, sense), up: scale(m, side) }]
            }
            Plan::Two { along, sides, x, y } => {
                let up = cross(a.row, along);
                let over = dot(sub(b.point, a.point), a.row);
                let across = scale(a.row, over.signum());
                let first = Fold { corner: add(a.point, add(scale(along, x), scale(up, y))), along, across, up: scale(up, sides[0]) };
                // Back the way it came where the rows run opposite ways.
                let out = scale(along, dot(a.row, b.row).signum());
                let corner = add(add(first.corner, scale(a.row, over)), scale(first.up, 2. * self.crease));
                vec![first, Fold { corner, along: across, across: out, up: scale(up, sides[1]) }]
            }
        }
    }

    /// Both rows, made square, and the normal of the plane a fold lies in.
    fn square(&self, a: Port, b: Port) -> (V3, V3, V3) {
        let wb = unit(sub(b.row, scale(a.row, dot(a.row, b.row))));
        (a.row, wb, cross(a.row, wb))
    }

    /// The runs a plan leaves to lay, and its folds.
    fn hops(&self, a: Port, b: Port, plan: Plan) -> (Vec<Hop>, Vec<Part>) {
        let mut from = (a.point, a.exit, a.lead);
        let mut w = a.row;
        let (mut hops, mut creases) = (Vec::new(), Vec::new());
        for f in self.folds(a, b, plan) {
            let p = self.fold(f, w);
            hops.push(Hop { from, to: (p.a, p.t, self.flat()), w });
            let (at, t, row) = p.end();
            (from, w) = ((at, t, self.flat()), row);
            creases.push(p);
        }
        // Between two folds the ribbon runs straight, its two creases clear
        // of each other: parallel where it goes on the way it came, closing
        // on one edge where it turns back.
        if let Plan::Two { .. } = plan {
            let back = if dot(a.row, b.row) < 0. { self.flat() } else { 0.5 * self.thickness };
            hops[1].from.2 = back;
            hops[1].to.2 = back;
        }
        hops.push(Hop { from, to: (b.point, scale(b.exit, -1.), b.lead), w });
        (hops, creases)
    }

    /// The whole ribbon: each run's moves with the folds between, the flats
    /// beside a fold cut along its crease.
    fn join(&self, hops: &[Hop], creases: &[Part], runs: &[Vec<Move>]) -> Option<Vec<Part>> {
        let mut parts: Vec<Part> = Vec::new();
        for (i, (hop, moves)) in hops.iter().zip(runs).enumerate() {
            let mut run = self.walk((hop.from.0, hop.from.1), hop.w, moves);
            let (at, t, _) = run.last()?.end();
            if !(norm(sub(at, hop.to.0)) < 1e-6 && norm(sub(t, hop.to.1)) < 1e-6) {
                return None;
            }
            // t_out = s w_in and t_in = s w_out: either side the crease runs
            // s mm further along for each mm across.
            if let Some(c) = i.checked_sub(1).map(|i| &creases[i]) {
                run[0].cut[0] = dot(c.t, hop.w).signum();
            }
            if let Some(c) = creases.get(i) {
                run.last_mut()?.cut[1] = dot(c.end().1, hop.w).signum();
            }
            parts.extend(run);
            parts.extend(creases.get(i));
        }
        parts.iter().all(|p| p.length.is_finite() && p.a.iter().all(|x| x.is_finite())).then_some(parts)
    }

    fn build(&self, a: Port, b: Port, plan: Plan, shapes: &[Shape]) -> Option<Laid> {
        let (hops, creases) = self.hops(a, b, plan);
        let runs = hops.iter().zip(shapes).map(|(h, &s)| self.moves(h, s)).collect::<Option<Vec<_>>>()?;
        let parts = self.join(&hops, &creases, &runs)?;
        let length = length(&parts);
        Some(Laid { plan, shapes: shapes.to_vec(), parts, length })
    }

    // ---- the search

    /// Every plan the rows allow, or why they allow none.
    fn plans(&self, a: Port, b: Port) -> Result<Vec<Plan>, No> {
        let d = sub(b.point, a.point);
        let (facing, turned) = (dot(a.row, b.row), norm(cross(a.row, b.row)));
        let grid = |lo: f64, hi: f64, pad: f64, given: &[f64]| {
            let mut v: Vec<f64> = vec![0.5 * (lo + hi)];
            v.extend(given);
            v.extend((0..=4).map(|i| lo + (hi - lo) * i as f64 / 4.));
            for k in [0.5, 1., 1.5, 2., 2.5, 3., 3.5, 4., 5., 6., 8., 10.] {
                v.extend([lo - k * pad, hi + k * pad]);
            }
            let mut out: Vec<f64> = Vec::new();
            for x in v {
                if !out.iter().any(|y| (x - y).abs() < 1e-6) {
                    out.push(x);
                }
            }
            out
        };
        let side = |up: V3| if dot(up, self.bias) < -1e-9 { [-1., 1.] } else { [1., -1.] };
        if turned > TRUE && facing.abs() > TRUE {
            return Err(No::Askew(libm::acos(facing.abs().min(1.)).to_degrees()));
        }
        if turned > TRUE {
            let m = self.square(a, b).2;
            let (na, nb) = (dot(a.point, m), dot(b.point, m));
            // Where each port's own bend would bring the ribbon into the fold.
            let (oa, ob) = (na + dot(a.exit, m) * (a.lead + self.bend), nb + dot(b.exit, m) * (b.lead + self.bend));
            let mut all = Vec::new();
            for s in side(m) {
                let shift = 2. * self.crease * s;
                let set = [na, nb - shift, oa, ob - shift];
                let (lo, hi) = (set.iter().copied().fold(f64::MAX, f64::min), set.iter().copied().fold(f64::MIN, f64::max));
                for at in grid(lo, hi, self.bend + self.crease + self.gap, &set) {
                    all.extend([1., -1.].map(|sense| Plan::One { sense, side: s, at }));
                }
            }
            return Ok(all);
        }
        let over = dot(d, a.row);
        let need = 2. * self.setback() + if facing > 0. { self.thickness } else { 2. * self.flat() };
        if over.abs() <= 1e-6 {
            if facing > 0. {
                return Ok(vec![Plan::Flat]);
            }
            return Err(No::Opposed);
        }
        if over.abs() < need {
            return Err(No::Aside(over.abs(), need));
        }
        let flat = sub(d, scale(a.row, over));
        let mut ways: Vec<V3> = Vec::new();
        for w in [Some(a.exit), Some(scale(b.exit, -facing.signum())), direction(flat), Some(cross(a.row, a.exit))].into_iter().flatten() {
            for w in [w, scale(w, -1.)] {
                if !ways.iter().any(|x| norm(sub(*x, w)) < 1e-6) {
                    ways.push(w);
                }
            }
        }
        let mut all = Vec::new();
        for along in ways {
            let up = cross(a.row, along);
            let (bx, by) = (dot(flat, along), dot(flat, up));
            let room = self.flat() + self.setback();
            let pad = room + self.bend;
            let (first, last) = (a.lead + room, bx - facing.signum() * (b.lead + room));
            let xs = grid(bx.min(0.), bx.max(0.), pad, &[first, last, 0.5 * (first + last)]);
            for s0 in side(up) {
                for s1 in side(up) {
                    let rise = 2. * self.crease * (s0 + s1);
                    let ys = grid((by - rise).min(0.), (by - rise).max(0.), self.bend + self.crease + self.gap, &[0., by, by - rise]);
                    for &x in &xs {
                        all.extend(ys.iter().map(|&y| Plan::Two { along, sides: [s0, s1], x, y }));
                    }
                }
            }
        }
        Ok(all)
    }

    /// Plans by the length their shortest runs would give, obstacles aside.
    fn ranked(&self, a: Port, b: Port, plans: Vec<Plan>) -> Vec<(f64, Plan)> {
        let direct = |h: &Hop| {
            let ((p, t, i), (q, u, j)) = (h.from, h.to);
            Some(i + j + Self::cost(&self.direct((add(p, scale(t, i)), t), (sub(q, scale(u, j)), u), h.w, None)?))
        };
        let mut ranked: Vec<(f64, Plan)> = plans
            .into_iter()
            .filter_map(|plan| {
                let (hops, creases) = self.hops(a, b, plan);
                Some((hops.iter().map(direct).sum::<Option<f64>>()? + length(&creases), plan))
            })
            .collect();
        ranked.sort_by(|x, y| (x.0 / 1e-6).round().total_cmp(&(y.0 / 1e-6).round()));
        ranked
    }

    /// The shortest clear ribbon of one plan, under `most` mm.
    fn lay(&self, a: Port, b: Port, plan: Plan, most: f64, spent: &mut usize, near: &mut Near) -> Option<Laid> {
        let (hops, creases) = self.hops(a, b, plan);
        if creases.iter().any(|c| self.blocked(std::slice::from_ref(c), near).is_some()) {
            return None;
        }
        let runs: Vec<Vec<(f64, Shape)>> = hops
            .iter()
            .enumerate()
            // The run between two folds is straight.
            .map(|(i, h)| if hops.len() == 3 && i == 1 { self.shapes(h).into_iter().take(1).collect() } else { self.shapes(h) })
            .collect();
        let least = |i: usize| runs[i].first().map_or(f64::INFINITY, |r| r.0);
        let floor: f64 = (0..runs.len()).map(least).sum::<f64>() + length(&creases);
        // Each run's few shortest that are clear, then the shortest set of
        // them the ribbon does not cross itself in.
        let mut clear: Vec<Vec<(f64, Shape)>> = Vec::new();
        for (i, (hop, run)) in hops.iter().zip(&runs).enumerate() {
            let mut kept = Vec::new();
            for &(l, s) in run {
                if floor - least(i) + l >= most || kept.len() == 3 || *spent > CHECKS {
                    break;
                }
                *spent += 1;
                let mut parts = self.walk((hop.from.0, hop.from.1), hop.w, &self.moves(hop, s)?);
                if i > 0
                    && let Some(p) = parts.first_mut()
                {
                    p.cut[0] = dot(creases[i - 1].t, hop.w).signum();
                }
                if let (Some(c), Some(p)) = (creases.get(i), parts.last_mut()) {
                    p.cut[1] = dot(c.end().1, hop.w).signum();
                }
                if self.blocked(&parts, near).is_none() && self.untangled(&parts) {
                    kept.push((l, s));
                }
            }
            if kept.is_empty() {
                return None;
            }
            clear.push(kept);
        }
        let mut sets: Vec<(f64, Vec<Shape>)> = vec![(length(&creases), vec![])];
        for run in &clear {
            sets = sets.iter().flat_map(|(l, s)| run.iter().map(move |(m, t)| (l + m, [s.as_slice(), &[*t]].concat()))).collect();
        }
        sets.sort_by(|x, y| x.0.total_cmp(&y.0));
        sets.into_iter().filter(|s| s.0 < most).find_map(|(_, shapes)| self.build(a, b, plan, &shapes).filter(|l| self.untangled(&l.parts)))
    }

    fn checked(&self, laid: Laid, near: &mut Near) -> Option<Laid> {
        (self.untangled(&laid.parts) && self.blocked(&laid.parts, near).is_none()).then_some(laid)
    }

    /// How many numbers place a plan's folds: a route's first.
    fn own(plan: Plan) -> usize {
        match plan {
            Plan::Flat => 0,
            Plan::One { .. } => 1,
            Plan::Two { .. } => 2,
        }
    }

    /// The numbers that place a route, one moved by d.
    fn nudged(&self, a: Port, b: Port, laid: &Laid, k: usize, d: f64) -> Option<Laid> {
        let (mut plan, mut shapes) = (laid.plan, laid.shapes.clone());
        let mut own: Vec<&mut f64> = match &mut plan {
            Plan::Flat => vec![],
            Plan::One { at, .. } => vec![at],
            Plan::Two { x, y, .. } => vec![x, y],
        };
        for s in &mut shapes {
            match s {
                Shape::Direct { wait, .. } => own.extend(wait.iter_mut()),
                Shape::Over { height, .. } => own.push(height),
            }
        }
        let n: &mut f64 = own.get_mut(k)?;
        *n += d;
        let ok = *n >= 0. || k < Self::own(laid.plan);
        ok.then(|| self.build(a, b, plan, &shapes)).flatten()
    }

    /// Pull a route in: each number that places it moved while that is
    /// shorter and still clear, by ever smaller steps.
    fn tighten(&self, a: Port, b: Port, mut best: Laid, near: &mut Near) -> Laid {
        let mut step = 0.25 * norm(sub(b.point, a.point)).max(self.bend);
        while step > 0.01 {
            let mut moved = false;
            for k in 0..8 {
                for d in [step, -step] {
                    if let Some(l) = self.nudged(a, b, &best, k, d).filter(|l| l.length < best.length - 1e-6).and_then(|l| self.checked(l, near)) {
                        best = l;
                        moved = true;
                    }
                }
            }
            if !moved {
                step *= 0.5;
            }
        }
        best
    }

    /// The shortest clear route found, and the plans by their bare length.
    fn shortest(&self, a: Port, b: Port, near: &mut Near) -> Result<(Laid, Vec<(f64, Plan)>), No> {
        let ranked = self.ranked(a, b, self.plans(a, b)?);
        let mut best: Option<Laid> = None;
        let mut spent = 0;
        for &(least, plan) in &ranked {
            let most = best.as_ref().map_or(f64::INFINITY, |b| b.length - 1e-6);
            if least >= most || spent > CHECKS {
                break;
            }
            if let Some(l) = self.lay(a, b, plan, most, &mut spent, near) {
                best = Some(l);
            }
        }
        if let Some(best) = best {
            // Where the bare ribbon is clear there is nothing to pull in.
            let bare = ranked.first().is_some_and(|r| best.length < r.0 + 1e-6);
            return Ok((if bare { best } else { self.tighten(a, b, best, near) }, ranked));
        }
        let near = ranked.first().and_then(|&(_, plan)| {
            let (hops, creases) = self.hops(a, b, plan);
            let runs = hops.iter().map(|h| self.moves(h, self.shapes(h).first()?.1)).collect::<Option<Vec<_>>>()?;
            self.blocked(&self.join(&hops, &creases, &runs)?, near)
        });
        Err(No::Blocked(near))
    }

    // ---- a bought length

    /// The slack laid as waves over a straight of length s, all of it arcs,
    /// each wave a rise and a fall at one radius; past a half turn's worth,
    /// its sides run straight. None tighter than the bend radius.
    fn waves(&self, s: f64, slack: f64, n: usize, side: f64) -> Option<Vec<Move>> {
        let base = s / n as f64;
        let ratio = (s + slack) / s;
        let (angle, wall) = if ratio >= FRAC_PI_2 {
            (FRAC_PI_2, 0.5 * (slack / n as f64 - (FRAC_PI_2 - 1.) * base))
        } else {
            // angle / sin(angle) = ratio, by halving to the last bit.
            let (mut lo, mut hi) = (0., FRAC_PI_2);
            for _ in 0..80 {
                let m: f64 = 0.5 * (lo + hi);
                if m / libm::sin(m).max(f64::MIN_POSITIVE) < ratio { lo = m } else { hi = m }
            }
            (hi, 0.)
        };
        let r = base / (4. * libm::sin(angle));
        if !(r >= self.bend && r > 0.5 * self.thickness && wall.is_finite()) {
            return None;
        }
        let a = side * angle;
        Some((0..n).flat_map(|_| [Move::Turn(a, r), Move::Go(wall), Move::Turn(-a, r), Move::Turn(-a, r), Move::Go(wall), Move::Turn(a, r)]).collect())
    }

    /// The route with its slack laid as waves in one of its straights.
    fn bowed(&self, a: Port, b: Port, laid: &Laid, want: f64, near: &mut Near) -> Option<Laid> {
        let slack = want - laid.length;
        let (hops, creases) = self.hops(a, b, laid.plan);
        let runs = hops.iter().zip(&laid.shapes).map(|(h, &s)| self.moves(h, s)).collect::<Option<Vec<_>>>()?;
        // Each straight's free length: not a port's lead, nor the flat a
        // fold's crease lies across.
        let mut free: Vec<(usize, usize, f64, f64, f64)> = Vec::new();
        for (i, run) in runs.iter().enumerate() {
            for (k, m) in run.iter().enumerate() {
                let Move::Go(l) = *m else { continue };
                let head = if k > 0 {
                    0.
                } else if i > 0 {
                    self.flat()
                } else {
                    a.lead
                };
                let tail = if k + 1 < run.len() {
                    0.
                } else if i < creases.len() {
                    self.flat()
                } else {
                    b.lead
                };
                if l - head - tail > 1e-6 {
                    free.push((i, k, head, l - head - tail, tail));
                }
            }
        }
        free.sort_by(|x, y| y.3.total_cmp(&x.3));
        for n in 1..=WAVES {
            for toward in [1., -1.] {
                for &(i, k, head, s, tail) in &free {
                    // The way the ribbon faces on this straight.
                    let t = self.walk((hops[i].from.0, hops[i].from.1), hops[i].w, &runs[i][..k]).last().map_or(hops[i].from.1, |p| p.end().1);
                    let up = if dot(cross(hops[i].w, t), self.bias) < -1e-9 { -1. } else { 1. };
                    let Some(bow) = self.waves(s, slack, n, toward * up) else { continue };
                    let mut all = runs.clone();
                    all[i] = Self::joined([&runs[i][..k], &[Move::Go(head)], &bow, &[Move::Go(tail)], &runs[i][k + 1..]].concat());
                    let Some(parts) = self.join(&hops, &creases, &all) else { continue };
                    let length = length(&parts);
                    if (length - want).abs() < 1e-9 * want.max(1.)
                        && let Some(l) = self.checked(Laid { parts, length, ..laid.clone() }, near)
                    {
                        return Some(l);
                    }
                }
            }
        }
        None
    }

    /// The route made this long by moving one of the numbers that place it,
    /// or by taking a run up and over.
    fn stretched(&self, a: Port, b: Port, laid: &Laid, want: f64, near: &mut Near) -> Option<Laid> {
        let mut tries: Vec<Laid> = Vec::new();
        for i in 0..laid.shapes.len() {
            if laid.shapes.len() == 3 && i == 1 {
                continue;
            }
            let hop = self.hops(a, b, laid.plan).0[i];
            let up = cross(hop.w, direction(sub(hop.to.0, hop.from.0)).unwrap_or(hop.from.1));
            let toward = if dot(up, self.bias) < -1e-9 { -1. } else { 1. };
            for side in [toward, -toward] {
                for ramp in [0.24, 0.4, 0.1] {
                    let mut l = laid.clone();
                    l.shapes[i] = Shape::Over { side, height: 0., ramp };
                    tries.push(l);
                }
            }
        }
        let over = tries.len();
        tries.push(laid.clone());
        for (n, from) in tries.into_iter().enumerate() {
            let own = Self::own(from.plan);
            // An Over's height is the first number of its shape.
            let ks: Vec<usize> = if n < over {
                let i = from.shapes.iter().position(|s| matches!(s, Shape::Over { height, .. } if *height == 0.))?;
                vec![own + from.shapes[..i].iter().map(|s| if matches!(s, Shape::Direct { .. }) { 2 } else { 1 }).sum::<usize>()]
            } else {
                (0..own).collect()
            };
            for k in ks {
                for way in [1., -1.] {
                    let at = |d: f64| self.nudged(a, b, &from, k, way * d);
                    let (mut lo, mut hi) = (0., want);
                    if at(hi).is_none_or(|l| !(l.length > want)) {
                        continue;
                    }
                    for _ in 0..90 {
                        let m = 0.5 * (lo + hi);
                        if at(m).is_none_or(|l| l.length < want) { lo = m } else { hi = m }
                    }
                    if let Some(l) = at(hi).filter(|l| (l.length - want).abs() < 1e-9 * want.max(1.)).and_then(|l| self.checked(l, near)) {
                        return Some(l);
                    }
                }
            }
        }
        None
    }

    /// The ribbon cut to a length: the shortest route with its slack bowed,
    /// then longer ones.
    fn cut(&self, a: Port, b: Port, best: &Laid, ranked: &[(f64, Plan)], want: f64, near: &mut Near) -> Option<Laid> {
        if (want - best.length).abs() < 1e-9 * want.max(1.) {
            return Some(best.clone());
        }
        if want < best.length {
            return None;
        }
        let fill = |l: &Laid, near: &mut Near| self.bowed(a, b, l, want, near).or_else(|| self.stretched(a, b, l, want, near));
        if let Some(l) = fill(best, near) {
            return Some(l);
        }
        let mut spent = 0;
        for &(least, plan) in ranked.iter().take(48) {
            if least > want {
                break;
            }
            if let Some(l) = self.lay(a, b, plan, want, &mut spent, near).and_then(|l| fill(&l, near)) {
                return Some(l);
            }
        }
        None
    }

    /// The ribbon laid between two ports, cut to `length` where it is bought.
    fn route(&self, a: Port, b: Port, length: Option<f64>) -> Result<Vec<Part>, No> {
        let mut near = Near::default();
        let (best, ranked) = self.shortest(a, b, &mut near)?;
        let Some(want) = length else { return Ok(best.parts) };
        if let Some(l) = self.cut(a, b, &best, &ranked, want, &mut near) {
            return Ok(l.parts);
        }
        if want < best.length {
            // The shortest that lays out, to a tenth: a little slack has to
            // go somewhere too.
            let mut need = (best.length * 10. - 1e-6).ceil() / 10.;
            let mut step = 0.1;
            for _ in 0..24 {
                if self.cut(a, b, &best, &ranked, need, &mut near).is_some() {
                    return Err(No::Short(need));
                }
                need = ((need + step) * 10.).round() / 10.;
                step *= 1.5;
            }
            return Err(No::Far(best.length));
        }
        Err(No::Slack(best.length))
    }
}
