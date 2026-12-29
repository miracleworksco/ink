//! Holds: places that clamp wires on their way (std.ink, `hold`). A clamp parts a wire: what it does on one
//! side is nothing to the other. So each stretch from hold to hold is settled by itself, and a wire is its
//! stretches end to end. Here is where each wire has its place in a hold, and which stretches settle together.
use super::solids::{No, Solid};
use super::*;
use ink_core::graph::Node;
use ink_route::{Bunch, DRAWN, neat, stands, straight};
use std::f64::consts::{FRAC_1_SQRT_2, PI, TAU};

/// The most wires in one round bundle.
const ROUND: usize = 7;

#[derive(Clone, PartialEq)]
pub(super) struct Hold {
    pub(super) name: String,
    /// What a harness draws it as (std's `harness-parts`), if anything.
    pub(super) drawn: String,
    pub(super) at: V3,
    /// Across the wires, off the face it is on, and along them.
    pub(super) axes: [V3; 3],
    /// How much of a wire it holds straight.
    pub(super) grip: f64,
    /// Whether the model says so, and not Ink.
    pub(super) grips: bool,
    /// How far out from its origin the wires begin, where they stand on something; else they lie about it.
    pub(super) face: Option<f64>,
    /// How wide a row may be: where no rows are said, the next one starts there.
    pub(super) wide: f64,
    /// Rows from the face out.
    pub(super) rows: Vec<Vec<Of>>,
    pub(super) seats: Vec<(String, Place)>,
    /// Points across it that a tie round its wires goes round as well.
    pub(super) deck: Vec<[f64; 2]>,
}

/// What stands in a row: wires as one round bundle, or room this wide, kept for what is not here.
#[derive(Clone, PartialEq)]
pub(super) enum Of {
    Wires(Vec<String>),
    Room(f64),
}

/// A wire as it comes to a hold: which way along the hold's z it runs, and where it comes from and goes to, across it.
pub(super) struct Passing<'a> {
    pub(super) name: &'a str,
    pub(super) radius: f64,
    pub(super) way: f64,
    pub(super) from: [f64; 2],
    /// Where in a row it stands: beside those that have less.
    pub(super) aside: f64,
}

/// Where a wire is in a hold: across it, off its face, and in which row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    pub(crate) at: [f64; 2],
    pub(super) row: usize,
}

/// Circles in a ring, each touching the next, about the first's middle where one fits inside; and the circle round them.
fn ring(radii: &[f64]) -> (Vec<[f64; 2]>, f64) {
    let n = radii.len();
    if n == 1 {
        return (vec![[0.; 2]], radii[0]);
    }
    // Past five, the thickest is inside and the rest are round it.
    let inside = (n > 5).then(|| (0..n).max_by(|&a, &b| radii[a].total_cmp(&radii[b]).then(b.cmp(&a))).expect("more than five"));
    let on: Vec<usize> = (0..n).filter(|i| Some(*i) != inside).collect();
    let turn = |r: f64, k: usize| 2. * ((radii[on[k]] + radii[on[(k + 1) % on.len()]]) / (2. * r)).min(1.).asin();
    let widest = on.iter().map(|&i| radii[i]).fold(0., f64::max);
    // No smaller than has room for the two widest that touch, and for the one inside.
    let beside = (0..on.len()).map(|k| 0.5 * (radii[on[k]] + radii[on[(k + 1) % on.len()]])).fold(0., f64::max);
    let (mut lo, mut hi) = (inside.map_or(0., |i| radii[i] + widest).max(beside), 2. * radii.iter().sum::<f64>());
    for _ in 0..80 {
        let r = 0.5 * (lo + hi);
        if (0..on.len()).map(|k| turn(r, k)).sum::<f64>() > TAU { lo = r } else { hi = r }
    }
    let mut at = vec![[0.; 2]; n];
    // Two lie side by side, four square, three and five with a flat side to the face.
    let mut angle = if on.len() == 2 {
        0.
    } else if on.len() % 2 == 1 {
        0.5 * PI
    } else {
        PI / on.len() as f64
    };
    for (k, &i) in on.iter().enumerate() {
        at[i] = [hi * angle.cos(), hi * angle.sin()];
        angle += if on.len() == 2 { PI } else { turn(hi, k).max(0.) };
    }
    (at, hi + widest)
}

/// Every wire's place in a hold, in the order they are given, then the rooms kept in it with their radii, or what is wrong. `turned` keeps how each round bundle
/// was turned where it was first held, so that it is the same all its way.
pub(super) fn pack(hold: &Hold, wires: &[Passing], gap: f64, turned: &mut HashMap<Vec<String>, (usize, bool)>) -> Result<(Vec<Place>, Vec<(Place, f64)>), String> {
    let find = |n: &String| wires.iter().position(|w| w.name == n);
    let mut out: Vec<Option<Place>> = vec![None; wires.len()];
    let mut set = |i: usize, p: Place| match out[i].replace(p) {
        None => Ok(()),
        Some(_) => Err(format!("wire '{}' has two places in it", wires[i].name)),
    };
    for (name, at) in &hold.seats {
        let i = find(name).ok_or_else(|| format!("it has a seat for '{name}', which does not pass it"))?;
        set(i, *at)?;
    }
    let mut rows: Vec<Vec<(Vec<usize>, f64)>> = Vec::new();
    for row in &hold.rows {
        let named = |n: &String| find(n).ok_or_else(|| format!("its rows name '{n}', which does not pass it"));
        let bundle = |of: &Of| match of {
            Of::Room(wide) => Ok((Vec::new(), *wide)),
            Of::Wires(b) if b.is_empty() || b.len() > ROUND => Err(format!("a round bundle in it is of 1 to {ROUND} wires, not {}: say them in rows", b.len())),
            Of::Wires(b) => Ok((b.iter().map(named).collect::<Result<Vec<_>, _>>()?, 0.)),
        };
        rows.push(row.iter().map(bundle).collect::<Result<_, _>>()?);
    }
    let size = |i: usize| stands(wires[i].radius) + 0.5 * gap;
    let loose: Vec<usize> = (0..wires.len()).filter(|&i| !hold.seats.iter().any(|(n, _)| n == wires[i].name)).collect();
    // More than are one round bundle lie about a point in rows, as many as each holds.
    let many = hold.face.is_none() && loose.len() > ROUND;
    let square = || (loose.len() as f64).sqrt().ceil() * 2. * loose.iter().map(|&i| size(i)).fold(0., f64::max) + 1e-9;
    let wide = if many { hold.wide.min(square()) } else { hold.wide };
    if hold.rows.is_empty() && hold.face.is_none() && !loose.is_empty() && !many {
        rows.push(vec![(loose, 0.)]);
    } else if hold.rows.is_empty() {
        // Side by side, in rows as wide as the hold, the first written next to the face.
        let mut across = 0.;
        for i in loose {
            if rows.is_empty() || across + 2. * size(i) > wide {
                rows.push(Vec::new());
                across = 0.;
            }
            across += 2. * size(i);
            rows.last_mut().expect("one was begun").push((vec![i], 0.));
        }
        let side = |b: &(Vec<usize>, f64)| wires[b.0[0]].aside;
        rows.iter_mut().for_each(|row| row.sort_by(|a, b| side(a).total_cmp(&side(b))));
    }
    let mut floor = hold.face.unwrap_or(0.);
    let (mut stand, mut rooms): (Vec<(usize, Place)>, Vec<(Place, f64)>) = (Vec::new(), Vec::new());
    for (row, bundles) in rows.iter().enumerate() {
        let round = |(b, wide): &(Vec<usize>, f64)| if b.is_empty() { (Vec::new(), 0.5 * wide) } else { ring(&b.iter().map(|&i| size(i)).collect::<Vec<_>>()) };
        let rings: Vec<_> = bundles.iter().map(round).collect();
        // As wide as its wires are, without the air between.
        let bare = |(b, wide): &(Vec<usize>, f64)| if b.is_empty() { *wide } else { 2. * ring(&b.iter().map(|&i| wires[i].radius + 0.5 * gap).collect::<Vec<_>>()).1 };
        let across: f64 = bundles.iter().map(bare).sum();
        if across > hold.wide + 1e-9 {
            let of: Vec<String> = bundles.iter().flat_map(|b| &b.0).map(|&i| format!("'{}'", wires[i].name)).collect();
            let of = if of.is_empty() { "room alone".into() } else { of.join(", ") };
            return Err(format!(
                "a row of {of} is {across:.2} mm wide and it has {:.2}: give it another row, (rows ROW ROW ...), or say (wide MM) where it may hang over",
                hold.wide
            ));
        }
        let (mut left, tall) = (-rings.iter().map(|r| r.1).sum::<f64>(), rings.iter().map(|r| 2. * r.1).fold(0., f64::max));
        for ((bundle, _), (at, r)) in bundles.iter().zip(&rings) {
            if bundle.is_empty() {
                rooms.push((Place { at: [left + r, floor + r], row }, *r));
                left += 2. * r;
                continue;
            }
            // Of the ways round and over, the one that leads each wire on from where it comes, as the wire sees it.
            let way = wires[bundle[0]].way;
            let mean = |k: usize| bundle.iter().map(|&i| wires[i].from[k]).sum::<f64>() / bundle.len() as f64;
            let (n, middle) = (bundle.len(), [mean(0), mean(1)]);
            let turn = |(steps, over): (usize, bool), p: [f64; 2]| {
                let (s, c) = (TAU * steps as f64 / if n > 5 { n - 1 } else { n } as f64).sin_cos();
                let q = [c * p[0] - s * p[1], s * p[0] + c * p[1]];
                [if over { -q[0] } else { q[0] }, q[1]]
            };
            let names: Vec<String> = bundle.iter().map(|&i| wires[i].name.to_string()).collect();
            let best = *turned.entry(names).or_insert_with(|| {
                let good = |t: (usize, bool)| {
                    bundle
                        .iter()
                        .zip(at)
                        .map(|(&i, &p)| (i, turn(t, p)))
                        .map(|(i, p)| p[0] * way * (wires[i].from[0] - middle[0]) + p[1] * (wires[i].from[1] - middle[1]))
                        .sum::<f64>()
                };
                let ways = (0..n).flat_map(|k| [(k, false), (k, true)]);
                ways.map(|t| (t, good(t))).fold(((0, false), f64::NEG_INFINITY), |a, b| if b.1 > a.1 + 1e-9 { b } else { a }).0
            });
            for (&i, &p) in bundle.iter().zip(at) {
                let p = turn(best, p);
                stand.push((i, Place { at: [left + r + way * p[0], floor + r + p[1]], row }));
            }
            left += 2. * r;
        }
        floor += tall;
    }
    let down = if hold.face.is_some() { 0. } else { 0.5 * floor };
    for (i, p) in stand {
        set(i, Place { at: [p.at[0], p.at[1] - down], ..p })?;
    }
    let out = out.into_iter().enumerate().map(|(i, p)| p.ok_or_else(|| format!("its rows leave out wire '{}'", wires[i].name))).collect::<Result<Vec<_>, _>>()?;
    for (i, p) in out.iter().enumerate() {
        for (j, q) in out[..i].iter().enumerate() {
            let (apart, need) = ((p.at[0] - q.at[0]).hypot(p.at[1] - q.at[1]), wires[i].radius + wires[j].radius + gap);
            if apart < need {
                return Err(format!("wires '{}' and '{}' are {apart:.2} mm apart in it and need {need:.2}", wires[j].name, wires[i].name));
            }
        }
    }
    rooms.iter_mut().for_each(|(p, _)| p.at[1] -= down);
    Ok((out, rooms))
}

impl Hold {
    pub(super) fn on(&self, p: Place) -> V3 {
        add(self.at, add(scale(self.axes[0], p.at[0]), scale(self.axes[1], p.at[1])))
    }

    /// How far from its place a wire that is alone in it may be, mm: anywhere across it, and down on its face, without the air Ink
    /// leaves there.
    pub(super) fn room(&self, wire: &Given) -> f64 {
        let across = if self.wide.is_finite() { (0.5 * self.wide - wire.kind.radius).max(0.) } else { 0. };
        let air = if self.face.is_some() { stands(wire.kind.radius) - wire.kind.radius + 0.5 * wire.gap } else { 0. };
        across.hypot(air)
    }

    /// A wire's end in it, that goes along its z (1) or back (-1) from here.
    pub(super) fn port(&self, p: Place, way: f64) -> Port {
        Port { point: self.on(p), exit: scale(self.axes[2], way), lead: 0.5 * self.grip, row: self.axes[0] }
    }

    /// Which way along its z a wire goes that comes from `a` and goes on to `b`; else whether it comes from the very
    /// side it goes on to, or square to it.
    pub(super) fn way(&self, a: V3, b: V3) -> Result<f64, bool> {
        super::wired::through_hold(self.at, self.axes[2], a, b)
    }

    /// A point as it is seen across it.
    pub(super) fn seen(&self, p: V3) -> [f64; 2] {
        let d = sub(p, self.at);
        [dot(d, self.axes[0]), dot(d, self.axes[1])]
    }
}

/// A loose wire as a model gives it.
#[derive(Clone)]
pub(super) struct Given {
    /// Its name as it is said, and as it was given.
    pub(super) name: String,
    pub(super) called: String,
    /// What of it the model fixes (`Ask::fixed`).
    pub(super) fixed: Fixed,
    pub(super) stock: String,
    /// The terminals it is on, where they have names.
    pub(super) on: [String; 2],
    /// What of it lies elsewhere, mm and where; and the wire this is a stretch of, if it is one, with which of how many.
    pub(super) also: Vec<(f64, String)>,
    pub(super) whole: (String, [f64; 2]),
    pub(super) look: Option<Value>,
    pub(super) ends: [(Port, [[NodeId; 3]; 3]); 2],
    pub(super) kind: loose::Kind,
    /// How far it is kept from all else, mm.
    pub(super) gap: f64,
    /// The parts it goes between: where nothing holds it, it settles with those that go there too, and goes round the others.
    pub(super) between: [String; 2],
    /// Its stretches from hold to hold, and the holds between them.
    pub(super) legs: Vec<Leg>,
    pub(super) through: Vec<usize>,
    /// What its first and last stretch come out of (`Loose::enters`).
    pub(super) enters: Vec<(usize, f64)>,
    /// All of the part that a bare end of it is on.
    pub(super) part: [Vec<usize>; 2],
}

/// A stretch of a wire, between its ends and the holds that part it.
#[derive(Clone, Default)]
pub(super) struct Leg {
    pub(super) stops: Vec<loose::Stop>,
    pub(super) cut: Option<loose::Cut>,
    /// An exact cut for this leg alone, independent of the rest of the wire.
    pub(super) stretch: Option<f64>,
    /// From a wire's end to its first hold, or end to end, with nothing said: as little spare as it comes to rest with.
    pub(super) eased: bool,
    /// It has an end on nothing, a jacket's: drawn, or longer where it needs to be.
    pub(super) bare: bool,
    /// It is to be drawn straight.
    pub(super) tight: bool,
}

impl Leg {
    /// How it is cut from one end to the other, or first tried where nothing is said.
    fn first(&self, a: Port, b: Port, bend: f64) -> loose::Cut {
        self.cut.unwrap_or_else(|| match self.stretch {
            _ if self.tight => straight(a, b),
            Some(mm) => loose::Cut::To(mm),
            None if self.eased => neat(a, b, bend),
            None => loose::Cut::Drawn(DRAWN[0]),
        })
    }
}

/// All that settles: the wires, the holds and what those are drawn as, each wire's place in each, and the parts.
#[derive(Clone)]
pub(super) struct Loom {
    pub(super) wires: Vec<Given>,
    pub(super) holds: Vec<Hold>,
    pub(super) solids: Vec<Solid>,
    pub(super) places: Places,
    pub(super) nodes: Vec<NodeId>,
    /// How far wires laid before, which are some of those, ask to be kept from.
    pub(super) asked: HashMap<NodeId, f64>,
    pub(super) ctx: Ctx,
    pub(super) down: V3,
    /// Whether each is laid or refused by itself (`(wiring ...)`); else the first refusal is the load's.
    pub(super) each: bool,
    /// Those that have no place in a hold: they are not laid.
    pub(super) out: Vec<bool>,
}

/// A wire as it lies, end to end, and the solid it is drawn as. Where something of it was refused, why, and it is a guess.
pub(crate) struct Lay {
    pub(crate) clamped: Vec<loose::Clamped>,
    pub(crate) path: Vec<Piece>,
    pub(crate) node: NodeId,
    pub(crate) refused: Vec<Unlaid>,
    /// How much longer it is to be, mm, where it was tried and lies so.
    pub(crate) lacks: Option<f64>,
    pub(crate) faced: bool,
}

/// How far aside of the second the first of two wires stands in a hold, along its x. They go on side by side from hold to hold
/// till they part, there and back, and in every hold on that way they stand as they do where they part. So they cross
/// between no two holds, and where their ends say different sides, once: past the hold where they part less. It ends: no wire
/// goes through a hold twice, so each step is one hold further along both.
fn beside(wires: &[Given], holds: &[Hold], ways: &HashMap<(usize, usize), f64>, sides: &HashMap<(usize, usize), f64>, h: usize, two: [usize; 2]) -> f64 {
    // The angle they part at, going out along this hold's z or against it.
    let parts = |out: f64| {
        let (mut at, mut along) = (h, out);
        loop {
            let hold = &holds[at];
            let [a, b] = two.map(|w| {
                let (wire, way) = (&wires[w], ways[&(at, w)] * along);
                let k = wire.through.iter().position(|t| *t == at).expect("it goes through it");
                let (leg, next) = if way > 0. { (&wire.legs[k + 1], wire.through.get(k + 1)) } else { (&wire.legs[k], k.checked_sub(1).map(|k| &wire.through[k])) };
                let stop = if way > 0. { leg.stops.first() } else { leg.stops.last() };
                let next = next.filter(|_| stop.is_none()).copied();
                let point = stop.map(stand).or(next.map(|n| holds[n].at)).unwrap_or_else(|| {
                    let end = wire.ends[usize::from(way > 0.)].0;
                    add(end.point, scale(end.exit, end.lead))
                });
                let goes = sub(point, hold.at);
                (dot(goes, hold.axes[0]).atan2(along * dot(goes, hold.axes[2])), next.map(|n| (n, way * ways[&(n, w)])))
            });
            if a.1.is_none() || a.1 != b.1 {
                return (a.0 - b.0) * sides[&(at, two[0])] * sides[&(h, two[0])];
            }
            (at, along) = a.1.expect("they go on");
        }
    };
    let apart = parts(1.) + parts(-1.);
    if apart.abs() > 1e-6 { apart } else { 0. }
}

/// Whether what is right of the first hold's middle, seen along its z, is left of the next one's: where the second holds the wires
/// from their other side, and not only a quarter turn round. The first's x is brought along as the line between them turns, without
/// twist.
fn turned_over(holds: [&Hold; 2], ways: [f64; 2]) -> bool {
    let [from, to] = [0, 1].map(|i| scale(holds[i].axes[2], ways[i]));
    let (x, axis, c) = (holds[0].axes[0], cross(from, to), dot(from, to));
    let once = cross(axis, x);
    let came = add(add(x, once), scale(cross(axis, once), 1. / (1. + c).max(0.01)));
    c > -0.99 && dot(came, holds[1].axes[0]) * ways[0] * ways[1] < -FRAC_1_SQRT_2
}

/// What was put wrong before the stretches settled, and is known now.
enum Again {
    /// A tie, and which stretch of its first wire it is on.
    Tie(usize, usize),
    /// Looms, as `jobs` tells them apart, whose rows find no rest all at once: each row settles on those before it.
    Rows(Vec<[usize; 3]>),
    /// A stretch that finds no rest among the others: it is laid before them, and they go round it.
    First(usize),
    /// Two that each stand in the other's way, whichever is laid first: they settle together.
    Together(usize, usize),
}

/// How the stretches are put, as `Again` has said it so far.
#[derive(Default)]
struct Put {
    /// Which stretch of its first wire each tie is on.
    on: Vec<usize>,
    by_row: Vec<[usize; 3]>,
    /// The latest goes before the others.
    first: Vec<usize>,
    together: Vec<Vec<usize>>,
}

/// What an obstacle past the parts is: a stretch laid before, or a hold's or a tie's solid.
enum Whose {
    Stretch(usize),
    Solid(usize),
}

impl Loom {
    /// Where stretch k of wire w begins and ends.
    fn ends(&self, w: usize, k: usize) -> [Port; 2] {
        let wire = &self.wires[w];
        let port = |h: usize, on: f64| {
            // (One without a place there is drawn through its middle.)
            let (place, way) = self.places.get(&(h, w)).copied().unwrap_or((Place { at: [0.; 2], row: 0 }, 1.));
            self.holds[h].port(place, way * on)
        };
        let [mut a, mut b] = [if k == 0 { wire.ends[0].0 } else { port(wire.through[k - 1], 1.0) }, wire.through.get(k).map_or(wire.ends[1].0, |&h| port(h, -1.0))];
        // Two that face each other nearer than they go straight for are straight all the way: that far, each its share.
        let far = norm(sub(b.point, a.point));
        if wire.legs[k].stops.is_empty() && a.lead + b.lead > far && loose::in_line(Port { lead: 0., ..a }, Port { lead: 0., ..b }) {
            let share = far / (a.lead + b.lead);
            (a.lead, b.lead) = (a.lead * share, b.lead * share);
        }
        [a, b]
    }

    fn way(&self, w: usize, k: usize) -> Vec<V3> {
        let [a, b] = self.ends(w, k);
        way(a, &self.wires[w].legs[k].stops, b)
    }

    /// About how long each stretch of a wire is, before it is laid.
    fn about(&self, w: usize) -> Vec<f64> {
        let wire = &self.wires[w];
        let said = |k: usize| match wire.legs[k].cut {
            Some(loose::Cut::Spare(mm) | loose::Cut::Drawn(mm)) => mm,
            _ => 0.,
        };
        let mut out: Vec<f64> = (0..wire.legs.len()).map(|k| wire.legs[k].stretch.unwrap_or_else(|| long(&self.way(w, k)) + said(k))).collect();
        let whole = |k: usize| if let Some(loose::Cut::To(l)) = wire.legs[k].cut { Some((k, l)) } else { None };
        if let Some((k, l)) = (0..out.len()).find_map(whole) {
            out[k] += (l - out.iter().sum::<f64>()).max(0.);
        }
        out
    }

    /// Which stretch of a wire is about so far along it.
    fn stretch_at(&self, w: usize, mm: f64) -> usize {
        let (about, mut far) = (self.about(w), 0.);
        about[..about.len() - 1]
            .iter()
            .take_while(|l| {
                far += **l;
                far <= mm
            })
            .count()
    }
}

/// By (hold, wire): the wire's place there, and which way along the hold's z it goes.
pub(super) type Places = std::collections::BTreeMap<(usize, usize), (Place, f64)>;

impl Given {
    /// Its name, with which stretch of it where it has several.
    fn stretch(&self, k: usize, holds: &[Hold]) -> String {
        if self.through.is_empty() {
            return self.name.clone();
        }
        let from = if k == 0 { "its start" } else { &holds[self.through[k - 1]].name };
        let to = self.through.get(k).map_or("its end", |&h| &holds[h].name);
        format!("{}, from {from} to {to},", self.name)
    }

    /// What an end of its stretch `k` is, 0 the one it starts from.
    fn its_end(&self, k: usize, end: usize, holds: &[Hold]) -> String {
        match (k + end).checked_sub(1).and_then(|h| self.through.get(h)) {
            Some(&h) => holds[h].name.clone(),
            None if self.on[end].is_empty() => format!("its {} end", ["first", "last"][end]),
            None => format!("its end at {}", self.on[end]),
        }
    }
}

/// Where a stop stands.
fn stand(s: &loose::Stop) -> V3 {
    match *s {
        loose::Stop::Via(p) | loose::Stop::Clip(p, _) => p,
    }
}

/// The points a stretch is laid through, end to end.
fn way(a: Port, stops: &[loose::Stop], b: Port) -> Vec<V3> {
    std::iter::once(a.point).chain(stops.iter().map(stand)).chain([b.point]).collect()
}

/// The point so far along a way.
fn point_on(way: &[V3], mut mm: f64) -> V3 {
    for s in way.windows(2) {
        let l = norm(sub(s[1], s[0]));
        if mm < l {
            return add(s[0], scale(sub(s[1], s[0]), mm.max(0.) / l));
        }
        mm -= l;
    }
    way[way.len() - 1]
}

fn long(way: &[V3]) -> f64 {
    way.windows(2).map(|p| norm(sub(p[1], p[0]))).sum()
}

/// The room a stretch has: as far aside as its length lets it hang, and some bends more.
fn room(through: &[V3], length: loose::Cut, bend: f64) -> [I; 3] {
    let far = long(through);
    let more = match length {
        loose::Cut::To(l) => 0.5 * (l - far).max(0.0),
        loose::Cut::Spare(mm) | loose::Cut::Drawn(mm) => 0.3 * far + mm,
    } + 3.0 * bend;
    let most = |i: usize, of: fn(f64, f64) -> f64, from: f64| through.iter().map(|p| p[i]).fold(from, of);
    std::array::from_fn(|i| I::new(most(i, f64::min, f64::INFINITY) - more, most(i, f64::max, f64::NEG_INFINITY) + more))
}

/// A smooth run from `a`, leaving along `out`, to `b`, coming in along `into`: a turn at each end and a line between, as
/// near `long` as those can be, and no turn begun nearer its end than `least` or a fifth of the way.
fn bend((a, out): (V3, V3), (b, into): (V3, V3), long: f64, least: f64) -> Vec<Piece> {
    let (way, both) = (sub(b, a), add(out, into));
    // The turns' corners lie as far along each end's way; at most so far that no line is left, where they are twice that apart.
    let (square, half) = (2. * (1. - dot(out, into)), dot(way, both));
    let most = if square > 1e-9 { ((half * half + square * dot(way, way)).sqrt() - half) / square } else { dot(way, way) / (2. * half).max(1e-9) };
    let most = most.min(4. * norm(way));
    let turn = |from: V3, along: V3, to: V3| {
        let chord = sub(to, from);
        let turn = 2. * norm(cross(along, chord)).atan2(dot(along, chord));
        let arc = direction(cross(along, chord)).filter(|_| turn > 1e-3).map(|axis| {
            let radius = 0.5 * norm(chord) / (0.5 * turn).sin();
            (add(from, scale(cross(axis, along), radius)), axis, radius, turn)
        });
        Piece { a: from, b: to, arc }
    };
    let run = |far: f64| {
        let (first, last) = (add(a, scale(out, far)), sub(b, scale(into, far)));
        let on = scale(direction(sub(last, first)).unwrap_or(out), far.min(0.5 * norm(sub(last, first))));
        let (from, to) = (add(first, on), sub(last, on));
        let back = turn(b, scale(into, -1.), to);
        let end = Piece { a: to, b, arc: back.arc.map(|(c, axis, r, turn)| (c, scale(axis, -1.), r, turn)) };
        [turn(a, out, from), Piece { a: from, b: to, arc: None }, end]
    };
    let (mut low, mut high) = (least.max(0.2 * norm(way)).min(most), most);
    if run(high).iter().map(|p| p.length()).sum::<f64>() > long {
        for _ in 0..20 {
            let far = 0.5 * (low + high);
            *(if run(far).iter().map(|p| p.length()).sum::<f64>() > long { &mut high } else { &mut low }) = far;
        }
    }
    run(high).into_iter().filter(|p| p.length() > 1e-9).collect()
}

/// About where wires come to rest, for a picture until it is known: held by their ends, holds, stops and ties, and as
/// deep between those as their spare lets them hang. What is in the way is not asked.
fn guess_of(bunch: &Bunch) -> loose::Settled {
    // Where each is held, and which way it runs there where that is said.
    let mut held: Vec<Vec<(V3, Option<V3>)>> = Vec::new();
    for l in &bunch.wires {
        let free = |p: Port, way: f64| (add(p.point, scale(p.exit, p.lead)), Some(scale(p.exit, way)));
        let stop = |s: &loose::Stop| (stand(s), if let loose::Stop::Clip(_, along) = s { Some(*along) } else { None });
        held.push(std::iter::once(free(l.a, 1.)).chain(l.stops.iter().map(stop)).chain([free(l.b, -1.)]).collect());
    }
    let mut ties = Vec::new();
    for t in &bunch.ties {
        let points = |held: &[(V3, Option<V3>)]| held.iter().map(|h| h.0).collect::<Vec<V3>>();
        let first = &points(&held[t.wires[0]]);
        let at = t.at.unwrap_or_else(|mm| point_on(first, mm - bunch.wires[t.wires[0]].a.lead));
        let run = |way: &[V3]| (0..way.len() - 1).min_by(|&i, &j| from_segment(at, way[i], way[i + 1]).total_cmp(&from_segment(at, way[j], way[j + 1]))).expect("two ends");
        let on = run(first);
        let along = direction(sub(first[on + 1], first[on])).unwrap_or(bunch.down);
        let across = direction(cross(along, bunch.down)).unwrap_or_else(|| unit(cross(along, if along[0].abs() < 0.5 { [1., 0., 0.] } else { [0., 1., 0.] })));
        let up = cross(across, along);
        let sizes: Vec<f64> = t.wires.iter().map(|&w| stands(bunch.wires[w].kind.radius) + 0.5 * bunch.gap).collect();
        let (places, radius) = ring(&sizes);
        for (&w, p) in t.wires.iter().zip(places) {
            let on = run(&points(&held[w]));
            held[w].insert(on + 1, (add(at, add(scale(across, p[0]), scale(up, p[1]))), Some(along)));
        }
        ties.push(loose::Tied { at, along, across, radius });
    }
    let hang = |(l, way): (&loose::Loose, Vec<(V3, Option<V3>)>)| {
        let far: f64 = way.windows(2).map(|r| norm(sub(r[1].0, r[0].0))).sum();
        let spare = match l.length {
            loose::Cut::To(whole) => whole - far - l.a.lead - l.b.lead,
            loose::Cut::Spare(mm) | loose::Cut::Drawn(mm) => mm,
        };
        // Which way it runs through each: as said, that way round it goes on in; else from the one before to the next.
        let runs = |i: usize| {
            let on = direction(sub(way[(i + 1).min(way.len() - 1)].0, way[i.saturating_sub(1)].0)).unwrap_or(bunch.down);
            way[i].1.map_or(on, |said| if i > 0 && i + 1 < way.len() && dot(said, on) < 0. { scale(said, -1.) } else { said })
        };
        let ends = |a, b| Piece { a, b, arc: None };
        let mut path = vec![ends(l.a.point, way[0].0)];
        for (i, run) in way.windows(2).enumerate() {
            let (a, b) = ((run[0].0, runs(i)), (run[1].0, runs(i + 1)));
            let chord = sub(b.0, a.0);
            let long = norm(chord) * (1. + spare.max(0.) / far.max(1e-9));
            let straight = bend(a, b, long, l.kind.bend);
            let more = long - straight.iter().map(|p| p.length()).sum::<f64>();
            let below = sub(bunch.down, scale(chord, dot(bunch.down, chord) / dot(chord, chord).max(1e-300)));
            // A shallow belly is longer than its chord by its depth's square, times 8/3 over the chord.
            let deep = (0.375 * more.max(0.) * norm(chord)).sqrt().min(0.5 * norm(chord));
            match direction(below).filter(|_| deep > 0.05 * norm(chord) && norm(below) > 0.1) {
                Some(below) => {
                    let lowest = (add(mid(a.0, b.0), scale(below, deep)), unit(chord));
                    path.extend(bend(a, lowest, 0.5 * long, l.kind.bend));
                    path.extend(bend(lowest, b, 0.5 * long, l.kind.bend));
                }
                None => path.extend(straight),
            }
        }
        path.push(ends(way[way.len() - 1].0, l.b.point));
        path.retain(|p| norm(sub(p.b, p.a)) > 1e-6);
        path
    };
    let mut paths: Vec<Vec<Piece>> = bunch.wires.iter().zip(held).map(hang).collect();
    for p in paths.iter_mut().flatten() {
        (p.a, p.b) = (p.a.map(marked), p.b.map(marked));
        p.arc = p.arc.map(|(centre, axis, r, turn)| (centre.map(marked), axis, marked(r), marked(turn)));
    }
    for t in &mut ties {
        (t.at, t.radius) = (t.at.map(marked), marked(t.radius));
    }
    loose::Settled { paths, ties, clamped: None }
}

/// What nobody has laid yet, as a body: nothing, and known for a guess.
pub(crate) fn unlaid() -> f64 {
    marked(1.)
}

/// A number of a guess, known as one by its last bits: which moves it by 6e-8 of itself at most.
pub(super) fn marked(x: f64) -> f64 {
    const LAST: u64 = (1 << 28) - 1;
    if x == 0. { x } else { f64::from_bits(x.to_bits() & !LAST | 0x9e3_779b) }
}

/// The rooms a job is tried in, the last of them everywhere.
const TRIES: usize = 4;

pub(super) fn hull(a: [I; 3], b: [I; 3]) -> [I; 3] {
    std::array::from_fn(|k| ink_core::interval::hull(a[k], b[k]))
}

fn wider(r: [I; 3], by: f64) -> [I; 3] {
    r.map(|i| I::new(i.lo - by, i.hi + by))
}

/// From point to point.
fn point_to_point(way: &[V3]) -> Vec<Piece> {
    way.windows(2).map(|p| Piece { a: p[0], b: p[1], arc: None }).filter(|p| p.length() > 1e-6).collect()
}

/// How far a point is from a segment.
fn from_segment(p: V3, a: V3, b: V3) -> f64 {
    let d = sub(b, a);
    let t = (dot(sub(p, a), d) / dot(d, d).max(1e-300)).clamp(0., 1.);
    norm(sub(p, add(a, scale(d, t))))
}

/// Stretches that settle together, in the order they are first met: those of one key, which says the two holds they are
/// between, the side of the one, or which of those in no hold have room to meet, and the row; and what a tie draws together. The rest lie on those before them.
pub(super) fn jobs<K: PartialEq>(keys: &[K], ties: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut of: Vec<usize> = (0..keys.len()).map(|i| keys.iter().position(|k| *k == keys[i]).expect("its own")).collect();
    for tie in ties {
        let first = tie.iter().map(|&i| of[i]).min().unwrap_or(0);
        let drawn: Vec<usize> = tie.iter().map(|&i| of[i]).collect();
        of.iter_mut().filter(|o| drawn.contains(o)).for_each(|o| *o = first);
    }
    let mut out: Vec<Vec<usize>> = Vec::new();
    let mut seen: Vec<usize> = Vec::new();
    for (i, o) in of.iter().enumerate() {
        match seen.iter().position(|s| s == o) {
            Some(k) => out[k].push(i),
            None => {
                seen.push(*o);
                out.push(vec![i]);
            }
        }
    }
    out
}

impl Doc {
    /// A hold as std writes it, (FRAME GRIP OPTIONS): the same one again wherever a wire names it.
    pub(super) fn route_hold(&mut self, e: &Sexp, parts: &[Value], holds: &mut Vec<Hold>) -> R<usize> {
        let [frame, grip, options] = parts else { return Err(self.err(e, "a hold is (hold FRAME GRIP option ...)")) };
        let Value::Vec(frame) = frame else { return Err(self.err(e, "a hold is (hold FRAME GRIP option ...)")) };
        let mut axes = [[0.0; 3]; 4];
        for (axis, v) in axes.iter_mut().zip(frame.iter()) {
            *axis = self.route_vector(e, v)?;
        }
        let [at, x, y, z] = axes;
        let mut hold = Hold {
            name: String::new(),
            drawn: String::new(),
            at,
            axes: [unit(x), unit(y), unit(z)],
            grip: self.route_number(e, grip)?,
            grips: true,
            face: None,
            wide: f64::INFINITY,
            rows: Vec::new(),
            seats: Vec::new(),
            deck: Vec::new(),
        };
        for (tag, parts) in self.route_tagged(e, options)? {
            match (tag.as_str(), parts.as_slice()) {
                ("called", [Value::Str(n)]) => hold.name = format!("hold '{n}'"),
                ("drawn", [Value::Str(kind)]) => hold.drawn = kind.clone(),
                ("on-face", [mm]) => hold.face = Some(self.route_number(e, mm)?),
                ("wide", [mm]) => hold.wide = self.route_number(e, mm)?,
                ("rows", rows) if !rows.is_empty() && hold.rows.is_empty() => {
                    for row in rows {
                        let Value::Vec(row) = row else {
                            return Err(self.err(e, "(rows ROW ...) takes lists of wires' names, one a row from the face out; a list in a row is a round bundle"));
                        };
                        let named = |v: &Value| if let Value::Str(n) = v { Some(n.clone()) } else { None };
                        let bundle = |v: &Value| match v {
                            Value::Vec(of) => of.iter().map(named).collect::<Option<Vec<_>>>().map(Of::Wires),
                            Value::Str(n) => Some(Of::Wires(vec![n.clone()])),
                            wide => self.route_number(e, wide).ok().filter(|w| *w > 0.0).map(Of::Room),
                        };
                        let Some(row) = row.iter().map(bundle).collect() else {
                            return Err(self.err(e, "a row of a hold is wires' names, lists of them for round bundles, or a number for room kept that wide"));
                        };
                        hold.rows.push(row);
                    }
                }
                ("seat", [Value::Str(n), x, y]) => hold.seats.push((n.clone(), Place { at: [self.route_number(e, x)?, self.route_number(e, y)?], row: 0 })),
                _ => {
                    return Err(self.err_hint(
                        e,
                        format!("a hold: '{tag}' is no option of it, or takes something else"),
                        Some("(rows ROW ...), (seat NAME X Y), (on-face MM), (wide MM), (called NAME)".into()),
                    ));
                }
            }
        }
        if !(hold.grip > 0.0) {
            return Err(self.err(e, "a hold grips a wire over some length: (hold FRAME GRIP option ...), GRIP over 0 mm"));
        }
        if let Some(k) = holds.iter().position(|h| h.at == hold.at && h.axes == hold.axes) {
            if hold.name.is_empty() {
                hold.name = holds[k].name.clone();
            }
            if holds[k] != hold {
                return Err(self.err_hint(
                    e,
                    format!("two different holds stand in one place, {}", holds[k].name),
                    Some("give one hold the name of a (def ...) and write that among every wire's options that goes through it".into()),
                ));
            }
            return Ok(k);
        }
        if hold.name.is_empty() {
            hold.name = format!("the hold at ({:.1}, {:.1}, {:.1})", at[0], at[1], at[2]);
        }
        holds.push(hold);
        Ok(holds.len() - 1)
    }

    /// Every wire's place in every hold it goes through, and which way it goes there, by (hold, wire); and the rooms each hold keeps.
    /// Those that are `out` pass no hold. Else a wire that has no place in one, and why.
    #[allow(clippy::type_complexity)]
    pub(super) fn route_places(&self, e: &Sexp, wires: &[Given], holds: &[Hold], out_of: &[bool]) -> Result<(Places, Vec<Vec<(Place, f64)>>), (usize, InkError)> {
        let mut through: Vec<Vec<(usize, f64, [f64; 2])>> = Vec::new();
        for (h, hold) in holds.iter().enumerate() {
            let mut here = Vec::new();
            for (w, wire) in wires.iter().enumerate().filter(|(w, _)| !out_of[*w]) {
                let Some(k) = wire.through.iter().position(|t| *t == h) else { continue };
                let end = |i: usize| add(wire.ends[i].0.point, scale(wire.ends[i].0.exit, wire.ends[i].0.lead));
                let before = wire.legs[k].stops.last().map(stand).unwrap_or_else(|| if k == 0 { end(0) } else { holds[wire.through[k - 1]].at });
                let after = wire.legs[k + 1].stops.first().map(stand).unwrap_or_else(|| wire.through.get(k + 1).map_or_else(|| end(1), |&n| holds[n].at));
                let way = hold.way(before, after).map_err(|back| {
                    let (what, hint) = if back {
                        (
                            "from the side it goes on to: which way it goes through is not told",
                            "write its holds in the order it meets them, or, where it does turn back, say how with (via X Y Z)",
                        )
                    } else {
                        (
                            "and leaves it square to it: which way it goes through is not told",
                            "turn the hold so that its z runs along the wire, or lay the wire in or out of it with (via X Y Z)",
                        )
                    };
                    (w, self.err_hint(e, format!("loose wire {} comes to {} {what}", wire.name, hold.name), Some(hint.into())))
                })?;
                here.push((w, way, hold.seen(before)));
            }
            through.push(here);
        }
        let ways: HashMap<(usize, usize), f64> = through.iter().enumerate().flat_map(|(h, here)| here.iter().map(move |t| ((h, t.0), t.1))).collect();
        // `sides`: which way a hold's x goes for each wire in it, as seen from the wire's first hold.
        let placed = |sides: &HashMap<(usize, usize), f64>| {
            let mut turned = HashMap::new();
            let (mut out, mut rooms) = (Places::new(), Vec::new());
            for (h, (hold, here)) in holds.iter().zip(&through).enumerate() {
                // Past those it stands beside. Of as many, and where nothing tells two apart, as they are given, seen along them.
                let written = |w: usize| w as f64 * sides[&(h, w)];
                let past = |w: usize| {
                    let of = |o: usize| match beside(wires, holds, &ways, sides, h, [w, o]) {
                        0. => written(w) - written(o),
                        apart => apart,
                    };
                    here.iter().filter(|o| o.0 != w).map(|o| of(o.0).signum()).sum::<f64>() + 1e-6 * written(w)
                };
                let (on, passing): (Vec<usize>, Vec<_>) =
                    here.iter().map(|&(w, way, from)| (w, Passing { name: &wires[w].called, radius: wires[w].kind.radius, way, from, aside: past(w) })).unzip();
                let gap = on.iter().map(|&w| wires[w].gap).fold(0., f64::max);
                // (Where they are too many it is the last that has no place: the thinnest, as they are laid.)
                let last = on.last().copied().unwrap_or(0);
                let (places, kept) = pack(hold, &passing, gap, &mut turned).map_err(|m| (last, self.err(e, format!("{}: {m}", hold.name))))?;
                out.extend(on.into_iter().zip(places).zip(&passing).map(|((w, p), by)| ((h, w), (p, by.way))));
                rooms.push(kept);
            }
            Ok((out, rooms))
        };
        let first = placed(&ways)?;
        // Those that go on in one row to a hold on their other side stay a row, laid over. More rows than one turn over as a
        // whole on the way, for the first of them is next to what holds them there too. `pack` fills its rows in the
        // order the wires are given and only then looks at sides, so these are the rows of the second round too: no third.
        let row = |h: usize, w: usize| first.0[&(h, w)].0.row;
        let mut over = ways.clone();
        for (w, wire) in wires.iter().enumerate().filter(|(w, _)| !out_of[*w]) {
            let mut side = 1.;
            for on in wire.through.windows(2) {
                let with = |o: &usize| !out_of[*o] && wires[*o].through.windows(2).any(|t| t == on || [t[1], t[0]] == *on);
                let one_row = (0..wires.len()).filter(with).all(|o| on.iter().all(|&h| row(h, o) == row(h, w)));
                if one_row && turned_over([&holds[on[0]], &holds[on[1]]], [ways[&(on[0], w)], ways[&(on[1], w)]]) {
                    side = -side;
                }
                over.insert((on[1], w), side * ways[&(on[1], w)]);
            }
        }
        if over == ways { Ok(first) } else { placed(&over) }
    }

    /// Settle every wire, by its stretches, and the ties: none for one round wires that were refused.
    pub(super) fn route_settled(&mut self, e: &Sexp, all: &Arc<Loom>, ties: &[loose::Tie]) -> R<(Vec<Lay>, Vec<Option<loose::Tied>>)> {
        // Which stretch of its first wire a tie so far along it is on is known once those before are cut: guessed, and seen to.
        let on = ties.iter().map(|t| t.at.err().map_or(0, |mm| all.stretch_at(t.wires[0], mm))).collect();
        let mut put = Put { on, ..Put::default() };
        let _beside = self.source.as_ref().filter(|_| !self.may_guess()).and_then(|s| s.ahead.as_ref()).map(ahead::Beside::new);
        for _ in 0..=4 * all.wires.iter().map(|w| w.legs.len()).sum::<usize>() {
            // (What settled before what was put wrong is kept.)
            match self.route_stretches(e, all, ties, &put)? {
                Ok(done) => return Ok(done),
                Err(Again::Tie(tie, stretch)) => put.on[tie] = stretch,
                Err(Again::Rows(looms)) => put.by_row.extend(looms),
                Err(Again::First(stretch)) => put.first.push(stretch),
                Err(Again::Together(one, other)) => put.together.push(vec![one, other]),
            }
        }
        Err(self.err_hint(e, "a tie so far along a loose wire stands now in one stretch of it, now in the next", Some("say where it stands instead: (tied-at WIRES FRAME)".into())))
    }

    /// Those that belong together settle together, each such job on the wires of those before it: a loom all at once, as it
    /// is laid in one pull, or if it is one of `by_row` row by row, or those that are put together, and what is put
    /// first before all else. Or what is to be put otherwise than that.
    fn route_stretches(&mut self, e: &Sexp, all: &Arc<Loom>, ties: &[loose::Tie], put: &Put) -> R<Result<(Vec<Lay>, Vec<Option<loose::Tied>>), Again>> {
        let Put { on, by_row, first: put_first, together } = put;
        let Loom { wires, holds, solids, places, nodes: parts, asked, ctx, down, .. } = &**all;
        let down = *down;
        const FREE: usize = usize::MAX;
        // Every stretch, wire by wire: which it is, between which holds, on which side of the only one, and in what row there.
        let mut legs: Vec<(usize, usize)> = Vec::new();
        let (mut looms, mut rows): (Vec<[usize; 3]>, Vec<usize>) = (Vec::new(), Vec::new());
        for (w, wire) in wires.iter().enumerate() {
            for k in 0..wire.legs.len() {
                let (from, to) = (if k == 0 { FREE } else { wire.through[k - 1] }, wire.through.get(k).copied().unwrap_or(FREE));
                let at = places.get(&(if from == FREE { to } else { from }, w));
                let ahead = from != to && (from == FREE || to == FREE) && at.is_some_and(|p| (p.1 > 0.0) == (to == FREE));
                legs.push((w, k));
                looms.push([from.min(to), from.max(to), ahead as usize]);
                rows.push(at.map_or(0, |p| p.0.row));
            }
        }
        // Those that nothing holds belong together where they go between the same two parts and have room to meet as they are
        // first cut. Another may come near, and one cut longer too: jobs are laid one after another, so one goes round the other.
        let bare: Vec<usize> = (0..legs.len()).filter(|&i| looms[i][0] == FREE).collect();
        let roomy = |&i: &usize| {
            let (wire, [a, b]) = (&wires[legs[i].0], all.ends(legs[i].0, 0));
            wider(room(&all.way(legs[i].0, 0), wire.legs[0].first(a, b, wire.kind.bend), wire.kind.bend), wire.kind.radius + wire.gap)
        };
        let rooms: Vec<[I; 3]> = bare.iter().map(roomy).collect();
        for (n, &i) in bare.iter().enumerate() {
            let met: Vec<usize> = (0..n).filter(|&m| wires[legs[bare[m]].0].between == wires[legs[i].0].between && meet(&rooms[m], &rooms[n])).map(|m| looms[bare[m]][2]).collect();
            for &j in &bare[..=n] {
                if met.contains(&looms[j][2]) || j == i {
                    looms[j][2] = met.iter().copied().min().unwrap_or(i);
                }
            }
        }
        let keys: Vec<([usize; 3], usize)> = looms.iter().zip(&rows).map(|(loom, row)| (*loom, if by_row.contains(loom) { *row } else { 0 })).collect();
        let at_once = |i: &usize| (0..legs.len()).any(|j| keys[j] == keys[*i] && rows[j] != rows[*i]);
        let ends = |(w, k): (usize, usize)| all.ends(w, k);
        let by_way = |(w, k): (usize, usize)| all.way(w, k);
        // A tie is on the stretch of each wire that comes nearest where it stands.
        let drawn: Vec<Vec<usize>> = ties
            .iter()
            .zip(on)
            .map(|(t, &on)| {
                let at = t.at.unwrap_or_else(|mm| point_on(&all.way(t.wires[0], on), mm - all.about(t.wires[0])[..on].iter().sum::<f64>()));
                let far = |i: usize| all.way(legs[i].0, legs[i].1).windows(2).map(|s| from_segment(at, s[0], s[1])).fold(f64::INFINITY, f64::min);
                let nearest = |w: usize| (0..legs.len()).filter(|&i| legs[i].0 == w).min_by(|&a, &b| far(a).total_cmp(&far(b))).expect("a wire has a stretch");
                let first = |w: usize| legs.iter().position(|l| *l == (w, on)).expect("its stretch");
                t.wires.iter().enumerate().map(|(i, &w)| if i == 0 && t.at.is_err() { first(w) } else { nearest(w) }).collect()
            })
            .collect();
        let drawn_in: Vec<Vec<usize>> = drawn.iter().chain(together).cloned().collect();
        let mut left = jobs(&keys, &drawn_in);
        // What is refused lies nowhere: it is in nothing's way, and what is as long as it leaves, or tied to it, waits with it.
        let mut refused: Vec<Option<Vec<Piece>>> = (0..legs.len()).map(|i| all.out[legs[i].0].then(|| point_to_point(&by_way(legs[i])))).collect();
        // A refusal affects the order immediately. Trying changes to explain it can wait
        // until that order stands. Remember its place among the other reports on each wire.
        enum Reason {
            Known(Unlaid),
            Pending { report: usize, leg: usize },
        }
        let mut told: Vec<Vec<Reason>> = wires.iter().map(|_| Vec::new()).collect();
        let mut pending = Vec::new();
        // How far from where Ink put it a wire may be in a hold: among others anywhere, and alone where it is wide and on its face.
        let roams = |h: usize, w: usize| if wires.iter().enumerate().any(|(o, wire)| o != w && wire.through.contains(&h)) { f64::INFINITY } else { holds[h].room(&wires[w]) };
        // A stretch by itself: from where to where, and what the model fixes of that.
        let stretch = |i: usize, most: Option<f64>, exact: bool| {
            let ((w, k), [a, b]) = (legs[i], ends(legs[i]));
            let wire = &wires[w];
            let holds_of = [k.checked_sub(1).map(|k| wire.through[k]), wire.through.get(k).copied()];
            let off = [0, 1].map(|e| holds_of[e].map_or(wire.fixed.off[e], |h| roams(h, w)));
            let leads = [0, 1].map(|e| holds_of[e].map_or(wire.fixed.leads[e], |h| if holds[h].grips { [a, b][e].lead } else { 0. }));
            let aside = [0, 1].map(|e| wire.fixed.aside[e].filter(|_| holds_of[e].is_none()));
            // Where the wire may go into a chain the other way, it may go through its holds the other way too: only how far apart they
            // are is as it was, and nothing of an end at a chain.
            if wire.fixed.turns {
                let still = aside.iter().all(Option::is_none);
                return still.then(|| Fixed { most, off, ..Fixed::default() }.never(a, &[], b, 0., wire.kind.bend)).flatten();
            }
            Fixed { most, exact, off, aside, leads, turns: false }.never(a, &[], b, 0., wire.kind.bend)
        };
        // The proof that a stretch lies nowhere, by what the model fixes: of it alone where it says how long that is, else of the whole
        // wire, from end to end and then through its holds, those first that fix it best.
        let never = |i: usize| {
            let ((w, k), wire) = (legs[i], &wires[legs[i].0]);
            let rooms: Vec<f64> = wire.through.iter().map(|&h| roams(h, w)).collect();
            let through = |most: f64| {
                let (mut through, mut cut, mut fixed) = (Vec::new(), 0., wire.fixed.clone());
                for (k, leg) in wire.legs.iter().enumerate() {
                    cut += leg.stretch.unwrap_or(0.);
                    if let Some(room) = rooms.get(k).filter(|room| **room <= most) {
                        let h = wire.through[k];
                        through.push((holds[h].on(places[&(h, w)].0), std::mem::take(&mut cut)));
                        // (Nearer to what is before it, and to what is after.)
                        fixed.most = fixed.most.map(|mm| (mm + 2. * room).next_up());
                    }
                }
                fixed.never(wire.ends[0].0, &through, wire.ends[1].0, cut, wire.kind.bend)
            };
            let own = wire.legs[k].stretch.and_then(|mm| stretch(i, Some(mm), true));
            own.or_else(|| std::iter::once(-1.).chain(rooms.iter().copied().filter(|room| room.is_finite())).find_map(through))
        };
        let mates = |of: &mut Vec<usize>, by: &[Vec<usize>]| {
            for _ in 0..by.len() {
                let more: Vec<usize> = by.iter().filter(|tie| tie.iter().any(|i| of.contains(i))).flatten().copied().collect();
                for i in more {
                    if !of.contains(&i) {
                        of.push(i);
                    }
                }
            }
        };
        let with_mates = |i: usize| {
            let mut all = vec![i];
            mates(&mut all, &drawn_in);
            all
        };
        for &i in put_first {
            let of = with_mates(i);
            left.iter_mut().for_each(|job| job.retain(|j| !of.contains(j)));
            left.insert(0, of);
        }
        left.retain(|job| !job.is_empty());
        // What stands in the way: the holds' own solids, and each tie's once it is drawn.
        let mut solids: Vec<Solid> = solids.clone();
        let mut starts = vec![None; legs.len()];
        let mut laid: Vec<Option<(Vec<Piece>, NodeId)>> = vec![None; legs.len()];
        let mut tied: Vec<Option<loose::Tied>> = vec![None; ties.len()];
        'jobs: while !left.is_empty() {
            // A stretch that takes what the others of its wire leave waits for them, and a tie so far along one for those before it.
            let waits = |i: &usize| {
                let (w, k) = legs[*i];
                let measured = ties.iter().zip(&drawn).any(|(t, d)| t.at.is_err() && d[0] == *i);
                let cut = wires[w].legs.len() > 1 && matches!(wires[w].legs[k].cut, Some(loose::Cut::To(_)));
                (0..legs.len()).any(|j| legs[j].0 == w && laid[j].is_none() && refused[j].is_none() && (cut && legs[j].1 != k || measured && legs[j].1 < k))
            };
            let Some(at) = left.iter().position(|job| !job.iter().any(waits)) else {
                let parted: Vec<[usize; 3]> = (0..legs.len()).filter(at_once).map(|i| looms[i]).collect();
                if !parted.is_empty() {
                    return Ok(Err(Again::Rows(parted)));
                }
                return Err(self.err_hint(
                    e,
                    "loose wires that settle together each wait for the other to be cut: a (length MM), or a tie so far along one, stands in stretches they share",
                    Some("write a (spare MM) in place of one length, or put it in another stretch; say where a tie stands with (tied-at WIRES FRAME)".into()),
                ));
            };
            let job = left.remove(at);
            // As clear as any of them asks, and of those laid before as clear as they ask.
            let gap = job.iter().map(|&i| wires[legs[i].0].gap).fold(0., f64::max);
            let hangs = |&i: &usize| {
                let (w, k) = legs[i];
                let without = |j: usize| legs[j].0 == w && refused[j].is_some();
                let cut = matches!(wires[w].legs[k].cut, Some(loose::Cut::To(_))) && (0..legs.len()).any(without);
                let tied = |(t, d): (&loose::Tie, &Vec<usize>)| {
                    d.contains(&i)
                        && (d.iter().any(|&j| refused[j].is_some())
                            || t.at.is_err() && (0..legs.len()).any(|j| legs[j].0 == legs[d[0]].0 && legs[j].1 < legs[d[0]].1 && refused[j].is_some()))
                };
                refused[i].is_some() || cut || ties.iter().zip(&drawn).any(tied)
            };
            if let Some(first) = job.iter().copied().find(hangs) {
                let mut with = vec![first];
                mates(&mut with, &drawn);
                for i in with {
                    let w = legs[i].0;
                    if refused[i].is_none() && told[w].is_empty() && !all.out[w] {
                        told[w].push(Reason::Known(Unlaid::NotFound(self.err_hint(
                            e,
                            format!("loose wire {} is tied to one that is not laid", wires[w].name),
                            Some("it is laid once that one is".into()),
                        ))));
                    }
                    refused[i].get_or_insert_with(|| point_to_point(&by_way(legs[i])));
                }
                let rest: Vec<usize> = job.into_iter().filter(|&i| refused[i].is_none()).collect();
                if !rest.is_empty() {
                    left.insert(at, rest);
                }
                continue;
            }
            let parted: Vec<[usize; 3]> = job.iter().copied().filter(at_once).map(|i| looms[i]).collect();
            let mut looms = Vec::new();
            for &i in &job {
                let ((w, k), [a, b]) = (legs[i], ends(legs[i]));
                let wire = &wires[w];
                let length = match wire.legs[k].cut {
                    Some(loose::Cut::To(whole)) => {
                        let rest =
                            whole - (0..legs.len()).filter(|&j| legs[j].0 == w && j != i).filter_map(|j| laid[j].as_ref()).map(|l| ink_route::path_length(&l.0)).sum::<f64>();
                        if !(rest > 0.0) {
                            let no = self.err_hint(
                                e,
                                format!("loose wire {} is {} long, and its other stretches take {} of that", wire.name, mm(whole), mm(whole - rest)),
                                Some(format!("make its (length MM) over {}", mm(whole - rest))),
                            );
                            if !all.each {
                                return Err(no);
                            }
                            told[w].push(Reason::Known(never(i).map_or(Unlaid::NotFound(no.clone()), |proof| Unlaid::Never(no.clone(), proof))));
                            refused[i] = Some(point_to_point(&by_way(legs[i])));
                            left.insert(at, job);
                            continue 'jobs;
                        }
                        loose::Cut::To(rest)
                    }
                    _ => wire.legs[k].first(a, b, wire.kind.bend),
                };
                let enters: Vec<(usize, f64)> = wire.enters.iter().copied().filter(|&(_, mm)| if mm > 0.0 { k == 0 } else { k + 1 == wire.legs.len() }).collect();
                looms.push(loose::Loose { a, b, kind: wire.kind, length, stops: wire.legs[k].stops.clone(), enters });
            }
            // It settles among what could come near the room it has, and on that alone. Where it comes to rest is then shown
            // to lie in that room, so what was left out touches none of it; or it settles again in one that goes as far as it did.
            let mut room: Vec<[I; 3]> = looms.iter().map(|l| room(&way(l.a, &l.stops, l.b), l.length, l.kind.bend)).collect();
            // The ties on this job, by their own number, and as it counts its wires.
            let (tied_here, pulled): (Vec<usize>, Vec<loose::Tie>) = ties
                .iter()
                .enumerate()
                .filter(|(t, _)| job.contains(&drawn[*t][0]))
                .map(|(n, t)| {
                    let before = |i: &usize| legs[*i].0 == t.wires[0] && legs[*i].1 < on[n];
                    let at = t.at.map_err(|mm| mm - (0..legs.len()).filter(before).filter_map(|i| laid[i].as_ref()).map(|l| ink_route::path_length(&l.0)).sum::<f64>());
                    (n, loose::Tie { wires: drawn[n].iter().map(|i| job.iter().position(|j| j == i).expect("a tie's stretches are one job")).collect(), at, wide: t.wide })
                })
                .unzip();
            if let Some(k) = pulled.iter().position(|t| t.at.is_err_and(|mm| mm < 0.)) {
                return Ok(Err(Again::Tie(tied_here[k], on[tied_here[k]].saturating_sub(1))));
            }
            // Whether how long one is, or where a tie on it stands, is by stretches that are guesses.
            let guesses: Vec<usize> = (0..legs.len()).filter(|&j| laid[j].as_ref().is_some_and(|l| self.is_guess(l.1))).collect();
            let measured = guesses.into_iter().any(|j| {
                let cut = |i: &usize| legs[*i].0 == legs[j].0 && matches!(wires[legs[j].0].legs[legs[*i].1].cut, Some(loose::Cut::To(_)));
                job.iter().any(cut) || tied_here.iter().any(|&t| ties[t].at.is_err() && ties[t].wires[0] == legs[j].0 && legs[j].1 < on[t])
            });
            let mut tries = 0;
            let settled = loop {
                let mut looms = looms.clone();
                let reach: Vec<[I; 3]> = room.iter().zip(&looms).map(|(r, l)| wider(*r, l.kind.radius + asked.values().copied().fold(gap, f64::max))).collect();
                let entered = |k: usize| looms.iter().any(|l| l.enters.iter().any(|&(e, _)| e == k));
                let near = self.route_near(parts, &reach, ctx);
                let mut near: Vec<usize> = (0..parts.len()).filter(|&k| near[k] || entered(k)).collect();
                self.route_in_order(&mut near, parts, looms[0].a.point, looms[0].b.point, ctx);
                for (k, _) in looms.iter_mut().flat_map(|l| &mut l.enters) {
                    *k = near.iter().position(|n| n == k).expect("what a wire comes out of is near it");
                }
                let mut nodes: Vec<NodeId> = near.iter().map(|&k| parts[k]).collect();
                for n in &mut nodes {
                    let more = asked.get(n).map_or(0., |theirs| theirs - gap);
                    if more > 0. {
                        let (name, more) = (self.placed_labels.get(n).cloned(), self.g.constant(more));
                        *n = self.g.sub(*n, more);
                        name.map(|name| self.placed_labels.entry(*n).or_insert(name));
                    }
                }
                let mut around = nodes.clone();
                let mut out = nodes.len() < parts.len();
                // What each of them past the parts is.
                let mut whose: Vec<Whose> = Vec::new();
                for (j, l) in laid.iter().enumerate() {
                    let Some((path, node)) = l else { continue };
                    let (radius, more) = (wires[legs[j].0].kind.radius, (wires[legs[j].0].gap - gap).max(0.));
                    let near = |r: &[I; 3]| path.iter().any(|p| meet(&p.bounds(radius + more), r));
                    if !reach.iter().any(near) {
                        out = true;
                        continue;
                    }
                    for (l, &i) in looms.iter_mut().zip(&job).filter(|(_, i)| legs[**i].0 == legs[j].0) {
                        let meets = 2.5 * l.kind.radius + gap;
                        match legs[i].1 as isize - legs[j].1 as isize {
                            1 => l.enters.push((around.len(), meets.max(l.a.lead))),
                            -1 => l.enters.push((around.len(), -meets.max(l.b.lead))),
                            _ => {}
                        }
                    }
                    around.push(if more > 0. { self.route_drawn(e, path, radius + more)? } else { *node });
                    whose.push(Whose::Stretch(j));
                }
                let held = around.len();
                for (n, solid) in solids.iter().enumerate() {
                    if !reach.iter().any(|r| meet(&solid.bounds, r)) {
                        out = true;
                        continue;
                    }
                    // What a wire is held by is as near as it is; that it is not in it is shown of the wire once it lies.
                    for (l, &i) in looms.iter_mut().zip(&job) {
                        let (w, k) = legs[i];
                        if k > 0 && solid.holds.contains(&wires[w].through[k - 1]) {
                            l.enters.push((around.len(), l.a.lead + ink_route::rim(l.kind.radius)));
                        }
                        if wires[w].through.get(k).is_some_and(|h| solid.holds.contains(h)) {
                            l.enters.push((around.len(), -l.b.lead - ink_route::rim(l.kind.radius)));
                        }
                    }
                    around.push(solid.node);
                    whose.push(Whose::Solid(n));
                }
                // A stretch that says no spare is drawn as tight as it comes to rest, and a loom all at once in the tightest way or not at all.
                let said = |k: usize| &wires[legs[job[k]].0].legs[legs[job[k]].1];
                let unsaid: Vec<usize> = (0..job.len()).filter(|&k| parted.is_empty() && said(k).cut.is_none() && said(k).stretch.is_none() && !said(k).eased).collect();
                let eased: Vec<usize> =
                    (0..job.len()).filter(|&k| parted.is_empty() && said(k).cut.is_none() && said(k).stretch.is_none() && (said(k).eased || said(k).bare)).collect();
                let first: Vec<[bool; 2]> = job.iter().map(|&i| [legs[i].1 == 0, legs[i].1 + 1 == wires[legs[i].0].legs.len()]).collect();
                let bunch = Bunch { wires: looms, ends: first, unsaid, eased, ties: pulled.clone(), down, gap };
                // (Where nothing it lies among moves, it is asked and kept as if nothing moved anywhere.)
                let scope = &self.route_scope(&around, ctx);
                let mut fixed = around.clone();
                self.hold_route(scope, fixed.iter_mut());
                let kind = if parted.is_empty() { "loose wires" } else { "a loom at once" };
                let key = if all.each && self.finding() { None } else { self.route_key(kind, &bunch, &fixed, scope) };
                let guess = self.may_guess();
                let ahead = self.source.as_ref().and_then(|s| s.ahead.clone());
                let settle = || {
                    let asked = |doc: &mut Self| ahead::Asked { bunch: bunch.clone(), fields: doc.route_fields(&fixed), ctx: scope.clone() };
                    let stop = self.nobody_waits();
                    match (ahead, key) {
                        (Some(ahead), Some(key)) if guess => {
                            let known = !measured && !around.iter().any(|&n| self.is_guess(n));
                            known.then(|| ahead.offer(key, || asked(self))).flatten().ok_or(No::Unsettled)
                        }
                        _ if guess => Err(No::Unsettled),
                        (Some(ahead), Some(key)) => {
                            ahead.pass(self, e, all, ties);
                            Ok(ahead.take(key, || asked(self), &stop))
                        }
                        _ => Ok(asked(self).settle(&stop)),
                    }
                };
                let mut guessed = false;
                let settled = ahead::kept_rest(key, settle).and_then(|settled| settled.map_err(No::Trouble));
                let settled = settled.and_then(|mut settled| {
                    // By std's own words for what a tie is made of, so by this crate's code.
                    let key = self.route_key("beside loose wires", &(&bunch, held, self.finest()), &fixed, scope);
                    let beside = || if guess && !self.passes() { Err(No::Unsettled) } else { self.beside_in_time(e, &bunch.wires, &fixed, held, scope, &settled) };
                    match kept_route(crate::code(), key, beside) {
                        Ok(ties) => settled.ties = ties,
                        // (Which way a tie's lock is turned is all that is not known. Where it has no room any way, the load says so.)
                        Err(_) if guess => guessed = true,
                        Err(no) => return Err(no),
                    }
                    Ok(settled)
                });
                let settled = if let Err(No::Unsettled) = settled {
                    guessed = true;
                    Ok(guess_of(&bunch))
                } else {
                    settled
                };
                if guessed {
                    self.guessed_wires(job.len());
                }
                // Whether something this was not asked among reaches into a box.
                let left_out = |me: &mut Self, b: [I; 3]| {
                    let far = |bounds: &[I; 3]| !reach.iter().any(|r| meet(bounds, r)) && meet(bounds, &b);
                    let rest: Vec<NodeId> = parts.iter().copied().filter(|n| !nodes.contains(n)).collect();
                    let wire = |(j, l): (usize, &Option<(Vec<Piece>, NodeId)>)| {
                        let bounds: Vec<[I; 3]> = l.iter().flat_map(|l| &l.0).map(|p| p.bounds(wires[legs[j].0].kind.radius)).collect();
                        !bounds.iter().any(|p| reach.iter().any(|r| meet(p, r))) && bounds.iter().any(|p| meet(p, &b))
                    };
                    solids.iter().any(|s| far(&s.bounds)) || laid.iter().enumerate().any(wire) || me.route_near(&rest, &[b], ctx).contains(&true)
                };
                let settled = match settled {
                    Err(No::Trouble(loose::Refusal { trouble: loose::Trouble::Stopped, .. })) => return Err(self.unwaited(e)),
                    // It is longer than the tie is far along it, where it goes on: the tie is on its next stretch.
                    Err(No::Trouble(loose::Refusal { trouble: loose::Trouble::Beyond(t, _), .. })) if on[tied_here[t]] + 1 < wires[ties[tied_here[t]].wires[0]].legs.len() => {
                        return Ok(Err(Again::Tie(tied_here[t], on[tied_here[t]] + 1)));
                    }
                    Err(No::Own(no)) => return Err(no),
                    Err(No::Unsettled) => unreachable!("they were laid"),
                    Err(No::Trouble(_)) if !parted.is_empty() => return Ok(Err(Again::Rows(parted))),
                    // What is refused among some is asked again among all that is anywhere the search looked, where one of those was
                    // left out: that may lead it another way. One that is nowhere there changes no step of it.
                    Err(No::Trouble(no))
                        if out
                            && tries < TRIES
                            && let Some(b) = no.looked.map(|b| std::array::from_fn(|k| I::new(b[0][k], b[1][k])))
                            && left_out(self, b) =>
                    {
                        tries += 1;
                        room.iter_mut().for_each(|r| *r = if tries < TRIES { hull(*r, b) } else { [I::ENTIRE; 3] });
                        continue;
                    }
                    // Only one that finds no rest before any other lies is refused: else those are to go round it.
                    Err(No::Trouble(no))
                        if all.each
                            && let Some(i) = Self::wire_at_fault(&no.trouble).map(|i| job[i])
                            && !put_first.contains(&i)
                            && (with_mates(i).len() < job.len() || whose.iter().any(|w| matches!(w, Whose::Stretch(_)))) =>
                    {
                        return Ok(Err(Again::First(i)));
                    }
                    // Nor one that lay there until another was put before it: those two settle together.
                    Err(No::Trouble(no))
                        if all.each
                            && let Some(i) = Self::wire_at_fault(&no.trouble).map(|i| job[i])
                            && let by = if let loose::Trouble::Faced { part, .. } = no.trouble { Some(part) } else { no.against.and_then(|(by, _)| by.ok()) }
                            && let Some(Whose::Stretch(j)) = by.and_then(|k| whose.get(k.checked_sub(nodes.len())?))
                            && [i, *j].iter().all(|&i| wires[legs[i].0].through.is_empty()) =>
                    {
                        return Ok(Err(Again::Together(i, *j)));
                    }
                    Err(No::Trouble(loose::Refusal { trouble: t, against, lay, .. })) => {
                        if all.each {
                            // The one at fault, and those a tie draws in with it.
                            let mut at_fault = match (Self::wire_at_fault(&t), &t) {
                                (Some(i), _) => vec![job[i]],
                                (_, loose::Trouble::Tie(t, ..) | loose::Trouble::Beyond(t, _)) => pulled[*t].wires.iter().map(|&i| job[i]).collect(),
                                _ => job.clone(),
                            };
                            let named = at_fault.len();
                            mates(&mut at_fault, &drawn);
                            let guess = guess_of(&bunch).paths;
                            for (n, &i) in at_fault.iter().enumerate() {
                                let (k, w) = (job.iter().position(|j| *j == i).expect("a tie's stretches are one job"), legs[i].0);
                                told[w].push(if n < named {
                                    Reason::Pending { report: pending.len(), leg: i }
                                } else {
                                    let no = self.err_hint(e, format!("loose wire {} is tied to one that is not laid", wires[w].name), Some("it is laid once that one is".into()));
                                    Reason::Known(Unlaid::NotFound(no))
                                });
                                let lies = lay.get(k).filter(|l| l.len() > 1 && l.iter().flatten().all(|x| x.is_finite()));
                                refused[i] = Some(lies.map_or_else(|| guess[k].clone(), |l| point_to_point(l)));
                            }
                            let rest: Vec<usize> = job.iter().copied().filter(|i| !at_fault.contains(i)).collect();
                            if !rest.is_empty() {
                                left.insert(at, rest);
                            }
                        }
                        let legs = &legs;
                        let explain = move |me: &mut Self, solids: &[Solid]| {
                            let nodes = &around[..near.len()];
                            let scope = &me.route_scope(&around, ctx);
                            let name = |i: usize| wires[legs[i].0].stretch(legs[i].1, holds);
                            let names: Vec<String> = job.iter().map(|&i| name(i)).collect();
                            let its_end = |i: usize, end: usize| wires[legs[job[i]].0].its_end(legs[job[i]].1, end, holds);
                            let laid = |k: usize| {
                                whose.get(k.checked_sub(nodes.len())?).map(|w| match w {
                                    Whose::Stretch(j) => format!("wire {}", name(*j).trim_end_matches(',')),
                                    Whose::Solid(n) => solids[*n].name.clone(),
                                })
                            };
                            // Between two holds with a part in its way, those may be raised over it.
                            let stopped = match t {
                                loose::Trouble::Shape(i, _) | loose::Trouble::Bend(i, ..) | loose::Trouble::Short(i, ..) => against.map(|_| i),
                                loose::Trouble::Faced { wire, .. } => Some(wire),
                                _ => None,
                            };
                            let up = stopped.filter(|&i| bunch.ends[i] == [false; 2]).map(|i| holds[wires[legs[job[i]].0].through[legs[job[i]].1]].axes[1]);
                            let mut clear = |me: &mut Self, l: &loose::Loose| {
                                let bore = [Piece { a: l.a.point, b: l.b.point, arc: None }];
                                let reach = l.kind.radius + gap;
                                let wire = me.route_drawn(e, &bore, reach).map(|node| (node, bore[0].bounds(reach)));
                                wire.is_ok_and(|wire| nodes.iter().all(|&n| me.route_within(wire, n, ctx).is_none()))
                            };
                            let mend = me.route_mended(&bunch, t, up, &around, scope, &mut clear);
                            // (What would mend it was not all tried.)
                            if me.nobody_waits()() {
                                return Err(me.unwaited(e));
                            }
                            let own = |i: usize, end: usize, part: usize| near.get(part).is_some_and(|k| wires[legs[job[i]].0].part[end].contains(k));

                            let mut no = me.route_tangled(e, (t, against, &mend), (&names, &its_end, &own), gap, &around, &laid, &bunch, &bunch.ties);
                            if let loose::Trouble::Faced { wire, end, part, .. } = t
                                && all.each
                                && bunch.ends[wire][end]
                                && part < nodes.len()
                                && let Some(obstacle) = me.route_named(nodes[part])
                                && let Some(hint) = me.header_hint(&wires[legs[job[wire]].0].on[end], &obstacle, end, no.hint.as_deref().unwrap_or_default())
                            {
                                no.hint = Some(hint);
                            }
                            // (With what it settles with, it may not lie so changed.)
                            if mend.tried() && bunch.wires.len() > 1 {
                                let tied = Self::wire_at_fault(&t).is_some_and(|i| bunch.ties.iter().any(|t| t.wires.contains(&i)));
                                let without = if tied { "its ties" } else { "those it settles with" };
                                no.message.push_str(&format!(". Each change was tried on this wire alone, without {without}"));
                            }
                            let lies = |k: usize| match whose.get(k.checked_sub(nodes.len())?)? {
                                Whose::Stretch(j) => Some(*j),
                                Whose::Solid(_) => None,
                            };
                            let on_a_part = against.is_some_and(|(by, _)| by.is_ok_and(|k| lies(k).is_none()));
                            // Two wires that cross on their way out of a hold: that is what is wrong, and which places would do, unless
                            // it lies as it is once it is longer. The one in the way is known, or it is any that settles with this one
                            // or lies there.
                            let (one, by) = match t {
                                loose::Trouble::Wires(i, j, _) if i != j => (Some(job[i]), vec![job[j]]),
                                loose::Trouble::Part(i, _, k, _) => (Some(job[i]), lies(k).into_iter().collect()),
                                loose::Trouble::Shape(i, _) | loose::Trouble::Bend(i, ..) | loose::Trouble::Short(i, ..) => {
                                    (Some(job[i]), job.iter().copied().chain((0..whose.len()).filter_map(|k| lies(nodes.len() + k))).collect())
                                }
                                _ => (None, Vec::new()),
                            };
                            let across = |i: usize| {
                                let ((w, k), [a, b]) = (legs[i], ends(legs[i]));
                                let through = by_way(legs[i]);
                                // Each hold it has an end in, on which side of it, its place across and that of where it goes on from there.
                                let from = (k > 0).then(|| (wires[w].through[k - 1], a, through[1]));
                                let to = wires[w].through.get(k).map(|&h| (h, b, through[through.len() - 2]));
                                [from, to]
                                    .into_iter()
                                    .flatten()
                                    .map(|(h, p, next)| (h, dot(p.exit, holds[h].axes[2]) > 0.0, places[&(h, w)].0.at[0], holds[h].seen(next)[0]))
                                    .collect::<Vec<_>>()
                            };
                            let crossed = one.into_iter().flat_map(|i| by.iter().map(move |&j| (i, j))).filter(|(i, j)| legs[*i].0 != legs[*j].0).find_map(|(i, j)| {
                                let same = across(i).into_iter().flat_map(|p| across(j).into_iter().map(move |q| (p, q))).find(|(p, q)| p.0 == q.0 && p.1 == q.1);
                                same.filter(|(p, q)| (p.2 - q.2) * (p.3 - q.3) < -1e-6).map(|(p, q)| (i, j, p, q))
                            });
                            if let Some((i, j, p, q)) = crossed.filter(|_| !on_a_part && mend.more.is_none()) {
                                let (one, other) = (&wires[legs[i].0].name, &wires[legs[j].0].name);
                                let side = if p.2 < q.2 { "left" } else { "right" };
                                no.message.push_str(&format!(". In {} wire {one} stands {side} of wire {other}, and it goes on across it", holds[p.0].name));
                                no.hint = Some(if all.each {
                                    format!("swap where the two start, or where they end, so that neither crosses the other, or give one of {one} and {other} a hold of its own")
                                } else {
                                    format!("let them change places in that hold's (rows ROW ...), so that neither crosses the other, or lay {one} before {other}")
                                });
                            }
                            Ok((no, mend.more, matches!(t, loose::Trouble::Faced { .. })))
                        };
                        if !all.each {
                            return Err(explain(self, &solids)?.0);
                        }
                        pending.push(explain);
                        continue 'jobs;
                    }
                    Ok(settled) => settled,
                };
                let loose::Settled { paths, ties: on_it, clamped } = settled;
                let mut went: Vec<[I; 3]> = paths.iter().map(|path| path.iter().map(|p| p.bounds(0.0)).reduce(hull).expect("a wire has a piece")).collect();
                let mut drawn = Vec::new();
                for (t, tie) in on_it.iter().zip(&pulled) {
                    for s in self.route_tie_solids(e, t, ctx)? {
                        went[tie.wires[0]] = hull(went[tie.wires[0]], s.bounds);
                        drawn.push(s);
                    }
                }
                if guessed || !out || went.iter().zip(&room).all(|(w, r)| hull(*w, *r) == *r) {
                    starts[job[0]] = clamped;
                    break (paths, on_it, drawn);
                }
                tries += 1;
                for ((r, w), l) in room.iter_mut().zip(went).zip(&bunch.wires) {
                    *r = if tries < TRIES { hull(*r, wider(w, 3.0 * l.kind.bend)) } else { [I::ENTIRE; 3] };
                }
            };
            for (&t, it) in tied_here.iter().zip(settled.1) {
                tied[t] = Some(it);
            }
            solids.extend(settled.2);
            for (&i, path) in job.iter().zip(settled.0) {
                let node = self.route_drawn(e, &path, wires[legs[i].0].kind.radius)?;
                // What lies is proof against any bound that says it cannot, by how long it came out.
                debug_assert!(
                    self.may_guess() || stretch(i, Some(ink_route::path_length(&path) + 1e-3), false).is_none(),
                    "{} lies, {} mm of it, and is said to be too short by {:?} {:?}",
                    wires[legs[i].0].name,
                    ink_route::path_length(&path),
                    ends(legs[i]),
                    wires[legs[i].0].fixed
                );
                laid[i] = Some((path, node));
            }
        }
        // And against any by what the model says of it, once all of the wire lies.
        let whole = |w: usize| (0..legs.len()).filter(|&i| legs[i].0 == w).all(|i| laid[i].is_some());
        debug_assert!(self.may_guess() || (0..legs.len()).all(|i| !whole(legs[i].0) || never(i).is_none()), "a wire that lies is said to be too short");
        let mut out: Vec<Lay> = Vec::new();
        let mut starts = starts.into_iter();
        let mut each = laid.into_iter().zip(refused);
        let reports = pending.into_iter().map(|explain| explain(self, &solids)).collect::<R<Vec<_>>>()?;
        for (wire, reasons) in wires.iter().zip(told) {
            let (mut lacks, mut faced) = (None, false);
            let told = reasons
                .into_iter()
                .map(|why| match why {
                    Reason::Known(no) => no,
                    Reason::Pending { report, leg } => {
                        let (no, more, blocked) = &reports[report];
                        (lacks, faced) = (*more, *blocked);
                        match never(leg) {
                            Some(proof) => Unlaid::Never(no.clone(), proof),
                            None => Unlaid::NotFound(no.clone()),
                        }
                    }
                })
                .collect();
            let mut lay: Option<(Vec<Piece>, Option<NodeId>)> = None;
            for (laid, refused) in each.by_ref().take(wire.legs.len()) {
                let (path, node) = laid.map(|(path, node)| (path, Some(node))).or(refused.map(|path| (path, None))).expect("every stretch is laid or refused");
                lay = Some(match lay {
                    None => (path, node),
                    Some((mut whole, _)) => {
                        whole.extend(path);
                        (whole, None)
                    }
                });
            }
            let (path, node) = lay.expect("a wire has a stretch");
            let node = match node {
                Some(node) => node,
                None => self.route_drawn(e, &path, wire.kind.radius)?,
            };
            let clamped = starts.by_ref().take(wire.legs.len()).flatten().collect();
            out.push(Lay { clamped, path, node, refused: told, lacks, faced });
        }
        Ok(Ok((out, tied)))
    }

    /// Puts parts in an order by where they are: how far from where a wire starts, from where it ends, and from a place
    /// beside. The order moves the last bits of a settling, and those can lead it to another rest: it must not turn on how
    /// a part is written.
    fn route_in_order(&self, near: &mut [usize], parts: &[NodeId], from: V3, to: V3, ctx: &Ctx) {
        let places = [from, to, add(from, [7., 11., 13.])];
        let far = |&k: &usize| match self.route_wires.get(&parts[k]) {
            Some((path, _)) => places.map(|at| norm(sub(path[0].a, at))),
            None => places.map(|at| eval_point(&self.route_tapes[&parts[k]], ctx, at)),
        };
        let mut by: Vec<([f64; 3], usize)> = near.iter().map(|k| (far(k), *k)).collect();
        by.sort_by(|(a, i), (b, j)| a.iter().zip(b).map(|(a, b)| a.total_cmp(b)).find(|o| o.is_ne()).unwrap_or(i.cmp(j)));
        near.iter_mut().zip(by).for_each(|(k, (_, by))| *k = by);
    }

    /// A laid wire as the solid std draws, for the next to lie on.
    pub(crate) fn route_drawn(&mut self, e: &Sexp, path: &[Piece], radius: f64) -> R<NodeId> {
        let pieces = self.route_path(path);
        let wide = Value::Field(self.g.constant(radius), None);
        let node = self.std_field("routed-wire", vec![Value::list(vec![pieces]), wide], e)?;
        // (As a union of parts has it: `route_parts` looks into what is tagged.)
        let bare = if let Node::Tag(_, bare) = self.g.nodes[node as usize] { bare } else { node };
        self.route_wires.insert(bare, (path.into(), radius));
        Ok(node)
    }

    /// Whether a guess is in what this draws, moved or drawn otherwise since: a number of one is (`marked`).
    pub(crate) fn is_guess(&mut self, n: NodeId) -> bool {
        let Some(drawing) = &mut self.drawing else { return false };
        for node in &self.g.nodes[drawing.guesses.len()..] {
            let (of, count) = node.children();
            let guess = matches!(node, Node::Const(c) if marked(*c) == *c && *c != 0.) || of[..count].iter().any(|&c| drawing.guesses[c as usize]);
            drawing.guesses.push(guess);
        }
        drawing.guesses[n as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hold(rows: &[&[&[&str]]]) -> Hold {
        let rows = rows.iter().map(|r| r.iter().map(|b| Of::Wires(b.iter().map(|n| n.to_string()).collect())).collect()).collect();
        Hold {
            name: String::new(),
            drawn: String::new(),
            at: [0.; 3],
            axes: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            grip: 9.2,
            grips: true,
            face: Some(4.6),
            wide: 9.2,
            rows,
            seats: Vec::new(),
            deck: Vec::new(),
        }
    }

    fn wires<'a>(names: &[&'a str], radius: f64) -> Vec<Passing<'a>> {
        names.iter().enumerate().map(|(i, name)| Passing { name, radius, way: 1., from: [i as f64, 0.], aside: i as f64 }).collect()
    }

    fn least(at: &[Place], radii: &[f64]) -> f64 {
        let pairs = (0..at.len()).flat_map(|i| (0..i).map(move |j| (i, j)));
        pairs.map(|(i, j)| (at[i].at[0] - at[j].at[0]).hypot(at[i].at[1] - at[j].at[1]) / (radii[i] + radii[j])).fold(f64::INFINITY, f64::min)
    }

    /// Wires in a hold stand clear of each other and on its face, whatever their sizes, and barely wider than they must.
    #[test]
    fn a_pack_is_tight_and_not_pressed() {
        for n in 2..=ROUND {
            let radii: Vec<f64> = (0..n).map(|i| [0.63, 1.5, 0.93][i % 3]).collect();
            for radii in [vec![0.63; n], radii] {
                let (at, round) = ring(&radii);
                let places: Vec<Place> = at.iter().map(|&at| Place { at, row: 0 }).collect();
                assert!(least(&places, &radii) > 1. - 1e-9, "{radii:?}: {at:?}");
                assert!(at.iter().zip(&radii).all(|(p, r)| p[0].hypot(p[1]) + r < round + 1e-9));
                assert!(round < 1.01 * radii.iter().sum::<f64>().max(3. * radii.iter().fold(0f64, |a, b| a.max(*b))), "{radii:?}: {round}");
            }
        }
        // Side by side till the hold is full, then in a second row.
        let on = pack(&hold(&[]), &wires(&["a", "b", "c", "d"], 1.5), 0., &mut HashMap::new()).unwrap().0;
        assert_eq!(on.iter().map(|p| p.row).collect::<Vec<_>>(), [0, 0, 1, 1]);
        assert!(on.iter().all(|p| p.at[1] >= 4.6 + 1.5) && least(&on, &[1.5; 4]) > 1.02);
        // As they come, whichever is written first.
        let mut crossed = wires(&["a", "b"], 1.5);
        crossed[0].aside = 9.;
        let on = pack(&hold(&[]), &crossed, 0., &mut HashMap::new()).unwrap().0;
        assert!(on[0].at[0] > on[1].at[0], "{on:?}");
        // As said: a pair on the face, a bundle over it.
        let said = pack(&hold(&[&[&["a"], &["b"]], &[&["c", "d"]]]), &wires(&["a", "b", "c", "d"], 1.5), 0., &mut HashMap::new()).unwrap().0;
        assert!(said[2].at[1] > said[0].at[1] + 3. && least(&said, &[1.5; 4]) > 1.02);
        // Room kept on the left moves the rest right.
        let roomy = Hold { rows: vec![vec![Of::Room(3.), Of::Wires(vec!["a".into()])]], ..hold(&[]) };
        let (on, rooms) = pack(&roomy, &wires(&["a"], 1.5), 0., &mut HashMap::new()).unwrap();
        assert!((on[0].at[0] - 1.5).abs() < 1e-9 && rooms[0].0.at[0] < -1.5 && rooms[0].1 == 1.5);
    }

    /// A round bundle leads each wire on from where it comes, and is the same where it runs back through a hold.
    #[test]
    fn a_bundle_keeps_its_turn_from_hold_to_hold() {
        let (names, mut turned) = (["a", "b", "c", "d"], HashMap::new());
        let on = pack(&hold(&[&[&names]]), &wires(&names, 0.63), 0., &mut turned).unwrap().0;
        assert!(on[0].at[0] < on[3].at[0], "{on:?}");
        let mut back = wires(&names, 0.63);
        back.iter_mut().for_each(|w| w.way = -1.);
        let again = pack(&hold(&[&[&names]]), &back, 0., &mut turned).unwrap().0;
        assert!(on.iter().zip(&again).all(|(p, q)| (p.at[0] + q.at[0]).abs() < 1e-9 && (p.at[1] - q.at[1]).abs() < 1e-9), "{on:?} {again:?}");
    }

    #[test]
    fn a_pack_that_cannot_be_is_refused() {
        let four = wires(&["a", "b", "c", "d"], 1.5);
        let says = |h: Hold| pack(&h, &four, 0., &mut HashMap::new()).err().unwrap();
        assert!(says(hold(&[&[&["a"], &["b"]]])).contains("leave out wire 'c'"));
        assert!(says(hold(&[&[&["a"], &["x"]]])).contains("name 'x', which does not pass it"));
        assert!(says(hold(&[&[&["a"], &["a"]]])).contains("'a' has two places"));
        let seats = [("a", [0., 0.]), ("b", [2., 0.]), ("c", [9., 0.]), ("d", [0., 9.])].map(|(n, at)| (n.to_string(), Place { at, row: 0 })).to_vec();
        assert!(says(Hold { seats, ..hold(&[]) }).contains("'a' and 'b' are 2.00 mm apart in it and need 3.00"));
    }
}
