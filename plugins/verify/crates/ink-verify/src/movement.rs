//! May these parts make this straight move past those? One question, for whoever moves parts about: a build order, a
//! way out for one part, a screw's way in.
//!
//! The answer is clear, blocked or not known, and comes with what it rests on: proven or only seen at points, or which
//! part is in the way and how far along. It is about the two sets and the move alone, whatever else is there.
//!
//! Parts may overlap by the check's own accuracy. Past that, only by what the design states, no deeper and nowhere else
//! ([`Movement::gives`]). A caller may allow more, `give`, and has to say so: that is force.
//!
//! The exact prover answers first. What it does not settle is traced: points of both surfaces go along the way, and one
//! is too far in where it would have to go further than allowed to the side, across the way, to be out. Depth along the
//! way says nothing: a sheet is shallow, and nothing goes through it.

use crate::fastener::ThreadZones;
use crate::narrowphase::{NarrowphaseOptions, pair_query, prepare_shape};
use crate::rigid::RigidTransform;
use crate::scene::{AssemblyScene, LocalShape};
use crate::swept::Passing;
use crate::types::{Aabb, PrecisionPreset};
use ink::v3::{cross, dot};
use ink_core::V3;
use ink_core::eval::{eval_grads, eval_points};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::{Mutex, OnceLock};

/// Evaluations the prover may spend on one pair before points are traced instead.
pub(crate) const FIRST_EVALS: usize = 256;
/// Cells of the grid a surface is read from, for one pair.
const SURFACE_CELLS: f64 = 4_000.0;
/// How far under a surface there has to be material for it to be one, mm.
const UNDER_MM: f64 = 0.02;
/// Steps a traced point takes at least the length of, so a flush face is not crept along. Points of one part start at
/// different places, so what one steps over another meets.
const STEPS: f64 = 100.0;
/// Past what is allowed by this much counts, as a multiple of it.
const OVER: f64 = 1.05;
/// A thread's depth over its pitch (ISO 68-1).
const THREAD_DEPTH: f64 = 0.6134;
/// Cosine beyond which a way is along a fastener's axis.
const ALONG: f64 = 1.0 - 1e-6;
/// Units a placement is written in: an entry of a rotation, and mm.
const UNIT: f64 = 1e-9;

/// A straight move of parts already moved by `from`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Leg {
    pub(crate) from: V3,
    pub(crate) dir: V3,
    pub(crate) length: f64,
}

impl Leg {
    /// Away from where they are assembled, until they are past.
    pub(crate) fn away(dir: V3) -> Self {
        Self { from: [0.0; 3], dir, length: f64::INFINITY }
    }

    fn seated(&self) -> bool {
        self.from == [0.0; 3]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Answer {
    /// Nowhere further in than may be: proven, or else not seen at any point traced.
    Clear { proven: bool },
    /// Part `mover` is stopped by part `by`, this far along the way, mm.
    Blocked { mover: usize, by: usize, after: f64 },
    /// Neither, for the evaluations allowed.
    Unknown,
}

/// What one pair's answer is, whichever copies of the two are asked about.
#[derive(Clone, Copy, PartialEq)]
enum Known {
    Clear { proven: bool },
    Blocked(f64),
    Unknown,
}

/// All within `r` of the axis of the first or the second of two parts.
#[derive(Clone, Copy)]
struct Round {
    second: bool,
    r: f64,
}

/// What may give between two parts on a move, and where.
#[derive(Clone, Copy)]
struct Give {
    /// How far they may overlap past the check's accuracy, mm.
    overlap: f64,
    /// Further than that where the design lets them share space, a seated fastener's thread or a stated contact.
    shared: bool,
    /// And where the thread a fastener turns out of is, or what an insert is melted into.
    round: Option<Round>,
    /// It is a stated contact: only what is deeper in than that counts at all, however far it is to the side.
    seat: bool,
}

/// A shape, where it is, and its box there.
#[derive(Clone, Copy)]
struct Placed {
    part: usize,
    shape: usize,
    pose: RigidTransform,
    aabb: Aabb,
}

/// One pair's question, worded so that copies placed alike ask the same: the second part at rest at the origin, the first
/// placed and sent off in whole [`UNIT`]s. What is proven is this question, to the bit, and an answer is kept by it. A
/// pair with a stated contact, which belongs to those two parts, is asked where it is.
struct Question {
    key: Key,
    a: Placed,
    b: Placed,
    dir: V3,
    travel: f64,
    round: Option<Round>,
    /// How deep the thread it turns out of is.
    thread: f64,
    /// [`Movement::spot`], once it is asked.
    spot: OnceLock<Option<(V3, f64)>>,
    /// [`Movement::points`], all over and close together.
    points: [OnceLock<[Vec<V3>; 2]>; 2],
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    own: Option<(usize, usize)>,
    shapes: (usize, usize),
    place: [i64; 12],
    dir: [i64; 3],
    length: u64,
    seated: bool,
    turned: bool,
    /// How far the two overlap where they are assembled, in units, where the design states that they do.
    seat: Option<i64>,
    give: u64,
}

pub(crate) struct Movement<'a> {
    pub(crate) scene: &'a AssemblyScene,
    precision: PrecisionPreset,
    clearance: f64,
    zones: ThreadZones<'a>,
    /// By part, the parts a thread holds it in.
    threads: Vec<Vec<usize>>,
    /// How far parts with a stated contact, and inserts and what they are melted into, overlap where they are assembled, mm.
    seats: FxHashMap<(usize, usize), f64>,
    /// By shape, how thick its material is, mm.
    thick: Vec<OnceLock<f64>>,
    /// The evaluations an answer had, and the answer.
    known: Mutex<FxHashMap<Key, (usize, Known)>>,
    depths: Mutex<FxHashMap<Key, Result<f64, &'static str>>>,
}

impl<'a> Movement<'a> {
    pub(crate) fn new(scene: &'a AssemblyScene, precision: PrecisionPreset, clearance: f64) -> Self {
        // Built in parallel before the proofs contend for them.
        (0..scene.shapes.len()).into_par_iter().for_each(|s| prepare_shape(&scene.shapes[s], &scene.ctx));
        let mut threads = vec![Vec::new(); scene.parts.len()];
        for (i, j) in crate::attachment::threads(scene) {
            threads[i].push(j);
            threads[j].push(i);
        }
        for l in scene.loose.iter().filter(|l| l.thread_mm > 0.0) {
            threads[l.part].push(l.on);
            threads[l.on].push(l.part);
        }
        let opts = NarrowphaseOptions { precision, max_dist_mm: 0.0 };
        let seat = |&(i, j): &(usize, usize)| {
            let (p, q) = (&scene.parts[i], &scene.parts[j]);
            let (a, b) = (&scene.shapes[p.shape_id], &scene.shapes[q.shape_id]);
            // Deepest inside both, half of how far they overlap: near where the two are first found to. And how deep the
            // surface of either is in the other, all over.
            let both = 2.0 * pair_query(a, &p.pose, b, &q.pose, &scene.ctx, &opts).max_penetration_mm;
            let region = p.world_aabb.intersect(&q.world_aabb);
            let deep = |(on, at): (&LocalShape, &RigidTransform), (of, to): (&LocalShape, &RigidTransform)| {
                let points = region.map_or(Vec::new(), |region| surface(on, at, &region, scene));
                values(of, to, &points, scene).into_iter().fold(0.0, |deep: f64, f| deep.max(-f))
            };
            ((i, j), both.max(deep((a, &p.pose), (b, &q.pose))).max(deep((b, &q.pose), (a, &p.pose))))
        };
        let melted = scene.inserts().iter().flat_map(|insert| insert.hosts().map(|host| (insert.part.min(host), insert.part.max(host))));
        let stated = scene.contact_pairs.keys().copied().filter(|&(i, j)| scene.swept_contact_pair(i, j).is_some());
        let stated: Vec<(usize, usize)> = stated.chain(melted).collect();
        Self {
            scene,
            precision,
            clearance,
            zones: ThreadZones::new(scene),
            threads,
            seats: stated.par_iter().map(seat).collect(),
            thick: scene.shapes.iter().map(|_| OnceLock::new()).collect(),
            known: Mutex::default(),
            depths: Mutex::default(),
        }
    }

    fn accuracy(&self) -> f64 {
        self.precision.tol_mm()
    }

    /// Does a thread join a part of `a` to one of `b`?
    pub(crate) fn threaded(&self, a: &[usize], b: &[usize]) -> bool {
        a.iter().any(|&i| self.threads[i].iter().any(|j| b.contains(j)))
    }

    /// Can it be screwed off: a screw, a nut, an insert?
    fn turns(&self, i: usize) -> bool {
        self.scene.parts[i].is_fastener() || self.scene.parts[i].receiver_kind.is_some()
    }

    /// Does a thread hold `a` on `b`? It does not hold what is itself screwed off.
    pub(crate) fn screwed(&self, a: &[usize], b: &[usize]) -> bool {
        self.threaded(a, b) && !a.iter().all(|&i| self.turns(i))
    }

    /// Are the two the halves of one part, and what is the front's shape against the rear then? [`crate::scene::Loose::without`].
    fn halves(&self, i: usize, j: usize) -> Option<usize> {
        self.scene.loose.iter().find(|l| (l.part, l.on) == (i, j) || (l.part, l.on) == (j, i)).and_then(|l| l.without)
    }

    /// Do the halves of one part start apart along `leg` other than along the part, the way they go together?
    fn askew(&self, moving: &[usize], past: &[usize], leg: &Leg) -> Option<(usize, usize)> {
        let mut pairs = moving.iter().flat_map(|&i| past.iter().map(move |&j| (i, j)));
        let along = |i: usize| dot(self.scene.parts[i].pose.apply_vec([0.0, 0.0, 1.0]), leg.dir).abs() > ALONG;
        pairs.find(|&(i, j)| leg.seated() && self.halves(i, j).is_some() && !along(i))
    }

    /// Do parts `moving` make the move `leg` past parts `past`, overlapping them by no more than `give` mm, nor than the two
    /// give, or by what the design states? The prover may spend `evals` on a pair.
    pub(crate) fn ask(&self, moving: &[usize], past: &[usize], leg: &Leg, give: f64, evals: usize) -> Answer {
        if leg.seated() && self.screwed(moving, past) && self.travels(&self.bounds(moving), &self.bounds(past), leg).is_some() {
            return Answer::Blocked { mover: moving[0], by: past[0], after: 0.0 };
        }
        if let Some((mover, by)) = self.askew(moving, past, leg) {
            return Answer::Blocked { mover, by, after: 0.0 };
        }
        let mut all = Answer::Clear { proven: true };
        for (&i, &j) in moving.iter().flat_map(|i| past.iter().map(move |j| (i, j))) {
            match self.pair(i, j, leg, give, evals) {
                Known::Blocked(after) => return Answer::Blocked { mover: i, by: j, after },
                Known::Unknown => all = Answer::Unknown,
                // Not proven: a catch between the two may be in what they share.
                Known::Clear { .. } if leg.seated() && all != Answer::Unknown && self.halves(i, j).is_some() => all = Answer::Clear { proven: false },
                Known::Clear { proven } if !proven && all != Answer::Unknown => all = Answer::Clear { proven },
                Known::Clear { .. } => {}
            }
        }
        all
    }

    /// How far `moving` has to be forced past `past`, which stop it, along `leg`, mm, as far as points of the two show, or
    /// why there is no saying.
    pub(crate) fn overlap(&self, moving: &[usize], past: &[usize], leg: &Leg) -> Result<f64, &'static str> {
        if leg.seated() && self.screwed(moving, past) {
            return Err("a thread holds it");
        }
        if self.askew(moving, past, leg).is_some() {
            return Err("its two halves part only along it");
        }
        let mut most = 0.0f64;
        for (&i, &j) in moving.iter().flat_map(|i| past.iter().map(move |j| (i, j))) {
            if let Known::Blocked(_) = self.pair(i, j, leg, 0.0, FIRST_EVALS) {
                most = most.max(self.far(i, j, leg)?);
            }
        }
        Ok(most)
    }

    /// [`Self::overlap`] of two parts, kept.
    fn far(&self, i: usize, j: usize, leg: &Leg) -> Result<f64, &'static str> {
        let q = self.question(i, j, leg, 0.0).expect("it is stopped");
        if let Some(far) = self.depths.lock().expect("no panic holds it").get(&q.key) {
            return *far;
        }
        let (gives, most) = (self.gives(&q), self.most(i, j));
        let far = if gives.iter().any(|g| self.trace(&q, g, true, OVER * most).is_some()) {
            Err("further than either gives")
        } else {
            gives.iter().filter_map(|g| self.depth(&q, g)).reduce(f64::max).map(|depth| depth.min(most)).ok_or("how far is not known")
        };
        self.depths.lock().expect("no panic holds it").insert(q.key, far);
        far
    }

    /// The most either of two parts is forced past the other, mm: two thirds of how thick the thinner is. A snap arm bent at
    /// its tip by `y` is strained at its root by 1.5 `t y / L^2`. At 2%, what most plastics come back from, one seven times
    /// as long as it is thick, in the middle of how they are made, gives that.
    pub(crate) fn most(&self, i: usize, j: usize) -> f64 {
        self.thick(self.scene.parts[i].shape_id).min(self.thick(self.scene.parts[j].shape_id)) * 2.0 / 3.0
    }

    fn pair(&self, i: usize, j: usize, leg: &Leg, give: f64, evals: usize) -> Known {
        // A clearance asked for is not given up.
        let give = if self.clearance > 0.0 { 0.0 } else { give };
        if give > 0.0 && !matches!(self.pair(i, j, leg, 0.0, evals), Known::Blocked(_)) {
            return self.pair(i, j, leg, 0.0, evals);
        }
        let give = if give > 0.0 { give.min(self.most(i, j)) } else { 0.0 };
        // What stops it at the most the two give does at any less.
        if give > 0.0
            && give < self.most(i, j)
            && let Known::Blocked(after) = self.pair(i, j, leg, f64::INFINITY, evals)
        {
            return Known::Blocked(after);
        }
        let Some(q) = self.question(i, j, leg, give) else { return Known::Clear { proven: true } };
        let kept = self.known.lock().expect("no panic holds it").get(&q.key).copied();
        if let Some((_, known)) = kept.filter(|&(spent, known)| spent >= evals || matches!(known, Known::Blocked(_) | Known::Clear { proven: true })) {
            return known;
        }
        let known = if give > 0.0 { self.forced(&q, give) } else { self.stopped(&q, evals) };
        self.known.lock().expect("no panic holds it").insert(q.key, (evals, known));
        known
    }

    /// What the design lets two parts overlap by, each to hold: a way is clear where all of them say so.
    /// - The accuracy of the check, but for a seated fastener's own thread, a stated contact and round an insert.
    /// - In a stated contact or round an insert, no more than they overlap where they are assembled.
    /// - Where a thread is found but no zone of it, as deep as a thread is, within the radius of the fastener.
    fn gives(&self, q: &Question) -> Vec<Give> {
        let mut all = vec![Give { overlap: 0.0, shared: q.key.seated, round: q.round, seat: false }];
        if q.key.turned {
            all.push(Give { overlap: q.thread, shared: true, round: None, seat: false });
        }
        all.extend(q.key.seat.map(|seat| Give { overlap: q.thread.max(seat as f64 * UNIT), shared: false, round: None, seat: true }));
        all
    }

    fn passing(&self, q: &Question, g: &Give) -> Option<Passing<'a>> {
        Passing::new(
            self.scene,
            [(q.a.part, q.a.pose), (q.b.part, q.b.pose)],
            [q.a.shape, q.b.shape],
            (q.dir, q.travel),
            self.clearance,
            g.overlap,
            g.shared,
            &self.zones,
            self.precision,
        )
    }

    fn stopped(&self, q: &Question, evals: usize) -> Known {
        let mut all = Known::Clear { proven: true };
        for g in self.gives(q) {
            let Some(passing) = self.passing(q, &g) else { continue };
            match passing.settle(evals) {
                Ok(None) => {}
                Ok(Some((_, after))) if g.round.is_none() => return Known::Blocked(after),
                _ if self.clearance > 0.0 => all = Known::Unknown,
                _ => match self.trace(q, &g, false, OVER * (g.overlap + self.accuracy())) {
                    Some((_, after)) => return Known::Blocked(after),
                    None => all = Known::Clear { proven: false },
                },
            }
        }
        all
    }

    /// Is a block one of no more than `give`? Not where no point shows it: how far that is, nobody knows.
    fn forced(&self, q: &Question, give: f64) -> Known {
        let gives = self.gives(q);
        if gives.iter().all(|g| self.trace(q, g, true, self.shown(g)).is_none()) {
            return Known::Blocked(0.0);
        }
        let deeper = gives.iter().find_map(|g| self.trace(q, g, true, OVER * give.max(g.overlap + self.accuracy())));
        deeper.map_or(Known::Clear { proven: false }, |(_, after)| Known::Blocked(after))
    }

    /// Where the two are found to overlap, and how far along.
    fn spot(&self, q: &Question) -> Option<(V3, f64)> {
        *q.spot.get_or_init(|| {
            let gives = self.gives(q);
            let proven = gives.iter().find_map(|g| self.passing(q, g)?.settle(FIRST_EVALS).ok()?);
            proven.or_else(|| gives.iter().find_map(|g| self.trace(q, g, false, self.shown(g))))
        })
    }

    /// Points of the surface of each of the two where they pass each other at all, or `close` together about where they are
    /// found to overlap: what a small part has and a coarse grid of a big one misses.
    fn points<'q>(&self, q: &'q Question, close: bool) -> &'q [Vec<V3>; 2] {
        q.points[usize::from(close)].get_or_init(|| {
            [(&q.a, &q.b, 1.0), (&q.b, &q.a, -1.0)].map(|(mover, other, way)| {
                let dir = q.dir.map(|x| way * x);
                let mut region = mover.aabb.intersect(&other.aabb.union(&shifted(&other.aabb, dir, -q.travel)));
                if close {
                    region = region.zip(self.spot(q)).and_then(|(region, (p, s))| {
                        let from: V3 = std::array::from_fn(|k| if way > 0.0 { p[k] - s * dir[k] } else { p[k] });
                        Aabb::new(from, from).expand(self.most(q.a.part, q.b.part)).intersect(&region)
                    });
                }
                region.map_or(Vec::new(), |region| surface(&self.scene.shapes[mover.shape], &mover.pose, &region, self.scene))
            })
        })
    }

    /// The least overlap the prover takes for a block.
    fn shown(&self, g: &Give) -> f64 {
        g.overlap + 0.9 * self.accuracy()
    }

    /// The furthest any point is in past what `g` allows, mm.
    fn depth(&self, q: &Question, g: &Give) -> Option<f64> {
        let mut deepest = self.shown(g);
        self.trace(q, g, true, deepest)?;
        let mut more = 1.25f64;
        while more > OVER {
            if self.trace(q, g, true, more * deepest).is_some() {
                deepest *= more;
            } else {
                more = more.sqrt();
            }
        }
        Some(deepest)
    }

    fn bounds(&self, parts: &[usize]) -> Aabb {
        parts.iter().fold(Aabb::empty(), |all, &k| all.union(&self.scene.parts[k].world_aabb))
    }

    /// How far a box goes along `leg` before it is past another or the leg ends. None where the two never meet.
    fn travels(&self, a: &Aabb, b: &Aabb, leg: &Leg) -> Option<f64> {
        // When they meet, and when they part.
        let (mut from, mut to) = (0.0f64, leg.length);
        for k in 0..3 {
            let (lo, hi) = (b.lo[k] - self.clearance - a.hi[k] - leg.from[k], b.hi[k] + self.clearance - a.lo[k] - leg.from[k]);
            if leg.dir[k].abs() > 1e-9 {
                let (s, t) = (lo / leg.dir[k], hi / leg.dir[k]);
                (from, to) = (from.max(s.min(t)), to.min(s.max(t)));
            } else if lo > 0.0 || hi < 0.0 {
                return None;
            }
        }
        (from <= to).then(|| (to + self.accuracy()).min(leg.length))
    }

    /// None where the boxes of the two never meet.
    fn question(&self, i: usize, j: usize, leg: &Leg, give: f64) -> Option<Question> {
        let (p, q) = (&self.scene.parts[i], &self.scene.parts[j]);
        let along = |k: usize| dot(self.scene.parts[k].pose.apply_vec([0.0, 0.0, 1.0]), leg.dir).abs() > ALONG;
        // A panel nut goes along its axis turning, and all but what it turns on is clear of its corners.
        let turning = self.scene.loose.iter().find(|l| l.part == i && l.on != j && along(i)).and_then(|l| l.turning);
        // The halves of a part share what is drawn in both until they are apart.
        let without = self.halves(i, j).filter(|_| leg.seated());
        let front = |k: usize| without.filter(|_| self.scene.loose.iter().any(|l| l.on == k && l.without == without));
        let shape = turning.or(front(i)).unwrap_or(p.shape_id);
        let against = front(j).unwrap_or(q.shape_id);
        self.travels(&p.pose.apply_aabb(&self.scene.shapes[shape].local_aabb), &q.world_aabb, leg)?;
        let turned = leg.seated() && self.threads[i].contains(&j) && self.turns(i) && along(i);
        let seat = self.seats.get(&(i.min(j), i.max(j))).filter(|_| leg.seated()).map(|seat| (seat / UNIT).round() as i64);
        let spec = || [p, q].into_iter().filter(|_| turned).find_map(|part| part.fastener.as_ref());
        let nut = self.scene.loose.iter().filter(|_| turned).find(|l| (l.part, l.on) == (i, j));
        let thread = nut.map(|l| l.thread_mm).or_else(|| Some(THREAD_DEPTH * spec()?.thread_pitch_mm?)).unwrap_or_default();
        let melted = [(false, p), (true, q)].into_iter().filter(|_| seat.is_some()).find_map(|(second, part)| Some((second, part.heat_set.as_deref()?.outer_dia_mm)));
        let round = nut
            .map(|l| (false, 2.0 * l.radius_mm))
            .or_else(|| spec().and_then(|f| Some((false, f.thread_diameter_mm?))))
            .or(melted)
            .map(|(second, d)| Round { second, r: 0.5 * d + self.accuracy() });
        let place = RigidTransform::from_translation(leg.from).compose(&p.pose);
        let back = q.pose.inverse();
        let stated = leg.seated() && self.scene.swept_contact_pair(i, j).is_some();
        let units = if stated { None } else { back.compose(&place).quantized() };
        let own = units.is_none().then_some((i, j));
        let (a, b, dir, units, way) = match units {
            Some(units) => {
                let way = back.apply_vec(leg.dir).map(|x| (x / UNIT).round() as i64);
                (snapped(&units), RigidTransform::IDENTITY, unit(way.map(|x| x as f64)), units, way)
            }
            None => (place, q.pose, leg.dir, std::array::from_fn(|k| if k < 3 { leg.from[k].to_bits() as i64 } else { 0 }), leg.dir.map(|x| x.to_bits() as i64)),
        };
        let placed = |part: usize, shape: usize, pose: RigidTransform| Placed { part, shape, pose, aabb: pose.apply_aabb(&self.scene.shapes[shape].local_aabb) };
        let (a, b) = (placed(i, shape, a), placed(j, against, b));
        let travel = self.travels(&a.aabb, &b.aabb, &Leg { from: [0.0; 3], dir, length: leg.length })?;
        let key = Key { own, shapes: (shape, against), place: units, dir: way, length: leg.length.to_bits(), seated: leg.seated(), turned, seat, give: give.to_bits() };
        Some(Question { key, a, b, dir, travel, round, thread, spot: OnceLock::new(), points: Default::default() })
    }

    /// Where, and how far along the way, a point of either surface has to go more than `deep` to the side to be out of the
    /// other, mm, but for where `g` lets it be. Points are taken all over, and if `close` about [`Self::spot`] too.
    fn trace(&self, q: &Question, g: &Give, close: bool, deep: f64) -> Option<(V3, f64)> {
        // How deep a point is before it is asked how far it is to the side.
        let floor = if g.seat { deep.min(OVER * (g.overlap + self.accuracy())) } else { 0.25 * self.accuracy() };
        let shares = OnceLock::new();
        let excused = |at: &[(V3, f64)]| -> Vec<bool> {
            let shared = if g.shared { shares.get_or_init(|| self.passing(q, g)).as_ref() } else { None };
            let mut out = shared.map_or(vec![false; at.len()], |passing: &Passing| passing.shares(at));
            if let Some(round) = g.round {
                let pose = if round.second { &q.b.pose } else { &q.a.pose };
                let axis = pose.apply_vec([0.0, 0.0, 1.0]);
                for ((p, s), out) in at.iter().zip(&mut out) {
                    let gone = if round.second { 0.0 } else { *s };
                    let from: V3 = std::array::from_fn(|k| p[k] - pose.t[k] - gone * q.dir[k]);
                    *out |= dot(from, from) - dot(from, axis).powi(2) <= round.r * round.r;
                }
            }
            out
        };
        let all = || (0..=usize::from(close)).rev().flat_map(|n| [(0, n), (1, n)]);
        all().find_map(|(side, n)| {
            let (other, way) = if side == 0 { (&q.b, 1.0) } else { (&q.a, -1.0) };
            // Where the moving part is by then, whichever of the two the points are on.
            let at = |p: &V3, s: f64| -> V3 { if side == 0 { std::array::from_fn(|k| p[k] + s * q.dir[k]) } else { *p } };
            let excused = |on: &[(V3, f64)]| excused(&on.iter().map(|(p, s)| (at(p, *s), *s)).collect::<Vec<_>>());
            let entered = self.enter(other, &self.points(q, n == 1)[side], q.dir.map(|x| way * x), q.travel, deep, floor, &excused);
            entered.map(|(p, s)| (at(&p, s), s))
        })
    }

    /// How far `points` go along `dir` before one is in `other`, `floor` deep and more than `deep` across the way. The first
    /// `deep` of the way does not count: what is in there by less than that is on its way out.
    fn enter(&self, other: &Placed, points: &[V3], dir: V3, travel: f64, deep: f64, floor: f64, excused: &dyn Fn(&[(V3, f64)]) -> Vec<bool>) -> Option<(V3, f64)> {
        let shape = &self.scene.shapes[other.shape];
        let field = |at: &[V3]| values(shape, &other.pose, at, self.scene);
        let u = unit(if dir[0].abs() < 0.9 { cross(dir, [1.0, 0.0, 0.0]) } else { cross(dir, [0.0, 1.0, 0.0]) });
        let v = cross(dir, u);
        // Eight ways to the side, half way and all of it.
        let aside: Vec<V3> = (0..16)
            .map(|n| (std::f64::consts::FRAC_PI_4 * n as f64, if n < 8 { deep } else { 0.5 * deep }))
            .map(|(turn, r)| std::array::from_fn(|k| r * (turn.cos() * u[k] + turn.sin() * v[k])))
            .collect();
        let least = (travel / STEPS).max(1e-6);
        // Each point, where it is on its way, and where it leaves the other's box.
        let mut on: Vec<(V3, f64, f64)> = points
            .iter()
            .filter_map(|p| {
                let (mut s, mut end) = (deep, travel);
                for k in 0..3 {
                    if dir[k].abs() > 1e-12 {
                        let (t0, t1) = ((other.aabb.lo[k] - p[k]) / dir[k], (other.aabb.hi[k] - p[k]) / dir[k]);
                        (s, end) = (s.max(t0.min(t1)), end.min(t0.max(t1)));
                    } else if p[k] < other.aabb.lo[k] || p[k] > other.aabb.hi[k] {
                        return None;
                    }
                }
                Some((*p, s, end))
            })
            .collect();
        loop {
            on.retain(|(_, s, end)| s <= end);
            if on.is_empty() {
                return None;
            }
            let at: Vec<V3> = on.iter().map(|(p, s, _)| std::array::from_fn(|k| p[k] + s * dir[k])).collect();
            let out = field(&at);
            let mut within: Vec<usize> = (0..on.len()).filter(|&n| out[n] <= -floor).collect();
            if !within.is_empty() {
                // As deep as that in every direction needs no asking to the side.
                let mut open: Vec<usize> = within.iter().copied().filter(|&n| out[n] > -deep).collect();
                // The nearest way out first: it nearly always is one.
                let local: Vec<V3> = open.iter().map(|&n| other.pose.inv_apply_point(at[n])).collect();
                let nearest: Vec<V3> = eval_grads(&shape.tape, &self.scene.ctx, &local)
                    .iter()
                    .zip(&open)
                    .map(|(&[_, x, y, z], &n)| {
                        let g = other.pose.apply_vec([x, y, z]);
                        let along = dot(g, dir);
                        let g: V3 = std::array::from_fn(|k| g[k] - along * dir[k]);
                        let size = dot(g, g).sqrt().max(1e-9);
                        std::array::from_fn(|k| at[n][k] + deep * g[k] / size)
                    })
                    .collect();
                let mut out_there = field(&nearest).into_iter();
                let mut gone = vec![false; on.len()];
                open.retain(|&n| {
                    gone[n] = out_there.next().expect("one a point") >= 0.0;
                    !gone[n]
                });
                let sides: Vec<V3> = open.iter().flat_map(|&n| aside.iter().map(move |a| (n, a))).map(|(n, a)| std::array::from_fn(|k| at[n][k] + a[k])).collect();
                for (&n, sides) in open.iter().zip(field(&sides).chunks(aside.len())) {
                    gone[n] = sides.iter().any(|&f| f >= 0.0);
                }
                within.retain(|&n| !gone[n]);
                let excused = if within.is_empty() { Vec::new() } else { excused(&within.iter().map(|&n| (on[n].0, on[n].1)).collect::<Vec<_>>()) };
                let first = within.iter().zip(excused).filter(|(_, excused)| !excused).map(|(&n, _)| (on[n].0, on[n].1)).min_by(|a, b| a.1.total_cmp(&b.1));
                if first.is_some() {
                    return first;
                }
            }
            for ((_, s, _), f) in on.iter_mut().zip(out) {
                // A field is taken to change no faster than distance.
                *s += (f + floor).max(least);
            }
        }
    }

    /// How thick the material of a shape is, mm: a sheet's thickness, two thirds of a rod's diameter. The mean depth of a
    /// point in it is a quarter of the one and a sixth of the other.
    fn thick(&self, shape: usize) -> f64 {
        *self.thick[shape].get_or_init(|| {
            let shape = &self.scene.shapes[shape];
            let b = &shape.local_aabb;
            // Spread evenly and in no rows: a grid can miss a thin wall that stands along it.
            let at = |i: usize| -> V3 { std::array::from_fn(|k| b.lo[k] + (b.hi[k] - b.lo[k]) * (i as f64 * [0.819_172_513, 0.671_043_607, 0.549_700_478][k]).fract()) };
            let depths: Vec<f64> = values(shape, &RigidTransform::IDENTITY, &(1..=16_000).map(at).collect::<Vec<_>>(), self.scene).into_iter().filter(|f| *f < 0.0).collect();
            4.0 * -depths.iter().sum::<f64>() / depths.len().max(1) as f64
        })
    }
}

fn unit(v: V3) -> V3 {
    let n = dot(v, v).sqrt();
    v.map(|x| x / n)
}

/// The placement `units` stands for, its rotation made one again.
fn snapped(units: &[i64; 12]) -> RigidTransform {
    let x = units.map(|u| u as f64 * UNIT);
    let z = unit([x[2], x[5], x[8]]);
    let along = dot([x[0], x[3], x[6]], z);
    let u = unit([x[0] - along * z[0], x[3] - along * z[1], x[6] - along * z[2]]);
    let v = cross(z, u);
    RigidTransform::from_rt(std::array::from_fn(|k| [u[k], v[k], z[k]]), [x[9], x[10], x[11]])
}

fn shifted(b: &Aabb, dir: V3, by: f64) -> Aabb {
    Aabb::new(std::array::from_fn(|k| b.lo[k] + dir[k] * by), std::array::from_fn(|k| b.hi[k] + dir[k] * by))
}

/// A placed shape's field at each point.
fn values(shape: &LocalShape, pose: &RigidTransform, at: &[V3], scene: &AssemblyScene) -> Vec<f64> {
    let local: Vec<V3> = at.iter().map(|p| pose.inv_apply_point(*p)).collect();
    let mut out = Vec::new();
    eval_points(&shape.tape, &scene.ctx, &local, &mut out);
    out
}

/// Points on the surface of a placed shape within `region`: a grid of the region, each cell centre near the surface put
/// on it.
fn surface(shape: &LocalShape, pose: &RigidTransform, region: &Aabb, scene: &AssemblyScene) -> Vec<V3> {
    let size: V3 = std::array::from_fn(|k| (region.hi[k] - region.lo[k]).max(1e-3));
    let cell = (size[0] * size[1] * size[2] / SURFACE_CELLS).cbrt();
    let n: [usize; 3] = std::array::from_fn(|k| ((size[k] / cell).ceil() as usize).clamp(2, 200));
    let step: V3 = std::array::from_fn(|k| size[k] / n[k] as f64);
    let reach = step.iter().fold(0.0f64, |a, &b| a.max(b));
    let centre = |i: usize| -> V3 {
        let c = [i % n[0], i / n[0] % n[1], i / n[0] / n[1]];
        std::array::from_fn(|k| region.lo[k] + (c[k] as f64 + 0.5) * step[k])
    };
    let mut at: Vec<V3> = (0..n[0] * n[1] * n[2]).map(centre).collect();
    let mut near = values(shape, pose, &at, scene).into_iter().map(|f| f.abs() <= reach);
    at.retain(|_| near.next().expect("one a point"));
    // Each on the surface, and one just under it: a hole cut to end on a face leaves a film there with nothing under it.
    let mut under = at.clone();
    for _ in 0..3 {
        let local: Vec<V3> = at.iter().map(|p| pose.inv_apply_point(*p)).collect();
        for ((p, under), [f, x, y, z]) in at.iter_mut().zip(&mut under).zip(eval_grads(&shape.tape, &scene.ctx, &local)) {
            let slope = (x * x + y * y + z * z).sqrt().max(1e-9);
            let normal = pose.apply_vec([x / slope, y / slope, z / slope]);
            *p = std::array::from_fn(|k| p[k] - normal[k] * f / slope);
            *under = std::array::from_fn(|k| p[k] - normal[k] * UNDER_MM);
        }
    }
    let solid = values(shape, pose, &under, scene);
    at.into_iter().zip(solid).filter(|(_, f)| (f + UNDER_MM).abs() < 0.5 * UNDER_MM).map(|(point, _)| point).collect()
}
