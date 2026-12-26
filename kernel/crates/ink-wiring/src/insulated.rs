//! `insulated`: a conductor or a contact at more volts than it is made for, whether anything flows or not.
//!
//! One rule for all of it. What a net stands at is a sum of supplies, known against another net of the same piece of the machine alone. Of
//! each conductor and contact there is a list of what it has to bear: against the reference of its own supply, across its open gap, and
//! against each thing that lies by it. Each is held to the figure that is said for that very thing, ac and dc apart, at every value its
//! supplies may be set to. It is a proven fault where it is one at all of them and nothing that nobody said could clear it; else it is told
//! with what would.
//!
//! The reference is the building's earth where the piece is on it. Else it is the return of the supply it stands on; and as nobody says which
//! joint of several supplies is on the earth, what another would do is told as that. Ac is compared by its rms value, as makers print it. The
//! waves of two supplies may stand any way to each other. Conductors that lie together, each insulated for the most that one of them can have:
//! IEC 60204-1, 13.1.3.

use crate::volts::{Draws, draws, solve};
use crate::world::World;
use crate::{Contact, Core, Figure, HANGS, NO_FAULT, Pin, Size, Wiring, at_most, change, fact, lacking, n, same_pins};
use ink_claims::{Fact, Verdict, Whose, lack};
use std::collections::{BTreeMap, BTreeSet};

/// Extra-low volts, ac and dc, that need no insulation to protect whoever touches them (IEC 60364-4-41, 414): below them a make that says
/// no volts is no question.
const LOW: Figure = Figure { ac: Some(50.0), dc: Some(120.0) };

pub(crate) fn is_low(volts: f64, ac: bool) -> bool {
    volts <= if ac { LOW.ac } else { LOW.dc }.expect("it has both")
}

/// What a cable of IEC 60227 may bear of dc over what it is rated for (IEC 60227-1, 3.3). A make in mm2 may be one: it is asked.
const DC: f64 = 1.5;
/// The settings of the supplies between two points that are tried, before only the ends of each are.
const SETTINGS: usize = 64;

/// Volts as what each supply adds: of one volt of it, the part and the part a quarter turn on.
type Sum = BTreeMap<usize, [f64; 2]>;

fn plus(a: &Sum, b: &Sum, times: f64) -> Sum {
    let mut sum = a.clone();
    for (s, v) in b {
        let at = sum.entry(*s).or_default();
        *at = [at[0] + times * v[0], at[1] + times * v[1]];
    }
    sum.retain(|_, v| v[0].hypot(v[1]) > 1e-9);
    sum
}

/// What a sum comes to at one setting of the supplies: dc, and the least and the most of ac, by how the waves of several may stand.
#[derive(Clone, Copy, Debug, Default)]
struct Is {
    dc: f64,
    ac: [f64; 2],
}

impl Is {
    fn most(&self) -> f64 {
        self.dc.hypot(self.ac[1])
    }

    /// However the waves stand.
    fn sure(&self) -> f64 {
        self.dc.hypot(self.ac[0])
    }

    fn says(&self, show: impl Fn(f64) -> String) -> String {
        let [least, most] = self.ac;
        let wave = || {
            if most - least > 1e-6 {
                format!("{} to {} V ac (by how the waves of two supplies stand to each other)", show(least), show(most))
            } else {
                format!("{} V ac, rms, {} at the peak", show(most), n(most * 2f64.sqrt()))
            }
        };
        if most < 1e-6 {
            format!("{} V dc", show(self.dc.abs()))
        } else if self.dc.abs() < 1e-6 {
            wave()
        } else {
            format!("{} V dc and {}", show(self.dc.abs()), wave())
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Bears {
    Fine,
    /// Nothing says what it bears of this.
    NotSaid,
    /// A fault, unless this is so; or if it is, where it begins with "if".
    Unless(String),
    No,
}

impl Bears {
    /// The worst last.
    fn rank(&self) -> u8 {
        match self {
            Bears::Fine => 0,
            Bears::NotSaid => 1,
            Bears::Unless(_) => 2,
            Bears::No => 3,
        }
    }
}

/// What something may have to bear.
struct Asked<'a> {
    /// An opening contact needs a switching rating even at extra-low voltage.
    switching: bool,
    /// The volts, against each of what may be its reference: the least of them is sure.
    volts: Vec<(Sum, &'a str)>,
    figure: Figure,
    /// What nobody said, on which it hangs though it be more than the figure.
    unless: Option<String>,
    /// How many times the figure it may bear of dc: past the figure that hangs on its maker.
    dc: f64,
    /// The joint that it takes on the earth.
    joint: Option<&'a str>,
    says: Box<dyn Fn(&str, &str, &dyn Fn() -> String) -> String + 'a>,
    /// What bears it, in words, and `(figure)`.
    bears: Rating,
}

#[derive(Clone, Copy)]
enum Rating {
    Wire(&'static str),
    Contact(&'static str),
}

impl Rating {
    fn says(self, f: Figure, rating: impl Fn(f64) -> String) -> String {
        match self {
            Self::Wire(at) => {
                f.ac.map_or_else(|| format!("its make does not say what volts its insulation bears{at}"), |v| format!("its insulation bears {} V{at}: its make says", rating(v)))
            }
            Self::Contact(what) => match (f.ac, f.dc) {
                (Some(ac), Some(dc)) if ac == dc => format!("its contact is {what} {} V", rating(ac)),
                (Some(ac), Some(dc)) => format!("its contact is {what} {} V ac and {} V dc", rating(ac), rating(dc)),
                (Some(ac), None) => format!("its contact is {what} {} V ac, and nothing says of dc", rating(ac)),
                (None, Some(dc)) => format!("its contact is {what} {} V dc, and nothing says of ac", rating(dc)),
                (None, None) => "nothing says what volts its contacts are good for".into(),
            },
        }
    }
}

struct Told {
    bears: Bears,
    /// How much of its figure it is.
    part: f64,
    volts: f64,
    says: String,
    joint: Option<String>,
    /// The settings that cause it, and one that clears it.
    settings: Vec<String>,
}

/// A supply between nets, and what it may be set to.
struct Supply {
    name: String,
    /// Volts, their other end where it is a range, and whether they are ac.
    sets: Vec<([f64; 2], bool)>,
}

/// What each net stands at.
struct Stands {
    supplies: Vec<Supply>,
    at: Vec<Option<At>>,
    /// Every return of a piece that is not on the earth.
    joints: Vec<Vec<(usize, String)>>,
    /// Supplies of which nobody says the volts, by the nets they are on: what they tie together, and whether the building's earth is in that.
    unsaid: Vec<(Vec<usize>, String)>,
    tied: Vec<usize>,
    /// Nets that hang by loads on a net such a supply is on.
    beside: BTreeMap<usize, String>,
    /// Nets of no known volts for that alone, and the supply.
    hang: BTreeMap<usize, String>,
    /// And those that hang on what a load takes that nobody says: which.
    lack: BTreeMap<usize, String>,
    earthed: BTreeSet<usize>,
    /// Of a net whose piece meets another only through a load or a resistor, or that hangs between two: what is not known.
    meets: BTreeMap<usize, String>,
}

#[derive(Clone)]
struct At {
    /// The piece of the machine that hangs together by its supplies.
    piece: usize,
    volts: Sum,
    /// What it stands against: the building's earth, or the returns of the supplies it is on.
    to: Vec<(Sum, String)>,
}

impl Stands {
    fn new(world: &World) -> Stands {
        let w = world.w;
        let net = |p: Pin| world.copper.net(p);
        let mut draws = draws(world, &[]);
        let mut supplies: Vec<Supply> = vec![];
        // Between nets, by the supplies: the return first. Three phases stand round a middle of their own.
        let mut steps: Vec<(usize, usize, Sum)> = vec![];
        let mut backs: Vec<(usize, String)> = vec![];
        let mut unsaid: Vec<(Vec<usize>, String)> = vec![];
        for (s, source) in w.sources.iter().enumerate().filter(|(s, _)| world.gives(*s) && !world.fights(*s)) {
            // (What several ratings on the same pins say it may be set to.)
            let same = |o: &&crate::Source| same_pins(&o.pins, &source.pins);
            if w.sources[..s].iter().enumerate().any(|(t, o)| world.gives(t) && same(&o)) {
                continue;
            }
            let all = w.sources.iter().enumerate().filter(|(t, o)| world.gives(*t) && same(o));
            let turned = |o: &crate::Source| if o.pins.len() == 2 && o.pins[0] != source.pins[0] { -1.0 } else { 1.0 };
            let Some(mut sets) = all.map(|(_, o)| Some(([o.volts?.0, o.volts?.1].map(|v| v * turned(o)), o.ac))).collect::<Option<Vec<_>>>() else {
                unsaid.push((source.pins.iter().map(|&p| net(p)).collect(), w.names(&source.pins)));
                continue;
            };
            sets.sort_by(|a, b| a.0[0].total_cmp(&b.0[0]).then(a.1.cmp(&b.1)));
            sets.dedup();
            let k = supplies.len();
            supplies.push(Supply { name: w.names(&source.pins), sets });
            if let [hot, back] = source.pins[..] {
                steps.push((net(back), net(hot), Sum::from([(k, [1.0, 0.0])])));
                backs.push((net(back), w.name(back).to_string()));
            } else {
                let turn = |i: usize| (i as f64 / 3.0 * std::f64::consts::TAU).sin_cos();
                let phase = |i: usize| Sum::from([(k, [turn(i).1, -turn(i).0].map(|x| x / 3f64.sqrt()))]);
                steps.extend(source.pins.iter().enumerate().map(|(i, &p)| (draws.nodes, net(p), phase(i))));
                backs.push((draws.nodes, format!("the middle of {}", w.names(&source.pins))));
                draws.nodes += 1;
            }
        }
        // The building's earth is what it is with no supply on it.
        let origins: Vec<(usize, String)> = w.earths.iter().filter(|e| e.origin).map(|e| (net(e.pin), w.name(e.pin).to_string())).collect();
        let mut stands = Stands {
            supplies,
            at: vec![None; draws.nodes],
            joints: vec![],
            unsaid,
            tied: vec![],
            beside: BTreeMap::new(),
            hang: BTreeMap::new(),
            lack: BTreeMap::new(),
            earthed: BTreeSet::new(),
            meets: BTreeMap::new(),
        };
        for (start, _) in origins.iter().chain(&backs) {
            if stands.at[*start].is_some() {
                continue;
            }
            let piece = stands.joints.len();
            let mut nets = vec![(*start, Sum::new())];
            let mut i = 0;
            while i < nets.len() {
                let (from, volts) = nets[i].clone();
                for (back, hot, v) in &steps {
                    for (a, b, times) in [(*back, *hot, 1.0), (*hot, *back, -1.0)] {
                        // (Of supplies in a ring: `power` tells of those that do not agree.)
                        if a == from && !nets.iter().any(|n| n.0 == b) {
                            nets.push((b, plus(&volts, v, times)));
                        }
                    }
                }
                i += 1;
            }
            let of = |net: usize| nets.iter().find(|n| n.0 == net).map(|n| n.1.clone());
            let on_earth = origins.iter().find_map(|(net, name)| Some((of(*net)?, name.clone())));
            for (net, volts) in &nets {
                let own = || backs.iter().zip(&stands.supplies).enumerate().filter(|(k, _)| steps.iter().any(|(a, b, v)| v.contains_key(k) && (a == net || b == net)));
                let own = || own().filter_map(|(_, ((back, name), _))| Some((of(*back)?, name.clone()))).collect();
                stands.at[*net] = Some(At { piece, volts: volts.clone(), to: on_earth.clone().map_or_else(own, |e| vec![e]) });
            }
            let joints = backs.iter().filter(|(back, _)| on_earth.is_none() && of(*back).is_some());
            stands.joints.push(joints.cloned().collect());
        }
        stands.behind(world, &draws);
        stands.tie(&origins);
        stands
    }

    /// What hangs on them by loads and resistors alone: on one piece, such as a lamp whose return is open, or between two.
    fn behind(&mut self, world: &World, draws: &Draws) {
        // A piece is one node, and so is a net that is in none.
        let pieces = self.joints.len();
        let ends = draws.branches.iter().map(|&(a, b, r)| (a, b, Some(r))).chain(draws.unknown.iter().map(|&(a, b)| (a, b, None)));
        let links: Vec<_> = ends.flat_map(|(a, b, r)| [(a, b, r), (b, a, r)]).collect();
        let at = self.at.clone();
        let part = |net: usize| at[net].as_ref().map_or(pieces + net, |at| at.piece);
        let mut from: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (l, &(a, b, _)) in links.iter().enumerate().filter(|(_, l)| part(l.0) != part(l.1)) {
            from.entry(part(a)).or_default().push(l);
            from.entry(part(b)).or_default();
        }
        // The nets round one that are in no piece, the ways to them, and the ways on into pieces: the nearest first.
        let round = |first: usize| {
            let (mut nets, mut by, mut rim, mut i) = (vec![first], vec![None], vec![], 0);
            while i < nets.len() {
                for &l in &from[&nets[i]] {
                    let to = part(links[l].1);
                    if to < pieces {
                        rim.push((l, i));
                    } else if !nets.contains(&to) {
                        nets.push(to);
                        by.push(Some((l, i)));
                    }
                }
                i += 1;
            }
            (nets, by, rim)
        };
        let named = |net: usize| at[net].as_ref().map_or("", |at| &at.to[0].1);
        for &first in from.keys() {
            let (nets, by, rim) = round(first);
            let is_piece = first < pieces;
            let (near, near_net) = if is_piece {
                (first, links[from[&first][0]].0)
            } else if let Some(&(l, _)) = rim.first() {
                (part(links[l].1), links[l].1)
            } else {
                continue;
            };
            if let Some(&(l, i)) = rim.iter().find(|&&(l, _)| part(links[l].1) != near) {
                let way = |l: usize, i: usize| std::iter::successors(Some((l, i)), |&(_, i)| by[i]).map(|(l, _)| l).collect::<Vec<_>>();
                let mut way_on = way(l, i);
                if !is_piece {
                    way_on.extend(way(rim[0].0, rim[0].1));
                }
                let mut names: Vec<String> = vec![];
                for name in way_on.iter().map(|&l| through(world, links[l].0, links[l].1)) {
                    if !names.contains(&name) {
                        names.push(name);
                    }
                }
                let not = format!("the volts between {} and {}, which are not known: they meet only through {}", named(near_net), named(links[l].1), names.join(" and "));
                self.meets.extend((0..at.len()).filter(|&net| part(net) == first).map(|net| (net, not.clone())));
                continue;
            }
            // Its ohms count where more than one of the piece's nets are round it.
            let unsaid = nets.iter().flat_map(|net| &from[net]).any(|&l| links[l].2.is_none());
            let several = rim.iter().any(|&(l, _)| links[l].1 != links[rim[0].0].1);
            let supplied = self.unsaid.iter().find(|(on, _)| nets.iter().any(|net| *net >= pieces && on.contains(&(net - pieces)))).map(|(_, name)| name.clone());
            if is_piece || self.at[first - pieces].is_some() {
                continue;
            }
            if let Some(name) = supplied {
                self.hang.insert(first - pieces, name);
                continue;
            }
            if unsaid && several {
                let of = nets.iter().flat_map(|net| &from[net]).find(|&&l| links[l].2.is_none()).map(|&l| through(world, links[l].0, links[l].1));
                self.lack.insert(first - pieces, of.unwrap_or_default());
                continue;
            }
            let known = |net: usize| at[net].as_ref();
            let keys: Vec<(usize, usize)> =
                rim.iter().flat_map(|&(l, _)| known(links[l].1)).flat_map(|at| at.volts.keys()).collect::<BTreeSet<_>>().into_iter().flat_map(|&s| [(s, 0), (s, 1)]).collect();
            let mut m = vec![vec![0.0; nets.len() + keys.len()]; nets.len()];
            for (i, net) in nets.iter().enumerate() {
                for &(_, to, r) in from[net].iter().map(|&l| &links[l]) {
                    let r = r.unwrap_or(1e3);
                    m[i][i] += 1.0 / r;
                    match known(to) {
                        Some(at) => keys.iter().enumerate().for_each(|(k, (s, x))| m[i][nets.len() + k] += at.volts.get(s).map_or(0.0, |v| v[*x]) / r),
                        None => m[i][nets.iter().position(|&n| n == pieces + to).expect("it is round it")] -= 1.0 / r,
                    }
                }
            }
            let on_rim = |on: &Vec<usize>| rim.iter().any(|&(l, _)| on.contains(&links[l].1));
            let beside = self.unsaid.iter().find(|(on, _)| on_rim(on)).map(|(_, name)| name.clone());
            let mut to: Vec<(Sum, String)> = vec![];
            for own in rim.iter().flat_map(|&(l, _)| known(links[l].1)).flat_map(|at| &at.to) {
                if !to.contains(own) {
                    to.push(own.clone());
                }
            }
            for (net, v) in nets.iter().zip(solve(m, nets.len()).into_iter().flatten()) {
                let mut volts = Sum::new();
                keys.iter().zip(v).for_each(|((s, x), v)| volts.entry(*s).or_default()[*x] = v);
                self.at[net - pieces] = Some(At { piece: near, volts, to: to.clone() });
                self.beside.extend(beside.clone().map(|name| (net - pieces, name)));
            }
        }
    }

    /// What the supplies of unsaid volts tie together: a number for each net, of its piece or of itself.
    fn tie(&mut self, origins: &[(usize, String)]) {
        let pieces = self.joints.len();
        let mut tied: Vec<usize> = self.at.iter().enumerate().map(|(net, at)| at.as_ref().map_or(pieces + net, |at| at.piece)).collect();
        for (nets, _) in &self.unsaid {
            let to = tied[nets[0]];
            for from in nets.iter().map(|&net| tied[net]).collect::<BTreeSet<_>>() {
                tied.iter_mut().filter(|t| **t == from).for_each(|t| *t = to);
            }
        }
        for net in (0..self.at.len()).filter(|&net| self.at[net].is_none()) {
            if let Some((_, name)) = self.unsaid.iter().find(|(nets, _)| tied[nets[0]] == tied[net]) {
                self.hang.insert(net, name.clone());
            }
        }
        self.earthed = origins.iter().map(|(net, _)| tied[*net]).collect();
        self.tied = tied;
    }

    /// The supply whose volts nobody says and which, were they said, could give a net another reference than it has.
    fn could_move(&self, net: usize) -> Option<&str> {
        let on_earth = |at: &At| self.joints[at.piece].is_empty();
        if self.at[net].as_ref().is_none_or(on_earth) {
            return None;
        }
        let ties = |nets: &[usize]| nets.contains(&net) || (self.earthed.contains(&self.tied[net]) && self.tied[nets[0]] == self.tied[net]);
        self.unsaid.iter().find(|(nets, _)| ties(nets)).map(|(_, name)| &**name).or_else(|| self.beside.get(&net).map(|name| &**name))
    }

    /// The same of what is between two that are not of one piece.
    fn could_join(&self, a: usize, b: usize) -> Option<&str> {
        self.unsaid.iter().find(|(nets, _)| self.tied[a] == self.tied[b] && self.tied[nets[0]] == self.tied[a]).map(|(_, name)| &**name).or_else(|| self.could_move(b))
    }

    /// Against its own references.
    fn own(&self, net: usize) -> Option<Vec<(Sum, &str)>> {
        let at = self.at[net].as_ref()?;
        Some(at.to.iter().map(|(zero, name)| (plus(&at.volts, zero, -1.0), name.as_str())).collect())
    }

    fn between(&self, a: usize, b: usize) -> Option<Sum> {
        let (a, b) = (self.at[a].as_ref()?, self.at[b].as_ref()?);
        (a.piece == b.piece).then(|| plus(&a.volts, &b.volts, -1.0))
    }

    /// Every setting of the supplies in it, each in words; and whether these are all there are.
    fn settings(&self, of: &[usize]) -> (Vec<BTreeMap<usize, (f64, bool)>>, bool) {
        let values = |s: usize| {
            let mut all: Vec<(f64, bool)> = self.supplies[s].sets.iter().flat_map(|(v, ac)| v.map(|v| (v, *ac))).collect();
            all.dedup();
            all
        };
        let whole = of.iter().map(|&s| values(s).len()).try_fold(1usize, |all, k| all.checked_mul(k).filter(|&all| all <= SETTINGS)).is_some();
        let mut all = vec![BTreeMap::new()];
        for &s in of {
            let mut values = values(s);
            if !whole {
                values = vec![values[0], values[values.len() - 1]];
            }
            all = all.iter().flat_map(|by| values.iter().map(move |&v| by.iter().map(|(k, v)| (*k, *v)).chain([(s, v)]).collect::<BTreeMap<_, _>>())).take(SETTINGS).collect();
        }
        (all, whole)
    }

    fn is(&self, sum: &Sum, by: &BTreeMap<usize, (f64, bool)>) -> Is {
        let (mut dc, mut waves) = (0.0, vec![]);
        for (s, [along, across]) in sum {
            let (volts, ac) = by[s];
            if ac {
                waves.push((volts * along.hypot(*across)).abs());
            } else {
                dc += volts * along;
            }
        }
        let (all, most) = (waves.iter().sum::<f64>(), waves.iter().copied().fold(0.0, f64::max));
        Is { dc, ac: [(2.0 * most - all).max(0.0), all] }
    }

    /// What comes of it at every setting.
    fn tell(&self, asked: &Asked) -> Told {
        let of: Vec<usize> = asked.volts.iter().flat_map(|v| v.0.keys().copied()).collect::<BTreeSet<_>>().into_iter().collect();
        let (settings, whole) = self.settings(&of);
        let one = |by: &BTreeMap<usize, (f64, bool)>| {
            let of = asked.volts.iter().map(|(sum, to)| (self.is(sum, by), *to)).map(|(is, to)| (judge(is, asked), is, to));
            of.reduce(|a, b| if (b.0.0.rank(), b.0.1, b.1.most()) < (a.0.0.rank(), a.0.1, a.1.most()) { b } else { a }).expect("it is against something")
        };
        let found: Vec<_> = settings.iter().map(one).collect();
        let bad = |b: &Bears| b.rank() > 1;
        let at = (0..found.len())
            .reduce(|a, b| if (found[b].0.0.rank(), found[b].0.1) > (found[a].0.0.rank(), found[a].0.1 * (1.0 + 1e-9)) { b } else { a })
            .expect("there is a setting");
        let ((mut bears, part), is, to) = found[at].clone();
        // (Of a range what lies between its ends may be nothing.)
        let over_zero = of.iter().any(|&s| self.supplies[s].sets.iter().any(|(v, _)| v[0] != v[1])) && found.iter().any(|f| f.1.dc * is.dc < 0.0);
        let mut set = vec![];
        if bad(&bears) {
            // (Those that have more than one value.)
            let several = |s: &usize| settings.iter().any(|by| by[s] != settings[0][s]);
            let says = |k: usize| of.iter().filter(|s| several(s)).map(|s| format!("{} at {} V", self.supplies[*s].name, n(settings[k][s].0.abs()))).collect::<Vec<_>>().join(", ");
            let clears = (0..found.len()).find(|&k| !bad(&found[k].0.0));
            // One operating range has to be borne throughout. Separate ratings are alternatives.
            let alternatives = of.iter().any(|&s| self.supplies[s].sets.len() > 1);
            if (alternatives && clears.is_some()) || !whole || over_zero {
                set.push(says(at));
                set.extend(clears.map(says));
                bears = Bears::Unless(if let Bears::Unless(why) = bears { why } else { String::new() });
            }
        }
        let sure = bears == Bears::No;
        let f = asked.figure;
        let (show, rating) = crate::voltage_words([is.dc.abs(), is.ac[0], is.ac[1], is.most()].into_iter(), f.ac.into_iter().chain(f.dc));
        let needs = || if is.most() < 1e-6 { "nothing".into() } else { format!("a {} V rating", show(is.most())) };
        Told {
            bears,
            part,
            volts: if sure { is.sure() } else { is.most() },
            says: format!("{}, and {}", (asked.says)(&is.says(&show), to, &needs), asked.bears.says(f, rating)),
            joint: asked.joint.map(String::from),
            settings: set,
        }
    }
}

/// Volts against the figure for them, ac and dc apart; and how much of it they are.
fn judge(is: Is, asked: &Asked) -> (Bears, f64) {
    let Figure { ac, dc } = asked.figure;
    let (has_ac, has_dc) = (is.ac[1] > 1e-6, is.dc.abs() > 1e-6);
    let part = |has: f64, may: Option<f64>| may.map_or(0.0, |may| has / may);
    let over = |has: f64, may: Option<f64>| may.is_some_and(|may| !at_most(has, may));
    let mut most = part(is.ac[1], ac).max(part(is.dc.abs(), dc));
    let bears = if !has_ac && !has_dc {
        Bears::Fine
    } else if has_ac && has_dc && ac != dc {
        // Figures of ac alone and of dc alone say nothing of the two in one.
        if over(is.ac[1], ac) || over(is.dc.abs(), dc) || ac.is_none() || dc.is_none() { Bears::Unless("it bears ac and dc together".into()) } else { Bears::Fine }
    } else if over(is.ac[0], ac) || over(is.dc.abs(), dc) {
        most = part(is.ac[0], ac).max(part(is.dc.abs(), dc));
        Bears::No
    } else if over(is.ac[1], ac) {
        Bears::Unless("the waves of the two supplies stand so that less is left".into())
    } else if has_ac && has_dc && over(is.most(), ac) {
        most = part(is.most(), ac);
        Bears::Unless("it bears more of ac and dc together".into())
    } else if (has_ac && ac.is_none() && (asked.switching || over(is.ac[1], LOW.ac))) || (has_dc && dc.is_none() && (asked.switching || over(is.dc.abs(), LOW.dc))) {
        Bears::NotSaid
    } else {
        Bears::Fine
    };
    let bears = match (&asked.unless, bears) {
        (Some(why), Bears::No) => Bears::Unless(why.clone()),
        (None, Bears::No) if !over(is.ac[0], ac) && at_most(is.dc.abs(), asked.dc * dc.unwrap_or(0.0)) => {
            Bears::Unless(format!("its maker allows more of dc, as IEC 60227-1, 3.3 does, {} times", n(asked.dc)))
        }
        (_, bears) => bears,
    };
    (bears, most)
}

/// The load or the resistor between two nodes.
fn through(world: &World, a: usize, b: usize) -> String {
    let w = world.w;
    // (The middle of a load of three phases is no pin's net.)
    let on = |pins: &[Pin]| [a, b].iter().all(|&n| n >= w.pins.len() || pins.iter().any(|&p| world.copper.net(p) == n));
    let loads = w.loads.iter().map(|l| &l.pins[..]).filter(|pins| on(pins));
    let mut all = loads.map(|pins| w.names(pins)).chain(world.copper.ohms.iter().filter(|o| on(&[o.0, o.1])).map(|o| w.names(&[o.0, o.1])));
    all.next().unwrap_or_default()
}

/// Conductors that lie with each, in one jacket (true) or held with it.
pub fn beside(w: &Wiring) -> Vec<BTreeMap<usize, bool>> {
    let mut all = vec![BTreeMap::new(); w.cores.len()];
    for b in &w.bundles {
        for &i in &b.cores {
            all[i].extend(b.cores.iter().filter(|&&j| j != i).map(|&j| (j, false)));
        }
    }
    for (i, core) in w.cores.iter().enumerate() {
        all[i].extend((0..w.cores.len()).filter(|&j| j != i && w.cores[j].wire == core.wire).map(|j| (j, true)));
    }
    all
}

/// The other contacts of the connector each is in.
pub fn contacts(w: &Wiring) -> Vec<Vec<Pin>> {
    let with = |p: Pin| (0..w.pins.len()).filter(|&q| q != p && w.pins[q].port == w.pins[p].port).collect();
    (0..w.pins.len()).map(|p| if w.pins[p].limits.is_empty() { vec![] } else { with(p) }).collect()
}

const CONTACT_RATING: &str = "check the maker’s contact voltage rating for this supply. On your own part, put both documented ratings in the port, for example (limit 3A 250V)";

/// The one answer of all that was told of one thing: the worst, and what is left open of the rest.
fn answer(name: &str, told: Vec<Told>, to: &str, lacks: &str, not: Vec<String>, by: Option<&String>) -> Option<Fact> {
    let joints: Vec<String> = told.iter().filter(|t| t.bears.rank() > 1).filter_map(|t| t.joint.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    // (The first of two that are as bad.)
    let worst = told.into_iter().reduce(|a, b| if (b.bears.rank(), b.part, b.volts) > (a.bears.rank(), a.part * (1.0 + 1e-9), a.volts * (1.0 + 1e-9)) { b } else { a });
    let Some(worst) = worst else {
        if let Some(load) = by {
            let says = format!("what it stands at is not known: it hangs on what {load} takes, which nobody says");
            return Some(change(lacking("insulated", name, [lack(Whose::Measured, "the current {} draws", load)], says), "say its amps, by its maker's sheet"));
        }
        // It hangs between two supplies, and that is all that is known.
        let mut f = (!not.is_empty()).then(|| fact("insulated", name, NO_FAULT, "what it stands at is not known"))?;
        f.left_out = not;
        return Some(f);
    };
    let mut f = match &worst.bears {
        Bears::Fine => fact("insulated", name, NO_FAULT, worst.says),
        Bears::NotSaid => change(lacking("insulated", name, [lack(Whose::Maker, "the voltage {} is insulated for", name)], worst.says), lacks),
        Bears::No => change(fact("insulated", name, Verdict::No, worst.says), to),
        Bears::Unless(why) => {
            let mut ifs = vec![];
            if let Some(joint) = &worst.joint {
                let others: Vec<&str> = joints.iter().filter(|j| *j != joint).map(|j| &**j).collect();
                let more = if others.is_empty() { String::new() } else { format!(", and so with {}", others.join(" or ")) };
                ifs.push(format!("if {joint} is the joint that is on the earth{more}"));
            }
            ifs.extend(worst.settings.first().map(|s| format!("with {s}")));
            let ifs = if ifs.is_empty() { String::new() } else { format!(" {}", ifs.join(" and ")) };
            let unless = if why.is_empty() { String::new() } else { format!(", unless {why}") };
            let mut f = change(fact("insulated", name, HANGS, format!("a fault{ifs}{unless}: {}", worst.says)), to);
            f.notes.extend(worst.settings.get(1).map(|s| format!("it is none with {s}")));
            f.left_out.extend((!why.is_empty()).then(|| format!("whether {why}: nobody said")));
            f
        }
    };
    if f.held != Some(Verdict::No) {
        f.left_out.extend(not);
    }
    (f.value, f.unit) = (Some(worst.volts), "V".into());
    Some(f)
}

pub fn insulated(world: &World) -> Vec<Fact> {
    let w = world.w;
    let stands = Stands::new(world);
    let mut facts = vec![];
    // One question of each supply that does not say its volts: whether what is on it bears them.
    let mut hang: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for i in 0..w.cores.len() {
        facts.extend(conductor(world, &stands, i));
        if let Some(supply) = ends(world, &w.cores[i]).iter().find_map(|net| stands.hang.get(net)) {
            hang.entry(supply).or_default().push(w.core_name(i));
        }
    }
    // A live switch needs a switching rating even at extra-low voltage. A signal jumper with no supply on it does not.
    let mut missing = BTreeSet::new();
    for (k, j) in w.joins.iter().enumerate() {
        if j.when.is_empty() || j.how != crate::How::Copper || w.part(j.a) != w.part(j.b) {
            continue;
        }
        let rated = |p: usize| w.pins[p].limits.iter().any(|c| c.volts.is_some() && c.ac.is_some());
        if rated(j.a) || rated(j.b) {
            continue;
        }
        if missing.contains(w.part(j.a)) {
            continue;
        }
        let gap = |state: &World, stands: &Stands| stands.between(state.copper.net(j.a), state.copper.net(j.b)).is_some_and(|sum| !sum.is_empty());
        let live = if world.closed[k] {
            let opened = world.plan.opening(&world.state, k);
            gap(&opened, &Stands::new(&opened))
        } else {
            gap(world, &stands)
        };
        if live {
            missing.insert(w.part(j.a));
        }
    }
    facts.extend(missing.into_iter().map(|part| {
        lacking(
            "switching-voltage",
            part,
            [lack(Whose::Maker, "the ac and dc voltage the contacts of {} switch", part)],
            "the part gives no AC or DC switching voltage for these contacts",
        )
    }));
    // And one of each port on more than extra-low volts whose contacts say of none what they are good for, as a wire's make is asked.
    let mut missing_kind = BTreeMap::new();
    let mut unrated: BTreeMap<&str, Told> = BTreeMap::new();
    for (p, pin) in w.pins.iter().enumerate() {
        if pin.limits.iter().any(|c| c.volts.is_some()) {
            if let Some(f) = contact(world, &stands, p) {
                // A row rated for only one kind of supply lacks the same fact on every pin.
                // Keep faults, open switch gaps and unknown supply voltages separate.
                let mut ratings = pin.limits.iter().filter(|c| c.volts.is_some());
                let one = ratings.next().and_then(|c| c.ac.zip(c.volts));
                if let Some((ac, v)) = one.filter(|_| f.held == Some(crate::NOT_SAID) && f.value.is_some() && ratings.next().is_none() && crate::current::limits(w, p).0.is_empty())
                {
                    missing_kind.entry((&pin.port, ac, v.to_bits())).or_insert_with(Vec::new).push(f);
                } else {
                    facts.push(f);
                }
            }
            if let Some(supply) = stands.hang.get(&world.copper.net(p)) {
                hang.entry(supply).or_default().push(pin.name.clone());
            }
            continue;
        }
        let asked = alone(&stands, &[world.copper.net(p)], Figure { ac: None, dc: None }, 1.0, Rating::Contact("good for"));
        for told in asked.iter().map(|a| stands.tell(a)).filter(|t| t.bears == Bears::NotSaid) {
            if unrated.get(&*pin.port).is_none_or(|had| told.volts > had.volts) {
                unrated.insert(&pin.port, Told { says: format!("{}: {}", pin.name, told.says), ..told });
            }
        }
    }
    for ((port, ac, volts), mut group) in missing_kind {
        let count = group.len();
        group.sort_by(|a, b| b.value.unwrap().total_cmp(&a.value.unwrap()).then(a.about.on.cmp(&b.about.on)));
        let mut findings = group.into_iter();
        let mut f = crate::with_others(findings.next().unwrap(), findings);
        if count > 1 {
            let kind = if ac { "dc" } else { "ac" };
            f.notes[0] = format!("{count} contacts lack a {kind} voltage rating. On {}: {}", f.about.on, f.notes[0]);
            f.about.on = format!("{port}/({} V missing {kind})", f64::from_bits(volts));
            f.lacks = vec![lack(Whose::Maker, &format!("the {kind} voltage the contacts of {{}} are insulated for"), port)];
        }
        facts.push(f);
    }
    facts.extend(unrated.into_iter().filter_map(|(port, told)| answer(port, vec![told], "", CONTACT_RATING, vec![], None)));
    for (supply, on) in hang {
        let more = if on.len() > 12 { format!(" and {} more", on.len() - 12) } else { String::new() };
        let nominal = w.sources.iter().find(|s| w.names(&s.pins) == supply).and_then(|s| s.nominal.as_ref());
        let what = on[..on.len().min(12)].join(", ");
        let (says, figure, fix) = match nominal {
            Some(v) => (
                format!("{}. Check the insulation of {what}{more}", v.describe(supply)),
                "the operating voltage range of {}",
                "give the maker's operating range in (gives ... (range LO HI) ...)",
            ),
            None => (
                format!("nobody says what volts it gives, so whether what is on it bears them is not known: {what}{more}"),
                "the voltage {} gives",
                "say its volts, by its maker's sheet",
            ),
        };
        facts.push(change(lacking("insulated", supply, [lack(Whose::Maker, figure, supply)], says), fix));
    }
    facts
}

/// The nets a conductor is on: two where it is no more than a resistor.
fn ends(world: &World, core: &Core) -> Vec<usize> {
    core.ends.iter().flatten().map(|&p| world.copper.net(p)).collect::<BTreeSet<_>>().into_iter().collect()
}

fn volts_unsaid(supply: &str) -> String {
    format!("{supply}, whose volts nobody says, makes it less")
}

/// What a thing on `nets` has to bear by itself, against its own reference.
fn alone<'a>(stands: &'a Stands, nets: &[usize], figure: Figure, dc: f64, bears: Rating) -> Vec<Asked<'a>> {
    let says = |v: &str, to: &str, _: &dyn Fn() -> String| format!("it stands at {v} against {to}");
    let own = nets.iter().filter_map(|&net| Some((stands.own(net)?, stands.could_move(net).map(volts_unsaid))));
    own.map(|(volts, unless)| Asked { switching: false, volts, figure, unless, dc, joint: None, says: Box::new(says), bears }).collect()
}

/// The same, were another joint of its supplies the one on the earth.
fn earthed<'a>(stands: &'a Stands, nets: &[usize], figure: Figure, bears: Rating) -> Vec<Asked<'a>> {
    let mut all = vec![];
    for &net in nets {
        let (Some(own), Some(at)) = (stands.own(net), &stands.at[net]) else { continue };
        // (Of one that it stands on alone that is told already.)
        for (joint, name) in stands.joints[at.piece].iter().filter(|(_, name)| own.len() > 1 || own[0].1 != name) {
            let says = |v: &str, to: &str, _: &dyn Fn() -> String| format!("it stands at {v} against {to}");
            let of =
                |volts| Asked { switching: false, volts: vec![(volts, &**name)], figure, unless: Some(String::new()), dc: 1.0, joint: Some(name), says: Box::new(says), bears };
            all.extend(stands.between(net, *joint).map(of));
        }
    }
    all
}

/// What lies by something and is called `name` stands at so much against its own reference, and what lies by it has to bear that.
fn needs<'a>(stands: &'a Stands, nets: &[usize], theirs: &[usize], name: &str, figure: Figure, dc: f64, bears: Rating) -> Vec<Asked<'a>> {
    let of = |(volts, unless)| {
        let name = name.to_string();
        let says = move |v: &str, to: &str, needs: &dyn Fn() -> String| format!("it needs {} beside {name}, which stands at {v} against {to}", needs());
        Asked { switching: false, volts, figure, unless, dc, joint: None, says: Box::new(says), bears }
    };
    let joined = |net: usize| nets.iter().find_map(|&a| stands.could_join(a, net)).or_else(|| stands.could_move(net));
    theirs.iter().filter_map(|&net| Some((stands.own(net)?, joined(net).map(volts_unsaid)))).map(of).collect()
}

/// What is between the two, where that is known.
fn between<'a>(stands: &'a Stands, nets: &[usize], theirs: &[usize], name: &str, figure: Figure, unless: Option<&str>, dc: f64, bears: Rating) -> Vec<Asked<'a>> {
    let of = |volts| {
        let name = name.to_string();
        let says = move |v: &str, _: &str, _: &dyn Fn() -> String| format!("{v} are between it and {name}");
        Asked { switching: false, volts: vec![(volts, "")], figure, unless: unless.map(String::from), dc, joint: None, says: Box::new(says), bears }
    };
    theirs.iter().flat_map(|&net| nets.iter().filter_map(move |&a| stands.between(a, net))).map(of).collect()
}

fn conductor(world: &World, stands: &Stands, i: usize) -> Option<Fact> {
    let w = world.w;
    let core = &w.cores[i];
    let nets = ends(world, core);
    let whole = Rating::Wire("");
    let loose = Rating::Wire(" where its jacket is off");
    let two = Rating::Wire(" between two of its cores");
    let dc = if matches!(core.size, Some(Size::Mm2(_))) { DC } else { 1.0 };
    let mut asked: Vec<Asked> = vec![];
    let mut parted: Vec<Asked> = vec![];
    for (volts, bears) in [(Some(core.volts), whole), (core.loose_volts.map(Some), loose)].into_iter().filter_map(|(v, b)| Some((v?, b))) {
        let figure = volts.map_or(Figure { ac: None, dc: None }, Figure::one);
        asked.extend(alone(stands, &nets, figure, dc, bears));
        // (Its figure for two cores is that of all of it, not of what is loose.)
        let cores = core.between_volts.filter(|_| volts == core.volts);
        for (&j, &jacket) in &world.plan.beside[i] {
            let theirs = ends(world, &w.cores[j]);
            let name = format!("{}, {} with it", w.core_name(j), if jacket { "in one jacket" } else { "held together" });
            let unless = (jacket && cores.is_none()).then_some("its maker allows more between two cores, say (vec \"volts\" 300V 500V)");
            let mut all = between(stands, &nets, &theirs, &name, cores.map_or(figure, Figure::one), unless, dc, if cores.is_some() { two } else { bears });
            if jacket || all.is_empty() {
                all.extend(needs(stands, &nets, &theirs, &name, figure, dc, bears));
            }
            // (What is held is held by its jacket; and another cable's own jacket lies between.)
            let another = w.cores.iter().filter(|c| c.wire == w.cores[j].wire).count() > 1;
            match (jacket, another) {
                (true, _) => asked.extend(all),
                (false, _) if volts != core.volts => {}
                (false, true) => parted.extend(all),
                (false, false) => asked.extend(all),
            }
        }
        asked.extend(earthed(stands, &nets, figure, bears));
    }
    let mut not: Vec<String> = nets.iter().filter_map(|net| stands.meets.get(net).cloned()).collect();
    let far = parted.iter().map(|a| stands.tell(a)).filter(|t| t.bears != Bears::Fine).reduce(|a, b| if b.part > a.part { b } else { a });
    not.extend(far.map(|t| format!("whether the jacket of the other parts them well enough: {}", t.says)));
    let told = asked.iter().map(|a| stands.tell(a)).collect();
    let mut f = answer(
        &w.core_name(i),
        told,
        "a wire whose insulation bears it, or lead it apart from what has the volts",
        "verify the insulation voltage with the wire maker. In your own wire make, include the documented rating, for example (vec \"volts\" 300V)",
        not,
        nets.iter().find_map(|net| stands.lack.get(net)),
    )?;
    if core.volts.is_none() && f.held == Some(NO_FAULT) {
        let missing = if core.insulation_c.is_none() { "voltage and temperature ratings" } else { "voltage rating" };
        f.left_out.push(format!("insulation {missing} for {}. Check the wire maker’s data sheet", w.core_name(i)));
    }
    f.notes.insert(1, w.core_said(i));
    Some(f)
}

fn contact(world: &World, stands: &Stands, p: Pin) -> Option<Fact> {
    let w = world.w;
    let pin = &w.pins[p];
    let net = |p: Pin| world.copper.net(p);
    let kind = |ac: bool, of: &[&Contact]| of.iter().filter(|c| c.ac.is_none_or(|kind| kind == ac)).filter_map(|c| c.volts).reduce(f64::max);
    let figure = |of: &[&Contact]| Figure { ac: kind(true, of), dc: kind(false, of) };
    // What a contact that opens says of ac or of dc is what it switches: that stands across its gap, and says nothing of the earth.
    let (switches, bears) = crate::current::limits(w, p);
    let volts = |of: &[&Contact]| of.iter().any(|c| c.volts.is_some());
    let (gap, all) = (figure(&switches), figure(&bears));
    let (gap_says, all_says) = (Rating::Contact("made to switch"), Rating::Contact("good for"));
    let mut asked = vec![];
    if volts(&switches) {
        for (_, j) in w.joins.iter().enumerate().filter(|(k, j)| !j.when.is_empty() && !world.closed[*k] && (j.a == p || j.b == p)) {
            let q = if j.a == p { j.b } else { j.a };
            let volts = stands.between(net(p), net(q)).map(|v| vec![(v, "")]);
            let says = move |v: &str, _: &str, _: &dyn Fn() -> String| format!("{v} are between it and {} while it is open", w.name(q));
            asked.extend(volts.map(|volts| Asked { switching: true, volts, figure: gap, unless: None, dc: 1.0, joint: None, says: Box::new(says), bears: gap_says }));
        }
    }
    let nets = [net(p)];
    if volts(&bears) {
        asked.extend(alone(stands, &nets, all, 1.0, all_says));
        // A connector is good for its volts from one contact to the next.
        for &q in &world.plan.contacts[p] {
            let known = between(stands, &nets, &[net(q)], w.name(q), all, None, 1.0, all_says);
            asked.extend(if known.is_empty() { needs(stands, &nets, &[net(q)], w.name(q), all, 1.0, all_says) } else { known });
        }
        asked.extend(earthed(stands, &nets, all, all_says));
    }
    let not = stands.meets.get(&nets[0]).cloned().into_iter().collect();
    answer(&pin.name, asked.iter().map(|a| stands.tell(a)).collect(), "a contact of its volts", CONTACT_RATING, not, stands.lack.get(&nets[0]))
}
