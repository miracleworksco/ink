//! `(drive NAME MEMBER STATION ... OPTION ...)`: one belt, chain, cable or cable chain from one declaration (std.ink, drives).
//!
//! The stations are instances already placed, so their frames give the path. From it come the member's body
//! (a belt's shape and carried profile, a chain's links, a cable's swept section), a coupling a run, each free
//! wheel's turn and the claims that it closes and meshes. The geometry is std's (belt-route, sync-belt-around,
//! roller-chain-around, cable-route); this places it and wires it up. A belt and a chain run in one plane, here;
//! a cable runs from wheel to wheel in space (cable.rs); a cable chain is its links between two clamps (cable_chain.rs).
use super::*;
use ink_core::v3::{cross, dot};

mod cable;
mod cable_chain;

const USAGE: &str = "usage: (drive NAME MEMBER STATION ... OPTION ...), its stations instances placed above, in the order the member meets them. \
                     MEMBER (timing-belt PROFILE WIDTH), (chain STANDARD), (cable DIAMETER ROPE) or (cable-chain LINK COUNT). `ink spec --section Drives`";
const USAGE_BELT: &str = "usage: (drive NAME (timing-belt PROFILE WIDTH) STATION ... OPTION ...): STATION (pulley PATH TEETH), (idler PATH RADIUS) or \
                     (clamp PATH POINT), instances placed above, in the order the belt meets them, a wheel with (pulley PATH TEETH FRAME) at a frame of its \
                     part, and cw or ccw last where it says which way the belt runs round its z; OPTION (teeth N) for a loop, (length MM) for an \
                     open belt, (fit MM), (tension T0 MORE ...), (advance MM), (phase MM), (attr KEY VALUE). `ink spec --section Drives`";
const USAGE_CHAIN: &str = "usage: (drive NAME (chain STANDARD) STATION ... OPTION ...): STANDARD a chain standard (ANSI-25, ANSI-35, ANSI-40, ISO-06B, a \
                     catalog's); STATION (sprocket PATH TEETH), one that idles (sprocket PATH TEETH idler) or on the chain's back (sprocket PATH TEETH \
                     back), (idler PATH RADIUS), a smooth roller on its back, each at (sprocket PATH TEETH FRAME) a frame of its part, with cw or ccw \
                     last where it says which way the chain runs round its z, or (clamp PATH POINT), what holds a pin of the chain, (clamp PATH POINT link) a link by its middle; instances placed \
                     above, in the order the chain meets them, a clamp first and last for an open chain; OPTION \
                     (links N), (slack MM), (connecting-link PART), (fit MM), (tension T0 MORE ...), (advance MM), (phase MM), (attr KEY VALUE). `ink \
                     spec --section Drives`";
/// The fewest teeth a sprocket is cut with (Martin's sprocket catalog: "17 teeth are recommended as a minimum
/// although 15 teeth are quite often used, and as low as 7 teeth can be cut").
const FEWEST_TEETH: f64 = 7.0;
/// The least wrap of a chain on a sprocket that passes power, degrees (Tsubaki's general catalog: "Chain wrap on
/// the small sprocket must be at least 120 degrees"; Martin: "at least 120 degrees of the small sprocket").
const LEAST_WRAP: f64 = 120.0;
/// How far a wheel the design turns may be from meshing, mm of belt: the kinematics agree or they do not.
const MESH: f64 = 1e-6;

/// How far a clamp that holds a chain may be from the pin, or the link's middle, it says it holds, mm.
const AT_PIN: f64 = 0.01;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// A toothed wheel: a belt's pulley, a chain's sprocket.
    Pulley,
    Idler,
    Clamp,
}

/// What runs in the plane.
#[derive(Clone, Copy, PartialEq)]
enum Flex {
    Belt,
    Chain,
}

struct Station {
    kind: Kind,
    path: String,
    at: Sexp,
    xf: Xf,
    /// A pulley's teeth, an idler's radius.
    size: NodeId,
    /// A sprocket on the chain's back, outside its loop.
    back: bool,
    /// A sprocket that passes no power (a tensioner's, a guide's): its wrap is not claimed.
    idle: bool,
    /// Where on its part a wheel's teeth or drum are, where it says: their middle, about z.
    groove: Option<Xf>,
    /// A clamp that holds a link of the chain by its middle, not a pin.
    link: bool,
    /// The way the member is said to run round it, about its own z: 1 counter-clockwise, -1 clockwise.
    said: Option<f64>,
    /// A clamp's point, or a wheel's origin, in the assembly's coordinates.
    o: [NodeId; 3],
    /// The same in the belt's plane.
    c: [NodeId; 2],
}

impl Station {
    /// Which face of the member is on it, 1 the front (a belt's teeth, the inside of a chain) or -1 the back. A
    /// member in one plane keeps its front to one side, so it runs one way round every wheel on its front and the
    /// other way round every wheel on its back.
    fn face(&self) -> f64 {
        if self.kind == Kind::Pulley && !self.back { 1.0 } else { -1.0 }
    }
}

/// A place on the member's path as the model loads: a wheel, or an open belt's end (radius 0).
#[derive(Clone, Copy)]
struct Turn {
    station: usize,
    c: [f64; 2],
    /// Its pitch path's radius, and the mm of member that pass a radian (the same but on a chain's sprocket).
    r: f64,
    rho: f64,
    /// 1 counter-clockwise, -1 clockwise.
    way: f64,
}

/// The straight run from wheel a to b as each is wrapped, where it leaves a and meets b: None where they share no such
/// tangent, one on the other.
fn run_between(a: &Turn, b: &Turn) -> Option<([f64; 2], [f64; 2])> {
    let (dx, dy, q) = (b.c[0] - a.c[0], b.c[1] - a.c[1], b.r * b.way - a.r * a.way);
    let (d2, l) = (dx * dx + dy * dy, (dx * dx + dy * dy - q * q).sqrt());
    let (tx, ty) = ((l * dx + q * dy) / d2, (l * dy - q * dx) / d2);
    let on = |w: &Turn| [w.c[0] + w.r * w.way * ty, w.c[1] - w.r * w.way * tx];
    l.is_finite().then(|| (on(a), on(b)))
}

/// The length of the path round `turns` in order: None where it crosses itself, as no member in one plane can, or two
/// that follow each other share no tangent.
fn runs_round(turns: &[Turn], closed: bool) -> Option<f64> {
    use std::f64::consts::TAU;
    let n = turns.len();
    let hops = (0..if closed { n } else { n - 1 }).map(|i| run_between(&turns[i], &turns[(i + 1) % n])).collect::<Option<Vec<_>>>()?;
    let mut points: Vec<[f64; 2]> = Vec::new();
    let mut length = 0.0;
    for (i, (leave, meet)) in hops.iter().enumerate() {
        let Turn { c, r, rho, way, .. } = turns[i];
        if closed || i > 0 {
            let (left, entry) = hops[(i + hops.len() - 1) % hops.len()];
            let from = (entry[1] - c[1]).atan2(entry[0] - c[0]);
            let turn = (way * ((leave[1] - c[1]).atan2(leave[0] - c[0]) - from)).rem_euclid(TAU);
            let turn = if turn > TAU - 1e-9 { 0.0 } else { turn };
            // Wrapped past half round, a wheel's own two runs meet this far from it, if either is that long.
            let (run_in, run_out) = ((entry[0] - left[0]).hypot(entry[1] - left[1]), (meet[0] - leave[0]).hypot(meet[1] - leave[1]));
            if turn > 0.5 * TAU && r * (0.5 * (TAU - turn)).tan() < run_in.min(run_out) {
                return None;
            }
            let steps = (turn / 0.1).ceil();
            points.extend((0..steps as usize).map(|k| from + way * turn * k as f64 / steps).map(|a| [c[0] + r * a.cos(), c[1] + r * a.sin()]));
            length += rho * turn;
        }
        points.push(*leave);
        if !closed && i + 1 == hops.len() {
            points.push(*meet);
        }
        length += (meet[0] - leave[0]).hypot(meet[1] - leave[1]);
    }
    let m = points.len();
    let sides: Vec<_> = (0..if closed { m } else { m - 1 }).map(|k| (points[k], points[(k + 1) % m])).collect();
    // Which side of the line p to q a point is, 0 within a nanometre of it.
    let side = |(p, q): ([f64; 2], [f64; 2]), x: [f64; 2]| {
        let off = (q[0] - p[0]) * (x[1] - p[1]) - (q[1] - p[1]) * (x[0] - p[0]);
        if off.abs() <= 1e-6 * (q[0] - p[0]).hypot(q[1] - p[1]) { 0.0 } else { off.signum() }
    };
    let cross = |a, b: ([f64; 2], [f64; 2])| side(a, b.0) * side(a, b.1) < 0.0;
    let crossed = sides.iter().enumerate().any(|(i, &a)| sides[i + 1..].iter().any(|&b| cross(a, b) && cross(b, a)));
    (!crossed).then_some(length)
}

/// A wheel's row as a loop's path reads it: centre, radius, way round.
fn first_four(row: &Value) -> Value {
    match row {
        Value::Vec(v) => Value::list(v[..4].to_vec()),
        v => v.clone(),
    }
}

/// The belt's plane in its assembly: unit axes (x, y in it, z its normal), all fixed at load.
struct Plane {
    x: [f64; 3],
    y: [f64; 3],
    n: [f64; 3],
}

impl Plane {
    /// A positive turn about a local axis, seen in the drive plane. A mirror can reverse
    /// x towards y without reversing z. Heights and the stated cw/ccw still go by z.
    fn turn_sign(&self, doc: &Doc, xf: &Xf, axis: usize) -> f64 {
        let column = |i: usize| xf.r.map(|row| doc.load_eval(row[i % 3]));
        dot(cross(column(axis + 1), column(axis + 2)), self.n).signum()
    }

    /// The plane square to `n`, its x and y the assembly's own axes where `n` is one of them.
    fn square_to(n: [f64; 3]) -> Plane {
        let axis = |k: usize, s: f64| std::array::from_fn(|i| if i == k { s } else { 0.0 });
        if let Some(k) = (0..3).find(|&k| n[k].abs() > 1.0 - 1e-12) {
            let x = axis((k + 1) % 3, 1.0);
            let y = cross(axis(k, n[k].signum()), x);
            return Plane { x, y, n: axis(k, n[k].signum()) };
        }
        let seed = if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
        let x = cross(seed, n);
        let l = dot(x, x).sqrt();
        let x = x.map(|v| v / l);
        Plane { x, y: cross(n, x), n }
    }
}

impl Doc {
    /// A number that is one value whatever the model does, as that number alone. A wheel on a motor's shaft
    /// has its centre on the shaft's axis: the frame it is read from turns and reads the shaft's length, the
    /// centre does neither, and a belt round it does not move with them. Its formula is asked: one that reads
    /// no param and no coordinate, and over all of t is a single number, is that number.
    fn still(&mut self, f: NodeId) -> NodeId {
        if let Some(v) = self.g.constant_value(f) {
            return self.g.constant(v);
        }
        let reads = |v: Var| self.g.reachable(&[f]).into_iter().any(|n| matches!(self.g.nodes[n as usize], graph::Node::Var(w) if w == v));
        let varies = self.g.reachable(&[f]).into_iter().any(|n| matches!(self.g.nodes[n as usize], graph::Node::Var(Var::Param(_) | Var::X | Var::Y | Var::Z)));
        if varies {
            return f;
        }
        let mut ctx = self.load_ctx_for(&[f]);
        if reads(Var::T) {
            ctx.t_span = Some((-1e12, 1e12));
            // How two parts that go the same way stand to each other: what they go by is in it twice, and cancels.
            if let Some(&[v]) = ink_kernel::rigid::simplified(&mut self.g, &[f], &ctx).as_deref()
                && !self.g.depends_on_t(v)
            {
                return v;
            }
        }
        let at = eval::eval_interval(&Tape::new(&self.g, f), &ctx, [ink_core::interval::I::point(0.0); 3], None);
        if at.lo == at.hi && at.lo.is_finite() { self.g.constant(at.lo) } else { f }
    }

    /// A record's number at `key`, where it is a record that has one.
    pub(crate) fn record_number(&self, rec: &Value, key: &str) -> Option<f64> {
        match rec {
            Value::Data(d) => d.get(key).and_then(|v| v.value().as_f64()),
            _ => None,
        }
    }

    pub(crate) fn std_call(&mut self, name: &str, args: Vec<Value>, at: &Sexp) -> R<Value> {
        let Some(BoundName::Function(f)) = self.files[0].bindings.get(name).map(|b| &b.value) else {
            return Err(self.err(at, format!("std has no '{name}', which a drive is built from")));
        };
        let f = Callable::User(name.to_string(), f.clone());
        self.call(&f, args, at)
    }

    pub(crate) fn std_field(&mut self, name: &str, args: Vec<Value>, at: &Sexp) -> R<NodeId> {
        let v = self.std_call(name, args, at)?;
        self.as_field(v, at)
    }

    /// `v . axis`, reading only the components `axis` has, as written where it is one of the assembly's.
    fn along(&mut self, v: [NodeId; 3], axis: [f64; 3]) -> NodeId {
        let mut sum = None;
        for (&f, &a) in v.iter().zip(&axis) {
            if a == 0.0 {
                continue;
            }
            let term = if a == 1.0 {
                f
            } else if a == -1.0 {
                self.g.neg(f)
            } else {
                let k = self.g.constant(a);
                self.g.mul(k, f)
            };
            sum = Some(match sum {
                Some(s) => self.g.add(s, term),
                None => term,
            });
        }
        sum.unwrap_or_else(|| self.g.constant(0.0))
    }

    /// The assembly's point at (x, y) of the plane, `d` along its normal.
    fn lift(&mut self, plane: &Plane, x: NodeId, y: NodeId, d: NodeId) -> Value {
        let p: [NodeId; 3] = std::array::from_fn(|i| self.along([x, y, d], [plane.x[i], plane.y[i], plane.n[i]]));
        Value::list(p.map(|f| Value::Field(f, None)).to_vec())
    }

    pub(super) fn drive_claim(&mut self, c: &Sexp, name: String, text: String, value: NodeId, terms: Vec<(String, NodeId)>) -> R<()> {
        if self.asserts.iter().any(|x| x.name == name) {
            return Err(self.err(c, format!("'{name}' is claimed already")));
        }
        let value = self.drive_marked(value);
        let (file, line, scope) = self.claim_site(c);
        self.asserts.push(AssertDef {
            name,
            claim: Claim::Value(value, Cmp::Ge, 0.0),
            text,
            bound: None,
            res: None,
            accuracy: None,
            quantity: None,
            file,
            scope,
            line,
            terms,
            fixed: Vec::new(),
        });
        Ok(())
    }

    /// The member drawn round a wheel where the drive's numbers put it (`ring`), held to the wheel's shape, both in
    /// the wheel's own coordinates: touching it (no overlap and no gap) or, for a chain, whose rollers seat with
    /// clearance, clear of it. Static: inside its wrap the member and the wheel move as one.
    fn drive_seats(&mut self, c: &Sexp, name: String, member: &str, wheel: NodeId, ring: NodeId, touches: bool) -> R<()> {
        let text = match touches {
            true => format!("the {member}, drawn all the way round the wheel where the drive's numbers put it, sits on the wheel's shape: no overlap and no gap"),
            false => format!("the {member}, drawn all the way round the wheel where the drive's numbers put it, is clear of the wheel's shape"),
        };
        let claim = if touches { Claim::Touches(wheel, ring) } else { Claim::Disjoint(wheel, ring) };
        self.drive_shape_claim(c, name, claim, text)
    }

    pub(super) fn drive_shape_claim(&mut self, c: &Sexp, name: String, claim: Claim, text: String) -> R<()> {
        if self.asserts.iter().any(|x| x.name == name) {
            return Err(self.err(c, format!("'{name}' is claimed already")));
        }
        let claim = match claim {
            Claim::Touches(a, b) => Claim::Touches(self.drive_marked(a), b),
            Claim::Disjoint(a, b) => Claim::Disjoint(self.drive_marked(a), b),
            Claim::Empty(f) => Claim::Empty(self.drive_marked(f)),
            other => other,
        };
        let (file, line, scope) = self.claim_site(c);
        self.asserts.push(AssertDef { name, claim, text, bound: None, res: None, accuracy: None, quantity: None, file, scope, line, terms: Vec::new(), fixed: Vec::new() });
        Ok(())
    }

    /// An allowance `fields` read, through solves too. What is made of their one value as the model loads holds at no other.
    fn drive_allowance(&self, fields: &[NodeId]) -> Option<usize> {
        use crate::load_reads::Read;
        if self.allowances.is_empty() {
            return None;
        }
        let reads = self.reads_behind(self.params_read(fields).into_iter().map(Read::Param));
        self.allowances.iter().find_map(|&(k, w)| (w != 0. && reads.contains(&Read::Param(k))).then_some(k))
    }

    /// A drive draws its member in one plane and one way round its wheels, and turns its wheels from one angle, all as the
    /// model loads. Where an allowance may change those (`fields`, by what each is), nothing the drive makes or claims is settled.
    /// (What moves the whole of its assembly is not read here.)
    fn drive_unsettled(&mut self, c: &Sexp, name: &str, fields: impl IntoIterator<Item = (String, Vec<NodeId>)>) -> R<()> {
        let Some((k, what)) = fields.into_iter().find_map(|(what, f)| self.drive_allowance(&f).map(|k| (k, what))) else { return Ok(()) };
        let zero = self.g.constant(0.);
        let why = format!("the drive '{name}' was worked out only at the nominal value of '{}', an allowance on {what}. Use numbers that do not read it", self.params[k].name);
        let mark = crate::estimate::marker(self, c, zero, why)?;
        self.building.as_mut().unwrap().unsettled = Some(mark);
        Ok(())
    }

    /// Whether the design moves what these place: each is no one number, for more than an allowance, which moves nothing.
    fn drive_moves(&self, fields: &[NodeId]) -> bool {
        fields.iter().any(|&f| {
            let read = self.params_read(&[f]);
            self.g.constant_value(f).is_none() && (self.g.depends_on_t(f) || read.is_empty() || read.iter().any(|k| !self.allowances.iter().any(|a| a.0 == *k)))
        })
    }

    /// `f`, left open where the drive being made is (`drive_unsettled`).
    fn drive_marked(&mut self, f: NodeId) -> NodeId {
        match self.building.as_ref().and_then(|b| b.unsettled) {
            Some(mark) => self.g.select(mark, f, f),
            None => f,
        }
    }

    /// The least and most `f` (a number of t) takes over the file's motion: an interval bound on each of 256
    /// equal pieces of its span, and where one of those is the least or the most of all, on its halves, until that is as
    /// good as reached. It then holds over the span as a box found at load does (a moment asked beyond it is
    /// refused). None where one is not finite, `f` reads t and the file states no motion, or it reads a param
    /// ranged or toleranced, or an allowance, whose every value it does not bound.
    fn over_motion(&mut self, f: NodeId) -> Option<(f64, f64)> {
        if self.drive_allowance(&[f]).is_some() || self.params_read(&[f]).iter().any(|&k| self.ranged.iter().any(|r| r.0 == k) || self.params[k].tol.is_some()) {
            return None;
        }
        let at = self.load_eval(f);
        if !self.g.depends_on_t(f) {
            return at.is_finite().then_some((at, at));
        }
        let (a, b) = self.span_here()?;
        let (t0, t1) = (a.min(0.0), b.max(0.0));
        self.load_t.push(((t0, t1), self.form_at.clone()));
        let tape = Tape::new(&self.g, f);
        let base = self.load_ctx_for(&[f]);
        const PIECES: usize = 256;
        /// How often a piece is halved at most, and how near what is reached a bound is good, of all that `f` goes through.
        const HALVED: usize = 4096;
        const NEAR: f64 = 1e-3;
        let over = |(a, b): (f64, f64)| {
            let ctx = eval::Ctx { t: 0.5 * (a + b), t_span: (a < b).then_some((a, b)), ..base.clone() };
            eval::eval_interval(&tape, &ctx, [ink_core::interval::I::point(0.0); 3], None)
        };
        let at = |k: usize| t0 + (t1 - t0) * k as f64 / PIECES as f64;
        let pieces: Vec<((f64, f64), ink_core::interval::I)> = (0..PIECES).map(|k| (at(k), at(k + 1))).map(|p| (p, over(p))).collect();
        if pieces.iter().any(|(_, i)| !(i.lo.is_finite() && i.hi.is_finite())) {
            return None;
        }
        let reached: Vec<_> = pieces.iter().map(|((a, b), _)| over((0.5 * (a + b), 0.5 * (a + b)))).collect();
        let most = |s: f64| reached.iter().map(|i| if s > 0.0 { i.lo } else { -i.hi }).fold(f64::NEG_INFINITY, f64::max);
        let near = NEAR * (most(1.0) + most(-1.0)).max(0.0);
        // The most of it, or of it the other way round.
        let end = |s: f64| {
            let (mut met, mut left) = (most(s), pieces.iter().map(|(p, i)| (if s > 0.0 { i.hi } else { -i.lo }, *p)).collect::<Vec<_>>());
            for _ in 0..HALVED {
                let k = (0..left.len()).max_by(|&i, &j| left[i].0.total_cmp(&left[j].0)).expect("there are pieces");
                let (high, (a, b)) = left[k];
                let mid = 0.5 * (a + b);
                if high <= met + near || !(a < mid && mid < b) {
                    break;
                }
                let of = |i: ink_core::interval::I| if s > 0.0 { (i.lo, i.hi) } else { (-i.hi, -i.lo) };
                met = met.max(of(over((mid, mid))).0);
                // (What holds over all of a piece holds over its half.)
                left[k] = (of(over((a, mid))).1.min(high), (a, mid));
                left.push((of(over((mid, b))).1.min(high), (mid, b)));
            }
            left.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max)
        };
        let (lo, hi) = (-end(-1.0), end(1.0));
        Some((lo, hi))
    }

    /// The first of 256 moments of the file's motion, evenly apart, at which the member cannot run round its wheels as
    /// it does as the model loads (`turns`, each `sense` about the plane): it would cross itself, a wheel having lifted
    /// off it or gone through it, or two wheels are on each other. The numbers of the drive follow it there without a
    /// word: a wrap that has shrunk to nothing is, a moment on, a whole turn.
    fn goes_wrong(&mut self, stations: &[Station], turns: &[Turn], sense: f64, closed: bool) -> Option<f64> {
        let centres: Vec<NodeId> = turns.iter().flat_map(|w| stations[w.station].c).collect();
        if !centres.iter().any(|&f| self.g.depends_on_t(f)) {
            return None;
        }
        let (a, b) = self.span_here()?;
        let ctx = self.load_ctx_for(&centres);
        let times: Vec<f64> = (0..256).map(|k| a + (b - a) * k as f64 / 255.0).collect();
        let mut at = Vec::new();
        eval::eval_times_many(&Tape::from_roots(&self.g, &centres), &ctx, [0.0; 3], &times, &mut at);
        times.into_iter().zip(at.chunks(centres.len())).find_map(|(t, c)| {
            let now: Vec<Turn> = turns.iter().zip(c.chunks(2)).map(|(w, c)| Turn { c: [c[0], c[1]], way: sense * w.way, ..*w }).collect();
            (c.iter().all(|v| v.is_finite()) && runs_round(&now, closed).is_none()).then_some(t)
        })
    }

    /// Where round a wheel its member lies at some moment of the motion: the arc (lo, hi), radians about the z of
    /// `xf` (the wheel's frame, or its groove's, as it moves) from its +x, hi - lo under 2 pi, that holds every arc
    /// the member wraps from where it meets the wheel (`entry`) to where it leaves (`exit`), `wrap` radians as the
    /// model loads, travelling counter-clockwise about that z where `ccw`. Each end's turn from where it is as the
    /// model loads is bounded over the motion; None where either may turn half a turn or more, or the arc may be
    /// all the way round. A wheel the drive turns carries its arc round with it: in its own frame the arc moves
    /// back as far as the member passes.
    fn loaded_arc(&mut self, xf: &Xf, before: [NodeId; 3], entry: [NodeId; 3], exit: [NodeId; 3], ccw: bool, wrap: f64) -> Option<(f64, f64)> {
        use std::f64::consts::{PI, TAU};
        if !(wrap > 0.0 && wrap < TAU) {
            return None;
        }
        let zero = self.g.constant(0.0);
        let own = |me: &mut Self, p: [NodeId; 3]| -> [NodeId; 2] {
            let v: [NodeId; 3] = std::array::from_fn(|i| me.g.sub(p[i], xf.t[i]));
            [0, 1].map(|j| crate::transform::frame_dot(&mut me.g, zero, [xf.r[0][j], xf.r[1][j], xf.r[2][j]], v))
        };
        let (b, e, x) = (own(self, before), own(self, entry), own(self, exit));
        let at = |me: &Self, p: [NodeId; 2]| [me.load_eval(p[0]), me.load_eval(p[1])];
        let (b, e0, x0) = (at(self, b), at(self, e), at(self, x));
        // The way it travels onto the wheel, where its run in has a length, is the way it wraps.
        let (d, cross) = ([e0[0] - b[0], e0[1] - b[1]], |p: [f64; 2], q: [f64; 2]| p[0] * q[1] - p[1] * q[0]);
        if d[0].hypot(d[1]) > 1e-9 * (1.0 + e0[0].hypot(e0[1])) && (cross(e0, d) > 0.0) != ccw {
            return None;
        }
        let (a_e, a_x) = (e0[1].atan2(e0[0]), x0[1].atan2(x0[0]));
        // The member's own arc as the model loads, as it travels: its angle checks the way round.
        let sweep = if ccw { (a_x - a_e).rem_euclid(TAU) } else { (a_e - a_x).rem_euclid(TAU) };
        if !((sweep - wrap).abs() <= 1e-6 * TAU) {
            return None;
        }
        // How far each end turns from where it is as the model loads.
        let turned = |me: &mut Self, p: [NodeId; 2], a0: f64| -> Option<(f64, f64)> {
            let (c0, s0) = (me.g.constant(a0.cos()), me.g.constant(a0.sin()));
            let (cx, sy, sx, cy) = (me.g.mul(c0, p[0]), me.g.mul(s0, p[1]), me.g.mul(s0, p[0]), me.g.mul(c0, p[1]));
            let (along, across) = (me.g.add(cx, sy), me.g.sub(cy, sx));
            let rel = me.g.bin(BinOp::Atan2, across, along);
            let (lo, hi) = me.over_motion(rel)?;
            (lo > -PI + 1e-6 && hi < PI - 1e-6).then_some((lo, hi))
        };
        let (de, dx) = (turned(self, e, a_e)?, turned(self, x, a_x)?);
        // Counter-clockwise from its first end to its last.
        let (lo, hi) = if ccw { (a_e + de.0, a_e + sweep + dx.1) } else { (a_x + dx.0, a_x + sweep + de.1) };
        (hi - lo < TAU - 1e-9).then_some((lo, hi))
    }

    /// The points whose angle about z, from +x, is between a and b (radians, b - a under 2 pi): two half-planes
    /// through the axis, distances to them.
    fn sector_z(&mut self, a: f64, b: f64) -> NodeId {
        let (x, y) = (self.g.var(Var::X), self.g.var(Var::Y));
        let side = |me: &mut Self, kx: f64, ky: f64| {
            let (kx, ky) = (me.g.constant(kx), me.g.constant(ky));
            let (px, py) = (me.g.mul(kx, x), me.g.mul(ky, y));
            me.g.add(px, py)
        };
        let from = side(self, a.sin(), -a.cos());
        let to = side(self, -b.sin(), b.cos());
        if b - a <= std::f64::consts::PI { self.g.max(from, to) } else { self.g.min(from, to) }
    }

    /// `f` turned by `-angle` about z: its value at p is f's at p turned by `angle`.
    fn turned_z(&mut self, f: NodeId, angle: f64) -> NodeId {
        let (x, y) = (self.g.var(Var::X), self.g.var(Var::Y));
        let (s, c) = angle.sin_cos();
        let (s, c) = (self.g.constant(s), self.g.constant(c));
        let (cx, sy, sx, cy) = (self.g.mul(c, x), self.g.mul(s, y), self.g.mul(s, x), self.g.mul(c, y));
        let (xr, yr) = (self.g.sub(cx, sy), self.g.add(sx, cy));
        self.g.subst(f, &[(Var::X, xr), (Var::Y, yr)])
    }

    /// What holds a drive's member on one of its wheels, both in the wheel's own coordinates (its groove's, for a
    /// cable at one): `seats`, the member drawn round it (`ring`), over the arc it wraps in the motion (`arc`; all
    /// the way round where None), touching its shape; and `support`, that the wheel's rim in `band` there is the
    /// same every `step` radians, both ways round. A wheel touching its member at one land, its rim too small
    /// everywhere else, or with teeth missing, is the same at no step: the member touches it at every step of its
    /// wrap only where both hold.
    #[allow(clippy::too_many_arguments)]
    fn drive_support(
        &mut self,
        c: &Sexp,
        prefix: &str,
        path: &str,
        member: &str,
        what: &str,
        wheel: NodeId,
        ring: NodeId,
        band: NodeId,
        arc: Option<(f64, f64)>,
        step: f64,
    ) -> R<()> {
        let deg = |r: f64| format!("{:.1}", r.to_degrees());
        let over = match arc {
            Some((a, b)) => format!("from {} to {} degrees about its axis, from its +x, the most it wraps over the motion", deg(a), deg(b)),
            None => "all the way round".to_string(),
        };
        let ring = match arc {
            Some((a, b)) => {
                let s = self.sector_z(a, b);
                self.g.max(ring, s)
            }
            None => ring,
        };
        let text = format!("the {member}, drawn round the wheel where the drive's numbers put it, {over}, sits on the wheel's shape: no overlap and no gap");
        self.drive_shape_claim(c, format!("{prefix}/seats-{path}"), Claim::Touches(wheel, ring), text)?;
        // Every point of the band, over the arc less a step, and the point a step on: the wheel holds both or neither.
        let region = match arc {
            Some((a, b)) if b - a > step => {
                let s = self.sector_z(a, b - step);
                self.g.max(band, s)
            }
            Some(_) => return Ok(()),
            None => band,
        };
        let on = self.turned_z(wheel, step);
        let (not_on, not_here) = (self.g.neg(on), self.g.neg(wheel));
        let (here_only, on_only) = (self.g.max(wheel, not_on), self.g.max(not_here, on));
        let differs = self.g.min(here_only, on_only);
        let f = self.g.max(region, differs);
        let text = format!(
            "the wheel's rim where the {member} runs{}, {over}, is the same every {what} ({} degrees): no {} is missing or out of place there, so seats-{path} holds it all along",
            if member == "belt" { " along its two edges" } else { "" },
            deg(step),
            if what == "tooth" { "tooth" } else { "land" }
        );
        self.drive_shape_claim(c, format!("{prefix}/support-{path}"), Claim::Empty(f), text)
    }

    /// `lo <= v <= hi`, as relate's claims are.
    fn drive_within(&mut self, c: &Sexp, name: String, what: &str, v: NodeId, lo: NodeId, hi: NodeId) -> R<()> {
        self.drive_within_said(c, name, what, "", v, lo, hi, Vec::new())
    }

    /// The same, saying what the number is and what moves it (`says`) and naming the numbers it is made of (`more`).
    fn drive_within_said(&mut self, c: &Sexp, name: String, what: &str, says: &str, v: NodeId, lo: NodeId, hi: NodeId, more: Vec<(String, NodeId)>) -> R<()> {
        let (l, h) = (self.g.bin_real(BinOp::Sub, v, lo), self.g.bin_real(BinOp::Sub, hi, v));
        let value = self.g.min(l, h);
        let says = if says.is_empty() { String::new() } else { format!(". {says}") };
        let text = format!("{what}: lo <= {what} <= hi, as value = min({what} - lo, hi - {what}) >= 0{says}");
        let mut terms = vec![(what.to_string(), v), ("lo".into(), lo), ("hi".into(), hi)];
        terms.extend(more);
        self.drive_claim(c, name, text, value, terms)
    }

    fn drive_number(&mut self, e: &Sexp, what: &str) -> R<NodeId> {
        let v = self.eval(e, &mut self.arg_env())?;
        let f = self.as_field(v, e)?;
        if self.g.depends_on_spatial(f) {
            return Err(self.err(e, format!("{what} is a number of params and t, not a field of x y z")));
        }
        Ok(f)
    }

    /// A point on the part at `path`, in the assembly's coordinates: a frame the part names, or a point in the
    /// part's own coordinates.
    fn station_point(&mut self, path: &str, path_at: &Sexp, xf: &Xf, size: &Sexp, what: &str, usage: &str) -> R<[NodeId; 3]> {
        let child = self.end_child(path).map_err(|m| self.err(path_at, m))?;
        let named = size.sym().filter(|n| self.arg_env().iter().all(|(k, _)| k != n) && self.def(n).is_none() && self.has_frame(&child, n));
        Ok(match named {
            Some(n) => self.frame_of(path, Some(n)).map_err(|m| self.err(size, m))?.0.t,
            None => {
                let v = self.eval(size, &mut self.arg_env())?;
                let p = match &v {
                    Value::Vec(p) if p.len() == 3 => p.iter().map(|x| self.as_field(x.clone(), size)).collect::<R<Vec<_>>>()?,
                    _ => return Err(self.err_hint(size, format!("{what} is a frame of its part or (vec x y z) in the part's coordinates"), Some(usage.into()))),
                };
                std::array::from_fn(|i| {
                    let mut at = xf.t[i];
                    for j in 0..3 {
                        let r = self.g.constant_value(xf.r[i][j]);
                        if r == Some(0.0) || self.g.as_const(p[j]) == Some(0.0) {
                            continue;
                        }
                        let term = if r == Some(1.0) { p[j] } else { self.g.mul(xf.r[i][j], p[j]) };
                        at = if self.g.constant_value(at) == Some(0.0) { term } else { self.g.add(at, term) };
                    }
                    at
                })
            }
        })
    }

    fn drive_station(&mut self, kind: Kind, s: &Sexp, args: &[Sexp], usage: &str) -> R<Station> {
        let (args, said) = match args {
            [rest @ .., last] if kind != Kind::Clamp && rest.len() >= 2 && matches!(last.sym(), Some("cw" | "ccw")) => {
                (rest, Some(if last.sym() == Some("cw") { -1.0 } else { 1.0 }))
            }
            _ => (args, None),
        };
        // A chain's sprocket may say it idles, inside the loop or on the chain's back.
        let (args, back, idle) = match args {
            [rest @ .., last] if kind == Kind::Pulley && usage == USAGE_CHAIN && rest.len() >= 2 && matches!(last.sym(), Some("back" | "idler")) => {
                (rest, last.sym() == Some("back"), true)
            }
            _ => (args, false, false),
        };
        let (args, link) = match args {
            [rest @ .., last] if kind == Kind::Clamp && usage == USAGE_CHAIN && rest.len() == 2 && last.sym() == Some("link") => (rest, true),
            _ => (args, false),
        };
        let (args, groove) = match args {
            [rest @ .., last] if kind != Kind::Clamp && rest.len() == 2 => (rest, Some(last)),
            _ => (args, None),
        };
        let [path_at, size] = args else {
            let forms = if usage == USAGE_CHAIN {
                "(sprocket PATH TEETH), (sprocket PATH TEETH idler), (sprocket PATH TEETH back) or (idler PATH RADIUS), after its number a frame of its part if its \
                 teeth are not at its origin, cw or ccw last where it says which way round, (clamp PATH POINT) or (clamp PATH POINT link)"
            } else {
                "(pulley PATH TEETH) or (idler PATH RADIUS), after its number a frame of its part if its teeth or drum are not at its origin, cw or ccw last where it \
                 says which way round, or (clamp PATH POINT)"
            };
            return Err(self.err_hint(s, format!("a station is {forms}"), Some(usage.into())));
        };
        let path = self.name_of(path_at)?;
        let asm = &self.building.as_ref().unwrap().asm;
        self.check_contact_path(asm, &path).map_err(|m| self.err_hint(path_at, m, Some("a drive's stations are instances placed above it".into())))?;
        let (part, _) = self.frame_of(&path, None).map_err(|m| self.err(path_at, m))?;
        let groove = groove.map(|g| self.groove_at(&path, g)).transpose()?;
        let xf = groove.map_or(part, |g| self.compose(&g, &part));
        let zero = self.g.constant(0.0);
        if kind != Kind::Clamp {
            let what = match (kind, usage == USAGE_CHAIN) {
                (Kind::Pulley, true) => "a sprocket's teeth",
                (Kind::Pulley, false) => "a pulley's teeth",
                _ => "an idler's radius",
            };
            let size = self.drive_number(size, what)?;
            if !self.g.as_const(size).is_some_and(|v| v > 0.0 && v.is_finite()) {
                return Err(self.err(&args[1], format!("{what} is a number above 0 fixed when the model loads")));
            }
            return Ok(Station { kind, path, at: path_at.clone(), xf, size, back, idle, groove, link, said, o: xf.t.map(|f| self.still(f)), c: [zero; 2] });
        }
        let o = self.station_point(&path, path_at, &xf, size, "a clamp's POINT", usage)?;
        Ok(Station { kind, path, at: path_at.clone(), xf, size: zero, back: false, idle: false, groove: None, link, said: None, o: o.map(|f| self.still(f)), c: [zero; 2] })
    }

    /// The shape of the wheel at `path` in its own coordinates, or in those of the place on it `groove`.
    fn wheel_shape(&mut self, path: &str, groove: Option<&Xf>) -> Result<NodeId, String> {
        let wheel = self.end_shape(path)?;
        let Some(local) = groove else { return Ok(wheel) };
        let back = self.inverse(local);
        let Value::Field(w, _) = self.to_world(&Value::Field(wheel, None), &back) else { unreachable!("a placed field is a field") };
        Ok(w)
    }

    /// Where on the wheel at `path` a station's FRAME is.
    fn groove_at(&mut self, path: &str, e: &Sexp) -> R<Xf> {
        self.frame_on(
            path,
            e,
            "a wheel's FRAME is where its teeth, drum or groove are on its part, their middle and their axis its z: a frame the part names, or (at ...) in its coordinates",
        )
    }

    /// A frame its part names, or one in the part's coordinates.
    fn frame_on(&mut self, path: &str, e: &Sexp, hint: &str) -> R<Xf> {
        let child = self.end_child(path).map_err(|m| self.err(e, m))?;
        if let Some(n) = e.sym()
            && let Ok(xf) = self.named_frame(&child, n)
        {
            return Ok(xf);
        }
        match self.eval(e, &mut self.arg_env()) {
            Ok(Value::Frame(xf, _)) => Ok(xf),
            Ok(_) => Err(self.err_hint(e, format!("no frame of '{path}' and no frame"), Some(hint.into()))),
            Err(_) if e.sym().is_some() => Err(self.err_hint(e, format!("'{path}' has no frame '{}'", e.sym().unwrap()), Some(hint.into()))),
            Err(e) => Err(e),
        }
    }

    /// The joint turning this wheel and its enclosing placements, innermost first.
    /// A reflection after the joint changes the tooth datum but not the joint's turn.
    fn rides_a_turn(&self, path: &str) -> Option<(&Joint, Vec<Xf>)> {
        fn find<'a>(doc: &'a Doc, asm: &'a Assembly, path: &str, depth: usize) -> Option<(&'a Joint, Vec<Xf>)> {
            let (name, rest) = path.split_once('/').map_or((path, None), |(p, q)| (p, Some(q)));
            let inst = asm.instances.iter().find(|i| i.name == name)?;
            // Follow the spindle before any local indexing turn on the mounted wheel.
            if depth < 32
                && let Some(carrier) = inst.on.iter().filter(|r| r.up == 0).find_map(|r| find(doc, asm, &r.path, depth + 1))
            {
                return Some(carrier);
            }
            if let Some(turn) = inst.joint.as_ref().filter(|j| j.turn) {
                return Some((turn, Vec::new()));
            }
            if let Some(rest) = rest
                && let Some(child) = doc.assembly(&inst.child)
                && let Some((joint, mut parents)) = find(doc, child, rest, depth)
            {
                parents.push(inst.at);
                return Some((joint, parents));
            }
            None
        }
        find(self, &self.building.as_ref().unwrap().asm, path, 0)
    }

    /// A body the kernel makes, from its clauses, which read what it is given by name.
    pub(super) fn made_body(&mut self, body: &str, given: Vec<(String, Value)>, clauses: &[Sexp], c: &Sexp) -> R<Body> {
        let kept = self.args.len();
        self.args.extend(given);
        let built = self.body_clauses(body.to_string(), None, Vec::new(), clauses, c);
        self.args.truncate(kept);
        built
    }

    pub(crate) fn made_kept(&mut self, built: Body) {
        self.body_index.insert(built.name.clone(), self.bodies.len());
        self.bodies.push(built);
    }

    /// An instance the kernel makes, placed on no part: a drive's member, whose material's push is on what its runs
    /// and wraps lie on, or a harness.
    pub(super) fn made_instance(&mut self, name: &str, child: &str, at: Xf) {
        self.building.as_mut().unwrap().push_instance(Instance::of(name.to_string(), child.to_string(), at));
    }

    /// An assembly the kernel makes, placed as the instance `name`: a harness's parts, a cable chain's links.
    pub(super) fn made_assembly(&mut self, name: &str, instances: Vec<Instance>, at: Xf, chain: Option<Arc<crate::model::CableChain>>) {
        let asm = format!("{}/{name}", self.building.as_ref().unwrap().asm.name);
        let (file, scope) = (self.file.clone(), self.scope);
        self.assembly_index.insert(asm.clone(), self.assemblies.len());
        self.assemblies.push(Assembly {
            name: asm.clone(),
            params: Vec::new(),
            of: None,
            instances,
            coordinate_inputs: Vec::new(),
            frames: Vec::new(),
            ports: Default::default(),
            wirings: Vec::new(),
            free_wires: Vec::new(),
            unlaid: false,
            frame_on: Vec::new(),
            mixed_frames: Vec::new(),
            mixed_placements: HashSet::new(),
            variable_bodies: HashSet::new(),
            relations: Vec::new(),
            clauses: Vec::new(),
            file,
            mass: None,
            scope,
            chain,
        });
        self.made_instance(name, &asm, at);
    }

    /// Refuses to turn a wheel that another instance is already placed on.
    fn drive_unridden(&self, name: &str, path: &str, at: &Sexp) -> R<()> {
        let asm = &self.building.as_ref().unwrap().asm;
        let Some(rider) = asm.instances.iter().find(|x| x.name != name && (x.reads.iter().any(|r| r == path) || x.on.iter().any(|r| r.up == 0 && r.path == path))) else {
            return Ok(());
        };
        let hint = format!("place '{}' below the drive: (frame-of {path}) then turns with the wheel", rider.name);
        Err(self.err_hint(at, format!("the drive turns '{path}', which '{}' is already placed on", rider.name), Some(hint)))
    }

    /// Turns the wheel at instance `k` about its own z by `deg` degrees, the drive `name` its joint.
    fn drive_turns(&mut self, k: usize, name: &str, deg: NodeId, c: &Sexp) -> R<()> {
        let deg = self.drive_marked(deg);
        let (zero, one) = (self.g.constant(0.0), self.g.constant(1.0));
        let motion = self.rotation([zero, zero, one], deg, c)?;
        // As an instance's own (turn z ...) is: its rate read from the same sine and cosine.
        let read = turn_sin_cos(&mut self.g, deg);
        self.g.speed_read(deg, &read);
        let anchor = self.building.as_ref().unwrap().asm.instances[k].at;
        let placed = self.compose(&motion, &anchor);
        let below = self.identity();
        let text = format!("(drive {name})");
        let inst = &mut self.building.as_mut().unwrap().asm.instances[k];
        inst.at = placed;
        inst.joint = Some(Joint { turn: true, axis: 2, anchor, below, motion, drive: deg, text, limits: None, speed_limits: None, clauses: Vec::new() });
        Ok(())
    }

    pub(super) fn drive(&mut self, c: &Sexp, parts: &[Sexp]) -> R<()> {
        if parts.len() < 4 {
            return Err(self.err_hint(c, "bad drive", Some(USAGE.into())));
        }
        let name = self.name_of(&parts[1])?;
        if name.contains('/') || self.building.as_ref().unwrap().instance(&name).is_some() {
            return Err(self.err(&parts[1], format!("a drive's NAME is its member's instance: '{name}' is invalid or duplicated")));
        }
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        // The member's head is the drive's own word: (chain ...), (cable ...) and (tendon ...) are read here.
        let (flex, b, width) = match parts[2].head_args() {
            Some(("cable" | "tendon", args)) => return self.drive_cable(c, parts, name, args),
            Some(("cable-chain", args)) => return self.drive_cable_chain(c, parts, name, args),
            Some(("chain", args)) => {
                let hint = "a chain is (chain STANDARD), STANDARD a chain standard: ANSI-25, ANSI-35, ANSI-40, ANSI-50, ANSI-60, ISO-04B to ISO-10B, or a catalog's";
                let [standard] = args else { return Err(self.err_hint(&parts[2], hint, Some(USAGE_CHAIN.into()))) };
                let rec = self.eval(standard, &mut self.arg_env())?;
                for key in [
                    "pitch",
                    "roller-diameter",
                    "inner-width",
                    "plate-height",
                    "outer-plate-height",
                    "inner-plate-thickness",
                    "outer-plate-thickness",
                    "pin-diameter",
                    "pin-length",
                ] {
                    if !self.record_number(&rec, key).is_some_and(|v| v > 0.0) {
                        return Err(self.err_hint(standard, format!("a chain standard is a record with '{key}', a number above 0: this has none"), Some(hint.into())));
                    }
                }
                let width = self.record_number(&rec, "inner-width").unwrap();
                (Flex::Chain, rec, Value::Field(self.g.constant(width), None))
            }
            other => {
                let msg = "a drive's member is (timing-belt PROFILE WIDTH), PROFILE a belt profile (gt2-2mm, htd-5m, a catalog's), (chain STANDARD), (cable DIAMETER ROPE) or (cable-chain LINK COUNT)";
                // A head nothing can call (roller-chain, v-belt) is no member: said as that, not as an unknown function with a
                // nearby name. What the evaluator would call, or refuse in words of its own, is left to it.
                let unknown = |me: &Self, h: &str| {
                    !h.is_empty() && !me.calls(h) && !me.args.iter().any(|(k, v)| k == h && matches!(v, Value::Fn(_))) && me.def(h).is_none() && me.later(h, &parts[2]).is_none()
                };
                if let Some((head, _)) = other.filter(|(h, _)| unknown(self, h)) {
                    return Err(self.err_hint(&parts[2], format!("{msg}: '{head}' is none of them"), Some(USAGE.into())));
                }
                // What goes wrong inside a belt (a profile std has no name for) is told std's profiles, before its own hint.
                let profiles = "a belt is (timing-belt PROFILE WIDTH), PROFILE a belt profile: gt2-2mm, gt2-3mm, htd-3m, htd-5m, htd-8m, or a catalog's";
                let member = self
                    .eval(&parts[2], &mut self.arg_env())
                    .map_err(|e| InkError { hint: Some(e.hint.iter().fold(profiles.to_string(), |m, h| format!("{m}. Else {h}"))), ..e })?;
                match member {
                    Value::Vec(m) if matches!(&m[..], [Value::Str(k), Value::Data(_), Value::Field(..)] if k == "timing-belt") => (Flex::Belt, m[1].clone(), m[2].clone()),
                    _ => return Err(self.err_hint(&parts[2], msg, Some(USAGE.into()))),
                }
            }
        };
        let chain = flex == Flex::Chain;
        let member = if chain { "chain" } else { "belt" };
        let usage = if chain { USAGE_CHAIN } else { USAGE_BELT };
        let bad = |me: &Self, at: &Sexp, msg: &str| me.err_hint(at, msg, Some(usage.into()));
        let fld = |f: NodeId| Value::Field(f, None);
        let num = |me: &mut Self, v: f64| Value::Field(me.g.constant(v), None);
        let p = self.std_field("drive-belt-pitch", vec![b.clone()], &parts[2])?;
        let Some(pitch) = self.g.as_const(p) else { return Err(bad(self, &parts[2], "a belt profile's pitch is a number")) };

        // The stations and options, in the order written.
        let (mut stations, mut attrs): (Vec<Station>, Vec<Sexp>) = (Vec::new(), Vec::new());
        let (mut teeth, mut length, mut fit, mut tension, mut advance, mut phase, mut slack) = (None, None, None, None, None, None, None);
        let mut connecting: Option<Sexp> = None;
        for s in &self.expand_for(&parts[3..])? {
            let Some((head, args)) = s.head_args() else { return Err(bad(self, s, "bad drive clause")) };
            let one = |me: &mut Self, slot: &mut Option<NodeId>, what: &str| -> R<()> {
                let [e] = args else { return Err(bad(me, s, &format!("usage: ({head} VALUE)"))) };
                if slot.is_some() {
                    return Err(me.err(s, format!("one ({head} ...) per drive")));
                }
                *slot = Some(me.drive_number(e, what)?);
                Ok(())
            };
            match head {
                "pulley" if !chain => stations.push(self.drive_station(Kind::Pulley, s, args, usage)?),
                "sprocket" if chain => stations.push(self.drive_station(Kind::Pulley, s, args, usage)?),
                "pulley" => return Err(bad(self, s, "a chain's toothed wheel is (sprocket PATH TEETH): a pulley is a belt's")),
                "sprocket" => return Err(bad(self, s, "a belt's toothed wheel is (pulley PATH TEETH): a sprocket is a chain's")),
                "idler" => stations.push(self.drive_station(Kind::Idler, s, args, usage)?),
                "clamp" => stations.push(self.drive_station(Kind::Clamp, s, args, usage)?),
                "teeth" if !chain => one(self, &mut teeth, "a belt's teeth")?,
                "links" if chain => one(self, &mut teeth, "a chain's links")?,
                "teeth" | "length" if chain => return Err(bad(self, s, "a chain is bought by its links: (links N)")),
                "links" => return Err(bad(self, s, "a belt loop is bought by its teeth: (teeth N)")),
                "length" => one(self, &mut length, "a belt's length")?,
                "slack" if chain => one(self, &mut slack, "a chain's slack")?,
                "connecting-link" if chain && connecting.is_none() && args.len() == 1 => connecting = Some(args[0].clone()),
                "fit" => one(self, &mut fit, "a drive's fit")?,
                "advance" => one(self, &mut advance, "a belt's advance")?,
                "phase" => one(self, &mut phase, "a belt's phase")?,
                "tension" if tension.is_none() && !args.is_empty() => {
                    let mut env = self.arg_env();
                    tension = Some(args.iter().map(|a| self.eval(a, &mut env)).collect::<R<Vec<Value>>>()?);
                }
                "attr" if args.len() == 2 => attrs.push(s.clone()),
                _ => return Err(bad(self, s, &format!("'{head}' is not a drive's station or option, or is given twice"))),
            }
        }
        let wheels: Vec<usize> = (0..stations.len()).filter(|&i| stations[i].kind != Kind::Clamp).collect();
        let clamps: Vec<usize> = (0..stations.len()).filter(|&i| stations[i].kind == Kind::Clamp).collect();
        let last = stations.len().saturating_sub(1);
        let open = stations.len() >= 2 && stations[0].kind == Kind::Clamp && stations[last].kind == Kind::Clamp;
        if wheels.is_empty() || (!open && wheels.len() < 2) {
            return Err(bad(
                self,
                c,
                if chain {
                    "a chain runs round wheels: a loop round two or more, an open chain from a clamp round one or more to a clamp"
                } else {
                    "a drive runs round wheels: a loop round two or more, an open belt from a clamp round one or more to a clamp"
                },
            ));
        }
        if open && clamps.len() != 2 {
            return Err(bad(self, c, &format!("an open {member} is held at its two ends only: (clamp ...) first and last")));
        }
        if !open && clamps.len() > 1 {
            return Err(bad(self, c, &format!("one clamp holds a loop (a carriage on a strand); two clamps are an open {member}'s ends, written first and last")));
        }
        if let Some((_, w)) = stations.iter().enumerate().find(|(i, s)| stations[..*i].iter().any(|e| e.path == s.path && !(open && e.kind == Kind::Clamp))) {
            return Err(self.err(&w.at, format!("'{}' is a station of this drive twice", w.path)));
        }
        match (open, teeth, length) {
            (true, None, Some(_)) | (false, Some(_), None) => {}
            (true, Some(_), None) if chain => {}
            _ if chain => return Err(bad(self, c, "a chain is bought by its links: give (links N)")),
            (true, ..) => return Err(bad(self, c, "an open belt is cut to length: give (length MM), clamp to clamp along its pitch line, and no (teeth N)")),
            (false, ..) => return Err(bad(self, c, "a loop is bought by its teeth: give (teeth N), and no (length MM)")),
        }
        if chain {
            // A chain is whole links, inner and pin links in turn: a loop of an odd number needs an offset link, which is not
            // drawn. An open one, from a pin to a pin, is any number.
            let n = self.g.as_const(teeth.unwrap());
            if !n.is_some_and(|n| n >= if open { 2.0 } else { 4.0 } && n.fract() == 0.0) {
                return Err(self.err_hint(c, "a chain's (links N) is a whole number fixed when the model loads", Some(usage.into())));
            }
            if !open && n.unwrap() % 2.0 != 0.0 {
                let hint = "move a sprocket to (roller-chain-center-distance ...), or add an idler sprocket, so an even count closes it";
                return Err(self.err_hint(
                    c,
                    format!("a chain of {} links needs an offset link, which a drive does not draw: its inner and pin links alternate, an even number round", n.unwrap()),
                    Some(hint.into()),
                ));
            }
            for &i in &wheels {
                let s = &stations[i];
                let n = self.g.as_const(s.size).unwrap();
                if s.kind == Kind::Pulley && (n.fract() != 0.0 || n < FEWEST_TEETH) {
                    return Err(self.err_hint(
                        &s.at,
                        format!("'{}' is a sprocket of {n} teeth: a sprocket has a whole number of teeth, {FEWEST_TEETH} or more", s.path),
                        Some(usage.into()),
                    ));
                }
            }
        } else if let Some(n) = teeth.and_then(|t| self.g.as_const(t)) {
            // A count worked out ((* 0.1 920)) is whole to rounding, and is then that whole number: std cuts the loop's end
            // at what its teeth are past a whole one, which a float's last bit would make a tooth.
            let whole = n.round();
            if !n.is_finite() || whole < 1.0 || (n - whole).abs() > 1e-9 {
                return Err(bad(self, c, &format!("a loop is bought by its teeth, a whole number: (teeth {n}) is none")));
            }
            teeth = Some(self.g.constant(whole));
        } else if let Some(t) = teeth {
            // A param can change after loading. Check the actual count beside closure,
            // independently of the fit allowance. A loop cannot gain teeth in motion.
            if self.g.value_depends_on(t, |v| v == Var::T) {
                return Err(bad(self, c, "a loop's tooth count cannot vary with t"));
            }
            let one = self.g.constant(1.0);
            let positive = self.g.sub(t, one);
            let whole = self.g.un(UnOp::Floor, t);
            let integral = self.g.bin_real(BinOp::Sub, whole, t);
            let value = self.g.min(positive, integral);
            self.drive_claim(c, format!("drive:{asm}/{name}/teeth"), "a belt has a positive whole number of teeth".into(), value, vec![("teeth".into(), t)])?;
        }
        if advance.is_some() && !clamps.is_empty() {
            return Err(bad(self, c, &format!("a clamp holds the {member}'s material, so it has no (advance ...): it follows the clamp")));
        }
        if chain && !clamps.is_empty() {
            // The clamp holds a pin, or a link's middle: that says where the pins are.
            if phase.is_some() {
                return Err(bad(self, c, "a clamp holds a chain by a pin, or by a link's middle, (clamp PATH POINT link), so it has no (phase ...)"));
            }
            if open && let Some(&j) = clamps.iter().find(|&&j| stations[j].link) {
                return Err(bad(self, &stations[j].at.clone(), "an open chain ends at its pins: (clamp PATH POINT), with no 'link'"));
            }
            if open && (slack.is_some() || connecting.is_some()) {
                return Err(bad(self, c, "an open chain is its links from clamp to clamp: (slack ...) and (connecting-link ...) are a loop's"));
            }
        }

        let read = stations.iter().map(|s| (format!("where '{}' is", s.path), s.xf.entries().into_iter().chain(s.o).chain(s.groove.iter().flat_map(Xf::entries)).collect()));
        let read: Vec<_> = read.chain([("its advance or phase".to_string(), advance.into_iter().chain(phase).collect())]).collect();
        self.drive_unsettled(c, &name, read)?;

        // The plane: square to the first wheel's axis, through its origin. Every wheel turns square to it.
        // A wheel on a motor's shaft turns about its own axis, which then reads the motor's angle and is no
        // constant: its axis is read where the model loads (params as given, t = 0).
        let axis = |me: &Self, s: &Station| -> [f64; 3] { std::array::from_fn(|i| me.load_eval(s.xf.r[i][2])) };
        let n0 = axis(self, &stations[wheels[0]]);
        let n0 = if n0.iter().copied().fold(0.0, |m: f64, v| if v.abs() > m.abs() + 1e-12 { v } else { m }) < 0.0 { n0.map(|v| -v) } else { n0 };
        // Exactly an axis of the assembly where it is one to rounding.
        let n0 = match (0..3).find(|&k| n0[k].abs() > 1.0 - 1e-12) {
            Some(k) => std::array::from_fn(|i| if i == k { n0[k].signum() } else { 0.0 }),
            None => n0,
        };
        let mut z_signs = vec![1.0; stations.len()];
        for &i in &wheels {
            let z = axis(self, &stations[i]);
            let along = dot(z, n0);
            const MIN_ALIGNMENT: f64 = 1.0 - 1e-9;
            if !along.is_finite() || along.abs() < MIN_ALIGNMENT {
                let s = &stations[i];
                let hint = "a drive is planar: every wheel turns about an axis (its frame's z) square to the drive plane";
                let msg = format!(
                    "'{}' turns about ({:.4} {:.4} {:.4}), not square to the drive plane, whose normal '{}' gives as ({:.4} {:.4} {:.4})",
                    s.path, z[0], z[1], z[2], stations[wheels[0]].path, n0[0], n0[1], n0[2]
                );
                return Err(self.err_hint(&s.at, msg, Some(hint.into())));
            }
            z_signs[i] = along.signum();
            // The route uses this fixed plane and axis sense throughout motion.
            let station = &stations[i];
            let axis = std::array::from_fn(|j| self.still(station.xf.r[j][2]));
            let alignment = self.along(axis, n0.map(|v| v * z_signs[i]));
            if self.g.as_const(alignment).is_none() {
                let min = self.g.constant(MIN_ALIGNMENT);
                let margin = self.g.sub(alignment, min);
                self.drive_claim(
                    c,
                    format!("drive:{asm}/{name}/axis-{}", station.path),
                    "the wheel stays square to the drive plane throughout motion".into(),
                    margin,
                    vec![("cos(tilt)".into(), alignment)],
                )?;
            }
        }
        // Which way round. Every wheel on the member's front is wrapped one way and every wheel on its back the other
        // (`face`), so one sign says it all: `sense`, the way round a wheel on its front, about the plane's normal.
        // The wheels say it (cw, ccw), or it is known where only one way runs without the member crossing itself: a
        // CoreXY's toothed wheels stand outside its loop, and its teeth face out. Where both do, its front faces into
        // its stations' own order. A loop's normal is then turned so that sense is 1.
        let at_load: Vec<[f64; 3]> = stations.iter().map(|s| s.o.map(|f| self.load_eval(f))).collect();
        let mut plane = Plane::square_to(n0);
        let q: Vec<[f64; 2]> = at_load.iter().map(|o| [dot(*o, plane.x), dot(*o, plane.y)]).collect();
        let area = (0..q.len()).map(|i| (q[i], q[(i + 1) % q.len()])).map(|(a, b)| a[0] * b[1] - a[1] * b[0]).sum::<f64>() * 0.5;
        let mut turns: Vec<Turn> = Vec::new();
        for (i, s) in stations.iter().enumerate() {
            if s.kind == Kind::Clamp {
                if open {
                    turns.push(Turn { station: i, c: q[i], r: 0.0, rho: 0.0, way: 1.0 });
                }
                continue;
            }
            let size = self.g.as_const(s.size).unwrap();
            let r = match (chain, s.kind == Kind::Pulley) {
                (true, true) => 0.5 * pitch / (std::f64::consts::PI / size).sin(),
                (true, false) => size + 0.5 * self.record_number(&b, "plate-height").unwrap(),
                (false, true) => pitch * size / std::f64::consts::TAU,
                (false, false) => {
                    let r = self.std_field("belt-back-pitch-r", vec![b.clone(), fld(s.size)], &s.at)?;
                    self.load_eval(r)
                }
            };
            let rho = if s.kind == Kind::Pulley { pitch * size / std::f64::consts::TAU } else { r };
            turns.push(Turn { station: i, c: q[i], r, rho, way: s.face() });
        }
        // Two wheels that share no tangent share none the other way round either.
        for k in 0..if open { turns.len() - 1 } else { turns.len() } {
            let (a, b) = (&turns[k], &turns[(k + 1) % turns.len()]);
            if run_between(a, b).is_none() {
                let (from, to) = (&stations[a.station], &stations[b.station]);
                let apart = (b.c[0] - a.c[0]).hypot(b.c[1] - a.c[1]);
                let msg = format!(
                    "the {member} has no straight run from '{}' to '{}': one is on the other, {apart:.3} mm apart where the {member}'s line is {:.3} and {:.3} mm from their centres",
                    from.path, to.path, a.r, b.r
                );
                return Err(self.err_hint(&to.at, msg, Some("move them apart, or change the order the stations are written in".into())));
            }
        }
        let round = |sense: f64| runs_round(&turns.iter().map(|w| Turn { way: sense * w.way, ..*w }).collect::<Vec<_>>(), !open);
        let told: Vec<(usize, f64)> = wheels.iter().filter_map(|&i| Some((i, stations[i].said? * z_signs[i] * stations[i].face()))).collect();
        let by_order = if area < -1e-9 { -1.0 } else { 1.0 };
        let (mut sense, other) = match told[..] {
            [(i, sense), ref rest @ ..] => {
                let at = &stations[i];
                if let Some(&(j, _)) = rest.iter().find(|r| r.1 != sense) {
                    let msg = format!("the {member} cannot run both ways said round '{}' and '{}'", at.path, stations[j].path);
                    let hint = "a member in one plane runs one way round every wheel on its front (a belt's teeth) and the other way round every wheel on its back, about \
                                parallel z's: say it at one wheel, the rest follow";
                    return Err(self.err_hint(&stations[j].at, msg, Some(hint.into())));
                }
                if round(sense).is_none() {
                    let (is, not) = if at.said == Some(1.0) { ("ccw", "cw") } else { ("cw", "ccw") };
                    return Err(self.err_hint(
                        &at.at,
                        format!("run {is} round '{}', the {member} crosses itself", at.path),
                        Some(format!("say {not}, or leave it to be worked out")),
                    ));
                }
                (sense, None)
            }
            [] => match (round(by_order), round(-by_order)) {
                (Some(_), other) => (by_order, other),
                (None, Some(_)) => (-by_order, None),
                (None, None) => {
                    let hint = "a wheel out of its order, or a wheel on the wrong face: a toothed wheel is on the front, an (idler ...) on the back";
                    return Err(self.err_hint(c, format!("the {member} crosses itself whichever way it runs round these wheels, in the order written"), Some(hint.into())));
                }
            },
        };
        if !open && sense < 0.0 {
            plane = Plane::square_to(n0.map(|v| -v));
            z_signs.iter_mut().for_each(|s| *s = -*s);
            sense = 1.0;
        }
        // The plane is where a clamp holds the belt; with no clamp, through the first pulley's origin (a wheel
        // may sit a little off it, the belt between its flanges).
        let on_plane = clamps.first().or(wheels.iter().find(|&&i| stations[i].kind == Kind::Pulley)).copied().unwrap_or(wheels[0]);
        let d = self.along(stations[on_plane].o, plane.n);
        for s in &mut stations {
            s.c = [self.along(s.o, plane.x), self.along(s.o, plane.y)];
        }
        let fit = fit.unwrap_or_else(|| self.g.constant(DRIVE_FIT_MM));
        if let Some(t) = self.goes_wrong(&stations, &turns, sense, !open) {
            let text = format!(
                "the {member} runs the way it does as the model loads all through the motion: at {t:.4} s it cannot, for it would cross itself, a wheel having lifted off \
                 it or gone through it. What the drive says of it from then on is of no {member}"
            );
            let no = self.g.constant(-1.0);
            self.drive_claim(c, format!("drive:{asm}/{name}/way"), text, no, vec![])?;
        }

        // std's arguments.
        let pt = |s: &Station| Value::list(vec![Value::Field(s.c[0], None), Value::Field(s.c[1], None)]);
        // A chain's rows say more: the stations a radian round each wheel (a sprocket's teeth times the pitch
        // over 2 pi, its pins on the larger pitch circle) and whether it has teeth. `mean` is the same loop on the
        // circles its material passes at its own speed, where a run's pull is its torque over the radius.
        let (mut circles, mut mean) = (Vec::new(), Vec::new());
        for &i in &wheels {
            let s = &stations[i];
            let (toothed, size) = (s.kind == Kind::Pulley, s.size);
            let r = match (chain, toothed, open) {
                (true, true, _) => self.std_field("roller-chain-r", vec![fld(p), fld(size)], &s.at)?,
                (true, false, _) => {
                    let edge = self.g.constant(0.5 * self.record_number(&b, "plate-height").unwrap());
                    self.g.add(size, edge)
                }
                (false, true, _) => self.std_field("sync-pitch-r", vec![fld(p), fld(size)], &s.at)?,
                (false, false, true) => size,
                (false, false, false) => self.std_field("belt-back-pitch-r", vec![b.clone(), fld(size)], &s.at)?,
            };
            let rho = if chain && toothed { self.std_field("sync-pitch-r", vec![fld(p), fld(size)], &s.at)? } else { r };
            let s = &stations[i];
            let dir = sense * s.face();
            let mut row = vec![Value::Field(s.c[0], None), Value::Field(s.c[1], None), Value::Field(r, None), num(self, dir)];
            mean.push(Value::list(vec![Value::Field(s.c[0], None), Value::Field(s.c[1], None), Value::Field(rho, None), num(self, dir), num(self, 1.0)]));
            if open {
                // (A chain's radius is its pins' on either face.)
                row.push(num(self, if toothed || chain { 1.0 } else { 0.0 }));
            }
            if chain {
                row.extend([Value::Field(rho, None), num(self, if toothed { 1.0 } else { 0.0 })]);
            }
            circles.push(Value::list(row));
        }
        let circles = Value::list(circles);
        let (start, end) = (pt(&stations[0]), pt(&stations[last]));
        let n = wheels.len();
        // A loop's clamp: on the run from the wheel before it to the one after.
        let held = (!open).then(|| clamps.first().copied()).flatten().map(|j| (j, (wheels.iter().rposition(|&w| w < j).unwrap_or(n - 1))));
        let run = match held {
            Some((j, k)) => {
                let k_at = num(self, k as f64);
                let Value::Vec(r) = self.std_call("belt-loop-run-at", vec![circles.clone(), k_at, pt(&stations[j])], c)? else { unreachable!("belt-loop-run-at gives a vec") };
                Some(r.iter().map(|v| self.as_field(v.clone(), c)).collect::<R<Vec<NodeId>>>()?)
            }
            None => None,
        };
        // A held loop is also the open belt from its clamp round to its clamp again: its runs, its wheels'
        // turns and what it carries are that route's, which starts at the material the clamp holds.
        let route = match held {
            Some((j, k)) => {
                let mut rows = Vec::new();
                for step in 1..=n {
                    let w = (k + step) % n;
                    if chain {
                        rows.push(mean[w].clone());
                        continue;
                    }
                    let s = &stations[wheels[w]];
                    let (toothed, size) = (s.kind == Kind::Pulley, s.size);
                    let r = if toothed { self.std_field("sync-pitch-r", vec![fld(p), fld(size)], &s.at)? } else { size };
                    let s = &stations[wheels[(k + step) % n]];
                    let row = vec![fld(s.c[0]), fld(s.c[1]), fld(r), num(self, if toothed { 1.0 } else { -1.0 }), num(self, if toothed { 1.0 } else { 0.0 })];
                    rows.push(Value::list(row));
                }
                Some((pt(&stations[j]), Value::list(rows), k))
            }
            None => None,
        };
        let routed = open || route.is_some();
        let (start, route_circles, end) = match &route {
            Some((grip, rows, _)) => (grip.clone(), rows.clone(), grip.clone()),
            None => (start, circles.clone(), end),
        };
        // The same route on the line a chain's material passes at its own speed.
        let mean_route = if held.is_some() { route_circles.clone() } else { Value::list(mean.clone()) };
        let mut angle_signs = vec![1.0; stations.len()];
        for &i in &wheels {
            angle_signs[i] = plane.turn_sign(self, &stations[i].xf, 2);
        }
        let turn_of = |me: &mut Self, w: usize, shift: NodeId, datum: f64| -> R<NodeId> {
            let (i, s) = (num(me, w as f64), fld(shift));
            let at = match (chain, open) {
                (true, false) => me.std_field("roller-chain-phase", vec![b.clone(), circles.clone(), fld(teeth.unwrap()), i, s], c)?,
                (_, true) => me.std_field("belt-route-phase", vec![b.clone(), start.clone(), route_circles.clone(), end.clone(), i, s], c)?,
                (false, false) => me.std_field("belt-loop-phase", vec![b.clone(), circles.clone(), fld(teeth.unwrap()), i, s], c)?,
            };
            if datum == 0.0 {
                return Ok(at);
            }
            // The rim's datum must point at the requested phase.
            let local = me.g.constant(angle_signs[wheels[w]] * datum);
            Ok(me.g.sub(at, local))
        };
        // Where the wheel's own +x points in the plane, and whether the design turns it.
        let heading = |me: &mut Self, s: &Station| -> ([NodeId; 2], bool) {
            let x = [s.xf.r[0][0], s.xf.r[1][0], s.xf.r[2][0]];
            let e = [me.along(x, plane.x), me.along(x, plane.y)];
            (e, me.drive_moves(&x))
        };

        // Each pulley's rim, read where the belt runs: where its lands are from its +x (on it for std's pulleys,
        // half a pitch on for some makers' drawings). A rim without one land a pitch is no pulley of these teeth.
        // A sprocket's is read on its pitch circle, where its teeth stand between the seats its pins sit in: a
        // gap a pitch, each wide enough for the chain's roller, a gap on its +x for std's sprockets.
        let (reach, pld) = match chain {
            true => (0.5 * self.record_number(&b, "plate-height").unwrap(), 0.0),
            false => {
                let reach = self.std_field("drive-belt-thickness", vec![b.clone()], c)?;
                let pld = self.std_field("drive-belt-pld", vec![b.clone()], c)?;
                (self.load_eval(reach), self.load_eval(pld))
            }
        };
        let roller = self.record_number(&b, "roller-diameter").unwrap_or(0.0);
        let half_width = match &width {
            Value::Field(f, _) => 0.5 * self.g.as_const(*f).unwrap_or(0.0),
            _ => 0.0,
        };
        let mut datum = vec![0.0; stations.len()];
        for &i in &wheels {
            let s = &stations[i];
            if s.kind != Kind::Pulley {
                continue;
            }
            let teeth_n = self.g.as_const(s.size).unwrap();
            let shape = self.wheel_shape(&s.path, s.groove.as_ref()).map_err(|m| self.err(&s.at, m))?;
            let s = &stations[i];
            // Half a belt tooth inside the tip circle, on the belt's plane; a sprocket on its pitch circle.
            let r = match chain {
                true => 0.5 * pitch / (std::f64::consts::PI / teeth_n).sin(),
                false => pitch * teeth_n / std::f64::consts::TAU - pld - 0.25 * reach,
            };
            let z = (self.load_eval(d) - dot(at_load[i], plane.n)) * z_signs[i];
            let step = std::f64::consts::TAU / teeth_n;
            let (tape, ctx) = (Tape::new(&self.g, shape), self.load_ctx_for(&[shape]));
            // One tooth's pitch round the rim: where its land (metal) starts and ends. Read from +x on the belt's
            // centre plane, then at other teeth and off the centre, until two agree: a set screw's hole may cross
            // the rim there, and a land it has cut into reads off its middle.
            const SAMPLES: usize = 64;
            let mut found = String::new();
            let (mut land, mut read) = (None, Vec::new());
            'rim: for off in [0.0, 0.5, -0.5] {
                for tooth in (0..8).map(|k| (k as f64 * teeth_n / 8.0).floor()) {
                    let metal = |a: f64| {
                        let a = a + tooth * step;
                        eval_point(&tape, &ctx, [r * a.cos(), r * a.sin(), z + off * half_width]) < 0.0
                    };
                    let at = |k: usize| k as f64 * step / SAMPLES as f64;
                    let solid: Vec<bool> = (0..SAMPLES).map(|k| metal(at(k))).collect();
                    let edges: Vec<usize> = (0..SAMPLES).filter(|&k| solid[k] != solid[(k + 1) % SAMPLES]).collect();
                    let [e0, e1] = edges[..] else {
                        if found.is_empty() {
                            found = match solid.iter().filter(|m| **m).count() {
                                0 => "nothing there".to_string(),
                                SAMPLES => "solid all round, with no grooves".to_string(),
                                _ => format!("{} lands in one tooth's pitch", edges.len() / 2),
                            };
                        }
                        continue;
                    };
                    let edge = |k: usize| {
                        let (mut lo, mut hi, was) = (at(k), at(k) + step / SAMPLES as f64, solid[k]);
                        for _ in 0..48 {
                            let mid = 0.5 * (lo + hi);
                            if metal(mid) == was { lo = mid } else { hi = mid }
                        }
                        0.5 * (lo + hi)
                    };
                    // The land runs from where metal starts to where it ends, across +x where it is solid there.
                    let (rise, fall) = if solid[(e0 + 1) % SAMPLES] { (edge(e0), edge(e1)) } else { (edge(e1) - step, edge(e0)) };
                    // The gap's chord on the pitch circle: what a roller seated there has to fit.
                    let wide = 2.0 * r * (0.5 * (step - (fall - rise))).sin();
                    // A sprocket's datum is its gap, half a tooth round from the land.
                    let datum = 0.5 * (rise + fall) + if chain { 0.5 * step } else { 0.0 };
                    let whole = 360.0 / teeth_n;
                    let datum = datum.to_degrees().rem_euclid(whole);
                    let agree = |&(other, _): &(f64, f64)| {
                        let off = (datum - other).abs();
                        off.min(whole - off) < 1e-6 * whole
                    };
                    if read.iter().any(agree) {
                        land = Some((datum, wide));
                        break 'rim;
                    }
                    read.push((datum, wide));
                }
            }
            let Some((land, seat)) = land.or(read.first().copied()) else {
                // No rim where the member runs because the wheel is not there: off its plane, said as that.
                if z.abs() > half_width && half_width > 0.0 {
                    let (member, width, wheel, datum) = match chain {
                        true => ("chain", "chain's inner width", "sprocket", "a catalog sprocket's tooth plane is its z = 0"),
                        false => ("belt", "belt's width", "pulley", "a catalog pulley's origin is on its belt's centre plane"),
                    };
                    let msg = format!(
                        "'{}' is {:.3} mm off the {member}'s plane, over half the {width} ({half_width} mm): the plane runs through '{}', square to its axis",
                        s.path,
                        z.abs(),
                        stations[on_plane].path
                    );
                    return Err(self.err_hint(&s.at, msg, Some(format!("move the {wheel} along its axis onto the {member}'s plane ({datum})"))));
                }
                let (hint, what) = match chain {
                    true => (
                        "give the sprocket its teeth (std's roller-sprocket-2d, a catalog sprocket of the chain's standard), TEETH as it has, its tooth plane on the chain's; a smooth roller on the chain's back is (idler PATH RADIUS)",
                        format!(
                            "'{}' is no {teeth_n}-tooth sprocket of pitch {pitch} mm where the chain runs: on its pitch circle, {r:.3} mm from its axis, its rim is {found}",
                            s.path
                        ),
                    ),
                    false => (
                        "give the pulley its teeth (std's timing pulleys, a catalog pulley of the belt's pitch), TEETH as it has, its origin on the belt's centre plane; a smooth wheel on the belt's back is (idler PATH RADIUS)",
                        format!("'{}' is no {teeth_n}-tooth pulley of pitch {pitch} mm where the belt runs: {r:.3} mm from its axis its rim is {found}", s.path),
                    ),
                };
                return Err(self.err_hint(&s.at, what, Some(hint.into())));
            };
            if chain && seat < roller {
                let hint = "the sprocket is another chain's: one of the chain's standard seats its roller (ASME B29.1: 1.005 d + 0.076 mm across)";
                return Err(self.err_hint(
                    &s.at,
                    format!("'{}' does not seat this chain: its gaps are {seat:.3} mm across on the pitch circle, the chain's rollers {roller} mm", s.path),
                    Some(hint.into()),
                ));
            }
            if chain {
                // One land establishes the phase. Check the entire pitch polygon on the chain plane:
                // each roller needs a clear seat to its full width and depth, and metal between seats.
                let half_gap = (0.5 * roller / r).asin();
                for k in 0..teeth_n as usize {
                    let a = land.to_radians() + k as f64 * step;
                    let field = |radius: f64, angle: f64| eval_point(&tape, &ctx, [radius * angle.cos(), radius * angle.sin(), z]);
                    let clear = [-half_gap, 0.0, half_gap].iter().all(|da| field(r, a + da) >= 0.0) && field(r - 0.5 * roller, a) >= 0.0;
                    if !clear || !(field(r, a + 0.5 * step) < 0.0) {
                        let problem = if clear { "the following tooth is missing" } else { "the roller does not fit" };
                        return Err(self.err(&s.at, format!("'{}' is no {teeth_n}-tooth sprocket of pitch {pitch} mm: at seat {} on the chain plane, {problem}", s.path, k + 1)));
                    }
                }
            }
            let whole = 360.0 / teeth_n;
            datum[i] = if land < 1e-7 * whole || whole - land < 1e-7 * whole { 0.0 } else { land };
        }

        // The belt's material: held by a clamp, else circulating by (advance ...); its teeth registered by
        // (phase ...), else to the first pulley the design turns itself.
        // A held loop circulates as its clamp moves along it, counted (in whole teeth) from where the joint
        // turning its first driven pulley is at zero: a wheel the drive turns is then at the same tooth
        // whatever pose the model loads in. With no such joint, from where the model loads.
        let base = match &run {
            Some(r) => {
                let at = match held {
                    // The chain that is at the clamp, a pin there or half a link on from one.
                    Some((j, k)) if chain => {
                        let k = num(self, k as f64);
                        let u = self.std_field("roller-chain-run-material", vec![b.clone(), circles.clone(), fld(teeth.unwrap()), k, fld(r[0])], c)?;
                        let half = self.g.constant(if stations[j].link { 0.5 * pitch } else { 0.0 });
                        self.g.sub(u, half)
                    }
                    _ => self.g.add(r[3], r[0]),
                };
                let driver = wheels.iter().filter(|&&i| stations[i].kind == Kind::Pulley).find_map(|&i| {
                    let (joint, parents) = self.rides_a_turn(&stations[i].path)?;
                    Some((i, joint.drive, joint.axis, joint.anchor, parents))
                });
                let since = driver.map_or(0.0, |(i, turn, axis, anchor, parents)| {
                    let frame = parents.iter().fold(anchor, |xf, parent| self.compose(&xf, parent));
                    let sign = plane.turn_sign(self, &frame, axis);
                    sign * stations[i].face() * self.load_eval(turn).to_radians() * pitch * self.g.as_const(stations[i].size).unwrap() / std::f64::consts::TAU
                });
                // (A chain's inner and pin links come round every other pitch.)
                let turn = if chain { 2.0 * pitch } else { pitch };
                let whole = ((self.load_eval(at) - since) / turn).round() * turn;
                let whole = self.g.constant(whole);
                Some(self.g.sub(at, whole))
            }
            None => advance,
        };
        let shifted = |me: &mut Self, phase: Option<NodeId>| match (base, phase) {
            (Some(b), Some(p)) => me.g.add(b, p),
            (Some(x), None) | (None, Some(x)) => x,
            (None, None) => me.g.constant(0.0),
        };
        // A wheel the design leaves free: its own instance here, with no joint, on nothing that turns, and still.
        let free_of = |me: &mut Self, s: &Station| -> Option<usize> {
            let asm_now = &me.building.as_ref().unwrap().asm;
            let own = asm_now.instances.iter().position(|x| x.name == s.path).filter(|&k| asm_now.instances[k].joint.is_none())?;
            (me.rides_a_turn(&s.path).is_none() && !heading(me, s).1).then_some(own)
        };
        // (An open chain's pins are where its clamps hold them.)
        if phase.is_none() && !(chain && open) {
            // The first pulley the design holds, turning or still (one with a joint of its own at a fixed angle).
            let driven = wheels.iter().enumerate().find(|&(_, &i)| stations[i].kind == Kind::Pulley && free_of(self, &stations[i]).is_none());
            if let Some((w, &i)) = driven {
                let s0 = shifted(self, None);
                let want = turn_of(self, w, s0, datum[i])?;
                let (e, _) = heading(self, &stations[i]);
                let teeth_n = self.g.as_const(stations[i].size).unwrap();
                let (have, want) = (self.load_eval(e[1]).atan2(self.load_eval(e[0])).to_degrees(), self.load_eval(want));
                let step = 360.0 / teeth_n;
                let off = (have - want) - ((have - want) / step).round() * step;
                // A turn of the wheel passes its pitch radius of belt, the way the belt runs round it.
                let direction = sense * stations[i].face();
                let mm = off.to_radians() * pitch * teeth_n / std::f64::consts::TAU * direction;
                let mm = mm - (mm / pitch).round() * pitch;
                if mm.abs() > 1e-9 {
                    phase = Some(self.g.constant(mm));
                }
            }
        }
        let shift = shifted(self, phase);
        // What a held loop carries is its route from the clamp, whose material the clamp holds still.
        let carried_shift = match (&run, phase) {
            (Some(_), Some(p)) => p,
            (Some(_), None) => self.g.constant(0.0),
            (None, _) => shift,
        };
        // The body: its shape and what a viewer bends along its path, the same belt.
        let (shape, mut carried, pieces, path_length) = if open && chain {
            let ends = [b.clone(), start.clone(), route_circles.clone(), end.clone()];
            let mean_path = self.std_call("belt-route-path", vec![b.clone(), start.clone(), mean_route.clone(), end.clone()], c)?;
            (
                self.std_call("roller-chain-route", [&ends[..], &[fld(teeth.unwrap())]].concat(), c)?,
                self.std_call("roller-chain-carried", vec![b.clone(), mean_path, fld(shift)], c)?,
                self.std_call("roller-chain-route-rigid-pieces", ends.to_vec(), c)?,
                self.std_field("belt-route-length", ends.to_vec(), c)?,
            )
        } else if open {
            let args = |_: &mut Self| vec![b.clone(), start.clone(), route_circles.clone(), end.clone(), width.clone(), fld(shift)];
            let (a, a2, a3) = (args(self), args(self), args(self));
            (
                self.std_call("belt-route", a, c)?,
                self.std_call("belt-route-carried", a2, c)?,
                self.std_call("belt-route-rigid-pieces", a3, c)?,
                self.std_field("belt-route-length", vec![b.clone(), start.clone(), route_circles.clone(), end.clone()], c)?,
            )
        } else if chain {
            // Its links, each rigid and whole. What it carries is along its mean line, where its runs' couplings are.
            let path = self.std_call("belt-loop-path", vec![circles.clone()], c)?;
            // (A held loop carries its chain from the clamp round to the clamp, still there.)
            let mean_path = match routed {
                true => self.std_call("belt-route-path", vec![b.clone(), start.clone(), mean_route.clone(), end.clone()], c)?,
                false => self.std_call("belt-loop-path", vec![Value::list(mean.iter().map(first_four).collect())], c)?,
            };
            (
                self.std_call("roller-chain-around", vec![b.clone(), circles.clone(), fld(teeth.unwrap()), fld(shift)], c)?,
                self.std_call("roller-chain-carried", vec![b.clone(), mean_path, fld(carried_shift)], c)?,
                self.std_call("roller-chain-around-rigid-pieces", vec![b.clone(), circles.clone(), fld(teeth.unwrap()), fld(shift)], c)?,
                self.std_field("path-length", vec![path], c)?,
            )
        } else {
            let path = self.std_call("belt-loop-path", vec![circles.clone()], c)?;
            let one = num(self, 1.0);
            (
                // A held loop is drawn along its path as it circulates, a tooth a pitch: its clamp's jaw then
                // reads the same travel the belt does. A free loop's teeth are read a pitch round (std).
                match run.is_some() {
                    true => self.std_call("belt-along", vec![b.clone(), path.clone(), width.clone(), one.clone(), fld(shift)], c)?,
                    false => self.std_call("sync-belt-around", vec![b.clone(), circles.clone(), fld(teeth.unwrap()), width.clone(), fld(shift)], c)?,
                },
                match routed {
                    true => self.std_call("belt-route-carried", vec![b.clone(), start.clone(), route_circles.clone(), end.clone(), width.clone(), fld(carried_shift)], c)?,
                    false => self.std_call("belt-carried", vec![b.clone(), path.clone(), width.clone(), one.clone(), fld(carried_shift)], c)?,
                },
                match run.is_some() {
                    true => self.std_call("belt-along-rigid-pieces", vec![b.clone(), path.clone(), width.clone(), one, fld(shift)], c)?,
                    false => self.std_call("sync-belt-around-rigid-pieces", vec![b.clone(), circles.clone(), fld(teeth.unwrap()), width.clone(), fld(shift)], c)?,
                },
                self.std_field("path-length", vec![path], c)?,
            )
        };
        // What it is bought as, N teeth or links of its pitch or a length.
        let nominal = match (teeth, length) {
            (Some(t), _) => self.g.mul(p, t),
            (None, l) => l.unwrap(),
        };
        // Held, it is that much material whatever its path: a carriage a hair out of line with its run changes the path's
        // length as it goes, and no belt enters or leaves.
        if let (true, Value::Vec(v)) = (routed, &mut carried) {
            std::sync::Arc::make_mut(v)[2] = fld(nominal);
        }
        let body = format!("{asm}/{name}");
        if !chain && let Some(rec) = &mut self.construction {
            // Keep the very arguments that built the shape. The shift includes the
            // pulley's tooth datum, even for a wheel inside another assembly.
            let args = if open {
                vec![Value::Str("route".into()), start.clone(), route_circles.clone(), end.clone()]
            } else if run.is_some() {
                vec![Value::Str("held".into()), circles.clone()]
            } else {
                vec![Value::Str("loop".into()), circles.clone(), fld(teeth.unwrap())]
            };
            rec.belts.insert(body.clone(), Value::list(vec![Value::list(args), width.clone(), fld(shift), b.clone()]));
        }
        let sym = |k: &str| Sexp::new(SK::Sym(k.to_string()), c.line, c.col);
        let list = |items: Vec<Sexp>| Sexp::new(SK::List(items.into()), c.line, c.col);
        let mut clauses = vec![list(vec![sym("shape"), sym("drive.shape")]), list(vec![sym("attr"), sym("carried"), sym("drive.carried")])];
        if chain {
            // What the chain is bought as, unless the design says: its standard's mass a metre, and a length of
            // stock broken a link short of the loop, which a connecting link closes.
            let says = |k: &[&str]| attrs.iter().any(|a| a.list().is_some_and(|l| l.get(1).and_then(Sexp::sym).is_some_and(|key| k.contains(&key))));
            let links = self.g.as_const(teeth.unwrap()).unwrap();
            // (An open chain is all its links; a loop is bought a link short.)
            let stock = if open { links } else { links - 1.0 };
            let mut ours = Vec::new();
            if let (false, Some(per_m)) = (says(&["mass", "density", "material"]), self.record_number(&b, "mass-kg-per-m")) {
                // A connecting link placed as a part weighs for itself.
                let drawn = if connecting.is_some() { links - 1.0 } else { links };
                ours.push(format!("(attr mass {}g)", per_m * pitch * drawn));
            }
            // Steel, as the catalog's chains are drawn.
            if !says(&["color", "metallic", "roughness"]) {
                ours.push("(attr color (vec .40 .43 .47)) (attr metallic .85) (attr roughness .3)".to_string());
            }
            if !says(&["links"]) {
                ours.push(format!("(attr links {stock})"));
            }
            if !says(&["process", "fabrication"]) {
                ours.push("(attr process \"buy\")".to_string());
            }
            if !says(&["description"]) {
                let standard = match &b {
                    Value::Data(r) => r.get("name").and_then(|v| v.value().as_str().map(str::to_string)),
                    _ => None,
                };
                let standard = standard.unwrap_or_else(|| format!("{pitch} mm pitch"));
                let and = if open { "" } else { " and a connecting link" };
                let description = format!("{standard} roller chain, {stock} links{and} ({links} pitches, {:.1} mm)", pitch * links);
                clauses.push(list(vec![sym("attr"), sym("description"), Sexp::new(SK::Str(description), c.line, c.col)]));
            }
            // Written of what the drive has come to.
            let reads = self.load_reads.so_far();
            let ours = crate::sexp::parse(&ours.join("\n")).expect("the chain's attributes parse");
            clauses.extend(ours.into_iter().map(|c| Sexp { reads: reads.clone(), ..c }));
        }
        clauses.extend(attrs);
        let mut built = self.made_body(&body, vec![("drive.shape".into(), shape), ("drive.carried".into(), carried)], &clauses, c)?;

        // Its instance, on the plane.
        let zero = self.g.constant(0.0);
        let place = {
            let cst = |me: &mut Self, v: f64| me.g.constant(v);
            let r: [[NodeId; 3]; 3] = std::array::from_fn(|i| [cst(self, plane.x[i]), cst(self, plane.y[i]), cst(self, plane.n[i])]);
            let t = std::array::from_fn(|i| self.along([zero, zero, d], [plane.x[i], plane.y[i], plane.n[i]])).map(|f| self.drive_marked(f));
            Xf { r, t }
        };

        // The runs, from each station to the next, in the order written.
        let span = |me: &mut Self, k: usize| -> R<[[NodeId; 2]; 2]> {
            let (k_at, flat) = (num(me, k as f64), num(me, 0.0));
            let v = match (chain, routed) {
                (true, true) => me.std_call("belt-route-span", vec![b.clone(), start.clone(), mean_route.clone(), end.clone(), k_at, flat], c)?,
                (true, false) => me.std_call("belt-loop-span", vec![Value::list(mean.iter().map(first_four).collect()), k_at], c)?,
                (false, true) => me.std_call("belt-route-span", vec![b.clone(), start.clone(), route_circles.clone(), end.clone(), k_at, flat], c)?,
                (false, false) => me.std_call("belt-loop-span", vec![circles.clone(), k_at], c)?,
            };
            let Value::Vec(ends) = v else { unreachable!("a span is two points") };
            let end = |me: &Self, v: &Value| -> R<[NodeId; 2]> {
                let Value::Vec(p) = v else { unreachable!("a span's end is a point") };
                Ok([me.as_field(p[0].clone(), c)?, me.as_field(p[1].clone(), c)?])
            };
            Ok([end(me, &ends[0])?, end(me, &ends[1])?])
        };
        // (from, to, its two ends in the plane)
        let mut runs: Vec<(usize, usize, [[NodeId; 2]; 2])> = Vec::new();
        match (open, held) {
            (true, _) => {
                for k in 0..=n {
                    runs.push((k, k + 1, span(self, k)?));
                }
            }
            (false, Some((j, at))) => {
                // Clamp, the wheels after it in turn, clamp.
                let stop = |step: usize| if step == 0 || step == n + 1 { j } else { wheels[(at + step) % n] };
                for k in 0..=n {
                    runs.push((stop(k), stop(k + 1), span(self, k)?));
                }
            }
            (false, None) => {
                for k in 0..n {
                    runs.push((wheels[k], wheels[(k + 1) % n], span(self, k)?));
                }
            }
        }
        // On the plane.
        self.made_instance(&name, &body, place);
        // The wheels: one the design leaves still is turned; one it turns is claimed to mesh.
        let (mut record, mut turned) = (Vec::new(), Vec::new());
        for (w, &i) in wheels.iter().enumerate() {
            let want = turn_of(self, w, shift, datum[i])?;
            let s = &stations[i];
            let (e, moves) = heading(self, s);
            let (toothed, path, at, size, sign) = (s.kind == Kind::Pulley, s.path.clone(), s.at.clone(), s.size, z_signs[i]);
            let own = free_of(self, &stations[i]);
            let free = own.is_some();
            if let Some(k) = own {
                self.drive_unridden(&name, &path, &at)?;
                if let Some(local) = stations[i].groove {
                    let [x, y, up] = [local.t[0], local.t[1], local.r[2][2]].map(|f| self.load_eval(f));
                    if x.hypot(y) > 1e-9 || up < 1.0 - 1e-12 {
                        let hint = "turn it yourself, (turn z ...) on an instance whose z is its shaft's, or name a frame on the wheel's own z";
                        return Err(self.err_hint(&at, format!("the drive turns '{path}' about its own z, which its frame's is not"), Some(hint.into())));
                    }
                }
                let rest = self.load_eval(e[1]).atan2(self.load_eval(e[0])).to_degrees();
                let mut deg = want;
                if rest.abs() > 1e-12 {
                    let r = self.g.constant(rest);
                    deg = self.g.sub(deg, r);
                }
                // The joint turns the instance, even when the groove frame itself is mirrored.
                let mount = &self.building.as_ref().unwrap().asm.instances[k].at;
                if plane.turn_sign(self, mount, 2) < 0.0 {
                    deg = self.g.neg(deg);
                }
                self.drive_turns(k, &name, deg, c)?;
                turned.push(path.clone());
            } else if toothed {
                let args = vec![fld(e[0]), fld(e[1]), fld(want), fld(size), fld(p)];
                let slip = self.std_field("drive-slip", args, &at)?;
                let (lo, hi) = (self.g.constant(-MESH), self.g.constant(MESH));
                let says = match chain {
                    true => format!(
                        "slip is mm of chain between the seats of '{path}', which the design holds or turns, and the chain's pins there, 0 at every seat: the chain passes \
                         the sprocket's teeth times its pitch over 2 pi each radian it turns, by (advance MM)"
                    ),
                    false => format!(
                        "slip is mm of belt between the teeth of '{path}', which the design holds or turns, and the belt's there, 0 at every groove: the belt passes the \
                         pulley's pitch radius each radian it turns, by (advance MM) on a free loop, by its clamp's travel on a held one"
                    ),
                };
                self.drive_within_said(c, format!("drive:{asm}/{name}/mesh-{path}"), "slip", &says, slip, lo, hi, Vec::new())?;
            }
            if toothed && i != on_plane {
                let off = self.along(stations[i].o, plane.n);
                let off = self.g.sub(off, d);
                if self.g.as_const(off) != Some(0.0) {
                    // Within half the belt's width, a pulley's centre is under the belt; a sprocket's teeth are
                    // between the chain's inner plates, their play half the width less the teeth's.
                    let play = match chain {
                        true => (half_width - 0.5 * self.record_number(&b, "tooth-width").unwrap_or(0.0)).max(0.0),
                        false => half_width,
                    };
                    let (lo, hi) = (self.g.constant(-play), self.g.constant(play));
                    self.drive_within(c, format!("drive:{asm}/{name}/in-plane-{path}"), "offset", off, lo, hi)?;
                }
            }
            // The member's plane in the wheel's own coordinates.
            let o_n = self.along(stations[i].o, plane.n);
            let dz = self.g.sub(d, o_n);
            let dz = if sign < 0.0 { self.g.neg(dz) } else { dz };
            let z_off = self.still(dz);
            // How far round each wheel the member runs, and on a toothed one its teeth in mesh.
            let k_at = num(self, w as f64);
            let deg = match open {
                true => self.std_field("belt-route-wrap", vec![b.clone(), start.clone(), route_circles.clone(), end.clone(), k_at], &at)?,
                false => self.std_field("belt-loop-wrap", vec![circles.clone(), k_at], &at)?,
            };
            // The band where the member meets this wheel, in the wheel's own coordinates, centred on the drive
            // plane: what the member's mesh relation lets the two overlap in, and where a belt's wheel is held to
            // be the same at every tooth (a pulley's) or step (an idler's) of its wrap.
            let band_w = match &width {
                Value::Field(f, _) if !self.g.depends_on_t(*f) => Some(*f),
                _ => None,
            };
            let mut zone = None;
            if !self.g.depends_on_t(z_off)
                && let Some(w_node) = band_w
                && let Some(sz) = self.g.as_const(size)
            {
                let (r_in, r_out, hz) = if chain {
                    if toothed {
                        let rp = 0.5 * pitch / (std::f64::consts::PI / sz).sin();
                        let rho = pitch * sz / std::f64::consts::TAU;
                        let sag = rp * (1.0 - (0.5 * pitch / rho).cos());
                        let plate_h = self.record_number(&b, "plate-height").unwrap().max(self.record_number(&b, "outer-plate-height").unwrap());
                        let r_in = (rp - 0.5 * plate_h.max(roller) - sag - 0.25).max(0.0);
                        let r_out = 0.5 * pitch * (0.6 + 1.0 / (std::f64::consts::PI / sz).tan()) + 0.25;
                        let hz = self.g.constant(0.5 * self.record_number(&b, "inner-width").unwrap() + 0.25);
                        (r_in, r_out, hz)
                    } else {
                        let r_in = (sz - 0.25).max(0.0);
                        let r_out = sz + 0.25;
                        let hz = self.g.constant(0.5 * self.record_number(&b, "pin-length").unwrap() + 0.25);
                        (r_in, r_out, hz)
                    }
                } else {
                    let back = self.record_number(&b, "back").unwrap_or(0.5 * reach);
                    let tooth_h = self.record_number(&b, "tooth-height").unwrap_or(reach - back);
                    let (r_in, r_out) = if toothed {
                        let r = pitch * sz / std::f64::consts::TAU;
                        let rad_m = (0.2 * tooth_h).clamp(0.1, 0.35);
                        ((r - pld - tooth_h - rad_m).max(0.0), r - pld + (0.5 * back).min(0.4))
                    } else {
                        let rad_m = (0.25 * back).clamp(0.15, 0.35);
                        ((sz - rad_m).max(0.0), sz + rad_m)
                    };
                    let half = self.g.constant(0.5);
                    let pad = self.g.constant(0.15);
                    let hw = self.g.mul(half, w_node);
                    let hz = self.g.add(hw, pad);
                    (r_in, r_out, hz)
                };
                if r_in.is_finite() && r_out.is_finite() && r_out > r_in {
                    let (ri, ro) = (num(self, r_in), num(self, r_out));
                    let ring = self.std_field("ring-2d", vec![ri, ro], &at)?;
                    let z0 = self.g.sub(z_off, hz);
                    let z1 = self.g.add(z_off, hz);
                    zone = Some(self.std_field("extrude-z", vec![fld(ring), fld(z0), fld(z1)], &at)?);
                }
            }
            // The member drawn round the wheel where the drive's numbers put it, held to the wheel's shape: a
            // belt's lands on a pulley's tips and its teeth in the grooves, its back on an idler's drum (touching:
            // no overlap, no gap); a chain's links clear of a sprocket's teeth and an idler's rim. Its radius is the
            // route's for this wheel, so the ring and the real member agree by construction; its lands (a chain's
            // pins) at the rim's datum, as the drive phases them. A belt's ring is cut to the arc it wraps over the
            // motion, and its wheel's rim there held the same at every tooth or step: one land touching it, or a
            // tooth, proves no other there.
            let seats = format!("drive:{asm}/{name}/seats-{path}");
            {
                let wheel = self.wheel_shape(&path, stations[i].groove.as_ref()).map_err(|m| self.err(&at, m))?;
                let n_or_r = self.g.as_const(size).unwrap();
                let shift = num(self, datum[i] / 360.0 * n_or_r * pitch);
                let ring = match (chain, toothed) {
                    (false, true) => {
                        let r = self.std_field("sync-pitch-r", vec![fld(p), fld(size)], &at)?;
                        let side = num(self, 1.0);
                        self.std_field("belt-ring", vec![b.clone(), fld(r), width.clone(), side, shift, fld(z_off)], &at)?
                    }
                    (false, false) => {
                        let r = self.std_field("belt-back-pitch-r", vec![b.clone(), fld(size)], &at)?;
                        let (side, none) = (num(self, -1.0), num(self, 0.0));
                        self.std_field("belt-ring", vec![b.clone(), fld(r), width.clone(), side, none, fld(z_off)], &at)?
                    }
                    (true, true) => {
                        let r = self.std_field("roller-chain-r", vec![fld(p), fld(size)], &at)?;
                        let rho = self.std_field("sync-pitch-r", vec![fld(p), fld(size)], &at)?;
                        self.std_field("roller-chain-ring", vec![b.clone(), fld(r), fld(rho), shift, fld(z_off)], &at)?
                    }
                    (true, false) => {
                        let edge = self.g.constant(0.5 * self.record_number(&b, "plate-height").unwrap());
                        let r = self.g.add(size, edge);
                        let none = num(self, 0.0);
                        self.std_field("roller-chain-ring", vec![b.clone(), fld(r), fld(r), none, fld(z_off)], &at)?
                    }
                };
                match (chain, zone) {
                    (false, Some(band)) => {
                        // Where it meets and leaves this wheel, and the run it comes in on, lifted off the plane.
                        let lift = |me: &mut Self, q: [NodeId; 2]| -> [NodeId; 3] { std::array::from_fn(|k| me.along([q[0], q[1], d], [plane.x[k], plane.y[k], plane.n[k]])) };
                        let (into, out) = (runs.iter().find(|r| r.1 == i).map(|r| r.2), runs.iter().find(|r| r.0 == i).map(|r| r.2));
                        let placed = self.frame_of(&path, None).ok().map(|f| f.0);
                        let placed = placed.map(|xf| stations[i].groove.map_or(xf, |g| self.compose(&g, &xf)));
                        let arc = match (into, out, placed) {
                            (Some([p0, q0]), Some([p1, _]), Some(xf)) => {
                                let (before, entry, exit) = (lift(self, p0), lift(self, q0), lift(self, p1));
                                let along = sense * stations[i].face();
                                let wrap = self.load_eval(deg).to_radians();
                                self.loaded_arc(&xf, before, entry, exit, along * angle_signs[i] > 0.0, wrap)
                            }
                            _ => None,
                        };
                        // Read along the belt's two edges, the outer quarter of each half of its width: a missing tooth or
                        // land spans the width, and a set screw tapped through the middle of a pulley's teeth is not read.
                        let edge = self.g.constant(half_width - (0.25 * half_width).min(1.0));
                        let z = self.g.var(Var::Z);
                        let off = self.g.sub(z, z_off);
                        let off = self.g.un(UnOp::Abs, off);
                        let edges = self.g.sub(edge, off);
                        let band = self.g.max(band, edges);
                        let whole = std::f64::consts::TAU;
                        let (step, what) = match (toothed, arc) {
                            (true, _) => (whole / self.g.as_const(size).unwrap(), "tooth"),
                            (false, Some((a, b))) => ((whole / 13.0).min(0.5 * (b - a)), "step"),
                            (false, None) => (whole / 13.0, "step"),
                        };
                        self.drive_support(c, &format!("drive:{asm}/{name}"), &path, "belt", what, wheel, ring, band, arc, step)?;
                    }
                    _ => self.drive_seats(c, seats.clone(), if chain { "chain" } else { "belt" }, wheel, ring, !chain)?,
                }
            }
            // Declare the intended mesh band between this wheel and the drive's member. A wrong ratio or phase
            // still fails `mesh-PATH`, a groove the member's teeth do not seat in fails `seats-PATH`, and a flange
            // or hub outside this band still fails `ink interfere`. What the band leaves unchecked is the member's
            // teeth entering and leaving the wheel.
            if let Some(zone) = zone {
                // (In the wheel's own coordinates, where a contact's zone is.)
                let zone = match &stations[i].groove {
                    Some(local) => {
                        let Value::Field(z, _) = self.to_world(&Value::Field(zone, None), local) else { unreachable!("a placed field is a field") };
                        z
                    }
                    None => zone,
                };
                let kind = crate::model::Kind {
                    name: "drive-mesh".into(),
                    skipped: Some(format!("the {member}'s teeth entering and leaving the wheel (how they seat in it is {seats})")),
                    mend: None,
                    claims: vec![seats.clone()],
                    data: Vec::new(),
                    clauses: Vec::new(),
                    site: format!("{}:{}", self.file, c.line),
                    unasked: false,
                    wiring: false,
                };
                self.building.as_mut().unwrap().asm.relations.push(Relation {
                    a: path.clone(),
                    b: name.clone(),
                    zone: Some(Zone { a: zone, b: None }),
                    kind: Some(Arc::new(kind)),
                });
            }
            if chain && toothed && !stations[i].idle {
                // A sprocket that passes power holds enough of the chain: a third of its teeth.
                let (lo, hi) = (self.g.constant(LEAST_WRAP), self.g.constant(360.0));
                self.drive_within(c, format!("drive:{asm}/{name}/wrap-{path}"), "wrap", deg, lo, hi)?;
            }
            let wrap = self.load_eval(deg);
            let s = &stations[i];
            let mut row = serde_json::json!({
                "kind": if !toothed { "idler" } else if chain { "sprocket" } else { "pulley" }, "part": s.path,
                (if toothed { "teeth" } else { "radius" }): self.g.as_const(s.size),
                "turned_by": if free { "drive" } else if moves { "design" } else { "none" },
                "mirrored": angle_signs[i] != sign,
                "wrap_deg": wrap, "wraps": if sense * s.face() * sign > 0.0 { "ccw" } else { "cw" },
            });
            if toothed {
                row["teeth_engaged"] = serde_json::json!(self.g.as_const(s.size).map(|n| wrap / 360.0 * n));
            }
            if chain && toothed {
                row["passes_power"] = serde_json::json!(!s.idle);
            }
            record.push(row);
        }
        let mut span_lengths = Vec::new();
        for (from, to, [p0, q0]) in &runs {
            let (pv, qv) = (self.lift(&plane, p0[0], p0[1], d), self.lift(&plane, q0[0], q0[1], d));
            let dx = [self.g.sub(q0[0], p0[0]), self.g.sub(q0[1], p0[1])];
            span_lengths.push((stations[*from].path.clone(), stations[*to].path.clone(), self.load_eval(dx[0]).hypot(self.load_eval(dx[1]))));
            let Some(tension) = &tension else { continue };
            let mut args = vec![Value::list(vec![pv, qv])];
            args.extend(tension.iter().cloned());
            let Value::Fn(kind) = self.std_call(if chain { "chain-span" } else { "belt-span" }, args, c)? else { unreachable!("a span gives a relation's kind") };
            self.relate_kind(c, c, USAGE, (stations[*from].path.clone(), None), (stations[*to].path.clone(), None), kind)?;
        }

        for &j in &clamps {
            record.push(serde_json::json!({"kind": "clamp", "part": stations[j].path}));
        }

        // It closes: a loop on its teeth, an open belt on its cut length.
        let gap = self.g.sub(path_length, nominal);
        // A chain may hang slack: its loop up to (slack MM) shorter than its links.
        let lo = match slack {
            Some(s) => self.g.add(fit, s),
            None => fit,
        };
        let (lo, hi) = (self.g.neg(lo), fit);
        let says = match chain {
            true => {
                "gap = path - chain, mm: the pins' path round the sprockets as placed (an open chain's, from clamp to clamp), less the chain's own length (its links times \
                     its pitch). Above hi the path is too \
                     long for the chain: bring a sprocket in, or two more links. Below lo it is too short, by more than its (slack MM): move a sprocket out, or two fewer \
                     links. Two sprockets close at (roller-chain-center-distance STANDARD TA TB LINKS)"
            }
            false => {
                "gap = path - belt, mm: the pitch path round the stations as placed, less the belt's own length (its teeth times its pitch, or its (length MM)). Above hi \
                      the path is too long for the belt: bring a wheel in, or give it more teeth. Below lo it is too short: move a wheel or an idler out, or fewer teeth. Two \
                      pulleys close at (sync-belt-center-distance PITCH TA TB TEETH)"
            }
        };
        // Two ways round, neither said: the other, for a design that meant it, and which of them closes.
        let says = match other {
            Some(l) => {
                let closes = |path: f64| (self.load_eval(lo)..=self.load_eval(hi)).contains(&(path - self.load_eval(nominal)));
                let first = wheels[0];
                let say = if sense * stations[first].face() * z_signs[first] > 0.0 { "cw" } else { "ccw" };
                let it = match (closes(self.load_eval(path_length)), closes(l)) {
                    (false, true) => format!("the other way closes: say {say} at '{}'", stations[first].path),
                    (true, false) => "only the way it runs closes".to_string(),
                    (true, true) => "both ways close: say cw or ccw at one".to_string(),
                    (false, false) => "neither way closes: say cw or ccw at one".to_string(),
                };
                format!("{says}. It could run the other way round every wheel too, {l:.3} mm: {it}")
            }
            None => says.to_string(),
        };
        let more = vec![("path".into(), path_length), (if chain { "chain" } else { "belt" }.into(), nominal)];
        self.drive_within_said(c, format!("drive:{asm}/{name}/closure"), "gap", &says, gap, lo, hi, more)?;
        if let (Some(r), Some((j, _))) = (&run, held) {
            // The clamp stays on its run, between the wheels, within the belt's thickness of its pitch line.
            let reach = self.g.constant(reach);
            let (off, ahead) = (self.g.un(UnOp::Abs, r[1]), self.g.sub(r[2], r[0]));
            let within = self.g.sub(reach, off);
            let both = self.g.min(r[0], ahead);
            let mut value = self.g.min(both, within);
            let mut text = format!("the clamp on its run: value = min(along, length - along, {} - |off|) >= 0", if chain { "half the plates' height" } else { "thickness" });
            let mut terms = vec![("along".into(), r[0]), ("length".into(), r[2]), ("off".into(), r[1])];
            if chain {
                // Its pins stand where the sprocket the design turns has them: the clamp has to be at one.
                let (from, most) = (phase.unwrap_or_else(|| self.g.constant(0.0)), self.g.constant(AT_PIN));
                let near = self.g.un(UnOp::Abs, from);
                let near = self.g.sub(most, near);
                value = self.g.min(value, near);
                let what = if stations[j].link { "the middle of a link" } else { "a pin" };
                text = format!(
                    "the clamp on its run and at {what} of the chain: value = min(along, length - along, half the plates' height - |off|, {AT_PIN} - |past|) >= 0, past its mm from {what}"
                );
                terms.push(("past".into(), from));
            }
            self.drive_claim(c, format!("drive:{asm}/{name}/clamp-{}", stations[j].path), text, value, terms)?;
        }

        if chain && open {
            // The link at each end is held straight: it is off the sprocket.
            let mut free = Vec::new();
            for (_, _, [p0, q0]) in [&runs[0], &runs[n]] {
                let (dx, dy) = (self.g.sub(q0[0], p0[0]), self.g.sub(q0[1], p0[1]));
                let (xx, yy) = (self.g.mul(dx, dx), self.g.mul(dy, dy));
                let l2 = self.g.add(xx, yy);
                free.push(self.g.un(UnOp::Sqrt, l2));
            }
            let least = self.g.min(free[0], free[1]);
            let value = self.g.bin_real(BinOp::Sub, least, p);
            let text = "each clamp's link is straight, off the wheel beside it: value = min(first, last) - pitch >= 0, the runs at the clamps".to_string();
            self.drive_claim(c, format!("drive:{asm}/{name}/clamps"), text, value, vec![("first".into(), free[0]), ("last".into(), free[1]), ("pitch".into(), p)])?;
        }

        // The solved drive, as data on the belt's body: what later proofs (contact bands, the load path) read.
        let n = |v: f64| serde_json::Number::from_f64(v).map_or(serde_json::Value::Null, serde_json::Value::Number);
        let data = serde_json::json!({
            "member": if chain { "chain" } else { "timing-belt" }, "pitch": pitch, "width": match &width { Value::Field(f, _) => self.g.as_const(*f), _ => None },
            "closed": !open, "teeth": teeth.filter(|_| !chain).and_then(|t| self.g.as_const(t)), "length": n(self.load_eval(path_length)),
            "nominal_length": n(self.load_eval(nominal)), "plane": {"normal": plane.n, "x": plane.x, "y": plane.y, "offset": n(self.load_eval(d))},
            "stations": record, "turns": turned,
            "runs": span_lengths.iter().map(|(a, b, l)| serde_json::json!({"from": a, "to": b, "length": n(*l)})).collect::<Vec<_>>(),
            "coupled": tension.is_some(),
        });
        let mut data = data;
        if chain {
            // What is bought: the chain by its standard, cut a link short of the loop, and the connecting link that closes it.
            let links = self.g.as_const(teeth.unwrap()).unwrap();
            let standard = match &b {
                Value::Data(r) => r.get("name").and_then(|v| v.value().as_str().map(str::to_string)),
                _ => None,
            };
            let more = serde_json::json!({
                "standard": standard, "links": links, "connecting_links": if open { 0 } else { 1 }, "roller_diameter": roller,
                "tensile_strength_N": self.record_number(&b, "tensile-strength-min-N"), "mass_kg_per_m": self.record_number(&b, "mass-kg-per-m"),
            });
            data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            if connecting.is_some() {
                // The part that rides the chain as one of its links: its push on the wheels is the chain's.
                data["rides"] = serde_json::json!([format!("{name}-connecting-link")]);
            }
        }
        let mut all: Vec<(String, Value)> = built.attrs.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        if all.iter().any(|(k, _)| k == "drive") {
            return Err(self.err(c, "a drive's belt has its own (attr drive ...): the solved drive"));
        }
        all.push(("drive".into(), Value::Data(Data::new(data))));
        all.push(("rigid-pieces".into(), pieces));
        built.attrs = Attrs::new(all);
        let drawn = built.shape;
        built.shape = self.drive_marked(drawn);
        self.made_kept(built);
        if let Some(part) = connecting {
            // The link that closes the loop: the part given, riding the chain as its first pin link, which it is.
            let one = num(self, 1.0);
            let Value::Frame(link, _) = self.std_call("roller-chain-link-at", vec![b.clone(), circles.clone(), fld(teeth.unwrap()), one, fld(shift)], &part)? else {
                unreachable!("roller-chain-link-at gives a frame")
            };
            let at = self.compose(&link, &place);
            let kept = self.args.len();
            self.args.push(("drive.link-frame".into(), Value::Frame(at, Arc::from(Vec::new()))));
            self.args.push(("drive.link-zone".into(), Value::Field(drawn, None)));
            let link_name = format!("{name}-connecting-link");
            let placed = list(vec![sym("instance"), sym(&link_name), part.clone(), sym("drive.link-frame")]);
            // The chain's own drawing of that link and the part are one piece of metal: they may overlap
            // wherever the chain is.
            let same = list(vec![sym("contact"), sym(&name), sym(&link_name), sym("drive.link-zone")]);
            let done = self.assembly_clauses(&[placed, same]);
            self.args.truncate(kept);
            done?;
        }
        Ok(())
    }
}
