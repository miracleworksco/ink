//! Wires through cable chains, and wires on what moves (docs/IR.md, Wiring).
//!
//! A chain parts a wire: what lies in it follows it, link by link, and what lies free on either side rides one part, the bed
//! or the carriage, and lies still on it. So free stretches are laid together by what they ride, where the machine stands
//! as the model loads, and carried from there as that part goes. In the chain each wire has its place, and its path is the
//! chain's own at that place: as long at every pose.
mod tilt;
use super::seats::{Lies, between, seat, to_wall};
use super::*;
use crate::graph::Node;
use crate::model::{CableChain, ChainRoom, Kind};
use crate::motion::Piece;
use crate::services::route::wired::{Ask, AskHold, Goes, Laid, Place, Settled, Step};
use ink_core::interval::I;
use ink_core::v3::{cross, direction, dot, norm, sub};
use std::collections::BTreeMap;

/// How far what rides a part may stray from it over the motion, mm: arithmetic, no more.
const RIDES: f64 = 1e-6;
/// What goes right round within one of so many stretches of the motion is taken as the round solid it sweeps.
const WHIRLS: usize = 16;
/// How many pieces of a motion bound where a point of it goes.
const PIECES: u32 = 1024;
/// How far aside of each other two clamps may be before a wire that goes from one to the other has a step in it, mm: under
/// this it is the rounding of a drawing, and finer than a wire is laid.
const ASIDE: f64 = 1e-3;
/// The most of its room what lies in a chain may fill (Tsubaki Kabelschlepp, Technical Handbook 2.05: "maximum cavity
/// fill should be less than or equal to 60% of cavity area",
/// https://www.ustsubaki.com/wp-content/uploads/kabelschlepp-02-technical_handbook.pdf).
const FILL: f64 = 0.6;
/// How much of a wire is straight past a chain's last hinge, by the link: its end piece.
const LED_OUT: f64 = 0.5;

/// A step of a wire's way. Where it stands is read once it is known what that rides.
#[derive(Clone)]
pub(super) enum Way {
    /// Laid through here, then let go.
    Through(Sexp, [NodeId; 3]),
    /// One of the holds.
    Held(usize),
    Spare(f64),
    Stretch(f64),
    /// One of the cable chains.
    Chain(usize),
}

/// A place that clamps wires.
pub(super) struct Holder {
    pub(super) name: String,
    pub(super) c: Sexp,
    pub(super) at: Xf,
    /// Where that is as the model loads, its origin and its axes: what it is known again by.
    pub(super) stood: [V3; 4],
    pub(super) grip: Option<f64>,
    pub(super) face: Option<f64>,
    pub(super) wide: Option<f64>,
    /// The places in it, where they were needed before its wires are laid.
    pub(super) seats: Vec<(String, Place)>,
    pub(super) tie: Option<Vec<[f64; 2]>>,
    pub(super) tie_guard: Option<NodeId>,
    /// The part it is: none for a place on a bigger one.
    pub(super) part: Option<Part>,
}

/// A part placed in the assembly: its path, what it is, and where.
#[derive(Clone)]
pub(super) struct Part {
    pub(super) path: String,
    pub(super) child: String,
    pub(super) at: Xf,
    /// The part whose own port it is put on, where it is a plug: it rides that one.
    pub(super) rides: Option<String>,
}

/// What stands in a wire's way.
#[derive(Clone)]
pub(super) enum Near {
    Part(Part),
    /// What was laid before it, by its path: where the model loads, what carries it from there, and how far it is to be kept from.
    Laid(String, NodeId, Option<Carried>, f64),
    /// What is round the assembly, by its path in the machine: as it stands where the model loads, which is what a wire that
    /// keeps its shape is laid round, and as it goes from there, where it does.
    Round(String, NodeId, Option<NodeId>),
}

/// How what is laid on a part that moves has moved since the model loaded, and that part by its instances from here down: none if
/// that is not known.
pub(super) type Carried = (Xf, Vec<String>);

/// A cable chain wires go through.
pub(super) struct Through {
    pub(super) name: String,
    pub(super) chain: Arc<CableChain>,
    /// Its instance's place.
    at: Xf,
    /// The rows and seats said: each wire by the wiring it is of and its name.
    rows: Vec<Vec<(usize, String)>>,
    seats: Vec<((usize, String), [f64; 2])>,
    /// What a wiring says its wires keep in it, mm, where that is not what it says of everywhere.
    clear: Vec<(usize, f64)>,
}

impl Through {
    /// How far a wiring's wires are to keep from its links and each other, where it says: of this chain, or of everywhere.
    fn keeps(&self, own: usize, clearance: Option<f64>) -> Option<f64> {
        self.clear.iter().find(|c| c.0 == own).map(|c| c.1).or(clearance)
    }
}

/// By (chain, wire), a wire's place in a cable chain.
pub(super) type Seats = BTreeMap<(usize, usize), [f64; 2]>;

/// Some wires as they are parted: what there is to ride, their free stretches, and what each is made of in order.
struct Sorted {
    groups: Vec<Option<Xf>>,
    frees: Vec<Free>,
    order: Vec<Vec<Of>>,
    /// Of each wire, at which of its two clamps it goes into each chain of its way (`ways_in`).
    turned: Vec<Vec<usize>>,
}

/// What one group is to the solver: its holds, by their place in the loom and as they stand, its wires, and the bodies near them.
struct Asked {
    held: Vec<usize>,
    holds: Vec<AskHold>,
    asks: Vec<Ask>,
    /// What is near, and how far each asks to be kept from.
    near: Vec<(String, NodeId, f64)>,
}

/// How long a stretch is cut, mm, and by whom: only what is stated proves anything of the wire (`Fixed`).
#[derive(Clone, Copy)]
pub(super) enum Cut {
    /// By the model, (stretch MM).
    Stated(f64),
    /// By Ink: as the stretch came to rest, or what the wire's others leave.
    Chosen(f64),
}

impl Cut {
    pub(super) fn mm(self) -> f64 {
        let (Cut::Stated(mm) | Cut::Chosen(mm)) = self;
        mm
    }
}

/// A free stretch of a wire: from its end, or a chain's, to the next.
pub(super) struct Free {
    pub(super) run: usize,
    pub(super) body: String,
    pub(super) cut: Option<Cut>,
    pub(super) clamps: Option<free::Clamps>,
    pub(super) ends: [(Xf, NodeId); 2],
    /// The part each end is on, by its path in the assembly.
    pub(super) on: [String; 2],
    /// The end link of a chain it comes out of there, by its path, and how far that reaches back round it.
    pub(super) out_of: [Option<(String, f64)>; 2],
    pub(super) steps: Vec<Way>,
    /// What of it the model fixes, once all of the wire is known.
    pub(super) fixed: Fixed,
    /// What it rides, which of the groups. None where its two ends ride parts that move apart.
    pub(super) group: Option<usize>,
    /// The hold at each of its ends that parts the wire there, one side of it from a loop on the other.
    pub(super) parted: [Option<usize>; 2],
}

/// What a wire is made of, in order: which of the free stretches, or which chain.
#[derive(Clone, Copy)]
enum Of {
    Free(usize),
    Chain(usize),
}

/// A stretch of a wire: its shape where the model loads, how that has moved, and how long it is.
pub(super) struct Lain {
    pub(super) shape: NodeId,
    pub(super) on: Option<Xf>,
    pub(super) length: f64,
    /// As it was laid free, or the chain it lies in, its place there and its line.
    pub(super) how: Result<Laid, (usize, [f64; 2], Value)>,
    /// Said beside its shape, of what bends as the chain does.
    pub(super) says: Vec<(&'static str, Value)>,
    /// Of one refused where the model loads that bends as the machine moves: zero there, and unknown elsewhere.
    pub(super) when: Option<NodeId>,
}

/// How far aside a wire's stripe is told by, in its radii: the stripe is as narrow as this is long.
pub(super) const STRIPED: f64 = 1.4;

impl Lain {
    /// That far aside of it: in a chain along its pins, which every bend there is square to.
    pub(super) fn beside(&self, radius: f64) -> V3 {
        self.how.as_ref().map_or([0., 0., STRIPED * radius], |l| l.beside(STRIPED))
    }

    pub(super) fn lies(&self) -> bool {
        self.how.as_ref().map_or(true, |l| l.refused.is_empty())
    }
}

/// A wire as it was laid, from end to end.
pub(super) struct Wired {
    pub(super) stretches: Vec<Lain>,
    /// Its tightest bend where it is free and lies, mm.
    pub(super) tightest: f64,
    /// Why it does not lie, of each stretch that was refused.
    pub(super) refused: Vec<Unlaid>,
    /// Zero where the rests used for that bend are known.
    pub(super) bend_guard: NodeId,
}

impl Wired {
    pub(super) fn length(&self) -> f64 {
        self.stretches.iter().map(|s| s.length).sum()
    }

    /// The length of each stretch of it that hangs in a loop between parts that move apart.
    pub(super) fn loops(&self) -> impl Iterator<Item = f64> + '_ {
        self.stretches.iter().filter(|s| s.how.as_ref().is_ok_and(|l| l.is_loop())).map(|s| s.length)
    }

    /// What each of its bodies is called: as it is, or NAME-1, NAME-2 where chains part it.
    pub(super) fn named(&self, name: &str) -> Vec<String> {
        match self.stretches.len() {
            1 => vec![name.to_string()],
            n => (1..=n).map(|k| format!("{name}-{k}")).collect(),
        }
    }
}

/// A tie round wires: the hold it is of, or which of those asked for, its frame and shape there, and how that has moved.
pub(super) struct Bound {
    pub(super) of: Result<usize, usize>,
    pub(super) frame: Value,
    pub(super) shape: Value,
    pub(super) node: NodeId,
    pub(super) on: Option<Xf>,
}

impl Bound {
    /// Other wires see the placed solid. Claims also read the local shape.
    fn guarded(mut self, doc: &mut Doc, loom: &Loom) -> Self {
        if let Ok(h) = self.of
            && let Some(guard) = loom.holds[h].tie_guard
        {
            self.node = doc.g.select(guard, self.node, self.node);
            if let Value::Field(f, _) = &mut self.shape {
                *f = doc.g.select(guard, *f, *f);
            }
        }
        self
    }
}

/// A sum of products, each by what it is a product of and how many times it is there.
#[derive(Clone, Default)]
struct Sum(BTreeMap<Vec<NodeId>, f64>);

impl Sum {
    /// The most products followed.
    const MOST: usize = 256;

    fn of(of: Vec<NodeId>, times: f64) -> Sum {
        Sum(BTreeMap::from([(of, times)]))
    }

    fn plus(mut self, o: &Sum, times: f64) -> Option<Sum> {
        for (of, k) in &o.0 {
            *self.0.entry(of.clone()).or_default() += k * times;
        }
        (self.0.len() <= Sum::MOST).then_some(self)
    }

    /// The number it is, where all that is in it but numbers cancels.
    fn fixed(&self) -> Option<f64> {
        self.0.iter().all(|(of, k)| of.is_empty() || k.abs() <= 1e-9).then(|| self.0.get(&Vec::new()).copied().unwrap_or(0.0))
    }

    fn times(&self, o: &Sum) -> Option<Sum> {
        self.0.iter().try_fold(Sum::default(), |s, (a, k)| {
            let by = o.0.iter().map(|(b, l)| {
                let mut of: Vec<NodeId> = a.iter().chain(b).copied().collect();
                of.sort_unstable();
                (of, k * l)
            });
            s.plus(&Sum(by.collect()), 1.0)
        })
    }
}

/// The chains a wire goes through, in order.
pub(super) fn chains_of(steps: &[Way]) -> impl Iterator<Item = usize> + '_ {
    steps.iter().filter_map(|s| if let Way::Chain(k) = s { Some(*k) } else { None })
}

/// Where this hold has a wire straight, as the model loads: none where it parts the wire.
pub(super) fn grip(run: &Run, wire: &Wired, hold: usize) -> Option<[V3; 2]> {
    let mut holds = run.holds();
    for (i, s) in wire.stretches.iter().enumerate() {
        let Ok(l) = &s.how else { continue };
        if let Some(at) = l.held.iter().find(|_| holds.next() == Some(hold)) {
            return Some(*at);
        }
        if wire.stretches.get(i + 1).is_some_and(|s| s.how.is_ok()) {
            holds.next(); // a grip that parts the wire
        }
    }
    None
}

/// What the tie of a hold where a loop begins is called among what is in a wire's way.
pub(super) fn tie_of(hold: &Holder) -> String {
    format!("the tie of {}", hold.name)
}

/// The holds where loops begin, each once, with a stretch that ends there.
fn partings(frees: &[Free]) -> Vec<(usize, usize)> {
    frees.iter().enumerate().filter_map(|(f, free)| Some((f, free.parted[1]?))).collect()
}

/// Which of a wire's stretches a tie at this hold goes round: both, where a loop begins there, the still one first.
pub(super) fn stretches_held(run: &Run, wire: &Wired, hold: usize) -> Vec<usize> {
    let mut holds = run.holds();
    for (i, s) in wire.stretches.iter().enumerate() {
        let Ok(l) = &s.how else { continue };
        if holds.by_ref().take(l.held.len()).any(|h| h == hold) {
            return vec![i];
        }
        if wire.stretches.get(i + 1).is_some_and(|s| s.how.is_ok()) && holds.next() == Some(hold) {
            let hangs = |k: usize| wire.stretches[k].how.as_ref().is_ok_and(Laid::is_loop);
            return if hangs(i) { vec![i + 1, i] } else { vec![i, i + 1] };
        }
    }
    Vec::new()
}

/// A wire's stretches for the record. `used` are the wiring's holds, by their number here.
pub(super) fn stretches_said(run: &Run, wire: &Wired, chains: &[Through], used: &[usize], clearance: Option<f64>) -> Vec<Stretch> {
    let mut holds = run.holds().filter_map(|h| used.iter().position(|&u| u == h));
    let mut previous = None;
    let said = |(i, (s, body)): (usize, (&Lain, String))| {
        let (chain, line, straight) = match &s.how {
            Err((k, at, line)) => (Some((*k, *at)), Some(line.clone()), None),
            Ok(l) => (None, None, Some((l.at, l.held.iter().map(|at| (holds.next().expect("a hold for each"), *at)).collect()))),
        };
        let (ends, held) = straight.unzip();
        let keeps = chain.and_then(|(k, _)| chains[k].keeps(run.own, clearance));
        let chain = chain.map(|(k, at)| (chains[k].name.clone(), at));
        let next = (chain.is_none() && wire.stretches.get(i + 1).is_some_and(|l| l.how.is_ok())).then(|| holds.next().expect("a hold between free stretches"));
        let clamps = [previous, next];
        previous = next;
        Stretch { body, length: s.length, chain, line, keeps, on: s.on, ends, clamps, held: held.unwrap_or_default() }
    };
    wire.stretches.iter().zip(wire.named(&run.name)).enumerate().map(said).collect()
}

/// Which of the places it was laid through a wire came to rest farthest from.
pub(super) fn strays(run: &Run, wire: &Wired) -> Option<Strays> {
    let places = run.steps.iter().filter_map(|s| if let Way::Through(e, _) = s { Some(e) } else { None });
    let mm = wire.stretches.iter().filter_map(|s| s.how.as_ref().ok()).flat_map(|l| l.strays.iter().copied());
    places.zip(mm).max_by(|a, b| a.1.total_cmp(&b.1)).map(|(place, mm)| Strays { mm, place: place.to_string() })
}

/// Where a wire runs farthest with nothing holding it. `past` is how much of it is loose core at each end.
/// `bare` is which of the holds have nothing drawn there.
pub(super) fn unheld(run: &Run, wire: &Wired, stretches: &[Stretch], holds: &[Hold], bare: &[bool], past: [f64; 2]) -> Option<Unheld> {
    let last = stretches.len() - 1;
    let mut longest: Option<Unheld> = None;
    for (i, (lain, s)) in wire.stretches.iter().zip(stretches).enumerate() {
        let Ok(laid) = &lain.how else { continue };
        let counts: Vec<bool> = s.held.iter().map(|(h, _)| !bare[*h]).collect();
        let mut runs = laid.runs(&counts);
        if runs.is_empty() {
            continue;
        }
        let end = |side: usize, beside: Option<usize>| match (s.clamps[side], beside.and_then(|b| stretches.get(b)?.chain.as_ref())) {
            (Some(h), _) => holds[h].name.clone(),
            (None, Some((chain, _))) => chain.clone(),
            (None, None) => run.on[side].to_string(),
        };
        if i == 0 {
            runs[0] += past[0];
        }
        if i == last {
            *runs.last_mut().expect("there is one") += past[1];
        }
        let stops: Vec<String> =
            [end(0, i.checked_sub(1))].into_iter().chain(s.held.iter().filter(|(h, _)| !bare[*h]).map(|(h, _)| holds[*h].name.clone())).chain([end(1, Some(i + 1))]).collect();
        for (mm, between) in runs.into_iter().zip(stops.windows(2)) {
            if longest.as_ref().is_none_or(|l| mm > l.mm) {
                longest = Some(Unheld { mm, between: [between[0].clone(), between[1].clone()] });
            }
        }
    }
    longest
}

impl Doc {
    /// A place as the model loads: its origin, and its axes.
    pub(super) fn stood_at(&self, x: &Xf) -> [V3; 4] {
        let at = |n: NodeId| self.load_eval(n);
        [x.t.map(at), [0, 1, 2].map(|i| at(x.r[i][0])), [0, 1, 2].map(|i| at(x.r[i][1])), [0, 1, 2].map(|i| at(x.r[i][2]))]
    }

    /// The cable chain a step names: one of the assembly being wired, or of one placed in it.
    pub(super) fn wired_chain(&mut self, path: &str, loom: &mut Loom) -> Option<usize> {
        let (names, child, rest) = self.wired_walk(path);
        let mut chain = self.assembly(&child)?.chain.clone().filter(|_| rest.is_empty())?;
        let name = names.join("/");
        if let Some(k) = loom.chains.iter().position(|c| c.name == name) {
            return Some(k);
        }
        // Where the assembly that has it is placed here.
        let (own, above) = names.split_last()?;
        let (mut under, mut within) = (self.identity(), None);
        for n in above {
            let i = self.wired_instance(within.as_deref(), n)?;
            (under, within) = (self.compose(&i.at, &under), Some(i.child));
        }
        let i = self.wired_instance(within.as_deref(), own)?;
        if !above.is_empty() {
            let [_, x, y, z] = self.stood_at(&under);
            let turned = |v: V3| std::array::from_fn(|i| v[0] * x[i] + v[1] * y[i] + v[2] * z[i]);
            let here = Arc::make_mut(&mut chain);
            here.clamps = here.clamps.map(|c| self.compose(&c, &under));
            here.axes = here.axes.map(turned);
            here.parts.iter_mut().for_each(|p| *p = format!("{}/{p}", above.join("/")));
        }
        let at = self.compose(&i.at, &under);
        loom.chains.push(Through { name, chain, at, rows: Vec::new(), seats: Vec::new(), clear: Vec::new() });
        Some(loom.chains.len() - 1)
    }

    /// What is placed as `name` in this assembly, or in the one being wired.
    fn wired_instance(&self, within: Option<&str>, name: &str) -> Option<Instance> {
        let all = within.map_or(Some(&self.building.as_ref()?.asm), |w| self.assembly(w));
        all?.instances.iter().find(|i| i.name == name).cloned()
    }

    /// `(within CHAIN (rows (WIRE ...) ...) (seat WIRE X Y) ... (clearance MM))`: where wires lie in a chain, by hand, and
    /// how near its links and each other.
    pub(super) fn wires_within(&mut self, w: &Sexp, chain: &Sexp, said: &[Sexp], loom: &mut Loom) -> R<()> {
        let how = "(within CHAIN (rows (WIRE ...) ...) (seat WIRE X Y) ... (clearance MM)): rows from the wall outside the bend in, each left to right; X to the right as the chain leaves its \
                   first clamp with the inside of its bend up, Y toward that inside, from the line of its hinges";
        let own = loom.own.len() - 1;
        let name = self.long(&self.path_in(chain)?);
        let Some(k) = loom.chains.iter().position(|c| c.name == name) else {
            return Err(self.err_hint(chain, format!("no wire here goes through a cable chain '{name}'"), Some(how.into())));
        };
        let (rows, seats) = (loom.chains[k].rows.iter().flatten(), loom.chains[k].seats.iter().map(|s| &s.0));
        let mut seen: Vec<String> = rows.chain(seats).filter(|(o, _)| *o == own).map(|(_, n)| n.clone()).collect();
        let mut wire = |me: &Self, e: &Sexp, loom: &Loom| -> R<(usize, String)> {
            let n = me.pin_name(e)?;
            let goes = loom.runs.iter().any(|r| r.own == own && r.name == n && chains_of(&r.steps).any(|c| c == k));
            if !goes || seen.contains(&n) {
                let why = if goes { "has two places in" } else { "does not go through" };
                return Err(me.err(w, format!("wire '{n}' {why} '{name}'")));
            }
            seen.push(n.clone());
            Ok((own, n))
        };
        for s in said {
            match s.head_args() {
                Some(("rows", rows)) if loom.chains[k].rows.is_empty() && !rows.is_empty() => {
                    for row in rows {
                        let Some(wires) = row.list().filter(|l| !l.is_empty()) else { return Err(self.err_hint(row, "a row is a list of wires", Some(how.into()))) };
                        let row = wires.iter().map(|n| wire(self, n, loom)).collect::<R<Vec<_>>>()?;
                        loom.chains[k].rows.push(row);
                    }
                }
                Some(("seat", [n, x, y])) => {
                    let n = wire(self, n, loom)?;
                    let mut mm = |e: &Sexp| {
                        let f = self.field_of(e, Quantity::Length, "a seat", &mut self.arg_env())?;
                        self.const_of(e, f)
                    };
                    let at = [mm(x)?, mm(y)?];
                    loom.chains[k].seats.push((n, at));
                }
                Some(("clearance", [mm])) if !loom.chains[k].clear.iter().any(|c| c.0 == own) => {
                    let f = self.field_of(mm, Quantity::Length, "a clearance", &mut self.arg_env())?;
                    match self.const_of(mm, f)? {
                        mm if mm >= 0.0 && mm.is_finite() => loom.chains[k].clear.push((own, mm)),
                        no => return Err(self.err(mm, format!("a clearance is 0 or more, not {no}"))),
                    }
                }
                _ => return Err(self.err_hint(s, format!("'{s}' says nothing of where wires lie"), Some(how.into()))),
            }
        }
        Ok(())
    }

    pub(super) fn moves(&self, x: &Xf) -> bool {
        x.r.iter().flatten().chain(&x.t).any(|&n| self.g.depends_on_t(n))
    }

    /// A placement as it stands where the model loads.
    pub(super) fn as_loaded(&mut self, x: &Xf) -> Xf {
        let (r, t) = (x.r.map(|row| row.map(|n| self.load_eval(n))), x.t.map(|n| self.load_eval(n)));
        let mut n = |v: f64| self.g.constant(v);
        Xf { r: r.map(|row| row.map(&mut n)), t: t.map(&mut n) }
    }

    /// How what stands at `x` has moved since the model loaded. Where it only slides, nothing turns.
    pub(super) fn moved(&mut self, x: &Xf) -> Xf {
        let was = self.as_loaded(x);
        if x.r.iter().flatten().any(|&n| self.g.depends_on_t(n)) {
            let back = self.inverse(&was);
            return self.compose(&back, x);
        }
        let mut out = self.identity();
        for i in 0..3 {
            if self.g.depends_on_t(x.t[i]) {
                out.t[i] = self.g.sub(x.t[i], was.t[i]);
            }
        }
        out
    }

    fn at_point(&mut self, p: [NodeId; 3]) -> Xf {
        Xf { t: p, ..self.identity() }
    }

    /// Which way a wire goes through a hold beside a loop: 1 along the hold's z, -1 against it. The loop does not tell, as it may
    /// stand off either side. What the wire comes from or goes on to there does, where that lies more along the hold than across it: a
    /// frame beside the hold, or, over a stretch that hangs still, the next hold or the wire's end. Anything less is the writer's to say.
    fn told_through(&self, run: &Run, steps: &[Way], loom: &Loom, h: usize, index: usize, moving: [bool; 2], tips: [V3; 2]) -> R<f64> {
        let [p, _, _, z] = loom.holds[h].stood;
        let next = |k: usize, step: Option<usize>| match step.map(|i| &steps[i]) {
            Some(Way::Through(_, p)) => Some(p.map(|n| self.load_eval(n))),
            _ if moving[k] => None,
            Some(Way::Held(o)) => Some(loom.holds[*o].stood[0]),
            _ => Some(tips[k]),
        };
        let stands = |i: &usize| matches!(steps[*i], Way::Through(..) | Way::Held(_));
        let beside = [(0..index).rev().find(stands), (index + 1..steps.len()).find(stands)];
        let (from, to) = (next(0, beside[0]), next(1, beside[1]));
        let part = |a: V3, b: V3| ink_core::v3::direction(ink_core::v3::sub(b, a)).map_or(0., |d| ink_core::v3::dot(d, z));
        let told: Vec<f64> =
            [from.map(|a| part(a, p)), to.map(|b| part(p, b))].into_iter().flatten().filter(|c| c.abs() > std::f64::consts::FRAC_1_SQRT_2).map(f64::signum).collect();
        match told[..] {
            [way] => Ok(way),
            [a, b] if a == b => Ok(a),
            _ => Err(self.err_hint(
                &run.c,
                format!("wire '{}': which way it goes through {} is not told: a loop beside a hold may stand off either side of it", run.name, loom.holds[h].name),
                Some("give the part a frame behind the hold, where the wire is to pass on the side away from the loop, and name it as the step next to the hold".into()),
            )),
        }
    }

    // Even without an exit direction, a stated stretch has to reach the centre of the grip.
    // A single pose can disprove reach. Missing a shortfall here leaves the direction error intact.
    fn short_at_grip(&mut self, run: &Run, hold: &Holder, grip: Xf, end: Xf, steps: &[Way]) -> Option<InkError> {
        let [Way::Stretch(mm)] = steps else { return None };
        let (a, b) = self.span_here()?;
        let distance = self.apart_of(end.t, grip.t);
        if !self.solves_read(&[distance]).is_empty() {
            return None;
        }
        let tape = Tape::new(&self.g, distance);
        let mut ctx = self.ctx_for(&[distance]);
        for t in [a, b, a.midpoint(b)] {
            ctx.t = t;
            let need = ink_core::eval::eval_interval(&tape, &ctx, [I::point(0.); 3], None).lo;
            if need.is_finite() && need > *mm {
                return Some(self.err(
                    &run.c,
                    format!("wire '{}': its {mm} mm stretch at {} is {:.1} mm too short at t={t}: even straight it needs {need:.1} mm", run.name, hold.name, need - mm),
                ));
            }
        }
        None
    }

    // Split at the middle of each grip. Each piece owns half the straight
    // length and faces out of the grip, opposite to its neighbour.
    // `steps` lead from one of `ends` to the other, a wire's own or a chain's, each on what `said` names. What rides along with a
    // chain's clamp stands still beside it, on whatever joints of its own it does so.
    fn loop_spans(&mut self, r: usize, steps: &[Way], ends: [(Xf, NodeId); 2], said: [&str; 2], loom: &Loom, gap: f64) -> R<Vec<(Free, bool)>> {
        let run = &loom.runs[r];
        let chained = run.steps.iter().any(|s| matches!(s, Way::Chain(_)));
        // A wire can go over a moving joint and back again. Only split
        // at the grips beside a moving loop. The other holds stay with
        // the stretches they carry and are packed and tied as usual.
        let held: Vec<_> = steps.iter().filter_map(|s| if let Way::Held(h) = s { Some(*h) } else { None }).collect();
        let mut start = (ends[0].0, said[0]);
        let mut moving = Vec::new();
        for end in held.iter().map(|&h| (loom.holds[h].at, loom.holds[h].c.sym().unwrap_or(""))).chain([(ends[1].0, said[1])]) {
            let apart = if chained && self.together(&start.0, &end.0) { None } else { Some(self.local_clamps(run, [start.0, end.0], [start.1, end.1])?) };
            moving.push(apart.is_some_and(|c| self.free_moves(&c)));
            start = end;
        }
        let split: Vec<usize> = held.iter().zip(moving.windows(2)).filter_map(|(&h, pair)| pair.contains(&true).then_some(h)).collect();
        if split.is_empty() {
            return Ok(Vec::new());
        }
        let mut spans = Vec::new();
        let mut first = ends[0];
        let mut name = said[0];
        let tip = |me: &Self, k: usize| {
            let (f, d) = ends[k];
            let [p, _, _, z] = me.stood_at(&f);
            ink_core::v3::add(p, ink_core::v3::scale(z, me.load_eval(d)))
        };
        let mut at = 0;
        for (i, part) in steps.split(|s| matches!(s, Way::Held(h) if split.contains(h))).enumerate() {
            let mut last = ends[1];
            let mut next = last;
            let mut to = said[1];
            if let Some(&h) = split.get(i) {
                let hold = &loom.holds[h];
                if loom.runs.iter().flat_map(Run::holds).filter(|&k| k == h).count() != 1 {
                    return Err(self.err_hint(
                        &run.c,
                        format!("wire '{}' crosses a moving joint at {}, which holds other wires too: give it a hold of its own", run.name, hold.name),
                        Some("for one cable in one clip, use (wire NAME MAKE (cores (CORE FROM TO) ...) ...) and name the hold once. Ink lays a round cable as one rod. Give separate moving wires their own holds. Flat ribbon cannot use a hold".into()),
                    ));
                }
                if hold.wide.is_some_and(|w| w < 2. * run.make.radius + gap) {
                    return Err(self.err(&run.c, format!("{} is too narrow for wire '{}'", hold.name, run.name)));
                }
                let index = steps.iter().position(|s| matches!(s, Way::Held(k) if *k == h)).unwrap();
                let nth = held.iter().position(|&k| k == h).unwrap();
                let mut f = hold.at;
                if let Some(face) = hold.face {
                    let mut off = self.identity();
                    off.t[1] = self.g.constant(face + ink_route::stands(run.make.radius) + 0.5 * gap);
                    f = self.compose(&off, &f);
                }
                let along = self
                    .told_through(run, steps, loom, h, index, [moving[nth], moving[nth + 1]], [tip(self, 0), tip(self, 1)])
                    .map_err(|why| self.short_at_grip(run, hold, f, first.0, part).or_else(|| self.short_at_grip(run, hold, f, ends[1].0, &steps[index + 1..])).unwrap_or(why))?;
                let flip = self.flip_x180();
                let back = self.compose(&flip, &f);
                // It bends no nearer than the hold's mouth, nor under the tie.
                let mut lead = hold.grip.map_or(run.make.radius, |mm| 0.5 * mm);
                if hold.tie.is_some() {
                    let wide = self.std_field("tie-wide", Vec::new(), &run.c)?;
                    lead = lead.max(0.5 * self.const_of(&run.c, wide)?);
                }
                let lead = self.g.constant(lead);
                last = (if along > 0. { back } else { f }, lead);
                next = (if along > 0. { f } else { back }, lead);
                to = hold.c.sym().unwrap_or("");
            }
            let (cut, own) = match part {
                [Way::Stretch(mm)] => (Some(Cut::Stated(*mm)), Vec::new()),
                _ => (None, part.to_vec()),
            };
            let of = held[at..].iter().take_while(|h| !split.contains(h)).count() + 1;
            let apart = moving[at..(at + of).min(moving.len())].contains(&true);
            at += of;
            let clamps = if apart || !chained { Some(self.local_clamps(run, [first.0, last.0], [name, to])?) } else { None };
            let parted = [i.checked_sub(1).map(|k| split[k]), split.get(i).copied()];
            let on = [name.into(), to.into()];
            spans.push((
                Free { run: r, body: String::new(), ends: [first, last], on, out_of: [None, None], steps: own, cut, clamps, group: None, parted, fixed: Fixed::default() },
                apart,
            ));
            first = next;
            name = to;
        }
        Ok(spans)
    }

    /// Seats these wires in their chains.
    pub(super) fn chains_seated(&mut self, loom: &Loom, runs: &[usize], seats: &mut Seats) -> R<()> {
        let c = loom.own[loom.runs[runs[0]].own].c.clone();
        (0..loom.chains.len()).try_for_each(|k| self.chain_seated(&c, loom, runs, k, seats))
    }

    /// The free stretches of these wires, by what they ride.
    fn sorted(&mut self, loom: &Loom, runs: &[usize], seats: &Seats, gaps: &[f64]) -> R<Sorted> {
        // What there is to ride: how each has moved, none where it never does.
        let mut groups: Vec<Option<Xf>> = Vec::new();
        let (mut frees, mut order, mut ways): (Vec<Free>, Vec<Vec<Of>>, Vec<Vec<usize>>) = (Vec::new(), Vec::new(), Vec::new());
        for &r in runs {
            let run = &loom.runs[r];
            let (sections, through) = parted(&run.steps);
            if let Some(twice) = through.iter().enumerate().find(|(i, k)| through[..*i].contains(k)) {
                return Err(self.err(&run.c, format!("wire '{}' goes through '{}' twice", run.name, loom.chains[*twice.1].name)));
            }
            let turned = self.ways_in(run, loom);
            let mut ports: Vec<[(Xf, NodeId); 2]> = Vec::new();
            let mut parts: Vec<[String; 2]> = Vec::new();
            let mut end_links: Vec<[Option<(String, f64)>; 2]> = Vec::new();
            for (&k, &turned) in through.iter().zip(&turned) {
                let chain = loom.chains[k].chain.clone();
                let at = seats[&(k, r)];
                let led = self.g.constant(LED_OUT * chain.pitch);
                ports.push([0, 1].map(|e| (self.chain_end(&chain, e ^ turned, at), led)));
                parts.push([0, 1].map(|e| chain.parts[e ^ turned].clone()));
                end_links.push([0, 1].map(|e| Some((format!("{}/{}", loom.chains[k].name, chain.end_link(e ^ turned)), -chain.end_links[e ^ turned][0][0]))));
            }
            let mut made = Vec::new();
            for (j, steps) in sections.into_iter().enumerate() {
                let first = if j == 0 { run.ends[0] } else { ports[j - 1][1] };
                let last = if j == through.len() { run.ends[1] } else { ports[j][0] };
                // A chain's clamp says best what is there; else the end does.
                let rides = if j == 0 && !through.is_empty() { last.0 } else { first.0 };
                let on = [if j == 0 { run.rides[0].to_string() } else { parts[j - 1][1].clone() }, if j == through.len() { run.rides[1].to_string() } else { parts[j][0].clone() }];
                let mut out_of = [if j == 0 { None } else { end_links[j - 1][1].clone() }, if j == through.len() { None } else { end_links[j][0].clone() }];
                let loops = self.loop_spans(r, &steps, [first, last], on.each_ref().map(String::as_str), loom, gaps[r])?;
                if !loops.is_empty() {
                    let count = loops.len();
                    for (i, (mut free, apart)) in loops.into_iter().enumerate() {
                        free.out_of = [out_of[0].take().filter(|_| i == 0), if i + 1 == count { out_of[1].take() } else { None }];
                        if !apart {
                            let x = free.clamps.as_ref().and_then(|c| c.carrier).unwrap_or(free.ends[0].0);
                            free.group = Some(self.group_of(&mut groups, x));
                        }
                        free.body = format!("{}-{}", run.name, made.len() + 1);
                        made.push(Of::Free(frees.len()));
                        frees.push(free);
                    }
                    made.extend(through.get(j).map(|&k| Of::Chain(k)));
                    continue;
                }
                // (Beside a chain, what stands still by its clamp needs none.)
                let clamps = if through.is_empty() || !self.together(&first.0, &last.0) {
                    Some(self.local_clamps(run, [first.0, last.0], on.each_ref().map(String::as_str))?)
                } else {
                    None
                };
                let apart = clamps.as_ref().is_some_and(|c| self.free_moves(c));
                let rides = clamps.as_ref().and_then(|c| c.carrier).unwrap_or(rides);
                let group = (!apart).then(|| self.group_of(&mut groups, rides));
                let body = if through.is_empty() { run.name.clone() } else { format!("{}-{}", run.name, made.len() + 1) };
                let (cut, steps) = match steps.as_slice() {
                    [Way::Stretch(mm)] => (Some(Cut::Stated(*mm)), Vec::new()),
                    _ => (None, steps),
                };
                made.push(Of::Free(frees.len()));
                frees.push(Free { run: r, body, ends: [first, last], on, out_of, steps, group, cut, clamps, parted: [None, None], fixed: Fixed::default() });
                made.extend(through.get(j).map(|&k| Of::Chain(k)));
            }
            order.push(made);
            ways.push(turned);
        }
        Ok(Sorted { groups, frees, order, turned: ways })
    }

    /// The holds as they are packed, before anything is laid: a wire that would be in the very part that holds it is not to be
    /// searched for a rest it cannot have. And where each jacket that is stripped from a hold on lies in that: it ends in line with
    /// its place there.
    pub(super) fn stripped_held(&mut self, loom: &mut Loom, runs: &[usize], seats: &Seats, gaps: &[f64]) -> R<()> {
        let from = |loom: &Loom, r: usize, k: usize| {
            let run = &loom.runs[r];
            run.jackets[k].as_ref().filter(|j| j.past().is_some()).and_then(|_| if k == 0 { run.holds().next() } else { run.holds().last() })
        };
        if !runs.iter().any(|&r| loom.runs[r].holds().next().is_some()) {
            return Ok(());
        }
        let c = loom.own[loom.runs[runs[0]].own].c.clone();
        let Sorted { groups, frees, .. } = self.sorted(loom, runs, seats, gaps)?;
        let mut in_it = Vec::new();
        for (f, h) in partings(&frees) {
            in_it.extend(self.parting(loom, &frees[f], h, &groups, &[], gaps)?.1.into_iter().map(|no| (frees[f].run, no)));
        }
        for (g, &on) in groups.iter().enumerate() {
            let here: Vec<usize> = (0..frees.len()).filter(|&f| frees[f].group == Some(g)).collect();
            if here.iter().any(|&f| frees[f].steps.iter().any(|s| matches!(s, Way::Held(_)))) {
                let Asked { holds, asks, .. } = self.group_asked(&c, loom, &frees, &here, on, &HashMap::new(), &[], gaps)?;
                in_it.extend(self.holds_tried(&c, &asks, &holds, &[])?.1.into_iter().map(|(w, no)| (frees[here[w]].run, no)));
            }
        }
        for (r, no) in in_it {
            loom.barred.entry(r).and_modify(|all| all.message = format!("{}. And {}", all.message, no.message)).or_insert(no);
        }
        for (g, &on) in groups.iter().enumerate() {
            let here: Vec<usize> = (0..frees.len()).filter(|&f| frees[f].group == Some(g)).collect();
            let of = |loom: &Loom, h: usize| here.iter().any(|&f| (0..2).any(|k| from(loom, frees[f].run, k) == Some(h)));
            if !(0..loom.holds.len()).any(|h| of(loom, h)) {
                continue;
            }
            let Asked { held, holds, asks, .. } = self.group_asked(&c, loom, &frees, &here, on, &HashMap::new(), &[], gaps)?;
            for (h, (grip, seats)) in held.into_iter().zip(self.wires_placed(&c, &asks, holds)?) {
                if !of(loom, h) {
                    continue;
                }
                for (&f, ask) in here.iter().zip(&asks) {
                    let Some((_, place)) = seats.iter().find(|s| s.0 == ask.name) else { continue };
                    for k in 0..2 {
                        if from(loom, frees[f].run, k) == Some(h) {
                            let run = &mut loom.runs[frees[f].run];
                            run.jackets[k].as_mut().expect("it is stripped").placed(place.at, 0.5 * grip + 2.0 * run.make.radius);
                        }
                    }
                }
                loom.holds[h].seats = seats;
            }
        }
        // (Beside a loop that moves a wire has its hold to itself, and is parted there.)
        for &r in runs {
            for k in 0..2 {
                let Some(h) = from(loom, r, k) else { continue };
                let (hold, run) = (&loom.holds[h], &mut loom.runs[r]);
                let radius = run.make.radius;
                let place = [0.0, hold.face.map_or(0.0, |face| face + ink_route::stands(radius) + 0.5 * gaps[r])];
                let jacket = run.jackets[k].as_mut().expect("it is stripped");
                if jacket.past().is_some_and(|p| p.place.is_none()) {
                    jacket.placed(place, 0.5 * hold.grip.unwrap_or(2.0 * radius) + 2.0 * radius);
                }
                self.jackets_end(run)?;
            }
        }
        Ok(())
    }

    /// The hold where a loop begins, with its one wire, among what is `near`: its tie, and why that or the wire has no room there.
    fn parting(&mut self, loom: &Loom, f: &Free, h: usize, groups: &[Option<Xf>], near: &[Near], gaps: &[f64]) -> R<(Vec<Bound>, Vec<InkError>)> {
        let (run, hold) = (&loom.runs[f.run], &loom.holds[h]);
        let mut groups = groups.to_vec();
        let g = self.group_of(&mut groups, hold.at);
        let on = groups[g];
        let rider = self.part_of(&hold.c);
        let ask = self.hold_asked(hold, on, &rider)?;
        // It goes straight through, whichever way: the tie is the same.
        let ends = [-1.0, 1.0].map(|way: f64| {
            let far = ink_core::v3::add(ask.at, ink_core::v3::scale(ask.axes[2], way * (hold.grip.unwrap_or(0.0) + 10.0 * run.make.radius)));
            let out = ask.axes[2].map(|v| -way * v);
            let across = [ask.axes[0], ink_core::v3::cross(out, ask.axes[0]), out];
            let r = std::array::from_fn(|i| std::array::from_fn(|k| self.g.constant(across[k][i])));
            (Xf { r, t: far.map(|v| self.g.constant(v)) }, self.g.constant(0.0))
        });
        let make = &run.make;
        let wire = Ask {
            name: run.name.clone(),
            ends,
            radius: make.radius,
            gap: gaps[f.run],
            between: Default::default(),
            bend: make.bend,
            weight: make.weight,
            ei: make.ei,
            steps: vec![Step::Held(0)],
            length: None,
            fixed: Fixed::default(),
            barred: None,
            bare: [true; 2],
            into: Default::default(),
            part: Default::default(),
            deep: [0.0; 2],
            on: Default::default(),
        };
        let nodes: Vec<NodeId> = self.near_kept(&run.c, near, on, &rider)?.into_iter().map(|n| n.1).collect();
        // (What holds it is its own, and not in its way.)
        let nodes: Vec<NodeId> = nodes.into_iter().filter(|n| !ask.parts.contains(n)).collect();
        let (ties, no) = self.holds_tried(&run.c, &[wire], &[ask], &nodes)?;
        Ok((ties.into_iter().map(|t| Bound { of: Ok(h), frame: t.frame, shape: t.shape, node: t.node, on }.guarded(self, loom)).collect(), no.into_iter().map(|n| n.1).collect()))
    }

    /// What the model fixes of each free stretch of a wire (`Fixed`), by all that the wire is made of.
    #[allow(clippy::too_many_arguments)]
    fn fix(&mut self, loom: &Loom, r: usize, made: &[Of], turned: &[usize], frees: &mut [Free], guided: &BTreeMap<(usize, usize), Lain>, seats: &Seats, gap: f64) -> R<()> {
        let run = &loom.runs[r];
        // Of each chain: how long the wire is in it at least, and how far off its place there may be. Unsaid, that is Ink's.
        let chain = |k: usize| {
            let (t, long) = (&loom.chains[k], guided[&(k, r)].length);
            if t.seats.iter().any(|((own, name), _)| *own == run.own && *name == run.name) {
                return (long, 0.);
            }
            let most = |of: fn(&ChainRoom) -> f64| t.chain.lanes.iter().map(of).fold(f64::NEG_INFINITY, f64::max);
            let (right, left, high, low) = (most(|l| l.right), -most(|l| -l.left), most(|l| l.high), -most(|l| -l.low));
            (t.chain.pitch * t.chain.links as f64 + std::f64::consts::PI * (t.chain.over - high), (right - left).hypot(high - low))
        };
        for (n, of) in made.iter().enumerate() {
            let Of::Free(f) = *of else { continue };
            let beside = [n.checked_sub(1).map(|n| made[n]), made.get(n + 1).copied()];
            for side in 0..2 {
                // (A chain's axes are square to one another but for rounding, and one near an axis of the model is put on that.)
                frees[f].fixed.aside[side] = if let Some(Of::Chain(k)) = beside[side] {
                    let [x, y, w] = loom.chains[k].chain.axes;
                    Some(dot(x, y).abs() + dot(x, w).abs() + 1e-12)
                } else {
                    None
                };
                (frees[f].fixed.off[side], frees[f].fixed.leads[side]) = match (beside[side], frees[f].parted[side]) {
                    // (Where it is loose from its jacket, that ends where Ink has it end.)
                    (None, _) if run.loose.iter().any(|l| l.side == side) => (f64::INFINITY, 0.),
                    (None, _) => (0., self.const_of(&run.c, frees[f].ends[side].1)?),
                    (Some(Of::Chain(k)), _) => (chain(k).1, 0.),
                    // (A hold that parts a loop has no other wire.)
                    (_, Some(h)) => {
                        let (hold, radius) = (&loom.holds[h], run.make.radius);
                        let across = hold.wide.map_or(0., |wide| (0.5 * wide - radius).max(0.));
                        let air = hold.face.map_or(0., |_| ink_route::stands(radius) - radius + 0.5 * gap);
                        (across.hypot(air), 0.5 * hold.grip.unwrap_or(0.))
                    }
                    _ => (f64::INFINITY, 0.),
                };
            }
        }
        // How long each is at least.
        let least = |me: &Self, of: &Of| match *of {
            Of::Chain(k) => chain(k).0,
            Of::Free(f) => match frees[f].cut {
                Some(Cut::Stated(mm)) => mm,
                Some(Cut::Chosen(_)) => 0.,
                None if frees[f].group.is_none() => 0.,
                None => {
                    let [a, b] = frees[f].ends.map(|(x, _)| me.stood_at(&x));
                    frees[f].fixed.apart(a[0], b[0], [a[3], b[3]])
                }
            },
        };
        let all: Vec<f64> = made.iter().map(|of| least(self, of)).collect();
        for (n, of) in made.iter().enumerate() {
            let Of::Free(f) = *of else { continue };
            // As the model says, just that; or at most what the others leave, which no rounding here makes less. (More than it is would
            // help a bend to be too much for it: so only what is said is asked for that. What is loose past a jacket is not in the
            // length of that.)
            let whole = run.length.filter(|_| run.loose.is_empty());
            let others = || all.iter().enumerate().filter(|(o, _)| *o != n).map(|(_, of)| of).sum::<f64>();
            let said = if let Some(Cut::Stated(mm)) = frees[f].cut { Some(mm) } else { whole.filter(|_| made.len() == 1) };
            let most = said.or_else(|| whole.map(|whole| whole * (1. + 1e-12) - others()));
            (frees[f].fixed.most, frees[f].fixed.exact) = (most, said.is_some());
        }
        // At which clamp it goes into each chain, Ink chose. So all this proves something only where it cannot lie the other ways either:
        // each leaves one stretch, by itself, less than its ends are apart.
        let chains: Vec<usize> = made.iter().filter_map(|of| if let Of::Chain(k) = *of { Some(k) } else { None }).collect();
        let place = |me: &Self, j: usize, clamp: usize| -> [V3; 2] {
            let (t, at) = (&loom.chains[chains[j]].chain, seats[&(chains[j], r)]);
            let [x, y, w] = t.axes;
            let hinge = me.stood_at(&t.clamps[clamp])[0];
            let inward = if clamp == 0 { at[1] } else { -at[1] };
            [std::array::from_fn(|i| hinge[i] + at[0] * w[i] + inward * y[i]), x.map(|v| -v)]
        };
        let whole = run.length.filter(|_| run.loose.is_empty());
        // (Of more than a few it is not asked.)
        let few = chains.len() <= 8;
        let other = (0..if few { 1usize << chains.len() } else { 0 }).filter(|way| (0..chains.len()).any(|j| way >> j & 1 != turned[j]));
        let mut turns = !few;
        for way in other {
            // Of each stretch: how far apart its ends are then, and how long it is said to be.
            let mut passed = 0;
            let mut each: Vec<(f64, Option<f64>)> = Vec::new();
            let mut within = 0.;
            for of in made {
                let f = match *of {
                    Of::Chain(k) => {
                        (passed, within) = (passed + 1, within + chain(k).0);
                        continue;
                    }
                    Of::Free(f) => f,
                };
                let free = &frees[f];
                let ends = [0, 1].map(|side| {
                    let beside = free.fixed.aside[side].map(|_| if side == 0 { (passed - 1, way >> (passed - 1) & 1 ^ 1) } else { (passed, way >> passed & 1) });
                    beside.map_or_else(
                        || {
                            let at = self.stood_at(&free.ends[side].0);
                            [at[0], at[3]]
                        },
                        |(j, clamp)| place(self, j, clamp),
                    )
                });
                let far = free.fixed.apart(ends[0][0], ends[1][0], [ends[0][1], ends[1][1]]);
                each.push((far, if let Some(Cut::Stated(mm)) = free.cut { Some(mm) } else { None }));
            }
            let least: Vec<f64> = each.iter().map(|&(far, said)| said.unwrap_or(far)).collect();
            let all = within + least.iter().sum::<f64>();
            let never = each.iter().any(|&(far, said)| said.is_some_and(|mm| mm < far * (1. - 1e-9))) || whole.is_some_and(|mm| mm < all * (1. - 1e-9));
            if !never {
                turns = true;
                break;
            }
        }
        for of in made {
            if let Of::Free(f) = *of {
                frees[f].fixed.turns = turns;
            }
        }
        Ok(())
    }

    /// Lays these wires: the free parts of each by what they ride, and the rest in its chains. `ties` are of wires, so far
    /// along the first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn wires_laid(
        &mut self,
        c: &Sexp,
        loom: &Loom,
        runs: &[usize],
        seats: &Seats,
        ties: &[(Vec<usize>, f64)],
        near: Vec<Near>,
        cores: &[Vec<Laid>],
        gaps: &[f64],
    ) -> R<(Vec<Wired>, Vec<Bound>)> {
        let Sorted { groups, mut frees, order, turned } = self.sorted(loom, runs, seats, gaps)?;
        // The ties where loops begin stand before any wire is laid.
        let (mut parting, mut no_room) = (Vec::new(), Vec::new());
        for (f, h) in partings(&frees).into_iter().filter(|(f, h)| loom.holds[*h].tie.is_some() && !loom.barred.contains_key(&frees[*f].run)) {
            let (ties, no) = self.parting(loom, &frees[f], h, &groups, &near, gaps)?;
            let part = self.part_of(&loom.holds[h].c);
            parting.extend(ties.into_iter().map(|t| (tie_of(&loom.holds[h]), t, part.clone())));
            no_room.extend(no.into_iter().next().map(|no| (frees[f].run, no)));
        }
        let mut near = near;
        near.extend(parting.iter().map(|(name, t, part)| Near::Laid(name.clone(), t.node, t.on.map(|x| (x, part.clone())), 0.0)));
        let mut guided: BTreeMap<(usize, usize), Lain> = BTreeMap::new();
        for (&(k, r), &at) in seats {
            let lain = self.guided(&loom.runs[r], &loom.chains[k], k, at)?;
            guided.insert((k, r), lain);
        }

        for ((&r, made), turned) in runs.iter().zip(&order).zip(&turned) {
            self.fix(loom, r, made, turned, &mut frees, &guided, seats, gaps[r])?;
        }

        // The groups one by one, and then those whose ends move apart. What a wire's own length leaves lies in the last of its
        // stretches to be laid that does not say its spare; the others are drawn as tight as they come to rest.
        let order_of = |f: usize| (frees[f].group.is_none(), frees[f].group, f);
        let mut laid: Vec<Option<Laid>> = frees.iter().map(|_| None).collect();
        let lies_not = |l: &Option<Laid>| l.as_ref().is_some_and(|l| !l.refused.is_empty());
        let last_of = |r: usize| {
            let spared = |f: usize| frees[f].steps.iter().any(|s| matches!(s, Way::Spare(_)));
            let of = (0..frees.len()).filter(|&f| frees[f].run == r && frees[f].cut.is_none());
            of.max_by_key(|&f| (frees[f].group.is_none(), !spared(f), order_of(f))).expect("a wire has a stretch")
        };
        let mut carried = vec![None; groups.len()];
        let mut turns = vec![false; groups.len()];
        let down = self.down_here(c)?;
        for (g, &on) in groups.iter().enumerate() {
            // Fixed separation still gives a moving wire when the carrier
            // tilts. Use the still solve only to find an unspecified cut.
            let axes = on.map(|x| self.gravity_at(&x, down)).unwrap_or_else(|| down.map(|v| self.g.constant(v)));
            let timed = axes.iter().any(|&n| self.g.depends_on_t(n));
            let params = self.params_read(&axes);
            if self.tilt_here().is_none() && !timed && params.is_empty() {
                continue;
            }
            let guided = |f: &Free| f.clamps.is_none() || f.steps.iter().any(|s| !matches!(s, Way::Spare(_)));
            turns[g] = !frees.iter().any(|f| f.group == Some(g) && guided(f));
            if turns[g] {
                continue;
            }
            // First lay each guided stretch on its link. Its bend and, until
            // we can follow that exact rest, its shape are known only there.
            if self.tilt_here().is_some() {
                return Err(self.err(c, "gravity turns across a guided wire: give the free stretch its own two clamps"));
            }
            if self.drawing.is_none() {
                let why = "a guided wire on a tilting part was settled only at the load pose".into();
                carried[g] = Some(self.rest_guard(c, &self.load_ctx_for(&axes), &params, timed, why)?);
            }
        }
        let mut ties_of: Vec<Vec<Bound>> = groups.iter().map(|_| Vec::new()).collect();
        let mut long: Vec<Option<f64>> = frees.iter().map(|f| f.cut.map(Cut::mm)).collect();
        // What each group was laid with: a stretch whose wire's others are laid after it, or with it, is laid again once
        // those say how long it is to be.
        let mut cuts: Vec<Option<HashMap<usize, f64>>> = vec![None; groups.len()];
        let mut settled = false;
        for _ in 0..6 {
            settled = true;
            for (g, &on) in groups.iter().enumerate() {
                let here: Vec<usize> = (0..frees.len()).filter(|&f| frees[f].group == Some(g)).collect();
                let mut cut = HashMap::new();
                for &f in &here {
                    let run = &loom.runs[frees[f].run];
                    if let Some(mm) = frees[f].cut.map(Cut::mm) {
                        cut.insert(f, mm);
                        continue;
                    }
                    let Some(whole) = run.length.filter(|_| last_of(frees[f].run) == f) else { continue };
                    let mut others = (0..frees.len()).filter(|&o| o != f && frees[o].run == frees[f].run);
                    // (Of one that was refused it is not known how long it is.)
                    if others.clone().any(|o| lies_not(&laid[o])) {
                        continue;
                    }
                    let Some(free) = others.try_fold(0., |all, o| Some(all + long[o]?)) else {
                        settled = false;
                        continue;
                    };
                    let rest = free + guided.iter().filter(|((_, r), _)| *r == frees[f].run).map(|(_, b)| b.length).sum::<f64>();
                    if rest >= whole {
                        // (Not known of a guess, which is as long as it is drawn.)
                        if self.may_guess() {
                            continue;
                        }
                        let long = if run.loose.is_empty() { "is" } else { "has a jacket" };
                        return Err(self
                            .err(&run.c, format!("wire '{}' {long} {whole:.1} mm long, and what lies in its cable chains and in its other stretches is {rest:.1} mm", run.name)));
                    }
                    cut.insert(f, whole - rest);
                }
                let as_was = |was: &HashMap<usize, f64>| was.len() == cut.len() && cut.iter().all(|(f, mm)| was.get(f).is_some_and(|w| (w - mm).abs() < 1e-6));
                if cuts[g].as_ref().is_some_and(as_was) {
                    continue;
                }
                settled &= cuts[g].is_none();
                if turns[g] && cut.len() == here.len() && here.iter().all(|&f| frees[f].steps.is_empty()) {
                    cut.iter().for_each(|(&f, &mm)| long[f] = Some(mm));
                } else {
                    // What the other groups lay is in the way of this one. (What tilts is followed later, and lies elsewhere than
                    // it was measured.)
                    let mut all = near.clone();
                    for (f, l) in frees.iter().zip(&laid) {
                        if let (Some(h), Some(l)) = (f.group.filter(|&h| h != g && !turns[h]), l.as_ref().filter(|l| l.refused.is_empty())) {
                            let label = format!("{}/{}/{}", self.building.as_ref().unwrap().asm.name, loom.own[loom.runs[f.run].own].name, f.body);
                            self.placed_labels.entry(l.node).or_insert_with(|| label.clone());
                            all.push(Near::Laid(label, l.node, groups[h].map(|x| (x, self.rigid_in(&f.on[0]))), gaps[f.run]));
                        }
                    }
                    for (h, ties) in ties_of.iter().enumerate().filter(|(h, _)| *h != g && !turns[*h]) {
                        let part = frees.iter().find(|f| f.group == Some(h)).map_or_else(Vec::new, |f| self.rigid_in(&f.on[0]));
                        all.extend(ties.iter().map(|t| Near::Laid(String::new(), t.node, t.on.map(|x| (x, part.clone())), 0.0)));
                    }
                    let lay = |me: &mut Self| me.group_laid(c, loom, &frees, &here, on, &cut, ties, &all, gaps);
                    let (wires, ties) = if turns[g] { self.by_cable(lay) } else { lay(self) }?;
                    for (&f, l) in here.iter().zip(wires) {
                        long[f] = frees[f].cut.map(Cut::mm).or(Some(l.length));
                        laid[f] = Some(l);
                    }
                    ties_of[g] = ties;
                }
                cuts[g] = Some(cut);
            }
            // (One of a wire laid again may be of another length than when the rest was cut by it.)
            if settled {
                break;
            }
        }
        if !settled {
            return Err(self.err(c, "the stretches of a wire with a (length MM) do not settle on how long each is: say the (spare MM) of all but one"));
        }
        // What a wire's own length leaves for the last of its stretches is not known while another part of it does not lie.
        let mut waits: HashMap<usize, InkError> = HashMap::new();
        for &r in runs {
            let run = &loom.runs[r];
            let mine: Vec<usize> = (0..frees.len()).filter(|&f| frees[f].run == r).collect();
            if run.length.is_none() || loom.barred.contains_key(&r) || mine.iter().all(|&f| frees[f].cut.is_some()) {
                continue;
            }
            let last = last_of(r);
            let what = if cores[r].iter().any(|c| !c.refused.is_empty()) {
                "one of its loose cores"
            } else if mine.iter().any(|&f| f != last && lies_not(&laid[f])) {
                "another stretch of it"
            } else {
                continue;
            };
            let no = self.err_hint(
                &run.c,
                format!("wire '{}' has a length, and {what} is not laid: what that leaves for the rest is not known", run.name),
                Some("it is laid once that is".into()),
            );
            match &mut laid[last] {
                Some(l) => l.refused.push(Unlaid::NotFound(no)),
                None => drop(waits.insert(last, no)),
            }
        }
        let mut bound: Vec<Bound> = ties_of.into_iter().flatten().collect();
        // A loop has no place where its tie has none.
        for (r, no) in no_room {
            let f = (0..frees.len()).find(|&f| frees[f].run == r && frees[f].group.is_none() && !waits.contains_key(&f));
            waits.extend(f.map(|f| (f, no)));
        }
        // (What does not lie still does not swing.)
        for (i, f) in frees.iter_mut().enumerate().filter(|(_, f)| f.group.is_some_and(|g| turns[g])) {
            if !lies_not(&laid[i]) {
                f.steps.clear();
                (f.group, f.cut, laid[i]) = (None, f.cut.or(long[i].map(Cut::Chosen)), None);
            }
        }
        for (f, no) in frees.iter().enumerate().filter(|(_, f)| f.group.is_none()).filter_map(|(i, f)| Some((i, loom.barred.get(&f.run)?))) {
            waits.insert(f, no.clone());
        }
        let mut guards = vec![None; frees.len()];
        if !self.pose_wires() && !self.may_guess() && self.drawing.is_none() && carried.iter().any(Option::is_some) {
            let mut around: Vec<_> = near
                .iter()
                .map(|n| match n {
                    Near::Round(name, still, moving) => Near::Laid(name.clone(), moving.unwrap_or(*still), None, 0.),
                    _ => n.clone(),
                })
                .collect();
            around.extend(bound.iter().map(|t| Near::Laid(t.of.map_or_else(|_| String::new(), |h| tie_of(&loom.holds[h])), t.node, t.on.map(|x| (x, Vec::new())), 0.0)));
            for (i, f) in frees.iter().enumerate() {
                let (Some(g), Some(l)) = (f.group, laid[i].as_mut()) else { continue };
                if carried[g].is_some()
                    && let Some(on) = groups[g]
                {
                    guards[i] = self.follow_guided(c, loom, &frees, i, on, &around, gaps, l, down)?;
                }
                if l.refused.is_empty() {
                    around.push(Near::Laid(f.body.clone(), l.node, groups[g].map(|x| (x, self.rigid_in(&f.on[0]))), gaps[f.run]));
                }
            }
        }
        let mut moving = if frees.iter().any(|f| f.group.is_none()) {
            // A whole length can supply the one remaining moving span.
            for &r in runs {
                let run = &loom.runs[r];
                let Some(whole) = run.length else { continue };
                let mut left = whole;
                let mut missing = None;
                for (i, f) in frees.iter().enumerate().filter(|(_, f)| f.run == r) {
                    if let Some(mm) = f.cut.map(Cut::mm).or_else(|| laid[i].as_ref().map(|l| l.length)) {
                        left -= mm;
                    } else if missing.replace(i).is_some() {
                        return Err(self.err(&run.c, format!("wire '{}' needs (stretch MM) between moving holds: more than one length is left to find", run.name)));
                    }
                }
                if let Some(i) = missing.filter(|i| !waits.contains_key(i)) {
                    if left <= 0. && self.may_guess() {
                        left = 1.;
                    }
                    if left <= 0. {
                        return Err(self.err_hint(
                            &run.c,
                            format!("wire '{}' has no length left for its moving stretch", run.name),
                            Some("increase (length MM) or shorten another stretch on this wire".into()),
                        ));
                    }
                    frees[i].cut = Some(Cut::Chosen(left));
                }
            }
            let mut around = near;
            // Two stretches with no chain between them meet in a grip: the end of the one is where the next begins.
            let meet = |w: &[Of]| if let [Of::Free(a), Of::Free(b)] = *w { Some([a, b]) } else { None };
            let grips: Vec<[usize; 2]> = order.iter().flat_map(|made| made.windows(2).filter_map(meet)).collect();
            for (i, (f, l)) in frees.iter().zip(&laid).enumerate() {
                if let (Some(group), Some(l)) = (f.group, l.as_ref().filter(|l| l.refused.is_empty())) {
                    let mut node = self.stretch_placed(l.node, groups[group]);
                    let beside = grips.iter().filter_map(|&[a, b]| if a == i { Some((b, 0)) } else { (b == i).then_some((a, 1)) });
                    for (end, _) in beside.filter(|(o, _)| frees[*o].group.is_none()).map(|(o, k)| frees[o].ends[k]) {
                        // The two halves of a grip share a cap at its middle.
                        let room = self.ball([0.; 3], 2. * loom.runs[f.run].make.radius + gaps[f.run]);
                        let room = self.warped(room, &end);
                        let outside = self.g.neg(room);
                        node = self.g.max(node, outside);
                    }
                    around.push(Near::Laid(f.body.clone(), node, None, gaps[f.run]));
                }
            }
            around.extend(bound.iter().map(|t| Near::Laid(String::new(), t.node, t.on.map(|x| (x, Vec::new())), 0.0)));
            if ties.iter().any(|(runs, _)| frees.iter().any(|f| f.group.is_none() && runs.contains(&f.run))) {
                return Err(self.err(c, "a tie cannot slide along a stretch that bends across a moving joint"));
            }
            // Those of wirings that share a hold, a chain or a contact are followed together, and round those before them: one that
            // does not settle leaves the others be.
            let mut made = HashMap::new();
            for (gap, owns) in super::groups(loom) {
                let here: Vec<usize> = (0..frees.len()).filter(|&f| frees[f].group.is_none() && owns.contains(&loom.runs[frees[f].run].own)).collect();
                if here.is_empty() {
                    continue;
                }
                let lain = self.apart_laid(c, loom, &frees, &here, &mut waits, &around, gap)?;
                let lies = here.iter().filter(|f| lain[f].how.as_ref().map_or(true, |l| l.refused.is_empty()));
                around.extend(lies.map(|f| Near::Laid(frees[*f].body.clone(), lain[f].shape, None, gaps[frees[*f].run])));
                made.extend(lain);
            }
            made
        } else {
            HashMap::new()
        };
        bound.extend(parting.into_iter().map(|p| p.1));
        let mut wires = Vec::new();
        for (&r, made) in runs.iter().zip(order) {
            let mut w = Wired { stretches: Vec::new(), tightest: f64::INFINITY, refused: Vec::new(), bend_guard: self.g.constant(0.) };
            let run = &loom.runs[r];
            let mine: Vec<usize> = (0..frees.len()).filter(|&f| frees[f].run == r).collect();
            // How long it is outside its chains is what they leave of it, each by the place in it: here, one that Ink chose.
            let chosen = made.iter().filter_map(|of| if let Of::Chain(k) = *of { Some(&loom.chains[k]) } else { None });
            let chosen = chosen.filter(|t| !t.seats.iter().any(|((own, name), _)| *own == run.own && *name == run.name)).map(|t| t.name.as_str()).next_back();
            for of in made {
                w.stretches.push(match of {
                    Of::Chain(k) => guided.remove(&(k, r)).expect("it was made"),
                    Of::Free(f) if frees[f].group.is_none() => {
                        let lain = moving.remove(&f).expect("each was laid");
                        w.refused.extend(lain.how.iter().flat_map(|l| l.refused.iter().cloned()));
                        lain
                    }
                    Of::Free(f) => {
                        let mut l = laid[f].take().expect("every group was laid");
                        self.led_whole(run, &mut l, [mine.first() == Some(&f), mine.last() == Some(&f)]);
                        if frees[f].cut.is_some() {
                            // (It is a (stretch MM) that says how long it is.)
                            for hint in l.refused.iter_mut().filter_map(|no| no.why_mut().hint.as_mut()) {
                                *hint = hint.replace("(length MM), or that much more (spare MM)", "(stretch MM)");
                            }
                        } else if run.length.is_some()
                            && let Some(chain) = chosen.filter(|_| !frees[f].steps.iter().any(|s| matches!(s, Way::Stretch(_))))
                        {
                            for no in l.refused.iter_mut().filter(|no| matches!(no, Unlaid::NotFound(_))) {
                                let no = no.why_mut();
                                let Some(hint) = no.hint.as_mut().filter(|h| h.starts_with("give it a longer (length MM)")) else { continue };
                                hint.push_str(". Or seat it there by (within CHAIN (seat WIRE X Y) ...): nearer the inside of the bend it takes less of its length");
                                // (Too short is what is proven so. This is short where Ink put it.)
                                let more = no.message.split_once(" more than it has").and_then(|(before, _)| before.rsplit(", ").next()).map(str::to_string);
                                let short = more.map_or("too short".into(), |more| format!("{more} short"));
                                let place = format!("{short} in the place Ink chose for it in '{chain}', and may fit nearer the inside of the bend: it has ");
                                no.message = no.message.replacen("too short: it has ", &place, 1);
                            }
                        }
                        let group = frees[f].group.expect("it rides one part");
                        if let Some(guard) = carried[group] {
                            let shape_guard = guards[f].unwrap_or(guard);
                            l.node = self.g.select(shape_guard, l.node, l.node);
                            w.bend_guard = self.g.add(w.bend_guard, guard);
                        }
                        self.judged(&run.c, &run.name, &mut l)?;
                        if l.refused.is_empty() {
                            w.tightest = w.tightest.min(l.tightest);
                        }
                        w.refused.extend(l.refused.iter().cloned());
                        Lain { shape: l.node, on: groups[group], length: l.length, how: Ok(l), says: Vec::new(), when: None }
                    }
                });
            }
            // Whatever its stretches say: its whole length against the way from pin to pin.
            if let Some(whole) = run.length.filter(|_| run.loose.is_empty() && !self.may_guess()) {
                let leads = [self.const_of(&run.c, run.ends[0].1)?, self.const_of(&run.c, run.ends[1].1)?];
                let [a, b] = run.ends.map(|(x, _)| {
                    let [point, row, _, exit] = self.stood_at(&x);
                    ink_route::Port { point, exit, lead: 0., row }
                });
                if let Some(proof) = (Fixed { most: Some(whole), leads, ..Fixed::default() }).never(a, &[], b, 0., run.make.bend) {
                    debug_assert!(!w.refused.is_empty(), "wire '{}' lies, and is said to be too short", run.name);
                    w.refused.iter_mut().for_each(|no| *no = Unlaid::Never(no.why().clone(), proof));
                }
            }
            if let Some(total) = run.length.filter(|_| w.refused.is_empty() && !self.may_guess())
                && run.steps.iter().any(|s| matches!(s, Way::Stretch(_)))
                && (total - w.length()).abs() > RIDES
            {
                return Err(self.err(&run.c, format!("wire '{}' says {total} mm but its stretches add up to {:.3} mm", run.name, w.length())));
            }
            wires.push(w);
        }
        Ok((wires, bound))
    }

    /// A cable that is led into what one core of it goes to: its jacket ends before that. `ends`: which of the wire's own this
    /// stretch has.
    fn led_whole(&self, run: &Run, l: &mut Laid, ends: [bool; 2]) {
        for (side, end) in ["from", "to"].into_iter().enumerate() {
            let at = format!("no way out at its end at {}:", run.said[side]);
            let whole = ends[side] && run.make.cores.len() > 1 && !run.loose.iter().any(|c| c.side == side);
            for no in l.refused.iter_mut().map(Unlaid::why_mut).filter(|no| whole && no.message.contains(&at)) {
                no.hint = Some(format!("its jacket goes all the way in there: (strip {end} MM) ends it that far before. Or {}", no.hint.take().unwrap_or_default()));
            }
        }
    }

    /// Whether what stands at one of these stands still to the other, all through the motion.
    pub(super) fn together(&mut self, a: &Xf, b: &Xf) -> bool {
        if !self.moves(a) && !self.moves(b) {
            return true;
        }
        let on = self.moved(a);
        self.rides(&on, b)
    }

    fn step_stands(&mut self, s: &Way, loom: &Loom) -> Option<Xf> {
        match s {
            Way::Held(h) => Some(loom.holds[*h].at),
            Way::Through(_, p) => Some(self.at_point(*p)),
            Way::Spare(_) | Way::Stretch(_) | Way::Chain(_) => None,
        }
    }

    /// At which of its two clamps a wire comes into each chain of its way: so that as many of its free stretches as can be
    /// ride one part from end to end, and it is short, over the whole way at once.
    pub(super) fn ways_in(&mut self, run: &Run, loom: &Loom) -> Vec<usize> {
        let (sections, through) = parted(&run.steps);
        if through.is_empty() {
            return Vec::new();
        }
        let stands: Vec<Vec<Xf>> = sections.iter().map(|s| s.iter().filter_map(|s| self.step_stands(s, loom)).collect()).collect();
        // A free stretch that comes apart in time can prevent the wire being laid at all. Among equal choices,
        // keep its ends together on the sliders, then choose the shorter way at the loaded pose.
        type Cost = (usize, usize, f64);
        let less = |a: &Cost, b: &Cost| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.total_cmp(&b.2));
        let leg = |me: &mut Self, (mut timed, mut sliders, far): Cost, j: usize, from: Xf, to: Xf| {
            let mut length = 0.0;
            let stops = &stands[j];
            for (a, b) in std::iter::once(&from).chain(stops).zip(stops.iter().chain([&to])) {
                if !me.together(a, b) {
                    timed += 1;
                } else if (me.slider_moves(a) || me.slider_moves(b)) && !me.slides_as_one(a, b) {
                    sliders += 1;
                }
                length += norm(sub(me.stood_at(a)[0], me.stood_at(b)[0]));
            }
            (timed, sliders, far + length)
        };
        // The best way so far that leaves the last chain at each of its clamps.
        let mut best: Vec<(Cost, Vec<usize>, Xf)> = vec![((0, 0, 0.0), Vec::new(), run.ends[0].0)];
        for (j, &k) in through.iter().enumerate() {
            let clamps = loom.chains[k].chain.clamps;
            let on = [0, 1].map(|turned| {
                let ways = best.iter().map(|(cost, ways, from)| {
                    let next = leg(self, *cost, j, *from, clamps[turned]);
                    (next, ways.iter().copied().chain([turned]).collect::<Vec<_>>(), clamps[1 ^ turned])
                });
                ways.min_by(|a, b| less(&a.0, &b.0)).expect("there is a way to it")
            });
            best = on.into();
        }
        let ends = best.into_iter().map(|(cost, ways, from)| (leg(self, cost, through.len(), from, run.ends[1].0), ways));
        ends.min_by(|a, b| less(&a.0, &b.0)).expect("a wire has an end").1
    }

    /// A wire's end at one of a chain's clamps, at its place in the link: out of the chain along the chain's own line, x
    /// across the chain.
    fn chain_end(&mut self, chain: &CableChain, clamp: usize, at: [f64; 2]) -> Xf {
        let [x, y, w] = chain.axes;
        let inward = if clamp == 0 { y } else { y.map(|v| -v) };
        let z = x.map(|v| -v);
        let across = cross(z, w);
        let hinge = chain.clamps[clamp];
        let mut end = self.as_loaded(&hinge);
        for i in 0..3 {
            end.r[i] = [w[i], across[i], z[i]].map(|v| self.g.constant(v));
            let off = self.g.constant(at[0] * w[i] + at[1] * inward[i]);
            end.t[i] = self.g.add(end.t[i], off);
        }
        if self.slider_moves(&hinge) {
            let on = self.by_sliders(hinge);
            return self.compose(&end, &on);
        }
        if self.moves(&hinge) {
            let on = self.moved(&hinge);
            return self.compose(&end, &on);
        }
        end
    }

    /// How what stands at `x` has gone since the model loaded, with the motion or where a slider stands.
    pub(super) fn carried(&mut self, x: &Xf) -> Xf {
        if self.slider_moves(x) { self.by_sliders(*x) } else { self.moved(x) }
    }

    /// How what stands at `x` goes with the sliders, from where they stood as the model loaded. Where it only slides, nothing turns.
    fn by_sliders(&mut self, x: Xf) -> Xf {
        let mut slide = x;
        if slide.r.iter().flatten().all(|&n| self.unmoved(n)) {
            slide = self.identity();
            slide.t = x.t;
        }
        let here = self.as_loaded(&slide);
        let back = self.inverse(&here);
        self.compose(&back, &slide)
    }

    /// Whether the sliders take these two places along as one.
    pub(super) fn slides_as_one(&mut self, a: &Xf, b: &Xf) -> bool {
        let [a, b] = [a, b].map(|x| self.by_sliders(*x));
        self.alike(&a, &b)
    }

    /// The group of what rides with `x`, a new one if there is none.
    fn group_of(&mut self, groups: &mut Vec<Option<Xf>>, x: Xf) -> usize {
        if self.slider_moves(&x) {
            let on = self.by_sliders(x);
            return groups.iter().position(|g| g.is_some_and(|g| self.alike(&g, &on))).unwrap_or_else(|| {
                groups.push(Some(on));
                groups.len() - 1
            });
        }
        let moves = self.moves(&x);
        let known = groups.iter().position(|g| match g {
            Some(on) => moves && !self.slider_moves(on) && self.rides(on, &x),
            None => !moves,
        });
        known.unwrap_or_else(|| {
            let on = moves.then(|| self.moved(&x));
            groups.push(on);
            groups.len() - 1
        })
    }

    /// Whether `x` goes as `on` does, all through the motion: it is, in the formulas themselves and at no chosen moment, where it
    /// stood as the model loaded and then carried by that.
    fn rides(&self, on: &Xf, x: &Xf) -> bool {
        let (was, mut known) = (self.stood_at(x), HashMap::new());
        let mut same = |of: [(NodeId, f64); 4], x: NodeId| {
            let carried = of.iter().filter(|o| o.1 != 0.0).try_fold(Sum::default(), |s, (n, times)| s.plus(&self.sum_of(*n, false, &mut known)?, *times));
            let off = carried.and_then(|to| to.plus(&self.sum_of(x, false, &mut known)?, -1.0));
            off.is_some_and(|d| d.0.iter().all(|(of, k)| k.abs() <= if of.is_empty() { RIDES } else { 1e-9 }))
        };
        // Where its origin and its axes stood, each carried.
        (0..3).all(|i| {
            let [a, b, c] = on.r[i];
            (0..4).all(|j| same([(a, was[j][0]), (b, was[j][1]), (c, was[j][2]), (on.t[i], if j == 0 { 1.0 } else { 0.0 })], if j == 0 { x.t[i] } else { x.r[i][j - 1] }))
        })
    }

    /// Whether a number is the same at every t and every slider.
    pub(super) fn unmoved(&self, n: NodeId) -> bool {
        self.g.constant_value(n).is_some() || !self.g.value_depends_on(n, |v| matches!(v, Var::T | Var::Param(_)))
    }

    /// How far one number is from another, where that is the same at every t and every slider: however each came to be worked out.
    pub(crate) fn off(&self, a: NodeId, b: NodeId) -> Option<f64> {
        if a == b {
            return Some(0.0);
        }
        let mut known = HashMap::new();
        self.sum_of(a, true, &mut known)?.plus(&self.sum_of(b, true, &mut known)?, -1.0)?.fixed()
    }

    /// This placement, each number of it that is the same at every t and every slider as that number: however it came to be worked out.
    pub(super) fn settled(&mut self, x: &Xf) -> Xf {
        let mut known = HashMap::new();
        let mut one = |n: NodeId| self.sum_of(n, true, &mut known).and_then(|s| s.fixed()).map_or(n, |v| self.g.constant(v));
        Xf { r: x.r.map(|r| r.map(&mut one)), t: x.t.map(&mut one) }
    }

    /// Whether two placements are one, but for the last digits of the arithmetic.
    pub(super) fn alike(&self, a: &Xf, b: &Xf) -> bool {
        a.t.iter().chain(a.r.iter().flatten()).zip(b.t.iter().chain(b.r.iter().flatten())).all(|(&a, &b)| self.off(a, b).is_some_and(|d| d.abs() <= RIDES))
    }

    /// A number as the sum of products it is, of what is neither, the sliders in it left open or where they stand. None where that
    /// is long: then it is not known what it is.
    fn sum_of(&self, n: NodeId, sliders: bool, known: &mut HashMap<NodeId, Option<Sum>>) -> Option<Sum> {
        let still = |n: NodeId| if sliders { self.unmoved(n) } else { !self.g.depends_on_t(n) };
        if still(n) {
            return Some(Sum::of(Vec::new(), self.load_eval(n)));
        }
        if let Some(s) = known.get(&n) {
            return s.clone();
        }
        let mut of = |n: NodeId| self.sum_of(n, sliders, known);
        let sum = match self.g.nodes[n as usize] {
            Node::Bin(BinOp::Add, a, b) => of(a).zip(of(b)).and_then(|(a, b)| a.plus(&b, 1.0)),
            Node::Bin(BinOp::Sub, a, b) => of(a).zip(of(b)).and_then(|(a, b)| a.plus(&b, -1.0)),
            Node::Bin(BinOp::Mul, a, b) => of(a).zip(of(b)).and_then(|(a, b)| a.times(&b)),
            Node::Bin(BinOp::Div, a, b) if still(b) => of(a).and_then(|a| Sum::default().plus(&a, 1.0 / self.load_eval(b))),
            Node::Un(UnOp::Neg, a) => of(a).and_then(|a| Sum::default().plus(&a, -1.0)),
            Node::Tag(_, a) | Node::Real(a) => of(a),
            _ => Some(Sum::of(vec![n], 1.0)),
        };
        known.insert(n, sum.clone());
        sum
    }

    /// The part a step names, by its instances from here down, if what it names there stands still in that part.
    fn part_of(&self, step: &Sexp) -> Vec<String> {
        self.rigid_in(step.sym().or_else(|| step.head_args().and_then(|(_, a)| a.first()?.sym())).unwrap_or(""))
    }

    /// The part whose own frame, hold or port this is, by its instances from here down: what stands there goes as the part does.
    /// Nothing where the part itself moves that, by t or by a slider: then only the placement says how it goes.
    pub(super) fn rigid_in(&self, path: &str) -> Vec<String> {
        let (at, child, rest) = self.wired_walk(path);
        match self.stays_in(&child, &rest.join("/")) {
            true => at,
            false => Vec::new(),
        }
    }

    /// `x` as it stands where its group is laid, if it rides with that group: as it stands still in a part, and no joint between that
    /// and the group's; or, as its placement says.
    fn stood(&mut self, e: &Sexp, what: &str, x: &Xf, on: Option<Xf>, [rider, part]: [&[String]; 2]) -> R<Xf> {
        let goes = match on {
            Some(on) => self.steps_between(rider, part).is_some_and(|s| s.is_empty()) || self.rides(&on, x),
            None => !self.moves(x),
        };
        if !goes {
            return Err(self.err_hint(
                e,
                format!("{what} moves with t against the rest of its stretch: a wire that bends as the machine moves is not laid yet"),
                Some("take it through a cable chain, by naming a (drive NAME (cable-chain ...)) in its way, or end and hold the stretch on what it rides".into()),
            ));
        }
        Ok(if on.is_some() { self.as_loaded(x) } else { *x })
    }

    pub(super) fn numbers(&mut self, e: &Sexp, v: [NodeId; 3]) -> R<V3> {
        let mut out = [0.0; 3];
        for (x, n) in out.iter_mut().zip(v) {
            *x = self.const_of(e, n)?;
        }
        Ok(out)
    }

    /// A hold as it is put to the solver, as it stands to what a group rides.
    fn hold_asked(&mut self, hold: &Holder, on: Option<Xf>, rider: &[String]) -> R<AskHold> {
        let part = self.part_of(&hold.c);
        let f = self.stood(&hold.c, &hold.name, &hold.at, on, [rider, &part])?;
        let mut axes = [[0.0; 3]; 3];
        for (k, axis) in axes.iter_mut().enumerate() {
            *axis = self.numbers(&hold.c, std::array::from_fn(|i| f.r[i][k]))?;
        }
        let parts = match &hold.part {
            Some(p) => self.part_solids(&hold.c, p, on, rider)?.into_iter().map(|s| s.1).collect(),
            None => Vec::new(),
        };
        Ok(AskHold {
            name: hold.name.clone(),
            at: self.numbers(&hold.c, f.t)?,
            axes,
            grip: hold.grip,
            face: hold.face,
            wide: hold.wide,
            seats: hold.seats.clone(),
            tie: hold.tie.clone(),
            parts,
        })
    }

    /// The free stretches of one group as they are put to the solver, among what is `near` as it stands to what they ride.
    #[allow(clippy::too_many_arguments)]
    fn group_asked(&mut self, c: &Sexp, loom: &Loom, frees: &[Free], here: &[usize], on: Option<Xf>, cut: &HashMap<usize, f64>, near: &[Near], gaps: &[f64]) -> R<Asked> {
        let stretches = |r: usize| frees.iter().filter(|o| o.run == r).count();
        // The part one of them ends on, by its instances from here down: all of them ride with it.
        let rider = self.rigid_in(&frees[here[0]].on[0]);
        // The holds of these stretches, by their place in the list asked.
        let of_holds = |f: usize| frees[f].steps.iter().filter_map(|s| if let Way::Held(h) = s { Some(*h) } else { None });
        let held: Vec<usize> = (0..loom.holds.len()).filter(|h| here.iter().any(|&f| of_holds(f).any(|k| k == *h))).collect();
        let mut holds = Vec::new();
        for &h in &held {
            holds.push(self.hold_asked(&loom.holds[h], on, &rider)?);
        }
        let nodes = self.near_kept(c, near, on, &rider)?;
        let one = here.iter().all(|&f| loom.runs[frees[f].run].own == loom.runs[frees[here[0]].run].own);
        let mut asks = Vec::new();
        for &f in here {
            let (free, run) = (&frees[f], &loom.runs[frees[f].run]);
            let nth = frees[..f].iter().filter(|o| o.run == free.run).count();
            // At a wire's own end, the very bodies there, or its own loose cores; at a chain's, the link it comes out of and what that is on.
            let own_end = [nth == 0, nth + 1 == stretches(free.run)];
            let mut steps = Vec::new();
            for s in &free.steps {
                steps.push(match s {
                    Way::Held(h) => Step::Held(held.iter().position(|k| k == h).expect("it was gathered")),
                    Way::Spare(mm) => Step::Spare(*mm),
                    Way::Stretch(mm) => Step::Stretch(*mm),
                    Way::Through(e, p) => {
                        // (A place turns with nothing: only where it is has to go along.)
                        let mut x = self.at_point(*p);
                        x.r = on.map_or(x.r, |on| on.r);
                        let part = self.part_of(e);
                        let x = self.stood(e, &format!("'{e}'"), &x, on, [&rider, &part])?;
                        Step::Through(self.numbers(e, x.t)?)
                    }
                    Way::Chain(_) => unreachable!("a chain parts a wire"),
                });
            }
            // (Past the hold it is stripped from a jacket goes on straight, to its end in line with its place there.)
            let straight = [0, 1].map(|k| own_end[k] && run.jackets[k].as_ref().is_some_and(|j| j.past().is_some()));
            if straight[0] {
                steps.insert(0, Step::Spare(0.0));
            }
            if straight[1] {
                steps.push(Step::Spare(0.0));
            }
            let mut ends = free.ends;
            for (k, end) in ends.iter_mut().enumerate() {
                let part = self.rigid_in(&free.on[k]);
                end.0 = self.stood(&run.c, &format!("wire '{}': its end at {}", run.name, free.on[k]), &end.0, on, [&rider, &part])?;
            }
            let name = if one { free.body.clone() } else { format!("{}/{}", loom.own[run.own].name, free.body) };
            let (make, length) = (&run.make, cut.get(&f).copied());
            let cores = |k: usize| run.loose.iter().filter(move |l| l.side == k);
            let loose = [0, 1].map(|k| own_end[k] && cores(k).next().is_some());
            // Of a wire with a length of its own, only the stretch that takes what is left has any to spare.
            let bare = loose.map(|l| l || run.length.is_some() && !cut.contains_key(&f));
            let on = [0, 1].map(|k| if own_end[k] { run.said[k].clone() } else { String::new() });
            let into = [0, 1].map(|k| {
                // (Where a hold parts it, what holds it there: the part, and its tie.)
                if let Some(hold) = free.parted[k].map(|h| &loom.holds[h]) {
                    let (tie, part) = (tie_of(hold), hold.part.as_ref().map(|p| p.path.split_once('/').map_or("", |p| p.1)));
                    let holds = |n: &str| n == tie || part.is_some_and(|p| n.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')));
                    return nodes.iter().filter(|n| holds(&n.0)).map(|n| (n.1, false)).collect();
                }
                let bodies: Vec<Entry> = match loose[k] {
                    _ if !own_end[k] => {
                        let on = self.wired_walk(&free.on[k]).0.join("/");
                        free.out_of[k].iter().map(|l| l.0.clone()).chain([on]).map(|body| Entry { body, face: false }).collect()
                    }
                    true => cores(k).map(|l| Entry { body: format!("{}/{}", loom.own[run.own].name, run.core_said(l)), face: false }).collect(),
                    false => run.into[k].clone(),
                };
                let of = |n: &(String, NodeId, f64)| {
                    let link = |l: &(String, f64)| l.0.strip_prefix(&n.0).is_some_and(|rest| rest.starts_with('/'));
                    let of = |i: &&Entry| n.0.strip_prefix(&i.body).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
                    // (The room a chain moves in is seen by the chain's own name.)
                    bodies.iter().find(of).map(|i| (n.1, i.face)).or(free.out_of[k].as_ref().filter(|l| link(l)).map(|_| (n.1, false)))
                };
                nodes.iter().filter_map(of).collect()
            });
            let part = [0, 1].map(|k| {
                let part = if own_end[k] && !loose[k] { self.bare_on(loom, &run.on[k]) } else { None };

                nodes.iter().filter(|n| part.as_ref().is_some_and(|p| within(&n.0, p))).map(|n| n.1).collect()
            });
            let deep = free.out_of.each_ref().map(|l| l.as_ref().map_or(0.0, |l| l.1));
            let mut between = [0, 1].map(|k| if own_end[k] { run.rides[k].part.clone() } else { free.on[k].clone() });
            between.sort();
            let barred = loom.barred.get(&free.run).cloned();
            asks.push(Ask {
                barred,
                name,
                ends,
                radius: make.radius,
                gap: gaps[free.run],
                between,
                bend: make.bend,
                weight: make.weight,
                ei: make.ei,
                steps,
                length,
                fixed: free.fixed.clone(),
                bare,
                into,
                part,
                deep,
                on,
            });
        }
        Ok(Asked { held, holds, asks, near: nodes })
    }

    /// The free stretches of one group settled together, among everything as it stands to what they ride.
    #[allow(clippy::too_many_arguments)]
    fn group_laid(
        &mut self,
        c: &Sexp,
        loom: &Loom,
        frees: &[Free],
        here: &[usize],
        on: Option<Xf>,
        cut: &HashMap<usize, f64>,
        ties: &[(Vec<usize>, f64)],
        near: &[Near],
        gaps: &[f64],
    ) -> R<(Vec<Laid>, Vec<Bound>)> {
        let stretches = |r: usize| frees.iter().filter(|o| o.run == r).count();
        let Asked { held, mut holds, mut asks, near: nodes } = self.group_asked(c, loom, frees, here, on, cut, near, gaps)?;
        let mut loose: Vec<(NodeId, f64)> = nodes.iter().filter(|n| n.2 > 0.0).map(|n| (n.1, n.2)).collect();
        let (mut tied, mut which) = (Vec::new(), Vec::new());
        for (t, (wires, mm)) in ties.iter().enumerate() {
            let of: Vec<Option<usize>> = wires.iter().map(|w| here.iter().position(|&f| frees[f].run == *w)).collect();
            if wires.iter().any(|&w| stretches(w) > 1) {
                return Err(self.err(c, "a (tied ...) counts along a whole wire, and one of its wires goes through a cable chain: hold them with a part, or a (held FRAME)"));
            }
            match of.iter().copied().collect::<Option<Vec<_>>>() {
                Some(of) => {
                    tied.push((of, *mm));
                    which.push(t);
                }
                None if of.iter().any(Option::is_some) => return Err(self.err(c, "a tie goes round wires that ride one part")),
                None => {}
            }
        }
        let mut nodes: Vec<NodeId> = nodes.into_iter().map(|n| n.1).collect();
        // In a drawing, stretches that ride their link keep the shape they were laid in.
        // Seeing another link as an obstacle at load must not pin its joints. The free loops
        // still see the moving obstacles at every pose, and claims use the unmodified fields.
        if self.drawing.is_some() {
            self.sliders_held(&mut asks, &mut holds, nodes.iter_mut().chain(loose.iter_mut().map(|l| &mut l.0)));
        }
        let Settled { wires, ties } = self.wires_settled(c, asks, holds, tied, &nodes, &loose).map_err(said_anew)?;
        let bound = ties.into_iter().map(|t| Bound { of: t.of.map(|h| held[h]).map_err(|k| which[k]), frame: t.frame, shape: t.shape, node: t.node, on }.guarded(self, loom));
        Ok((wires, bound.collect()))
    }

    pub(crate) fn is_slider(&self, k: usize) -> bool {
        self.param_limits.contains_key(&k) && !self.solved_params.contains(&k)
    }

    /// What is asked of wires that ride one part, with every slider where it stands as the model loads.
    pub(super) fn sliders_held<'a>(&mut self, asks: &'a mut [Ask], holds: &'a mut [AskHold], nodes: impl Iterator<Item = &'a mut NodeId>) {
        let ctx = self.load_ctx();
        let sliders: Vec<usize> = (0..self.params.len()).filter(|&k| self.is_slider(k)).collect();
        let at: Vec<_> = sliders.into_iter().map(|k| (Var::Param(k as u32), self.g.constant(ctx.params[k]))).collect();
        if at.is_empty() {
            return;
        }
        let held = holds.iter_mut().flat_map(|h| &mut h.parts);
        let ends = asks.iter_mut().flat_map(|a| a.into.iter_mut().flatten().map(|i| &mut i.0).chain(a.part.iter_mut().flatten()));
        for n in nodes.chain(held).chain(ends) {
            let was = *n;
            *n = self.g.subst(was, &at);
            if let Some(label) = self.placed_labels.get(&was).cloned() {
                self.placed_labels.entry(*n).or_insert(label);
            }
        }
    }

    /// What is `near` as [`Self::near_seen`] has it, each with how far it asks to be kept from.
    pub(super) fn near_kept(&mut self, c: &Sexp, near: &[Near], on: Option<Xf>, rider: &[String]) -> R<Vec<(String, NodeId, f64)>> {
        let (lying, stands): (Vec<Near>, Vec<Near>) = near.iter().cloned().partition(|n| matches!(n, Near::Laid(.., gap) if *gap > 0.0));
        let mut out: Vec<_> = self.near_seen(c, &stands, on, rider)?.into_iter().map(|(name, n)| (name, n, 0.0)).collect();
        for n in lying {
            let Near::Laid(.., gap) = n else { continue };
            out.extend(self.near_seen(c, &[n], on, rider)?.into_iter().map(|(name, n)| (name, n, gap)));
        }
        Ok(out)
    }

    /// What is near to what a group rides, each body by its path in the assembly.
    pub(super) fn near_seen(&mut self, c: &Sexp, near: &[Near], on: Option<Xf>, rider: &[String]) -> R<Vec<(String, NodeId)>> {
        let mut out = Vec::new();
        for n in near {
            match n {
                Near::Part(p) => out.extend(self.part_solids(c, p, on, rider)?),
                Near::Round(path, still, _) => out.push((path.clone(), *still)),
                Near::Laid(path, node, theirs, _) => {
                    // (It goes along where it moves as this does, in whatever formulas each says so.)
                    let along = match (&on, theirs) {
                        (Some(on), Some((theirs, _))) => self.rides(on, theirs),
                        (on, theirs) => on.is_none() && theirs.is_none(),
                    };
                    if along {
                        out.push((path.clone(), *node));
                        continue;
                    }
                    // (Through only the joints between, as a part is. What never moves stands in the assembly itself.)
                    let steps = match theirs {
                        _ if on.is_none() => None,
                        None => self.steps_from(rider, &[]),
                        Some((_, part)) => self.steps_between(rider, part).zip(self.frame_of(&part.join("/"), None).ok()).map(|(mut steps, (whole, _))| {
                            if !steps.is_empty() {
                                steps.insert(0, (self.as_loaded(&whole), true));
                            }
                            steps
                        }),
                    };
                    let seen = if let Some(steps) = steps {
                        self.stepped(*node, &steps)
                    } else {
                        // Take the query point from its link to the assembly,
                        // then into the earlier wire's link. Inverting the
                        // relative placement would turn the same long arm
                        // out and back, losing the cancellation over time.
                        let mut seen = theirs.as_ref().map_or(*node, |(at, _)| self.warped(*node, at));
                        if let Some(here) = on {
                            let map = self.along_map(&here);
                            seen = self.g.subst(seen, &map);
                        }
                        seen
                    };
                    if let Some(label) = self.placed_labels.get(node).cloned() {
                        self.placed_labels.entry(seen).or_insert(label);
                    }
                    out.push((path.clone(), seen));
                }
            }
        }
        let under = format!("{}/", self.building.as_ref().unwrap().asm.name);
        for (path, _) in &mut out {
            if let Some(own) = path.strip_prefix(&under) {
                *path = own.into();
            }
        }
        Ok(out)
    }

    /// A part's solids to what a group rides: as the model loads, if it goes along; else as it goes by. A cable chain is all
    /// it passes over, as its clamps see that. The end link at one that goes along is by itself: a wire that comes out of it has
    /// its place there.
    fn part_solids(&mut self, e: &Sexp, p: &Part, on: Option<Xf>, rider: &[String]) -> R<Vec<(String, NodeId)>> {
        let whole = self.identity();
        self.solids_seen(e, p, &whole, on, rider)
    }

    /// The same of a part in an assembly placed at `under`.
    fn solids_seen(&mut self, e: &Sexp, p: &Part, under: &Xf, on: Option<Xf>, rider: &[String]) -> R<Vec<(String, NodeId)>> {
        if let Some((chain, swept)) = self.assembly(&p.child).and_then(|a| a.chain.clone()).and_then(|c| Some((c.clone(), c.swept.clone()?))) {
            let hinges = chain.clamps.map(|c| self.compose(&c, under));
            let along = |me: &Self, x: &Xf| on.map_or(!me.moves(x), |on| me.moves(x) && me.rides(&on, x));
            // Of one that goes along that is all. Else a chain goes no farther than either sees it: one sees it go as far past
            // the other as that ever comes toward it.
            let from: &[usize] = if along(self, &hinges[0]) {
                &[0]
            } else if along(self, &hinges[1]) {
                &[1]
            } else {
                &[0, 1]
            };
            let mut seen = Vec::new();
            for &k in from {
                // From the hinge there, along the chain's own axes.
                let [x, y, w] = chain.axes;
                let inward = if k == 0 { y } else { y.map(|v| -v) };
                let mut there = self.as_loaded(&chain.clamps[k]);
                there.r = std::array::from_fn(|i| [x[i], inward[i], w[i]].map(|v| self.g.constant(v)));
                if self.moves(&chain.clamps[k]) {
                    let moved = self.moved(&chain.clamps[k]);
                    there = self.compose(&there, &moved);
                }
                let there = self.compose(&there, under);
                let there = self.seen(&there, on);
                let mut boxes = Vec::new();
                for b in swept[k].iter().chain([&chain.end_links[k]]) {
                    let sides = b.iter().flatten().map(|&v| Value::Field(self.g.constant(v), None)).collect();
                    let shape = self.std_field("box-bounds", sides, e)?;
                    let Value::Field(shape, _) = self.to_world(&Value::Field(shape, None), &there) else { unreachable!("a placed field is a field") };
                    boxes.push(shape);
                }
                seen.push(boxes);
            }
            let other = seen.get(1).cloned().map(|boxes| self.reduce(BinOp::Min, &boxes));
            let mut out = Vec::new();
            let last = seen[0].len() - 1;
            for (i, &shape) in seen[0].iter().enumerate() {
                if other.is_none() && i == last {
                    let path = format!("{}/{}", p.path, chain.end_link(from[0]));
                    self.placed_labels.entry(shape).or_insert_with(|| path.clone());
                    out.push((path, shape));
                    continue;
                }
                let shape = other.map_or(shape, |other| self.g.max(shape, other));
                self.placed_labels.entry(shape).or_insert_with(|| format!("where '{}' goes", p.path));
                out.push((p.path.clone(), shape));
            }
            return Ok(out);
        }
        // Each part of an assembly that moves within itself is seen for itself: some may ride along, and others not.
        if self.has_chain(&p.child) || on.is_some() && self.moves_within(&p.child) {
            let inside: Vec<(String, String, Xf)> = self.assembly(&p.child).expect("a chain is in it").instances.iter().map(|i| (i.name.clone(), i.child.clone(), i.at)).collect();
            let mut out = Vec::new();
            for (name, child, at) in inside {
                let at = self.compose(&at, &p.at);
                out.extend(self.solids_seen(e, &Part { path: format!("{}/{name}", p.path), child, at, rides: p.rides.clone() }, &p.at, on, rider)?);
            }
            return Ok(out);
        }
        // (A part's path starts with the name of the assembly it is in, which may hold a / of its own.)
        let inside = p.path.strip_prefix(&self.building.as_ref().unwrap().asm.name).and_then(|x| x.strip_prefix('/')).unwrap_or("");
        let path = self.wired_walk(p.rides.as_deref().unwrap_or(inside)).0;
        let Some(steps) = on.and_then(|_| self.steps_between(rider, &path)) else {
            let at = self.seen(&p.at, on);
            return self.solids_near(e, p, &at, &[]);
        };
        // (Two parts each placed by one motion ride together too.)
        if steps.is_empty() || on.is_some_and(|on| self.rides(&on, &p.at)) {
            let at = self.as_loaded(&p.at);
            return self.solids_near(e, p, &at, &[]);
        }
        // (A plug stands in what it rides as it does where the model loads.)
        let here = match (&p.rides, self.frame_of(&path.join("/"), None)) {
            (Some(_), Ok((whole, _))) => {
                let (at, whole) = (self.as_loaded(&p.at), self.as_loaded(&whole));
                let back = self.inverse(&whole);
                self.compose(&at, &back)
            }
            _ => self.identity(),
        };
        self.solids_near(e, p, &here, &steps)
    }

    /// Each body of a part placed at `at` and taken on through `steps`, and no farther than it comes.
    fn solids_near(&mut self, e: &Sexp, p: &Part, at: &Xf, steps: &[(Xf, bool)]) -> R<Vec<(String, NodeId)>> {
        let mut out = Vec::new();
        for item in self.bodies_of(&p.path, &p.child, at).map_err(|m| self.err(e, m))? {
            let mut node = match self.whirled(e, &item, steps) {
                Some(round) => round,
                None => {
                    let at = self.placed_field(&item);
                    self.stepped(at, steps)
                }
            };
            if let Some((reach, goes)) = self.reach_of(e, &item, steps) {
                node = self.g.max(node, reach);
                self.part_goes.insert(node, goes);
            }
            self.placed_labels.entry(node).or_insert_with(|| item.label.clone());
            out.push((item.label, node));
        }
        Ok(out)
    }

    /// A solid taken through these placements, one after the other.
    fn stepped<'a>(&mut self, mut node: NodeId, steps: impl IntoIterator<Item = &'a (Xf, bool)>) -> NodeId {
        for (at, back) in steps {
            let from = if *back { self.along_map(at) } else { self.inverse_map(at) };
            node = self.g.subst(node, &from);
        }
        node
    }

    /// The round solid a body stays within that turns about an axis which stays as it is, there or in the body, placed as it
    /// goes, where it goes right round in a small part of the motion: no moment of it says where such a one is not.
    fn whirled(&mut self, e: &Sexp, i: &Item, steps: &[(Xf, bool)]) -> Option<NodeId> {
        let mut steps = steps.to_vec();
        let mut at = i.instance.as_ref().map_or_else(|| self.identity(), |i| i.1);
        while !self.moves(&at) && steps.first().is_some_and(|s| !s.1) {
            at = self.compose(&at, &steps.remove(0).0);
        }
        if self.slider_moves(&at) || self.g.depends_on_t(i.shape) {
            return None;
        }
        let moves = at.r.map(|row| row.map(|n| self.g.depends_on_t(n)));
        let still = |row: [bool; 3]| row == [false; 3];
        let column = |k: usize| moves.map(|row| row[k]);
        if moves.map(still) == [true; 3] {
            return None;
        }
        let one = |k: usize| std::array::from_fn(|j| f64::from(u8::from(j == k)));
        let now = self.as_loaded(&at).r.map(|row| row.map(|n| self.g.as_const(n).unwrap_or(f64::NAN)));
        let own = (0..3).find(|&k| still(column(k))).map(|k| (one(k), now.map(|row| row[k])));
        // (In the body, and where it stands.)
        let (inside, there) = own.or_else(|| (0..3).find(|&k| still(moves[k])).map(|k| (now[k], one(k))))?;
        let read: Vec<NodeId> = at.t.into_iter().chain(at.r.into_iter().flatten()).chain([i.shape]).collect();
        let all = self.reduce(BinOp::Min, &read);
        let over = self.load_scope(e, all, "how far a part comes").ok()?;
        // (An axis that a tolerance tilts is not one.)
        let (inside, there) = (about(inside)?, about(there)?);
        // One turn after another is one but for the last digits, which the round solid is wider by.
        let rigid = ink_kernel::rigid::turn_bounds(&self.g, &at.r, &over).is_some_and(|b| b.skew <= 0.1 * crate::motion::ROUNDING);
        let turns = Tape::from_roots(&self.g, &read[3..12]);
        if !over.p_spans.is_empty() || !goes_round(&turns, &over, inside[0], there) || !rigid {
            return None;
        }
        let zero = self.g.constant(0.0);
        let mut turned = |r: [V3; 3]| r.map(|row| row.map(|v| self.g.constant(v)));
        let upright = Xf { r: turned(inside), t: [zero; 3] };
        let stands = Xf { r: turned(std::array::from_fn(|i| there.map(|axis| axis[i]))), t: at.t };
        let shape = self.warped(i.shape, &upright);
        let still = Ctx { t_span: None, ..over };
        let (lo, hi, _) = self.bounded_at_load(e, &i.label, shape, &still).ok()?.found?;
        let shape = Tape::new(&self.g, shape);
        let shape = crate::motion::round_within(&mut self.g, &shape, &still, lo, hi)?;
        let Value::Field(node, _) = self.to_world(&Value::Field(shape, None), &stands) else { unreachable!("a placed field is a field") };
        Some(self.stepped(node, &steps))
    }

    /// The box a moving body never leaves, where one is known. Over a whole turn its field alone may be under 0 anywhere about
    /// its axis: sine and cosine are read there each at its own worst. How far it reaches is known from how big it is.
    fn reach_of(&mut self, e: &Sexp, i: &Item, steps: &[(Xf, bool)]) -> Option<(NodeId, Arc<Goes>)> {
        let steps: Vec<(Xf, bool)> = i.instance.iter().map(|(_, at)| (*at, false)).chain(steps.iter().copied()).collect();
        if self.g.depends_on_t(i.shape) || !steps.iter().any(|(x, _)| self.moves(x)) || steps.iter().any(|(x, _)| self.slider_moves(x)) {
            return None;
        }
        // As large, and as far on its way, as any tolerance lets it be: not only as it loads.
        let read: Vec<NodeId> = steps.iter().flat_map(|(x, _)| x.entries()).chain([i.shape]).collect();
        let read = self.reduce(BinOp::Min, &read);
        let ctx = self.load_scope(e, read, "how far a part comes").ok()?;
        // (All of it is in there: the third number is only how finely that was looked for. One without bounds is as big as it is.)
        let still = Ctx { t_span: None, ..ctx.clone() };
        let (lo, hi, _) = self.bounded_at_load(e, &i.label, i.shape, &still).ok()?.found?;
        let steps = steps.iter().map(|(x, back)| (x.entries().map(|n| Tape::new(&self.g, n)), *back)).collect();
        let goes = Goes { steps, shape: std::array::from_fn(|k| I::new(lo[k], hi[k])), seen: Default::default() };
        let sides = goes.over(&ctx);
        if sides.iter().any(|s| !s.lo.is_finite() || !s.hi.is_finite()) {
            return None;
        }
        let sides = sides.into_iter().flat_map(|s| [s.lo, s.hi]).map(|v| Value::Field(self.g.constant(v), None)).collect();
        Some((self.std_field("box-bounds", sides, e).ok()?, Arc::new(goes)))
    }

    fn moves_within(&self, child: &str) -> bool {
        self.assembly(child).is_some_and(|a| a.instances.iter().any(|i| self.moves(&i.at) || self.moves_within(&i.child)))
    }

    /// The placements that take a part to where the rider sees it, each as it is or, where it says so, back out of it. Both go by their
    /// instances from here down, through only the joints that stand between them; none where nothing between them moves. A point is
    /// taken through one after the other, each turning it about its own joint: multiplied out, or by way of the world, every joint
    /// would act at the whole machine's arm, and over a stretch of time that does not cancel.
    fn steps_between(&mut self, rider: &[String], part: &[String]) -> Option<Vec<(Xf, bool)>> {
        if part.is_empty() { None } else { self.steps_from(rider, part) }
    }

    /// The same, of the assembly itself where the part is none of what is in it.
    fn steps_from(&mut self, rider: &[String], part: &[String]) -> Option<Vec<(Xf, bool)>> {
        if rider.is_empty() {
            return None;
        }
        let shared = rider.iter().zip(part).take_while(|(a, b)| a == b).count();
        let (rider, part) = (self.steps_to(rider)?, self.steps_to(part)?);
        let between: Vec<Xf> = rider[shared..].iter().chain(&part[shared..]).copied().collect();
        if !between.iter().any(|x| self.moves(x)) {
            // (What a slider alone moves has to go on reading it.)
            return (!between.iter().any(|x| self.slider_moves(x))).then(Vec::new);
        }
        let mut steps: Vec<(Xf, bool)> = part[shared..].iter().rev().map(|x| (*x, false)).collect();
        steps.extend(rider[shared..].iter().map(|x| (*x, true)));
        // And from there out to where the rider stands as the model loads.
        for x in rider.iter().rev() {
            steps.push((self.as_loaded(x), false));
        }
        // What stays put between two joints is one placement.
        let mut out: Vec<(Xf, bool)> = Vec::new();
        for (x, back) in steps {
            if self.moves(&x) {
                out.push((x, back));
                continue;
            }
            let x = if back { self.inverse(&x) } else { x };
            match out.last().copied() {
                Some((last, _)) if !self.moves(&last) => *out.last_mut().expect("it has a last") = (self.compose(&last, &x), false),
                _ => out.push((x, false)),
            }
        }
        Some(out)
    }

    /// Where a point of a placed part stands in what the part is placed in.
    fn along_map(&mut self, at: &Xf) -> Vec<(Var, NodeId)> {
        let p = [Var::X, Var::Y, Var::Z];
        let of = p.map(|v| self.g.var(v));
        (0..3).map(|i| (p[i], crate::transform::frame_dot(&mut self.g, at.t[i], at.r[i], of))).collect()
    }

    /// The placements on the way to a part, each in the one before.
    fn steps_to(&self, path: &[String]) -> Option<Vec<Xf>> {
        let mut part = Some(&self.building.as_ref()?.asm);
        let steps = path.iter().map(|name| {
            let it = part?.instances.iter().find(|x| x.name == *name)?;
            part = self.assembly(&it.child);
            Some(it.at)
        });
        steps.collect()
    }

    fn has_chain(&self, child: &str) -> bool {
        self.assembly(child).is_some_and(|a| a.chain.is_some() || a.instances.iter().any(|i| self.has_chain(&i.child)))
    }

    /// A placement as what a group rides sees it: where the model loads, if it goes along; else as it goes by.
    fn seen(&mut self, x: &Xf, on: Option<Xf>) -> Xf {
        let Some(on) = on else { return *x };
        if self.moves(x) && self.rides(&on, x) {
            return self.as_loaded(x);
        }
        let back = self.inverse(&on);
        self.compose(x, &back)
    }

    /// The places of the wires in one chain, and the claims on them.
    fn chain_seated(&mut self, c: &Sexp, loom: &Loom, runs: &[usize], k: usize, seats: &mut Seats) -> R<()> {
        let t = &loom.chains[k];
        let of: Vec<usize> = runs.iter().copied().filter(|&r| chains_of(&loom.runs[r].steps).any(|n| n == k)).collect();
        if of.is_empty() {
            return Ok(());
        }
        let Some(rooms) = t.chain.rooms() else {
            let hint = "its LINK says so: (attr cable-chain (data width MM inside MM outside MM cable MM))";
            return Err(self.err_hint(&loom.runs[of[0]].c, format!("the links of '{}' do not say what room is in them for a wire", t.name), Some(hint.into())));
        };
        if t.chain.aside > ASIDE {
            let far = if t.chain.aside.is_finite() { format!("{:.3} mm", t.chain.aside) } else { "no one knows how far".into() };
            let msg = format!("the clamps of '{}' come to stand {far} aside of each other along its pins: a wire through it would not come out where it goes on", t.name);
            return Err(self.err_hint(&loom.runs[of[0]].c, msg, Some("put the clamps in line: a (fit MM) is the chain's own play, and lets no wire step aside".into())));
        }
        let gap = of.iter().filter_map(|&r| t.keeps(loom.runs[r].own, loom.own[loom.runs[r].own].solved.clearance)).fold(0.0, f64::max);
        let w = t.chain.axes[2];
        let mut kinds: Vec<(f64, f64, bool)> = Vec::new();
        let mut lies = Vec::new();
        for &r in &of {
            let run = &loom.runs[r];
            let tube = run.make.cores.is_empty();
            let like = (run.make.radius, run.make.weight, tube);
            let kind = kinds.iter().position(|x| *x == like).unwrap_or_else(|| {
                kinds.push(like);
                kinds.len() - 1
            });
            // Where it comes from and goes on to, along the pins.
            let j = run.steps.iter().position(|s| matches!(s, Way::Chain(n) if *n == k)).expect("it goes through");
            let from = run.steps[..j].iter().rev().find_map(|s| self.step_stands(s, loom)).unwrap_or(run.ends[0].0);
            let to = run.steps[j + 1..].iter().find_map(|s| self.step_stands(s, loom)).unwrap_or(run.ends[1].0);
            let side = [from, to].iter().map(|p| (0..3).map(|i| w[i] * self.load_eval(p.t[i])).sum::<f64>()).sum();
            lies.push(Lies { name: run.name.clone(), radius: run.make.radius + 0.5 * gap, weight: run.make.weight, tube, kind, side });
        }
        let find = |n: &(usize, String)| of.iter().position(|&r| (loom.runs[r].own, &loom.runs[r].name) == (n.0, &n.1)).expect("it was found to go through");
        let rows = t.rows.iter().map(|r| r.iter().map(find).collect()).collect();
        let said: Vec<(usize, [f64; 2])> = t.seats.iter().map(|(n, at)| (find(n), *at)).collect();
        // As far off the walls and each other as the wiring keeps its wires, where there is room for that; else as they fit, and the claims on them say so.
        let off = 0.5 * gap;
        let within: Vec<ChainRoom> = rooms.iter().map(|r| ChainRoom { left: r.left + off, right: r.right - off, low: r.low + off, high: r.high - off }).collect();
        let sat = seat(&within, &lies, &rows, &said);
        lies.iter_mut().for_each(|l| l.radius -= off);
        let sat = sat.or_else(|_| seat(&rooms, &lies, &rows, &said));
        let sat = sat.map_err(|m| {
            self.err_hint(c, format!("cable chain '{}': {m}", t.name), Some("(within CHAIN (rows (WIRE ...) ...)) or (within CHAIN (seat WIRE X Y) ...) lays them by hand".into()))
        })?;
        self.chain_claims(c, t, loom, &of, &lies, &sat.at, &rooms)?;
        seats.extend(of.into_iter().zip(sat.at).map(|(r, at)| ((k, r), at)));
        Ok(())
    }

    /// What is claimed of the wires in one chain: numbers fixed as the model loads, so proven or refuted.
    #[allow(clippy::too_many_arguments)]
    fn chain_claims(&mut self, c: &Sexp, t: &Through, loom: &Loom, of: &[usize], lies: &[Lies], at: &[[f64; 2]], rooms: &[ChainRoom]) -> R<()> {
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        let prefix = format!("wiring:{asm}/{}", t.name);
        let n = |me: &mut Self, v: f64| me.g.constant(v);
        // Clear of the walls, of each other, and no thicker than its maker lets in.
        let (mut wall, mut apart, mut air) = (f64::INFINITY, f64::INFINITY, f64::INFINITY);
        for (i, a) in lies.iter().enumerate() {
            let off = to_wall(rooms, a.radius, at[i]);
            wall = wall.min(off);
            air = air.min(off - 0.5 * a.air());
            for (j, b) in lies.iter().enumerate().skip(i + 1) {
                let off = between(a, at[i], b, at[j]);
                apart = apart.min(off);
                air = air.min(off - 0.5 * (a.air() + b.air()));
            }
        }
        let thickest = lies.iter().max_by(|a, b| a.radius.total_cmp(&b.radius)).expect("a wire goes through");
        let mut value = wall.min(apart);
        let mut terms = vec![("to-wall-mm".to_string(), n(self, wall))];
        if apart.is_finite() {
            terms.push(("apart-mm".into(), n(self, apart)));
        }
        let mut text = format!("the wires in '{}' keep off its walls and off each other, whichever way its links turn", t.name);
        if let Some(cable) = t.chain.cable {
            value = value.min(cable - 2.0 * thickest.radius);
            terms.extend([("thickest-mm".into(), n(self, 2.0 * thickest.radius)), ("largest-mm".into(), n(self, cable))]);
            text += &format!(", and none is thicker than the {cable} mm its maker lets in: the thickest is '{}'", thickest.name);
        }
        if air < -1e-9 {
            text += ". They have less air than is advised round each: a tenth of a cable's diameter and 1 mm at least, 15% and 2 mm for an air tube (igus, Tsubaki)";
        }
        let value = n(self, value);
        self.drive_claim(c, format!("{prefix}/fits"), text, value, terms)?;
        // How full it is.
        let area: f64 = lies.iter().map(|l| std::f64::consts::PI * l.radius * l.radius).sum();
        let room: f64 = t.chain.lanes.iter().map(|r| (r.right - r.left) * (r.high - r.low)).sum();
        let (full, most) = (n(self, area / room), n(self, FILL));
        let value = self.g.sub(most, full);
        let text = format!("the wires in '{}' fill no more than {FILL} of the room in it (Tsubaki Kabelschlepp's handbook)", t.name);
        self.drive_claim(c, format!("{prefix}/fill"), text, value, vec![("fill".into(), full), ("most".into(), most)])?;
        // Each make at its tightest: its place nearest the inside of the bend.
        let mut makes: Vec<(&Make, usize)> = Vec::new();
        for (i, &r) in of.iter().enumerate() {
            let make = &loom.runs[r].make;
            match makes.iter_mut().find(|(m, _)| m.stock == make.stock && m.radius == make.radius && m.moving_bend == make.moving_bend) {
                Some((_, inner)) if at[i][1] > at[*inner][1] => *inner = i,
                Some(_) => {}
                None => makes.push((make, i)),
            }
        }
        for (make, i) in makes {
            // The rounds of its own line: the bend, and where it starts to climb.
            let [w, h] = at[i].map(|v| n(self, v));
            let line = self.chain_path(&t.chain, h, w, c)?;
            let rounds: Vec<NodeId> = crate::motion::pieces_of(&line).into_iter().flatten().filter_map(|p| if let Piece::Round { r, .. } = p { Some(r) } else { None }).collect();
            let bends = self.reduce(BinOp::Min, &rounds);
            // (Two wirings may each have a wire of this name.)
            let name = match lies.iter().filter(|l| l.name == lies[i].name).count() {
                1 => lies[i].name.clone(),
                _ => format!("{}/{}", loom.own[loom.runs[of[i]].own].name, lies[i].name),
            };
            let stock = if make.stock.is_empty() { String::new() } else { format!(", {}", make.stock) };
            let (value, least) = match make.moving_bend {
                Some(least) => {
                    let least = n(self, least);
                    (self.g.sub(bends, least), Some(least))
                }
                None => {
                    let why = format!("the make of '{name}'{stock} says no bend for a wire that moves: (vec \"moving-bend\" MM) in it, from its maker");
                    let zero = n(self, 0.0);
                    (crate::estimate::marker(self, c, zero, why)?, None)
                }
            };
            let text = format!("'{name}'{stock} bends in '{}' no tighter than its maker lets it moving: value = the least radius of its line there - least", t.name);
            let mut terms = vec![("bend-mm".into(), bends)];
            terms.extend(least.map(|l| ("least-mm".to_string(), l)));
            self.drive_claim(c, format!("{prefix}/bend/{name}"), text, value, terms)?;
        }
        Ok(())
    }

    /// The part of a wire that lies in a chain: a round section along the chain's own path at its place.
    fn guided(&mut self, run: &Run, t: &Through, k: usize, at: [f64; 2]) -> R<Lain> {
        let (h, w) = (self.g.constant(at[1]), self.g.constant(at[0]));
        let path = self.chain_path(&t.chain, h, w, &run.c)?;
        let length = t.chain.pitch * t.chain.links as f64 + std::f64::consts::PI * (t.chain.over - at[1]);
        let num = |me: &mut Self, v: f64| Value::Field(me.g.constant(v), None);
        let (d, l, zero) = (num(self, 2.0 * run.make.radius), num(self, length), num(self, 0.0));
        let shape = self.std_field("cable-along", vec![d.clone(), path.clone()], &run.c)?;
        let carried = self.std_call("cable-carried", vec![d.clone(), path.clone(), l, zero], &run.c)?;
        let pieces = self.std_call("cable-rigid-pieces", vec![d, path.clone()], &run.c)?;
        Ok(Lain { shape, on: Some(t.at), length, how: Err((k, at, path)), says: vec![("carried", carried), ("rigid-pieces", pieces)], when: None })
    }

    /// What the wires in chains are to the rest: that they keep off the links and each other each claims for itself
    /// (`Doc::clear_in_chains`), so it is not asked of each pair again, and where one stretch goes on as the next they are one wire.
    pub(super) fn chains_related(&mut self, c: &Sexp, loom: &Loom, wires: &[Wired]) -> R<()> {
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        let site = format!("{}:{}", self.file, c.line);
        let relate = |me: &mut Self, a: String, b: String, zone: Option<NodeId>, skipped: String, claims: Vec<String>| {
            let kind = Kind {
                name: "cable-chain-wire".into(),
                skipped: Some(skipped),
                mend: None,
                unasked: zone.is_none(),
                claims,
                data: Vec::new(),
                clauses: Vec::new(),
                site: site.clone(),
                wiring: true,
            };
            me.building.as_mut().unwrap().asm.relations.push(Relation { a, b, zone: zone.map(|a| Zone { a, b: None }), kind: Some(Arc::new(kind)) });
        };
        let mut lying: Vec<Vec<String>> = vec![Vec::new(); loom.chains.len()];
        for (r, w) in loom.runs.iter().zip(wires) {
            let names: Vec<String> = w.named(&r.name).into_iter().map(|n| format!("{}/{n}", loom.own[r.own].name)).collect();
            for (i, s) in w.stretches.iter().enumerate() {
                if let Ok(l) = &s.how
                    && w.stretches.get(i + 1).is_some_and(|n| n.how.is_ok())
                {
                    // The two rounded ends are one wire at the middle of
                    // the grip. Keep the rest of both bodies in the check.
                    let cap = self.about_end(c, l.at[1], 2. * r.make.radius)?;
                    relate(self, names[i].clone(), names[i + 1].clone(), Some(cap), format!("where wire '{}' continues through a hold", r.name), Vec::new());
                }
                let Err((k, ..)) = s.how else { continue };
                // It runs on into the free stretches either side of it, about its ends.
                for (free, end) in [(i - 1, 1), (i + 1, 0)] {
                    let Ok(l) = &w.stretches[free].how else { unreachable!("a chain stands between free stretches") };
                    let [p, q] = l.at[end].0;
                    let about = self.about_end(c, l.at[end], norm(sub(q, p)) + 2.0 * r.make.radius)?;
                    relate(self, names[free].clone(), names[i].clone(), Some(about), format!("where wire '{}' goes on through '{}'", r.name, loom.chains[k].name), Vec::new());
                }
                lying[k].push(names[i].clone());
            }
        }
        for (t, of) in loom.chains.iter().zip(lying) {
            let asks = |a: &str| vec![format!("wiring:{asm}/{a}/in-chain")];
            for (i, a) in of.iter().enumerate() {
                relate(self, a.clone(), t.name.clone(), None, format!("how a wire lies in the links of '{}', which its own claim asks", t.name), asks(a));
                for b in &of[..i] {
                    relate(
                        self,
                        a.clone(),
                        b.clone(),
                        None,
                        format!("how far apart two wires lie in '{}', which a claim on one of them asks", t.name),
                        [asks(a), asks(b)].concat(),
                    );
                }
            }
        }
        Ok(())
    }

    /// All within `r` of a stretch's end, as the stretch's own body has it: placed by the end's own frame, where a loop has one.
    /// What the whole stretch rides is no part of that: its body is placed by it, and what is said of the body with it.
    fn about_end(&mut self, c: &Sexp, ([p, _], on): crate::wiring::Straight, r: f64) -> R<NodeId> {
        let ball = self.ball(p, r);
        let Some(on) = on else { return Ok(ball) };
        let placed = self.stretch_placed(ball, Some(on));
        let p = p.map(|v| self.g.constant(v));
        let at = std::array::from_fn(|i| crate::transform::frame_dot(&mut self.g, on.t[i], on.r[i], p));
        self.kept_where_it_goes(c, placed, at, r)
    }

    /// A solid no farther than `r` from a point that moves so, clipped to the box the point stays in, which it lies in anyway. It is
    /// bounded a piece of the motion at a time: over all of it at once, a point on the end of an arm might be anywhere.
    fn kept_where_it_goes(&mut self, c: &Sexp, solid: NodeId, at: [NodeId; 3], r: f64) -> R<NodeId> {
        // Where a slider moves it too, the box at this setting would be wrong at the next.
        let slides = self.params_read(&at).iter().any(|&k| self.slider_range(k).is_some());
        if slides || !at.iter().any(|&n| self.g.depends_on_t(n)) {
            return Ok(solid);
        }
        let all = self.reduce(BinOp::Min, &at);
        let ctx = self.load_scope(c, all, "a wire's hold")?;
        let Some((a, b)) = ctx.t_span else { return Ok(solid) };
        let mut sides = Vec::new();
        for n in at {
            let tape = Tape::new(&self.g, n);
            let piece = |k: u32| a + (b - a) * f64::from(k) / f64::from(PIECES);
            let over = |k: u32| ink_core::eval::eval_interval(&tape, &Ctx { t_span: Some((piece(k), piece(k + 1))), ..ctx.clone() }, [I::new(0., 0.); 3], None);
            let (lo, hi) = (0..PIECES).map(over).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), i| (lo.min(i.lo), hi.max(i.hi)));
            if !(hi - lo).is_finite() {
                return Ok(solid);
            }
            sides.extend([lo - r, hi + r].map(|v| Value::Field(self.g.constant(v), None)));
        }
        let within = self.std_field("box-bounds", sides, c)?;
        Ok(self.g.max(solid, within))
    }

    pub(super) fn ball(&mut self, p: V3, r: f64) -> NodeId {
        let sq: Vec<NodeId> = [Var::X, Var::Y, Var::Z]
            .into_iter()
            .zip(p)
            .map(|(v, p)| {
                let (v, p) = (self.g.var(v), self.g.constant(p));
                let d = self.g.sub(v, p);
                self.g.un(UnOp::Square, d)
            })
            .collect();
        let sum = self.g.add(sq[0], sq[1]);
        let sum = self.g.add(sum, sq[2]);
        let (far, r) = (self.g.un(UnOp::Sqrt, sum), self.g.constant(r));
        self.g.sub(far, r)
    }
}

/// A wire's steps from chain to chain, and those chains.
fn parted(steps: &[Way]) -> (Vec<Vec<Way>>, Vec<usize>) {
    let mut sections = vec![Vec::new()];
    for s in steps {
        match s {
            Way::Chain(_) => sections.push(Vec::new()),
            s => sections.last_mut().expect("a wire has a stretch").push(s.clone()),
        }
    }
    (sections, chains_of(steps).collect())
}

/// Three axes at right angles, the last of them this one.
fn about(z: V3) -> Option<[V3; 3]> {
    let least = (0..3).min_by(|&i, &j| z[i].abs().total_cmp(&z[j].abs())).expect("there are three");
    let x = direction(cross(std::array::from_fn(|k| f64::from(u8::from(k == least))), z))?;
    Some([x, cross(z, x), z])
}

/// Whether what turns as `turns` says takes this line of its own all the way round there, within one of [`WHIRLS`] parts of the
/// motion. Only looked at here and there: what it is asked for holds either way.
fn goes_round(turns: &Tape, over: &Ctx, line: V3, there: [V3; 3]) -> bool {
    let Some((from, to)) = over.t_span else { return false };
    let mut r = Vec::new();
    (0..WHIRLS).any(|k| {
        let mut seen = [false; 8];
        for n in 0..64 {
            // (Nowhere in step with a steady turn.)
            let share = (f64::from(n) * 0.618_033_988_749_895).fract();
            let now = Ctx { t: from + (to - from) * (k as f64 + share) / WHIRLS as f64, t_span: None, ..over.clone() };
            ink_core::eval::eval_points_many(turns, &now, &[[0.; 3]], &mut r);
            let points: V3 = std::array::from_fn(|i| dot(std::array::from_fn(|j| r[3 * i + j]), line));
            let [x, y] = [there[0], there[1]].map(|axis| dot(points, axis));
            seen[usize::from(x > 0.) + 2 * usize::from(y > 0.) + 4 * usize::from(x.abs() > y.abs())] = true;
        }
        seen == [true; 8]
    })
}
