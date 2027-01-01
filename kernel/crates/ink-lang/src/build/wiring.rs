//! `(wiring NAME CLAUSE ...)`: what is wired to what in an assembly, and which way it goes (docs/IR.md, Wiring).
//!
//! It names instances already placed. From where their pins and holds are come the wires, settled by their weight among
//! every part (services/route/wired.rs), a body for each, the ties and plugs round them, the claims on them, and what
//! was solved, as data (`wiring::Wiring`).
use super::*;
use crate::V3;
use crate::ports::{self, Picked, Port, Ports, TakesWire};
use crate::services::route::wired::Laid;
use crate::wiring::*;
use guided::{Bound, Carried, Holder, Lain, Near, Part, STRIPED, Way, Wired};
use parted::{Ended, Side};

mod ends;
mod flat;
mod free;
mod guided;
mod parted;
mod seats;

const USAGE: &str = "(wiring NAME CLAUSE ...): CLAUSE (wire NAME FROM TO MAKE STEP ...), (part NAME PATH), (way NAME STEP ...), (mate PORT PORT), (tied MM WIRE ...), (ties MAKER NUMBER), \
    (apart WIRE WIRE MM), (unused PATH/PORT ...), (state PATH STATE), (set PATH AMPS [(peak AMPS)] [(most VOLTS)]), (set PIN pulled-up), (ambient DEGC) or (ambient COLDEST WARMEST), (clearance MM), (held every MM), (within CHAIN (rows (WIRE ...) ...) (seat WIRE X Y) (clearance MM)) or (attr KEY VALUE). `ink spec --section Wiring`";
const WIRE: &str = "(wire NAME FROM TO MAKE STEP ...): FROM and TO a pin, PATH/PORT/PIN, or a port, PATH/PORT, whose pins each core meets by name; or \
    (wire NAME MAKE (cores (CORE FROM TO) ...) STEP ...), an end a pin or open. MAKE such as (fep-wire 24 \"red\") or (ribbon 10 3mm), or (supplied), FROM's own leads. STEP, in order \
    from FROM: a placed part that holds it, a (hold NAME ...) of the assembly by its name, (held PATH/FRAME), a cable chain it goes through, a frame it is laid through, a way's name, (spare MM) or (stretch MM); (length MM), the whole wire's; (guarded) if nothing conductive can reach it anywhere; (strip from|to MM) or \
    (strip from|to FRAME), how far or to where a cable's jacket is stripped; and (end from|to PART), what goes on that end in place of what its port says";
const HOLD: &str = "a part that holds wires says so beside its ports, (hold clip FRAME (grip 9.2mm) (face 4.6mm) (wide 9.2mm) (tie)), FRAME's z along the wires \
    and its y off the face they lie on";

/// How far two mated halves may stand from home along the way they go together, mm, where nothing says more; and how far
/// aside, of one pin. Of more pins, half their pitch.
const MATED: f64 = 0.5;
/// No way of a housing is deeper, mm: what stands farther behind a pin is not in it.
const DEEP: f64 = 30.0;

/// How clear a wire that was refused is drawn: it is a guess.
const GUESS: f64 = 0.7;

/// An earth's colour, two in one.
const EARTH: &str = "green-yellow";

const COLORS: [(&str, &str); 13] = [
    ("black", "#1C1D20"),
    ("brown", "#6B3A1E"),
    ("red", "#C42A1E"),
    ("orange", "#E0701A"),
    ("yellow", "#E3BE1E"),
    ("green", "#1E8C4A"),
    ("blue", "#1F4FB5"),
    ("violet", "#6E3FA3"),
    ("grey", "#7F858C"),
    ("gray", "#7F858C"),
    ("white", "#E8E8E4"),
    ("pink", "#DE8FA5"),
    ("clear", "#DCE2E4"),
];

/// The name of the colour a wire drawn in `hex` was given by, or in two, A/B.
pub fn wire_color_name(hex: &str) -> Option<&'static str> {
    if let Some((a, b)) = hex.split_once('/') {
        return (wire_color_name(a) == Some("green") && wire_color_name(b) == Some("yellow")).then_some(EARTH);
    }
    COLORS.iter().find(|c| c.1.eq_ignore_ascii_case(hex)).map(|c| c.0)
}

/// Which side of a half is known to stand on the other.
#[derive(Clone, Copy, PartialEq)]
enum Meets {
    /// Its pins, where it meets it.
    Face,
    /// Only where its wires leave, behind.
    Behind,
}

/// How near a wire's end comes to what it is on, mm: as near as a part is placed.
const ON: f64 = 0.05;

/// Where a wire ends: a port, one pin of it, or a plain frame.
#[derive(Clone)]
struct Terminal {
    /// The port's or frame's place in the assembly.
    at: Xf,
    pins: Vec<At>,
    /// The part as it is written, and what the port there says: that of the very part it is of, whatever passes it on, or
    /// of the plug put on it.
    part: String,
    port: Option<Port>,
    /// The very part's path.
    own: String,
    /// True when the contact on `own` is a plain frame (forwarded by an assembly as a port), not a port of `own`:
    /// its place on `own` is `port.name`, not `port.name/pin`.
    own_frame: bool,
    /// The part's own port or frame, by its name, whatever is put on that.
    on: String,
    /// Whether its pins go as that does: those of a plug may move within the plug.
    rides: bool,
}

impl Terminal {
    /// What a wire ends on here: the plug on it, if there is one.
    fn end(&self) -> End {
        End { part: self.pins.first().map_or(&self.part, |p| &p.end.part).clone(), at: self.on.clone() }
    }

    /// What a wire here goes as: the port it is on; or a place behind that which is no frame of the part, so that only its
    /// placement says how it goes.
    fn behind(&self) -> End {
        let at = if self.rides { self.on.clone() } else { format!("{}/{}", self.on, self.end()) };
        End { part: self.part.clone(), at }
    }

    /// Which pin of `port` this end is, handling a port that forwards a plain frame of `own`.
    fn pin_of(&self, port: &Port, end: &End) -> Option<usize> {
        if self.own_frame { (port.pins.len() == 1 && end.at == port.name).then_some(0) } else { pin_of(port, end) }
    }
}

/// What goes on one pin, and how thick it is there: with its insulation, and its copper alone, none of a tube.
#[derive(Clone)]
struct Pinned {
    end: End,
    at: Xf,
    radius: f64,
    copper: Option<f64>,
}

impl Pinned {
    fn of(make: &Make, end: End, at: Xf) -> Pinned {
        Pinned { end, at, radius: make.radius, copper: (!make.cores.is_empty()).then(|| make.copper()) }
    }
}

#[derive(Clone)]
struct At {
    ring: Option<NodeId>,
    name: String,
    end: End,
    at: Xf,
}

/// What a wire is made of, its colour, and what each of its cores is alone: under no name, any core.
struct Read {
    make: Make,
    look: Look,
    cores: Vec<(String, CoreMake)>,
}

type CoreMake = (Make, Look);

/// A wire's colour, and its stripe's.
type Look = Vec<Value>;

/// What goes on a port, or on each pin of it a wire goes to.
#[derive(Clone)]
struct Puts {
    /// Where that is said, and at which end of the wire.
    c: Sexp,
    part: String,
    crimp: Option<crate::ports::Crimp>,
    /// How many wires go into it as one, where that is said.
    ways: Option<u32>,
    named: Named,
    side: usize,
}

/// A way of a housing that a wire goes to, and the contacts it may get there. Which one waits till every wire is read: two may
/// share one.
struct Wanted {
    c: Sexp,
    end: End,
    at: Xf,
    /// Which wiring brings it, what it is called there and the path of its housing.
    own: usize,
    name: String,
    housing: String,
    from: crate::ports::Crimp,
    /// All that go in the housing, where its maker has no other: none said.
    only: Vec<String>,
    named: Named,
    /// How many wires the wire says it takes.
    ways: Option<u32>,
}

/// A contact that the design places in a way itself: its path, what it is and which way that is.
struct Seated {
    path: String,
    part: String,
    way: End,
    /// It is in the way, but not on the pin.
    loose: bool,
}

/// Who names the one contact of a way. A wire's word goes before a socket's.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Named {
    /// The wires pick it.
    None,
    Socket,
    Wire,
}

/// Contacts in a row, by name and place.
struct Row {
    axis: Xf,
    rings: Vec<Option<NodeId>>,
    names: Vec<String>,
    at: Vec<Xf>,
}

struct Round {
    error: NodeId,
    radii: [Vec<NodeId>; 2],
    tilt: NodeId,
}

/// Two rows as they meet, one to one: the pairs, and how far from its nearest each contact is that has no other.
struct Meeting {
    /// For a round mate, the worst error in the axes and paired contacts, live as the assembly moves.
    round: Option<Round>,
    pairs: Vec<(usize, usize)>,
    /// Those of either row (0 or 1) that meet none, and how far off the nearest is.
    alone: Vec<([usize; 2], f64)>,
    /// These by name, for whoever reads of them.
    named: Vec<String>,
    /// How far aside of its own one may be: under half of how far apart the contacts of either row are.
    most: f64,
}

/// Whether what this path names is that part, or in it.
fn within(path: &str, part: &str) -> bool {
    path.strip_prefix(part).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// What goes on a port, by its two sides: the contacts that meet it, and the pins its wires go to.
struct Sides {
    meets: Port,
    wires: Port,
    /// The wires' pin of each contact.
    behind: Vec<usize>,
    how: Meets,
}

impl Read {
    /// What the core of this name is alone: as its own word says, else as the one for any core does.
    fn core(&self, name: &str) -> Option<&CoreMake> {
        let said = |of: &str| self.cores.iter().rfind(|(n, _)| n == of).map(|c| &c.1);
        said(name).or_else(|| said(""))
    }
}

/// A wire as it is written, its ends and way found.
struct Run {
    /// Which wiring's it is.
    own: usize,
    name: String,
    c: Sexp,
    make: Make,
    look: Look,
    cores: Vec<Core>,
    ends: [(Xf, NodeId); 2],
    /// Where they are, before wires that share a contact are laid beside each other there.
    spots: [V3; 2],
    said: [String; 2],
    on: [End; 2],
    /// The parts placed here that its ends ride, and where on them: of an end on a plug, what that is on.
    rides: [End; 2],
    steps: Vec<Way>,
    length: Option<f64>,
    guarded: bool,
    supplied: Option<String>,
    /// Its cores past the ends of its jacket.
    loose: Vec<parted::Loose>,
    /// How long it came with its part.
    came: Option<f64>,
    /// What each end goes into.
    into: [Vec<Entry>; 2],
    /// The pins each end is on, its jacket and all.
    pins: [Vec<Pinned>; 2],
    /// And how those stand to what they are said to be on.
    stood: Vec<(End, ends::Stood)>,
    /// And how those end that are stripped.
    jackets: [Option<parted::Jacket>; 2],
    /// How tight one that is flat folds, mm.
    fold: Option<f64>,
}

/// What the wirings of an assembly gather as they are read. They are laid together, sharing holds and plugs.
#[derive(Default)]
struct Loom {
    own: Vec<Own>,
    ways: Vec<(String, Vec<Sexp>)>,
    holds: Vec<Holder>,
    /// What each hold is called, and the part it is of.
    held: Vec<(String, Option<String>)>,
    runs: Vec<Run>,
    plugs: Vec<Fitted>,
    /// The cable chains wires go through, and how they are said to lie in them.
    chains: Vec<guided::Through>,
    /// The crimps on the plugs' pins: the pin, the paths of its plug and of the crimp, and the crimp's own solid.
    crimps: Vec<(End, String, String, NodeId)>,
    wanted: Vec<Wanted>,
    /// The assembly's own `(hold ...)`s, each with the part inside it is passed on from.
    here: Vec<(ports::Hold, Option<Passed>)>,
    /// The wires that are not to be laid, as a hold of theirs is in their way, and why: known before any is.
    barred: HashMap<usize, InkError>,
}

/// A part inside, by its path, what it is, and which of its places.
type Passed = (String, String, String);

/// A plug put on a port: known again by the contacts it is on, never by its name.
struct Fitted {
    on: Vec<End>,
    /// Which wiring brings it.
    own: usize,
    name: String,
    part: Part,
}

/// One wiring of them.
struct Own {
    name: String,
    c: Sexp,
    attrs: Vec<Sexp>,
    /// `(ties MAKER NUMBER)`: which ties its are.
    tie: Option<[String; 2]>,
    /// `(tied MM WIRE ...)` and `(apart WIRE WIRE MM)`, read once every wire is.
    ties: Vec<Sexp>,
    apart: Vec<Sexp>,
    /// The plugs it brings, as its instances.
    placed: Vec<Instance>,
    solved: Wiring,
    inputs: crate::load_reads::ReadSet,
}

/// Who makes a bought thing, and their number for it, as the bill reads them.
fn made_by([maker, number]: &[String; 2]) -> [(&'static str, Value); 2] {
    [("manufacturer", Value::Str(maker.clone())), ("mpn", Value::Str(number.clone()))]
}

impl Loom {
    /// Whether a wiring says that a pin stays bare on purpose.
    fn bare(&self, end: &End) -> bool {
        self.own.iter().any(|own| own.solved.unused.contains(end))
    }

    /// The wiring being read.
    fn now(&mut self) -> &mut Own {
        self.own.last_mut().expect("a wiring is read")
    }

    /// The number of this hold, or of the one it is (`Doc::same_hold`); what its part says of it then counts.
    fn keep(&mut self, same: Option<usize>, name: String, part: Option<String>, hold: Holder) -> usize {
        match same {
            Some(k) => {
                if self.holds[k].grip.is_none() {
                    (self.holds[k], self.held[k]) = (hold, (name, part));
                }
                k
            }
            None => {
                self.holds.push(hold);
                self.held.push((name, part));
                self.holds.len() - 1
            }
        }
    }
}

/// Two ends on one contact, whatever path each was reached by.
fn one_spot(a: &V3, b: &V3) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6)
}

/// The contacts that go in the housing with this port, where its maker has no other.
fn only(port: Option<&Port>) -> Vec<String> {
    port.and_then(|p| p.crimp.as_ref()).filter(|list| list.all).map_or(Vec::new(), |list| list.parts.clone())
}

/// The contact placed by hand that a wire's end goes into.
fn placed_crimp(loom: &Loom, pin: &End) -> Option<Entry> {
    loom.own.iter().flat_map(|own| &own.solved.crimps).find(|c| c.placed && c.on == *pin).map(|c| Entry { body: c.name.clone(), face: false })
}

fn is(e: &Sexp, head: &str) -> bool {
    e.head_args().is_some_and(|(h, _)| h == head)
}

impl Doc {
    /// A number as the model loads, of what moves too.
    fn at_load(&self, n: NodeId) -> f64 {
        self.load_value(n).unwrap_or_else(|| self.load_eval(n))
    }

    fn wire_err<T>(&self, at: &Sexp, msg: impl Into<String>) -> R<T> {
        Err(self.err_hint(at, msg, Some(WIRE.into())))
    }

    /// Every `(wiring ...)` of the assembly being built, once all else in it is placed.
    pub(super) fn wirings(&mut self, written: &[&Sexp], holds: &[ports::Hold], passed: &[Option<Passed>]) -> R<()> {
        let mut named: Vec<(String, &Sexp, &[Sexp])> = Vec::new();
        for c in written {
            let [_, name, clauses @ ..] = c.list().unwrap() else { return Err(self.err_hint(c, "a wiring has a name and wires", Some(USAGE.into()))) };
            let n = self.name_of(name)?;
            if n.contains('/') || named.iter().any(|(m, ..)| *m == n) || self.building.as_ref().unwrap().asm.instances.iter().any(|i| i.name == n) {
                return Err(self.err(name, format!("a wiring's NAME is its instance: '{n}' is invalid or duplicated")));
            }
            named.push((n, c, clauses));
        }
        if named.is_empty() {
            return Ok(());
        }
        // By name: which of two brings the plug they share does not turn on where they are written.
        named.sort_by(|a, b| a.0.cmp(&b.0));
        let mut loom = Loom { here: holds.iter().cloned().zip(passed.iter().cloned()).collect(), ..Loom::default() };
        for (name, c, clauses) in named {
            let (file, line, scope) = self.claim_site(c);
            let solved = Wiring { name: name.clone(), site: Some((file, line, scope)), ..Wiring::default() };
            loom.own.push(Own { name, c: c.clone(), attrs: Vec::new(), tie: None, ties: Vec::new(), apart: Vec::new(), placed: Vec::new(), solved, inputs: None });
            loom.ways.clear();
            let (made, inputs) = self.reading(|me| me.wiring(clauses, &mut loom));
            made?;
            loom.now().inputs = inputs;
        }
        self.wires_made(loom)
    }

    // Packing fixes each mounted tie's frame and cross section before the
    // wires settle. Include dimensions already read as numbers (the face,
    // deck, wire radii and gap), and the ends and guides that order a row.
    // Wirings sharing a hold, contact or chain are packed together.
    fn guard_ties(&mut self, loom: &mut Loom) -> R<()> {
        use crate::load_reads::Read;
        if self.allowances.is_empty() || !loom.holds.iter().any(|h| h.tie.is_some()) {
            return Ok(());
        }
        for (_, owners) in groups(loom) {
            let runs = loom.runs.iter().filter(|r| owners.contains(&r.own));
            let tied: Vec<_> = runs.clone().flat_map(Run::holds).filter(|&h| loom.holds[h].tie.is_some()).collect();
            let Some(&first) = tied.first() else { continue };
            let mut fields = Vec::new();
            for run in runs {
                for (end, lead) in run.ends {
                    fields.extend(end.entries());
                    fields.push(lead);
                }
                for step in &run.steps {
                    match step {
                        Way::Held(h) => fields.extend(loom.holds[*h].at.entries()),
                        Way::Through(_, at) => fields.extend(at),
                        _ => {}
                    }
                }
            }
            let inputs = owners.iter().flat_map(|&o| loom.own[o].inputs.as_deref().unwrap_or_default()).copied();
            let reads = self.reads_behind(inputs.chain(self.params_read(&fields).into_iter().map(Read::Param)));
            if self.allowances.iter().any(|&(k, w)| w != 0. && reads.contains(&Read::Param(k))) {
                let zero = self.g.constant(0.);
                let guard = crate::estimate::marker(self, &loom.holds[first].c, zero, "the cable tie was packed only at nominal values of its input allowances".into())?;
                for h in tied {
                    loom.holds[h].tie_guard = Some(guard);
                }
            }
        }
        Ok(())
    }

    fn wiring(&mut self, clauses: &[Sexp], loom: &mut Loom) -> R<()> {
        let clauses = self.expand_for(clauses)?;
        self.building.as_mut().unwrap().short.clear();
        for w in clauses.iter().filter(|w| is(w, "part")) {
            let [_, n, path] = w.list().unwrap() else { return Err(self.err_hint(w, "a part's short name is (part NAME PATH)", Some(USAGE.into()))) };
            let n = self.pin_name(n)?;
            if self.building.as_ref().unwrap().short.iter().any(|(m, _)| *m == n) || self.building.as_ref().unwrap().asm.instances.iter().any(|i| i.name == n) {
                return Err(self.err(w, format!("'{n}' names two parts")));
            }
            let path = self.wired_part(path)?.0;
            self.building.as_mut().unwrap().short.push((n, path));
        }
        for w in clauses.iter().filter(|w| is(w, "unused")) {
            let [_, ports @ ..] = w.list().unwrap() else { unreachable!("it has a head") };
            if ports.is_empty() {
                return Err(self.err_hint(w, "(unused PATH/PORT ...) or (unused PATH/PORT/PIN ...): what stays bare on purpose", Some(USAGE.into())));
            }
            for port in ports {
                let bare = self.terminal(port)?.pins.into_iter().map(|p| p.end);
                loom.now().solved.unused.extend(bare);
            }
        }
        for w in clauses.iter().filter(|w| is(w, "way")) {
            let [_, n, steps @ ..] = w.list().unwrap() else { return Err(self.err_hint(w, "a way has a name", Some(USAGE.into()))) };
            let n = self.name_of(n)?;
            if loom.ways.iter().any(|(m, _)| *m == n)
                || self.building.as_ref().unwrap().short.iter().any(|(m, _)| *m == n)
                || self.building.as_ref().unwrap().asm.instances.iter().any(|i| i.name == n)
            {
                return Err(self.err(w, format!("'{n}' names a way and something else")));
            }
            loom.ways.push((n, self.expand_for(steps)?));
        }
        for w in &clauses {
            let bad = |me: &Self| Err(me.err_hint(w, format!("'{w}' is no clause of a wiring"), Some(USAGE.into())));
            match w.head_args() {
                Some(("way" | "part" | "unused", _)) => {}
                Some(("wire", args)) => self.wire(w, args, loom)?,
                Some(("mate", [a, b])) => self.mate(w, [a, b], loom)?,
                Some(("ties", [maker, number])) if loom.now().tie.is_none() => {
                    let [Value::Str(maker), Value::Str(number)] = [self.eval(maker, &mut self.arg_env())?, self.eval(number, &mut self.arg_env())?] else { return bad(self) };
                    loom.now().tie = Some([maker, number]);
                }
                Some(("tied", [_, _, ..])) => loom.now().ties.push(w.clone()),
                Some(("apart", [_, _, _])) => loom.now().apart.push(w.clone()),
                Some(("state", [path, state])) => {
                    let (path, child) = self.wired_part(path)?;
                    let state = self.pin_name(state)?;
                    self.one_with_state(w, &child, &path, &state)?;
                    loom.now().solved.states.push((path, state));
                }
                Some(("set", [pin, how])) if how.sym() == Some("pulled-up") => {
                    let path = self.long(&self.path_in(pin)?);
                    let (at, child, rest) = self.wired_walk(&path);
                    let end = self.end_at(&at, &child, &rest.join("/"));
                    let (_, def, _) = self.wired_walk(&end.part);
                    let can = self
                        .part_places(&def)
                        .is_some_and(|(_, ports)| ports.facts.iter().any(|f| matches!(&f.says, ports::Says::Signal(s) if s.can_pull_up && ports.name(s.pin) == end.at)));
                    if !can {
                        return Err(self.err(pin, format!("'{path}' must be an input whose part says (can-pull-up) before you can set its pull-up")));
                    }
                    loom.now().solved.pull_ups.push(end);
                }
                Some(("set", [path, amps, options @ ..])) => {
                    let number = |me: &mut Self, e: &Sexp, unit, name| {
                        let f = me.field_of(e, unit, name, &mut me.arg_env())?;
                        me.const_of(e, f)
                    };
                    let mut set = Set { path: self.wired_path(path)?, amps: number(self, amps, Quantity::Current, "amps")?, peak: None, max_volts: None };
                    for option in options {
                        match option.head_args() {
                            Some(("peak", [a])) if set.peak.is_none() => set.peak = Some(number(self, a, Quantity::Current, "amps")?),
                            Some(("most", [v])) if set.max_volts.is_none() => {
                                let volts = number(self, v, Quantity::Voltage, "volts")?;
                                if !volts.is_finite() || volts <= 0.0 {
                                    return Err(self.err(v, "the most volts a drive can put on a contact must be positive"));
                                }
                                set.max_volts = Some(volts);
                            }
                            _ => return bad(self),
                        }
                    }
                    loom.now().solved.sets.push(set);
                }
                Some(("ambient", ts @ ([_] | [_, _]))) if loom.now().solved.ambient_c.is_none() => {
                    let mut c = [0.0; 2];
                    for (k, t) in [&ts[0], &ts[ts.len() - 1]].into_iter().enumerate() {
                        let f = self.field_of(t, Quantity::Temperature, "ambient", &mut self.arg_env())?;
                        c[k] = self.const_of(t, f)?;
                    }
                    if c[0] > c[1] {
                        return Err(self.err(w, format!("the coldest it is there comes first, (ambient {}degC {}degC)", c[1], c[0])));
                    }
                    loom.now().solved.ambient_c = Some(c);
                }
                Some(("clearance", [mm])) if loom.now().solved.clearance.is_none() => {
                    let f = self.field_of(mm, Quantity::Length, "a clearance", &mut self.arg_env())?;
                    match self.const_of(mm, f)? {
                        mm if mm >= 0.0 && mm.is_finite() => loom.now().solved.clearance = Some(mm),
                        no => return Err(self.err(mm, format!("a clearance is 0 or more, not {no}"))),
                    }
                }
                Some(("held", [every, mm])) if every.sym() == Some("every") && loom.now().solved.held_every.is_none() => {
                    let f = self.field_of(mm, Quantity::Length, "a distance", &mut self.arg_env())?;
                    match self.const_of(mm, f)? {
                        mm if mm > 0.0 && mm.is_finite() => loom.now().solved.held_every = Some(mm),
                        no => return Err(self.err(mm, format!("wires are held every so many mm, more than 0, not {no}"))),
                    }
                }
                Some(("attr", [_, _])) => loom.now().attrs.push(w.clone()),
                Some(("within", [_, _, ..])) => {}
                _ => return bad(self),
            }
        }
        for w in &clauses {
            if let Some(("within", [chain, said @ ..])) = w.head_args() {
                self.wires_within(w, chain, said, loom)?;
            }
        }
        Ok(())
    }

    /// `path` with its first part's `(part NAME PATH)` in place of the short name, and without this assembly's own name before it, as every
    /// answer writes a path: `root/board/drive`.
    fn long(&self, path: &str) -> String {
        let (first, rest) = path.split_once('/').map_or((path, None), |(f, r)| (f, Some(r)));
        let b = self.building.as_ref().unwrap();
        match (b.short.iter().find(|(n, _)| n == first), rest) {
            (Some((_, long)), _) => rest.map_or(long.clone(), |r| format!("{long}/{r}")),
            (None, Some(rest)) if b.asm.name == first && b.asm.instances.iter().all(|i| i.name != first) => rest.into(),
            _ => path.into(),
        }
    }

    /// The instance `path` names, below this assembly's own, as a path and its child, and what is left of it.
    fn wired_walk(&self, path: &str) -> (Vec<String>, String, Vec<String>) {
        let (mut at, mut child) = (Vec::new(), self.building.as_ref().unwrap().asm.name.clone());
        let path = self.long(path);
        let mut segs = path.split('/').map(str::to_string).peekable();
        while let Some(seg) = segs.peek() {
            let asm = self.building.as_ref().map(|b| &b.asm).filter(|a| a.name == child).or(self.assembly(&child));
            let Some(i) = asm.and_then(|a| a.instances.iter().find(|i| i.name == *seg)) else { break };
            child = i.child.clone();
            at.extend(segs.next());
        }
        (at, child, segs.collect())
    }

    /// What an end at `end` of `t` rides: a plug is in nothing placed here, and goes with the port it is on.
    fn ridden(&self, t: &Terminal, end: &End) -> End {
        match self.wired_walk(&end.part).0.is_empty() {
            true => t.behind(),
            false => end.clone(),
        }
    }

    /// The header floor is where a plug stops. A bare wire starting there may hit
    /// its own header. Only offer a plug the part names for this specific port.
    pub(crate) fn header_hint(&self, terminal: &str, obstacle: &str, side: usize, fallback: &str) -> Option<String> {
        let asm = &self.building.as_ref()?.asm.name;
        let (path, child, rest) = self.wired_walk(terminal);
        if path.is_empty() || format!("{asm}/{}", path.join("/")) != obstacle {
            return None;
        }
        let body = self.body(&child)?;
        let port = body.ports.port(rest.first()?)?;
        if port.pins.len() < 2 || port.mates.is_some() || port.leads.is_some() || port.unknown_leads {
            return None;
        }
        let key = format!("plug-for-{}", port.name);
        let Some(Value::Vec(spec)) = body.attrs.iter().find(|(k, _)| *k == key).map(|(_, v)| v) else {
            return Some(format!("if this is a plug header, no mating plug is listed for {terminal}. Check the drawing or {fallback}"));
        };
        let [Value::Str(path), Value::Str(alias)] = spec.as_slice() else { return None };
        let plug = std::path::Path::new(path).file_stem()?.to_str()?;
        let file = &self.files[self.scope.file as usize];
        let existing = file
            .objects
            .iter()
            .filter_map(|(name, object)| {
                let body = self.body(object)?;
                (name.rsplit('.').next() == Some("part") && self.files[body.scope.file as usize].path.ends_with(path.as_str())).then_some(name)
            })
            .min();
        let end = ["from", "to"][side];
        if let Some(name) = existing {
            return Some(format!("use the {plug} mating plug already imported. Add (end {end} {name}) to this wire"));
        }
        let free = |a: &String| !file.objects.keys().chain(file.bindings.keys()).any(|k| k.split('.').next() == Some(a));
        let name = std::iter::once(alias.clone()).chain((2..).map(|n| format!("{alias}{n}"))).find(free)?;
        Some(format!("use the {plug} mating plug. Add (import \"{path}\" as {name}) with the imports and (end {end} {name}.part) to this wire"))
    }

    /// A placed part.
    fn wired_part(&self, e: &Sexp) -> R<(String, String)> {
        let path = self.long(&self.path_in(e)?);
        let (at, child, rest) = self.wired_walk(&path);
        match at.is_empty() || !rest.is_empty() {
            true => {
                let b = self.building.as_ref().unwrap();
                let instances = self.assembly(&child).map_or(&b.asm.instances[..], |a| &a.instances[..]);
                let short = b.short.iter().map(|(n, _)| n.as_str()).filter(|_| at.is_empty());
                let near = choices(rest.first().map_or("", |r| r), "Parts there", instances.iter().map(|i| i.name.as_str()).chain(short));
                Err(self.err(e, format!("no part '{path}' is placed above. {near}")))
            }
            false => Ok((path, child)),
        }
    }

    /// A placed part, or a port of one.
    fn wired_path(&self, e: &Sexp) -> R<String> {
        let path = self.long(&self.path_in(e)?);
        let (at, child, rest) = self.wired_walk(&path);
        match (&rest[..], self.part_places(&child)) {
            _ if at.is_empty() => self.wired_part(e).map(|p| p.0),
            ([], _) => Ok(path),
            ([port], Some((_, ports))) if ports.port(port).is_some() => Ok(path),
            _ => Err(self.err(e, format!("'{}' has no part and no port '{}'", at.join("/"), rest.join("/")))),
        }
    }

    fn path_in(&self, e: &Sexp) -> R<String> {
        match &e.k {
            SK::Sym(s) | SK::Str(s) => Ok(s.clone()),
            _ => Err(self.err(e, format!("expected a path to a part, a port or a pin, got {e}"))),
        }
    }

    /// The very part that says what `there`, a frame or PORT/PIN of the part at `path`, is.
    fn end_at(&self, path: &[String], child: &str, there: &str) -> End {
        let (mut path, mut child, mut there) = (path.to_vec(), child.to_string(), there.to_string());
        while let Some((_, ports)) = self.part_places(&child) {
            let passed = match there.split_once('/').map(|(port, pin)| (ports.port(port), pin)) {
                Some((Some(port), pin)) => port.pins.iter().find(|p| p.name == pin).and_then(|p| p.of.clone()),
                // A frame that is a part's inside, by the same name or another.
                _ => self.assembly(&child).and_then(|a| {
                    let (_, reads, its, _) = a.frame_on.iter().find(|(f, ..)| *f == there)?;
                    // (One that reads no part is the assembly's own.)
                    let of = reads.first()?;
                    let inside = self.wired_child(&child, of)?;
                    Some((of.clone(), self.part_places(&inside)?.0.get((*its)? as usize)?.0.clone()))
                }),
            };
            let Some((of, its)) = passed else { break };
            let Some(next) = self.wired_child(&child, &of) else { break };
            path.extend(of.split('/').map(str::to_string));
            (child, there) = (next, its);
            // (A port of one pin passed on by the port's own name.)
            if let Some((_, ports)) = self.part_places(&child)
                && let Some(port) = ports.port(&there)
                && let [only] = &port.pins[..]
            {
                there = format!("{there}/{}", only.name);
            }
        }
        End { part: path.join("/"), at: there }
    }

    /// The very part under the body or assembly `def` that says what `there`, a frame or PORT/PIN of it, is.
    pub fn end_of(&self, def: &str, there: &str) -> End {
        self.end_at(&[], def, there)
    }

    fn wired_child(&self, child: &str, path: &str) -> Option<String> {
        path.split('/').try_fold(child.to_string(), |c, seg| Some(self.assembly(&c)?.instances.iter().find(|i| i.name == seg)?.child.clone()))
    }

    /// A pin by the very part it is of, as the wiring names it: a port passed on by an assembly is the port inside.
    fn asked_pin(&mut self, e: &Sexp) -> R<String> {
        // (In quotes too, as a wire's end may be: a pin's name can have a space.)
        let path = self.resolve(&self.path_in(e)?).map_err(|m| self.err(e, m))?;
        let placed = path.rmatch_indices('/').take(2).find_map(|(i, _)| Some((&path[..i], self.target(&path[..i])?.def, &path[i + 1..])));
        let Some((part, def, there)) = placed else { return Err(self.err(e, format!("'{path}' names no pin. Give the full path PART/PORT/PIN"))) };
        let (name, pin) = there.split_once('/').map_or((there, None), |(port, pin)| (port, Some(pin)));
        let ports = self.part_places(&def).map_or(crate::ports::NONE, |(_, ports)| ports);
        let Some(port) = ports.port(name) else {
            let near = choices(name, "Its ports", ports.ports.iter().map(|p| p.name.as_str()));
            return Err(self.err(e, format!("'{part}' has no port '{name}'. {near}")));
        };
        let pin = match (pin, &port.pins[..]) {
            (Some(pin), pins) if pins.iter().any(|p| p.name == pin) => pin,
            (None, [only]) => &only.name,
            _ => {
                let why = pin.map_or_else(|| "needs one pin".into(), |pin| format!("has no pin '{pin}'"));
                let near = choices(pin.unwrap_or_default(), "Its pins", port.pins.iter().map(|p| p.name.as_str()));
                return Err(self.err(e, format!("'{part}/{name}' {why}. {near}")));
            }
        };
        let end = self.end_of(&def, &format!("{name}/{pin}"));
        Ok([part, &end.part, end.pin_name()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/"))
    }

    /// A wiring requirement on a placed machine. Pin paths start at the root.
    pub(crate) fn asked_wired(&mut self, e: &Sexp) -> R<Asked> {
        let usage = "(unpowered PATH (state PART STATE) ...) asks that nothing live reaches PATH in that state, (earthed PATH) that it is bonded to earth, (pin-map (PIN PIN) ...) which pins must connect; `ink spec --section Wiring`";
        let bad = |me: &Self, at: &Sexp, what: String| Err(me.err_hint(at, what, Some(usage.into())));
        if let Some(("pin-map", args)) = e.head_args() {
            // With no machine, even a well-spelled pair would never be checked.
            if self.default_target_name().is_none() {
                return bad(self, e, "pin-map needs a machine. Place the parts in an assembly or name the body root".into());
            }
            let mut pairs = vec![];
            for pair in args {
                let Some([a, b]) = pair.list() else { return bad(self, pair, "give a pair of pins, (PIN PIN), each by its full path".into()) };
                pairs.push((self.asked_pin(a)?, self.asked_pin(b)?));
            }
            return if pairs.is_empty() { bad(self, e, "pin-map needs at least one pair of pins".into()) } else { Ok(Asked::PinMap(pairs)) };
        }
        let (Some((head, [path, states @ ..])), whole) = (e.head_args(), e) else { return bad(self, e, format!("'{e}' names no part")) };
        let placed = |me: &mut Self, e: &Sexp| -> R<(String, String)> {
            let path = me.path_of(e)?;
            match me.target(&path) {
                Some(t) => Ok((path, t.def)),
                None => {
                    let why = me.items(&path).err().unwrap_or_else(|| format!("'{path}' is no placed part"));
                    Err(me.err(e, why))
                }
            }
        };
        let (path, _) = placed(self, path)?;
        if head == "earthed" {
            return if states.is_empty() { Ok(Asked::Earthed { path }) } else { bad(self, whole, "(earthed PATH) names one part".into()) };
        }
        let mut said = Vec::new();
        for s in states {
            let Some(("state", [part, state])) = s.head_args() else { return bad(self, s, format!("'{s}' is not (state PART STATE)")) };
            let state = self.pin_name(state)?;
            // PART as it is written, or under the machine PATH is in.
            let named = self.path_in(part)?;
            let under = format!("{}/{named}", path.split('/').next().unwrap_or_default());
            let found = if self.target(&under).is_some() { (under.clone(), self.target(&under).unwrap().def) } else { placed(self, part)? };
            self.one_with_state(s, &found.1, &found.0, &state)?;
            said.push((found.0, state));
        }
        Ok(Asked::Unpowered { path, states: said })
    }

    /// Whether `path` names one part that has the state: itself, or the one part in it that does.
    fn one_with_state(&self, at: &Sexp, child: &str, path: &str, state: &String) -> R<()> {
        let all = self.states_under(child, path);
        let have: Vec<&str> = all.iter().filter(|(_, s)| s.contains(state)).map(|(p, _)| p.as_str()).collect();
        match have[..] {
            [_] => Ok(()),
            [] => Err(self.err(at, format!("'{path}' has no state '{state}'. {}", choices(state, "Its states", all.iter().flat_map(|(_, s)| s).map(String::as_str))))),
            _ => Err(self.err(at, format!("'{path}' has {} parts with a state '{state}', and one stands in it: say which, {}", have.len(), have.join(" or ")))),
        }
    }

    /// The parts at `path` or in it that have states, each of its own, and those.
    fn states_under(&self, child: &str, path: &str) -> Vec<(String, Vec<String>)> {
        let mut out: Vec<_> = self.part_places(child).filter(|(_, p)| !p.states.is_empty()).map(|(_, p)| vec![(path.to_string(), p.states.concat())]).unwrap_or_default();
        // A bought part is an assembly round its body, whose states are its own.
        if out.is_empty()
            && let Some(a) = self.assembly(child)
        {
            out = a.instances.iter().flat_map(|i| self.states_under(&i.child, &format!("{path}/{}", i.name))).collect();
        }
        out
    }

    /// PATH/PORT, PATH/PORT/PIN or PATH/FRAME.
    fn terminal(&mut self, e: &Sexp) -> R<Terminal> {
        let written = self.path_in(e)?;
        let (path, child, rest) = self.wired_walk(&written);
        if path.is_empty() {
            let b = self.building.as_ref().unwrap();
            let first = written.split('/').next().unwrap_or_default();
            return self.wire_err(
                e,
                format!(
                    "no part '{first}' is placed above. {}",
                    choices(first, "Parts there", b.short.iter().map(|(n, _)| n.as_str()).chain(b.asm.instances.iter().map(|i| i.name.as_str())))
                ),
            );
        }
        let part = path.join("/");
        let (frames, ports) = self.part_places(&child).unwrap_or((&[], crate::ports::NONE));
        let names = |ports: &Ports| ports.ports.iter().map(|p| p.name.clone()).chain(frames.iter().map(|(n, _)| n.clone()).filter(|n| ports.port(n).is_none())).collect::<Vec<_>>();
        let missing = |what: &str| {
            let names = names(ports);
            format!("{what}. {}", choices(rest.first().map_or("", |r| r), "Its ports and frames", names.iter().map(String::as_str)))
        };
        let there = rest.join("/");
        let Some(port) = rest.first().and_then(|p| ports.port(p)).cloned() else {
            if let [frame] = &rest[..]
                && frames.iter().any(|(f, _)| f == frame)
            {
                let (at, _) = self.frame_of(&part, Some(frame)).map_err(|m| self.err(e, m))?;
                return Ok(Terminal {
                    at,
                    pins: vec![At { ring: None, name: frame.clone(), end: self.end_at(&path, &child, frame), at }],
                    own: part.clone(),
                    own_frame: false,
                    part,
                    port: None,
                    on: frame.clone(),
                    rides: true,
                });
            }
            let msg = if rest.is_empty() {
                missing(&format!("'{written}' is a part: a wire goes to a port or a pin of it"))
            } else {
                missing(&format!("'{part}' has no port or frame '{there}'"))
            };
            return self.wire_err(e, msg);
        };
        if rest.len() > 2 || rest.get(1).is_some_and(|pin| !port.pins.iter().any(|p| p.name == *pin)) {
            let pins = port.pins.iter().map(|p| p.name.as_str());
            return self.wire_err(e, format!("'{part}/{}' has no pin '{}'. {}", port.name, rest[1..].join("/"), choices(&rest[1], "Its pins", pins)));
        }
        let (mut at, _) = self.frame_of(&part, Some(&there)).map_err(|m| self.err(e, m))?;
        let mut pins = Vec::new();
        for p in port.pins.iter().filter(|p| rest.get(1).is_none_or(|pin| *pin == p.name)) {
            let there = format!("{}/{}", port.name, p.name);
            let (at, _) = self.frame_of(&part, Some(&there)).map_err(|m| self.err(e, m))?;
            pins.push(At { ring: p.ring, name: p.name.clone(), end: self.end_at(&path, &child, &there), at });
        }
        // A port of one pin is that pin, wherever it stands in its port.
        if let [one] = &pins[..] {
            at = one.at;
        }
        // What is passed on is the part's own: its lug, its leads and their colours are of the pin there.
        let on = port.name.clone();
        let (own, port, own_frame) = self.very_port(&pins).unwrap_or_else(|| (part.clone(), port, false));
        Ok(Terminal { at, pins, part, own, own_frame, on, port: Some(port), rides: true })
    }

    /// The very part these pins are of, whatever passes them on, and its port there — or, where an assembly passes a
    /// plain frame on as a port, that frame as a one-pin port (`own_frame = true`).
    fn very_port(&self, pins: &[At]) -> Option<(String, Port, bool)> {
        let first = &pins.first()?.end;
        let (_, child, _) = self.wired_walk(&first.part);
        let (frames, ports) = self.part_places(&child)?;
        if let Some((port, _)) = first.at.split_once('/')
            && !pins.iter().any(|p| p.end.part != first.part || p.end.at.split_once('/').is_none_or(|(q, _)| q != port))
            && let Some(found) = ports.port(port)
            && pins.iter().all(|p| pin_of(found, &p.end).is_some())
        {
            return Some((first.part.clone(), found.clone(), false));
        }
        let [only] = pins else { return None };
        let &(_, at) = frames.iter().find(|(f, _)| *f == only.end.at)?;
        let name = only.end.at.clone();
        let port = Port {
            pins: vec![crate::ports::PortPin { ring: None, name: name.clone(), at, of: None, on: None }],
            name,
            at,
            lead: None,
            seats: 1,
            mates: None,
            leads: None,
            takes_wire: None,
            unknown_leads: false,
            as_wire: false,
            termination: Default::default(),
            crimp: None,
        };
        Some((only.end.part.clone(), port, true))
    }

    fn wire_point(&self, e: &Sexp, t: &Terminal) -> R<()> {
        if let Some(p) = t.pins.iter().find(|p| p.ring.is_some()) {
            return self.wire_err(e, format!("{} is a ring: give the wire a point terminal joined to it", p.end));
        }
        Ok(())
    }

    /// Where a wire to `t` goes in truth: onto what the port `mates` with, or `puts` in place of that. One of several
    /// contacts goes on the port once; one of a single contact, a crimp, on each pin a wire goes to. `side` is the wire's.
    fn plugged(&mut self, e: &Sexp, t: Terminal, side: usize, puts: Option<&Puts>, loom: &mut Loom) -> R<Terminal> {
        let Some(port) = t.port.clone() else {
            return match puts {
                Some(p) => self.wire_err(&p.c, format!("'{e}' is a plain frame: {} goes on a port", p.part)),
                None => Ok(t),
            };
        };
        let of_port = |m: &crate::ports::Mates| Puts { c: e.clone(), part: m.part.clone(), crimp: m.crimp.clone(), ways: None, named: Named::Socket, side };
        // Named on the wire, a contact that goes in the housing here goes in that, whether it is placed or put on: one of those it
        // lists, or any that takes a wire.
        let of = |list: &crate::ports::Crimp, p: &Puts| {
            let goes = || self.wire_port(&p.part).is_some_and(|q| q.takes_wire.is_some() && q.pins.len() == 1);
            let listed = list.parts.iter().any(|c| self.same_part(c, &p.part)) || goes();
            listed.then(|| crate::ports::Crimp { parts: vec![p.part.clone()], ..list.clone() })
        };
        let puts = match (puts, &port.mates) {
            (Some(p), None) => match port.crimp.as_ref().and_then(|list| of(list, p)) {
                Some(one) => {
                    self.wire_point(e, &t)?;
                    self.crimp_wanted(&p.c, &t, one, Named::Wire, p.ways, loom);
                    return Ok(t);
                }
                None => Some(p.clone()),
            },
            (Some(p), Some(m)) => {
                let its = self.part_places(&m.part).into_iter().flat_map(|(_, ports)| &ports.ports).filter_map(|q| q.crimp.as_ref());
                Some(match m.crimp.iter().chain(its).find_map(|list| of(list, p)) {
                    Some(one) => Puts { c: p.c.clone(), crimp: Some(one), ways: p.ways, named: Named::Wire, ..of_port(m) },
                    None => p.clone(),
                })
            }
            (None, Some(m)) => Some(of_port(m)),
            (None, None) => None,
        };
        let Some(puts) = puts else {
            self.wire_point(e, &t)?;
            if let Some(from) = &port.crimp {
                self.crimp_wanted(e, &t, from.clone(), Named::None, None, loom);
            }
            return Ok(t);
        };
        let sides = self.sides(e, &t, &port, &puts)?;
        if sides.wires.pins.iter().any(|p| p.ring.is_some()) {
            return self.wire_err(e, "a wire needs a point on the back of the plug, not a ring");
        }
        let Some(wired) = t.pins.iter().map(|p| t.pin_of(&port, &p.end)).collect::<Option<Vec<_>>>() else {
            return self.wire_err(e, format!("cannot match the pins of '{e}' to port '{}'", port.name));
        };
        let sockets: Vec<Vec<usize>> = if sides.meets.pins.len() == 1 { wired.iter().map(|&k| vec![k]).collect() } else { vec![(0..port.pins.len()).collect()] };
        let mut on: Vec<(usize, End, Xf)> = Vec::new();
        for socket in &sockets {
            on.extend(self.put_on(e, &t, &port, socket, &wired, &puts, &sides, loom)?);
        }
        let mut pins = Vec::new();
        for (p, k) in t.pins.iter().zip(&wired) {
            let (_, end, at) = on.iter().find(|o| o.0 == *k).expect("each wired pin has one");
            pins.push(At { ring: None, name: p.name.clone(), end: end.clone(), at: *at });
        }
        // A cable goes to the middle of what it goes to.
        let at = self.pin_middle(&pins.iter().map(|p| p.at).collect::<Vec<_>>());
        let rides = ["mate", &sides.wires.name].iter().all(|side| self.stays_in(&puts.part, side));
        Ok(Terminal { at, pins, port: Some(Port { mates: None, ..sides.wires }), own_frame: false, rides, ..t })
    }

    /// The two sides of what goes on `port`. The one that meets it is the port its frame `mate` is, or of several the one that
    /// faces as that does; of one that says neither, its wires' pins stand for its contacts, and a lone contact is at `mate`.
    fn sides(&mut self, e: &Sexp, t: &Terminal, port: &Port, puts: &Puts) -> R<Sides> {
        let Some((_, ports)) = self.part_places(&puts.part) else { return Err(self.err(e, format!("'{}' is no part", puts.part))) };
        let ports = ports.ports.clone();
        let mate = self.frame_in(&puts.part, "mate").map_err(|m| self.err_hint(e, m, Some("what goes on a port has a (frame mate F), met face to face with the port's".into())))?;
        let along = |f: &Xf| (0..3).map(|i| self.load_value(f.r[i][2]).unwrap_or(0.0) * self.load_value(mate.r[i][2]).unwrap_or(0.0)).sum::<f64>();
        let (faces, wires): (Vec<&Port>, Vec<&Port>) = ports.iter().partition(|p| p.name == "mate" || ports.len() > 1 && along(&p.at) > 0.9);
        let face = faces.iter().find(|p| p.name == "mate").or(faces.first());
        let what = format!("what goes on '{}/{}' ({}), {},", t.part, t.on, row(port).join(" "), puts.part);
        let wires = wires.iter().find(|p| same_names(&row(p), &row(port))).or(if wires.len() == 1 { wires.first() } else { None }).or(face.filter(|_| wires.is_empty()));
        let Some(&wires) = wires else {
            let rows = ports.iter().map(|p| format!("{} ({})", p.name, row(p).join(" "))).collect::<Vec<_>>().join(", ");
            let no = if rows.is_empty() {
                "says no (port ...) its wires go to".into()
            } else {
                format!("has more than one port its wires may go to, and none with the pins of this: {rows}")
            };
            return Err(self.err(e, format!("{what} {no}")));
        };
        let all: Vec<usize> = (0..wires.pins.len()).collect();
        let Some(&&face) = face.filter(|f| f.name != wires.name).as_ref() else {
            return Ok(match &wires.pins[..] {
                [one] => {
                    let pin = crate::ports::PortPin { ring: None, name: one.name.clone(), at: mate, of: None, on: None };
                    Sides { meets: Port { name: "mate".into(), at: mate, pins: vec![pin], ..wires.clone() }, wires: wires.clone(), behind: all, how: Meets::Face }
                }
                _ => Sides { meets: wires.clone(), wires: wires.clone(), behind: all, how: Meets::Behind },
            });
        };
        // Which wire is behind which contact: by name, or in the maker's order where the two sides share none. Once, for all.
        let (front, back) = (row(face), row(wires));
        let behind: Option<Vec<usize>> = match same_names(&front, &back) {
            true => front.iter().map(|n| back.iter().position(|m| m == n)).collect(),
            false => (front.len() == back.len() && !front.iter().any(|n| back.contains(n))).then_some(all),
        };
        let Some(behind) = behind else {
            let how = "its two sides have the same names, or each its own and as many, in one order";
            return Err(self.err_hint(e, format!("{what} does not say which of its wires ({}) is behind which contact ({})", back.join(" "), front.join(" ")), Some(how.into())));
        };
        Ok(Sides { meets: face.clone(), wires: wires.clone(), behind, how: Meets::Face })
    }

    /// Puts a plug on these pins of `port`, or finds it there: where a wire to each of `wired` goes. It stands face to face
    /// with the port by its frame `mate`, set sideways so that its contacts stand on the pins. A contact of the machine is
    /// known by the very part it is of, and takes one thing.
    #[allow(clippy::too_many_arguments)]
    fn put_on(&mut self, e: &Sexp, t: &Terminal, port: &Port, socket: &[usize], wired: &[usize], puts: &Puts, sides: &Sides, loom: &mut Loom) -> R<Vec<(usize, End, Xf)>> {
        let there = |k: usize| if t.own_frame { port.name.clone() } else { format!("{}/{}", port.name, port.pins[k].name) };
        let ends: Vec<End> = socket.iter().map(|&k| End { part: t.own.clone(), at: there(k) }).collect();
        let known = loom.plugs.iter().find(|p| p.on.iter().any(|x| ends.contains(x)));
        if let Some(other) = known.filter(|p| p.part.child != puts.part || p.on != ends) {
            let on = ends.iter().find(|x| other.on.contains(x)).expect("they share one");
            let side = ["from", "to"][puts.side];
            return Err(self.err_hint(
                &puts.c,
                format!("'{on}' has {} on it, and this puts {} in the same place", other.part.child, puts.part),
                Some(format!("two wires on one contact go into one crimp: say it on both, (end {side} PART (ways 2)), or put one of them on another pin")),
            ));
        }
        let single = socket.len() == 1 && sides.meets.pins.len() == 1;
        let (new, placed) = (known.is_none(), known.map(|p| (p.name.clone(), p.own, p.part.at)));
        // Where it stands in its pin's own frame, or its port's.
        let (inverse, flip) = (self.frame_in(&puts.part, "mate").map(|f| self.inverse(&f)).map_err(|m| self.err(e, m))?, self.flip_x180());
        let mut on = self.compose(&inverse, &flip);
        let base = if single && port.pins[socket[0]].ring.is_none() { port.pins[socket[0]].at } else { port.at };
        let sockets: Vec<Xf> = socket.iter().map(|&k| port.pins[k].at).collect();
        let round = socket.iter().any(|&k| port.pins[k].ring.is_some()) || sides.meets.pins.iter().any(|p| p.ring.is_some());
        if round && sides.how == Meets::Behind {
            return self.wire_err(e, "a ring needs the mating face of the plug: give it a (port mate F (pins ...))");
        }
        let aside = if round { [0.0; 3] } else { self.set_by_pins(&base, &sockets, &sides.meets, &on) };
        for (i, by) in aside.into_iter().enumerate() {
            let by = self.g.constant(by);
            on.t[i] = self.g.add(on.t[i], by);
        }
        let (name, owner, at) = match placed {
            Some(known) => known,
            None => {
                let (path, ..) = self.wired_walk(&t.part);
                // (A name that has a point of its own stands in <>, so that no two paths give one name.)
                let plain = |n: &String| if n.contains(['.', '<', '>']) { format!("<{n}>") } else { n.clone() };
                let written = t.pins.iter().find(|p| t.pin_of(port, &p.end) == Some(socket[0])).map_or(&port.pins[socket[0]].name, |p| &p.name);
                let pin = if single && *written != t.on && port.pins.len() > 1 { format!(".{written}") } else { String::new() };
                let name = format!("{}.{}{pin}-plug", path.iter().map(plain).collect::<Vec<_>>().join("."), t.on);
                let whole = self.frame_of(&t.own, Some(&if single { there(socket[0]) } else { port.name.clone() })).map_err(|m| self.err(e, m))?.0;
                (name, loom.own.len() - 1, self.compose(&on, &whole))
            }
        };
        let plug = format!("{}/{name}", loom.own[owner].name);
        // Pins and contacts are told there too: what moves the port moves both, and changes nothing of which is on which.
        let from = self.inverse(&base);
        let pins = Row {
            axis: self.compose(&port.at, &from),
            rings: socket.iter().map(|&k| port.pins[k].ring).collect(),
            names: socket.iter().map(|&k| port.pins[k].name.clone()).collect(),
            at: sockets.iter().map(|p| self.compose(p, &from)).collect(),
        };
        // What a contact is called: as the pins are, by either of its sides, where that has the same names; else as it is.
        let (front, back) = (row(&sides.meets), row(&sides.wires));
        let names = if !same_names(&front, &pins.names) && same_names(&back, &pins.names) { sides.behind.iter().map(|&k| back[k].clone()).collect() } else { front };
        let contacts = Row {
            axis: self.compose(&sides.meets.at, &on),
            rings: sides.meets.pins.iter().map(|p| p.ring).collect(),
            names,
            at: sides.meets.pins.iter().map(|p| self.compose(&p.at, &on)).collect(),
        };
        if sides.how == Meets::Behind && !same_names(&pins.names, &contacts.names) && !self.squarely(&pins.at[0], &contacts.at[0]) {
            return Err(self.err_hint(
                e,
                format!("nothing says where the contacts of {} are at the face it meets '{}/{}' by, nor which is which", puts.part, t.part, t.on),
                Some("its wires leave another way than the port faces: give it a (port mate F (pins ...)) as well".into()),
            ));
        }
        let mut met = self.meeting(&pins, &contacts, sides.how);
        met.alone.retain(|([row, k], _)| *row == 1 || !loom.bare(&ends[*k]));
        met.named = met.alone.iter().map(|([row, k], _)| if *row == 0 { ends[*k].to_string() } else { format!("{} of {}", contacts.names[*k], puts.part) }).collect();
        // The pin of the plug that is its own part's, as a wire's end names it.
        let inside = |me: &Self, k: usize| {
            let end = me.end_at(&[], &puts.part, &format!("{}/{}", sides.wires.name, sides.wires.pins[k].name));
            End { part: if end.part.is_empty() { plug.clone() } else { format!("{plug}/{}", end.part) }, at: end.at }
        };
        if new {
            let path = format!("{}/{plug}", self.building.as_ref().unwrap().asm.name);
            let still = |e: &&End| {
                let frame = if t.own_frame { e.at.as_str() } else { e.at.split('/').next().unwrap_or("") };
                self.stays_in(&puts.part, "mate") && self.stays_in(&self.wired_walk(&e.part).1, frame)
            };
            let rides = ends.first().filter(still).map(|e| e.part.clone());
            loom.plugs.push(Fitted { on: ends.clone(), own: owner, name: name.clone(), part: Part { path, child: puts.part.clone(), at, rides } });
            let what = if single && port.pins.len() > 1 { format!("{}/{}/{}", t.part, t.on, pins.names[0]) } else { format!("{}/{}", t.part, t.on) };
            self.mates_meet(e, &what, [&pins.at, &contacts.at], &met, sides.how, loom)?;
            let now = loom.now();
            for &(i, k) in &met.pairs {
                if met.round.is_some() || self.stands(&pins.at[i], &contacts.at[k], sides.how, met.most).is_ok() {
                    now.solved.mates.push([ends[i].clone(), inside(self, sides.behind[k])]);
                }
            }
            now.placed.push(Instance::of(name.clone(), puts.part.clone(), at));
            now.solved.plugs.push(Plug { name: name.clone(), part: puts.part.clone(), on: ends.clone(), ways: Vec::new() });
        }
        // What the socket says goes in the housing, else what that says itself.
        let (crimp, named) = match &puts.crimp {
            Some(c) => (Some(c), if c.parts.len() == 1 { puts.named } else { Named::None }),
            None => (sides.wires.crimp.as_ref(), Named::None),
        };
        let mut out = Vec::new();
        for (i, &k) in socket.iter().enumerate().filter(|(_, k)| wired.contains(k)) {
            // Where none stands on it the claim says so, and the wire is drawn to the nearest.
            let nearest = |me: &Self| {
                let far = |q: &Xf| me.apart(&pins.at[i], q, sides.how).0;
                (0..contacts.at.len()).min_by(|&a, &b| far(&contacts.at[a]).total_cmp(&far(&contacts.at[b]))).expect("a plug has a contact")
            };
            let contact = met.pairs.iter().find(|p| p.0 == i).map_or_else(|| nearest(self), |p| p.1);
            let behind = sides.behind[contact];
            let end = inside(self, behind);
            // (What a crimp takes is told with it.)
            let takes = puts.ways.unwrap_or(1);
            let its = loom.own[owner].solved.plugs.iter_mut().find(|p| p.name == name).expect("it was put there");
            match its.ways.iter().find(|(x, _)| *x == end) {
                _ if crimp.is_some() => {}
                Some((_, ways)) if *ways != takes => {
                    let how = format!("wires that share it say the same of it: (end {} PART (ways N)) on each", ["from", "to"][puts.side]);
                    return Err(self.err_hint(&puts.c, format!("the crimp on '{}' takes {ways} by one of its wires, and {takes} by this", ends[i]), Some(how)));
                }
                Some(_) => {}
                None => its.ways.push((end.clone(), takes)),
            }
            let pin = At { ring: None, name: sides.wires.pins[behind].name.clone(), end, at: self.compose(&sides.wires.pins[behind].at, &at) };
            if let Some(from) = crimp {
                let called = format!("{name}.{}-crimp", pin.name);
                loom.wanted.push(Wanted {
                    c: puts.c.clone(),
                    end: pin.end.clone(),
                    at: pin.at,
                    own: owner,
                    name: called,
                    housing: plug.clone(),
                    from: from.clone(),
                    only: only(Some(&sides.wires)),
                    named,
                    ways: puts.ways,
                });
            }
            out.push((k, pin.end, pin.at));
        }
        Ok(out)
    }

    /// How far aside a plug goes, placed at `on` in the coordinates of `base`, for most of its contacts to stand on these
    /// pins: a housing is placed by its case, whose middle its contacts need not be.
    fn set_by_pins(&mut self, base: &Xf, pins: &[Xf], meets: &Port, on: &Xf) -> [f64; 3] {
        let from = self.inverse(base);
        let seen = |me: &mut Self, p: &Xf, to: &Xf| {
            let at = me.compose(p, to);
            (at.t.map(|n| me.load_value(n).unwrap_or(f64::NAN)), me.load_value(at.r[2][2]).unwrap_or(0.0))
        };
        let pins: Vec<V3> = pins.iter().map(|p| seen(self, p, &from).0).collect();
        let contacts: Vec<(V3, f64)> = meets.pins.iter().map(|p| seen(self, &p.at, on)).collect();
        if contacts.iter().any(|c| c.1.abs() < 0.9) {
            return [0.0; 3];
        }
        let far = |a: V3, b: V3| (a[0] - b[0]).hypot(a[1] - b[1]);
        let near = pins.iter().enumerate().flat_map(|(k, &p)| pins[..k].iter().map(move |&q| far(p, q))).fold(1.0, f64::min);
        let mut ways: Vec<V3> = pins.iter().flat_map(|p| contacts.iter().map(move |(c, _)| [p[0] - c[0], p[1] - c[1], 0.0])).collect();
        ways.sort_by(|a, b| a[0].hypot(a[1]).total_cmp(&b[0].hypot(b[1])));
        // The least of those that fit it best.
        let mut best = (0, [0.0; 3]);
        for by in ways {
            let on_pins = contacts.iter().filter(|(c, _)| pins.iter().any(|&p| far([c[0] + by[0], c[1] + by[1], 0.0], p) < 0.05 * near)).count();
            if on_pins > best.0 {
                best = (on_pins, by);
            }
            if on_pins == pins.len().min(contacts.len()) {
                break;
            }
        }
        best.1
    }

    /// How far a contact is aside of a pin, and out along the way the pin faces: nothing of that is known where only its wire's
    /// side is.
    fn apart(&self, pin: &Xf, contact: &Xf, how: Meets) -> (f64, f64) {
        let mm = |v: [NodeId; 3]| v.map(|n| self.at_load(n));
        let (a, b, z) = (mm(pin.t), mm(contact.t), mm(std::array::from_fn(|i| pin.r[i][2])));
        let d: V3 = std::array::from_fn(|i| b[i] - a[i]);
        let out: f64 = (0..3).map(|i| d[i] * z[i]).sum();
        let aside = (0..3).map(|i| (d[i] - out * z[i]).powi(2)).sum::<f64>().sqrt();
        (aside, if how == Meets::Behind { 0.0 } else { out.abs() })
    }

    /// Whether a contact stands on a pin, as the claim on them has it, or how far off it is.
    fn stands(&self, pin: &Xf, contact: &Xf, how: Meets, most: f64) -> Result<(), f64> {
        let (aside, out) = self.apart(pin, contact, how);
        if aside <= most && out <= MATED { Ok(()) } else { Err(aside.hypot(out)) }
    }

    /// Whether what leaves a contact goes the way its pin faces.
    fn squarely(&self, pin: &Xf, contact: &Xf) -> bool {
        (0..3).map(|i| self.at_load(pin.r[i][2]) * self.at_load(contact.r[i][2])).sum::<f64>() > 0.9
    }

    /// Compare nominal contacts in one port frame. A point keeps its azimuth against another point.
    /// Only a full circle forgets it. Names cannot decide polarity here.
    fn round_meeting(&mut self, a: &Row, b: &Row) -> Meeting {
        let zero = self.g.constant(0.);
        let from = self.inverse(&a.axis);
        let other = self.compose(&b.axis, &from);
        let back = self.g.constant(-1.);
        let tilt = self.apart_of(other.r.map(|r| r[2]), [zero, zero, back]);
        let offset = self.apart_of(other.t, [zero; 3]);
        let axis = self.g.max(offset, tilt);
        let mut error = axis;
        let [left, right] = [a, b].map(|row| {
            row.at
                .iter()
                .zip(&row.rings)
                .map(|(at, ring)| {
                    let p = self.compose(at, &from).t;
                    let radius = ring.unwrap_or_else(|| self.apart_of([p[0], p[1], zero], [zero; 3]));
                    (p, [radius, zero, p[2]])
                })
                .collect::<Vec<_>>()
        });
        let mut pairs = Vec::new();
        let mut nearest = [vec![f64::INFINITY; left.len()], vec![f64::INFINITY; right.len()]];
        let most = 1e-6; // numerical roundoff only, never half the pitch
        for (i, p) in left.iter().enumerate() {
            for (k, q) in right.iter().enumerate() {
                let gap = if a.rings[i].is_some() || b.rings[k].is_some() { self.apart_of(p.1, q.1) } else { self.apart_of(p.0, q.0) };
                let gap = self.g.max(gap, axis);
                let mm = self.at_load(gap);
                nearest[0][i] = nearest[0][i].min(mm);
                nearest[1][k] = nearest[1][k].min(mm);
                if mm <= most {
                    pairs.push((i, k));
                    error = self.g.max(error, gap);
                }
            }
        }
        let mut alone = Vec::new();
        for (side, distances) in nearest.into_iter().enumerate() {
            for (i, mm) in distances.into_iter().enumerate() {
                if mm > most {
                    alone.push(([side, i], mm));
                }
            }
        }
        let radii = [left, right].map(|row| row.into_iter().map(|(_, polar)| polar[0]).collect());
        Meeting { round: Some(Round { error, radii, tilt }), pairs, alone, named: Vec::new(), most }
    }

    /// Which of two rows of contacts meet: those of one name where both have the same names; else those that stand on each
    /// other, each the other's nearest. It is the same whichever row is first, and one to one.
    fn meeting(&mut self, a: &Row, b: &Row, how: Meets) -> Meeting {
        if a.rings.iter().chain(&b.rings).any(Option::is_some) {
            return self.round_meeting(a, b);
        }
        let apart = |row: &Row| {
            let mm = |f: &Xf| f.t.map(|n| self.at_load(n));
            let at: Vec<V3> = row.at.iter().map(mm).collect();
            at.iter().enumerate().flat_map(|(k, p)| at[..k].iter().map(move |q| ink_core::v3::norm(ink_core::v3::sub(*p, *q)))).fold(f64::INFINITY, f64::min)
        };
        let near = apart(a).min(apart(b));
        let most = if near.is_finite() { 0.5 * near - 1e-6 } else { MATED };
        if let ([_], [_]) = (&a.at[..], &b.at[..]) {
            return Meeting { round: None, pairs: vec![(0, 0)], alone: Vec::new(), named: Vec::new(), most };
        }
        if same_names(&a.names, &b.names) {
            let pairs = a.names.iter().enumerate().map(|(i, n)| (i, b.names.iter().position(|m| m == n).expect("the same names"))).collect();
            return Meeting { round: None, pairs, alone: Vec::new(), named: Vec::new(), most };
        }
        // (Seen the way the pins of `a` face: two halves that do not face each other are no fit whatever pairs.)
        let far: Vec<Vec<f64>> = a.at.iter().map(|p| b.at.iter().map(|q| self.apart(p, q, how)).map(|(aside, out)| aside.hypot(out)).collect()).collect();
        let least = |at: &mut dyn Iterator<Item = (usize, f64)>| at.min_by(|x, y| x.1.total_cmp(&y.1)).expect("a row has a contact");
        let of_a: Vec<(usize, f64)> = far.iter().map(|to| least(&mut to.iter().copied().enumerate())).collect();
        let of_b: Vec<(usize, f64)> = (0..b.at.len()).map(|k| least(&mut far.iter().map(|to| to[k]).enumerate())).collect();
        let meets = |i: usize, k: usize| of_a[i].0 == k && of_b[k].0 == i && self.stands(&a.at[i], &b.at[k], how, most).is_ok();
        let pairs: Vec<(usize, usize)> = of_a.iter().enumerate().filter(|(i, (k, _))| meets(*i, *k)).map(|(i, (k, _))| (i, *k)).collect();
        let alone = of_a.iter().enumerate().filter(|(i, _)| !pairs.iter().any(|p| p.0 == *i)).map(|(i, m)| ([0, i], m.1));
        let alone = alone.chain(of_b.iter().enumerate().filter(|(k, _)| !pairs.iter().any(|p| p.1 == *k)).map(|(k, m)| ([1, k], m.1))).collect();
        Meeting { round: None, pairs, alone, named: Vec::new(), most }
    }
    /// The contacts of the housing `t` is a port of, wanted on each of its pins this wire goes to.
    fn crimp_wanted(&self, c: &Sexp, t: &Terminal, from: crate::ports::Crimp, named: Named, ways: Option<u32>, loom: &mut Loom) {
        let path = self.wired_walk(&t.part).0.join(".");
        let only = only(t.port.as_ref());
        for pin in &t.pins {
            let name = format!("{path}.{}.{}-crimp", t.on, pin.name);
            loom.wanted.push(Wanted {
                c: c.clone(),
                end: pin.end.clone(),
                at: pin.at,
                own: loom.own.len() - 1,
                name,
                housing: t.own.clone(),
                from: from.clone(),
                only: only.clone(),
                named,
                ways,
            });
        }
    }

    /// Puts the contact in each way of a housing that a wire goes to: the one that the design places there itself, else the one
    /// that is named, else the one that all the wires in it pick by their size. Where that settles none, none is drawn. It is
    /// worked out here alone and written down: a second assembly that wires that way, or places a contact in it, is an error.
    fn crimps_picked(&mut self, loom: &mut Loom) -> R<()> {
        let mut ways: Vec<Vec<Wanted>> = Vec::new();
        for w in std::mem::take(&mut loom.wanted) {
            match ways.iter_mut().find(|all| all[0].end == w.end) {
                Some(all) => all.push(w),
                None => ways.push(vec![w]),
            }
        }
        let seated = if ways.is_empty() { Vec::new() } else { self.contacts_placed(&ways) };
        for all in ways {
            let way = all.iter().rev().max_by_key(|w| w.named).expect("a wire goes there");
            let (end, one) = (&way.end, &way.from.parts[0]);
            if let Some((asm, wiring)) = self.wired_inside(end) {
                let how = format!("write both wires in one (wiring ...): move this one into {asm}, or that one here");
                return Err(self.err_hint(
                    &way.c,
                    format!("'{end}' is wired here and in {asm} ({wiring}): the contact in a way is picked once, by all the wires in it"),
                    Some(how),
                ));
            }
            let wires: Vec<_> = loom.runs.iter().flat_map(|r| r.cores.iter().map(move |c| (r, c))).filter(|(_, c)| c.ends.iter().flatten().any(|e| e == end)).collect();
            // (A tube has no conductor to crimp.)
            if wires.is_empty() {
                continue;
            }
            let sizes = wires.iter().map(|(r, c)| c.at_contact(&r.make)).map(|(size, over)| Some((size?, over))).collect::<Option<Vec<_>>>();
            let said: Vec<&Wanted> = all.iter().filter(|w| w.named == Named::Wire).collect();
            let its = said.iter().find_map(|w| w.ways);
            if let Some(other) = said.iter().find(|w| !self.same_part(&w.from.parts[0], one) || w.ways.is_some() && w.ways != its) {
                let named = |w: &Wanted| format!("{}{}", w.from.parts[0], w.ways.map_or(String::new(), |n| format!(" (ways {n})")));
                let first = said.iter().find(|w| w.ways == its).unwrap_or(&way);
                return Err(self.err_hint(
                    &other.c,
                    format!("'{end}' has {} on it by one of its wires, and {} by this", named(first), named(other)),
                    Some("wires that share a crimp say the same of it: (end from|to PART (ways N)) on each".into()),
                ));
            }
            let takes = its.unwrap_or(way.from.ways);
            let from = crate::ports::Crimp { ways: takes, ..way.from.clone() };
            // Where its maker has no other, no other goes in, whoever puts it there.
            let goes = |me: &Self, part: &String| {
                if me.wire_port(part).is_some_and(|p| p.pins.iter().any(|pin| pin.ring.is_some())) {
                    return me.wire_err(&way.c, format!("'{part}' needs a point terminal for the wire, not a ring"));
                }
                if way.only.is_empty() || way.only.iter().any(|p| me.same_part(p, part)) {
                    return Ok(());
                }
                let said = format!("'{end}' has {part} in it, and takes only {}: its housing says that its maker has no other, (all)", way.only.join(", "));
                Err(me.err_hint(&way.c, said, Some("put one of those there, or leave it to the wire to pick".into())))
            };
            let mut here = seated.iter().filter(|s| s.way == *end);
            if let Some(Seated { path, part, loose, .. }) = here.next() {
                if let Some(other) = here.next() {
                    return self.wire_err(&way.c, format!("'{end}' has two contacts placed in it, '{path}' and '{}': leave out one", other.path));
                }
                goes(self, part)?;
                if way.named == Named::Wire && (*loose || !self.same_part(part, one)) {
                    let how = "leave out the (end ...), or the part that is placed there";
                    return Err(self.err_hint(&way.c, format!("'{end}' has '{path}' placed in it, {part}, and this puts {one} there"), Some(how.into())));
                }
                let solved = &mut loom.own[way.own].solved;
                if *loose {
                    solved.unpicked.push(Unpicked { on: end.clone(), from, refused: None, loose: Some(path.clone()) });
                } else {
                    solved.crimps.push(Crimp { name: path.clone(), on: end.clone(), ways: takes, picked: false, placed: true });
                }
                continue;
            }
            let mut within = crate::ports::Within::default();
            sizes.iter().flatten().for_each(|(size, over)| within.with(*size, *over));
            let kinds: Vec<Option<TakesWire>> = way.from.parts.iter().map(|p| crate::ports::nearest(self.wire_port(p)?.takes_wire.as_deref()?, &within).cloned()).collect();
            let picked = match way.named {
                Named::None if sizes.is_none() => Picked::Open,
                Named::None => crate::ports::pick(kinds.iter().map(Option::as_ref), &within),
                _ => Picked::One(0),
            };
            if let Picked::One(k) = picked {
                goes(self, &way.from.parts[k])?;
                self.crimped(way, &way.from.parts[k], takes, loom)?;
                continue;
            }
            // Where those are all there are, the nearest stands for them.
            let most = |t: &TakesWire| t.room(&within).0[1];
            let nearest = || kinds.iter().flatten().max_by(|a, b| most(a).total_cmp(&most(b))).cloned();
            let refused = (picked == Picked::Refused && way.from.all).then(nearest).flatten();
            loom.own[way.own].solved.unpicked.push(Unpicked { on: end.clone(), from, refused, loose: None });
        }
        Ok(())
    }

    /// The assembly inside this one that wires this way, and by which of its wirings.
    fn wired_inside(&self, end: &End) -> Option<(String, String)> {
        let (mut under, mut rest) = end.part.split_once('/')?;
        loop {
            let (_, def, _) = self.wired_walk(under);
            let on = End { part: rest.into(), at: end.at.clone() };
            let does = |w: &&Arc<Wiring>| w.crimps.iter().any(|c| c.on == on) || w.unpicked.iter().any(|u| u.on == on);
            if let Some(w) = self.assembly(&def)?.wirings.iter().find(does) {
                let at = w.site.as_ref().map_or(String::new(), |(file, line, _)| format!(", {file}:{line}"));
                return Some((format!("'{under}'"), format!("(wiring {} ...){at}", w.name)));
            }
            let (seg, _) = rest.split_once('/')?;
            under = &end.part[..under.len() + 1 + seg.len()];
            rest = &end.part[under.len() + 1..];
        }
    }

    /// No contact is placed in a way that an assembly inside this one wires: that one has drawn its own.
    pub(super) fn none_placed_inside(&mut self, c: &Sexp) -> R<()> {
        let named = c.head_args().filter(|(head, _)| *head == "instance").and_then(|(_, args)| args.first()?.sym());
        let placed = named.and_then(|name| self.building.as_ref()?.asm.instances.iter().find(|i| i.name == name));
        let Some(i) = placed.filter(|i| i.seat.as_ref().is_some_and(|(part, _)| self.wired_walk(part).0.len() > 1)).cloned() else { return Ok(()) };
        let Some(end) = self.placed_on_pin("", &i) else { return Ok(()) };
        match self.wired_inside(&end) {
            Some((asm, wiring)) => self.wire_err(c, format!("'{}' is placed in '{end}', whose contact {asm} works out ({wiring}): place it there, or leave it out", i.name)),
            None => Ok(()),
        }
    }

    /// Whether two names are of one part. (The same file imported twice has two: its scope and its own name are one.)
    fn same_part(&self, a: &str, b: &str) -> bool {
        let of = |part: &str| self.body(part).map(|b| b.scope().file).or(self.assembly(part).map(|a| a.scope.file));
        let own = |part: &str| part.rsplit('.').next().map(str::to_string);
        a == b || own(a) == own(b) && of(a).is_some() && of(a) == of(b)
    }

    /// Where a contact takes its wire.
    fn wire_port(&self, part: &str) -> Option<&Port> {
        let ports = &self.part_places(part)?.1.ports;
        ports.iter().find(|p| p.takes_wire.is_some()).or(ports.first())
    }

    /// The pin of a housing that `i`, in the assembly at `under`, is placed on by its frame, where it is a contact of one wire or one
    /// that the housing lists.
    fn placed_on_pin(&self, under: &str, i: &Instance) -> Option<End> {
        let (part, frame) = i.seat.as_ref()?;
        let (path, housing, _) = self.wired_walk(&format!("{under}{part}"));
        let there = if frame.contains('/') {
            frame.clone()
        } else {
            let [pin] = &self.part_places(&housing)?.1.port(frame)?.pins[..] else { return None };
            format!("{frame}/{}", pin.name)
        };
        let end = self.end_at(&path, &housing, &there);
        let list = self.port_of(&end)?.crimp.as_ref()?;
        let one = self.wire_port(&i.child).is_some_and(|w| w.pins.len() == 1);
        (one || list.parts.iter().any(|p| self.same_part(p, &i.child))).then_some(end)
    }

    /// The port that a pin is one of, as its own part says it.
    fn port_of(&self, end: &End) -> Option<&Port> {
        self.part_places(&self.wired_walk(&end.part).1)?.1.port(end.at.split('/').next()?)
    }

    /// The contacts that the assembly has in these ways already, however deep: on the pin, by its frame or by where it stands; and
    /// one that takes wires and stands in the way but not on the pin.
    fn contacts_placed(&mut self, ways: &[Vec<Wanted>]) -> Vec<Seated> {
        // (How far aside of a pin its way goes: half the way to the next.)
        let wide: Vec<f64> = ways
            .iter()
            .map(|all| {
                let Some(port) = self.port_of(&all[0].end) else { return MATED };
                let at = |p: &ports::PortPin| p.at.t.map(|n| self.at_load(n));
                let own = port.pins.iter().find(|p| all[0].end.at.ends_with(&format!("/{}", p.name))).map(at);
                let next = own.into_iter().flat_map(|own| port.pins.iter().map(move |p| ink_core::v3::norm(ink_core::v3::sub(own, at(p)))));
                let next = next.filter(|mm| *mm > MATED).fold(f64::INFINITY, f64::min);
                if next.is_finite() { 0.5 * next } else { MATED }
            })
            .collect();
        let mut out = Vec::new();
        self.each_placed(&mut |me, under, i| {
            let mut put = |way: &End, loose| out.push(Seated { path: format!("{under}{}", i.name), part: i.child.clone(), way: way.clone(), loose });
            if let Some(way) = me.placed_on_pin(under, i) {
                put(&way, false);
                return true;
            }
            let Some((port, takes)) = me.wire_port(&i.child).map(|p| (p.at, p.takes_wire.is_some() && p.pins.len() == 1)) else { return false };
            let at = me.compose(&port, &i.at);
            for (all, wide) in ways.iter().zip(&wide) {
                if !takes && !all.iter().flat_map(|w| &w.from.parts).any(|k| me.same_part(k, &i.child)) {
                    continue;
                }
                // (As both stand where the model loads, and only if they go as one: then it is so wherever a slider takes them.)
                let [pin, here] = [&all[0].at, &at].map(|x| me.as_loaded(x));
                let back = me.inverse(&pin);
                let off = me.compose(&here, &back);
                let [x, y, z] = off.t.map(|n| me.at_load(n));
                if me.squarely(&pin, &here) && x.hypot(y) < *wide && (-DEEP..MATED).contains(&z) && me.slides_as_one(&all[0].at, &at) && me.together(&all[0].at, &at) {
                    put(&all[0].end, [x, y, z].iter().any(|mm| mm.abs() >= 0.05));
                    return true;
                }
            }
            false
        });
        out
    }

    /// Each instance the assembly has, by the path it is under, however deep, but in one that this takes.
    fn each_placed(&mut self, takes: &mut dyn FnMut(&mut Self, &str, &Instance) -> bool) {
        let mut left: Vec<(String, Instance)> = self.building.as_ref().unwrap().asm.instances.iter().map(|i| (String::new(), i.clone())).collect();
        while let Some((under, i)) = left.pop() {
            if !takes(self, &under, &i)
                && let Some(a) = self.assembly(&i.child)
            {
                for inner in a.instances.clone() {
                    let at = self.compose(&inner.at, &i.at);
                    left.push((format!("{under}{}/", i.name), Instance { at, ..inner }));
                }
            }
        }
    }

    /// The crimp of a way: its own port on the pin.
    fn crimped(&mut self, way: &Wanted, part: &str, ways: u32, loom: &mut Loom) -> R<()> {
        let Wanted { c, end, at: pin, own: owner, name, housing, named, .. } = way;
        let at = match self.wire_port(part).map(|p| p.at) {
            Some(leaves) => {
                let back = self.inverse(&leaves);
                self.compose(&back, pin)
            }
            None => *pin,
        };
        let own = self.identity();
        let solids: Vec<NodeId> = self.solids_of(name, part, &own).map_err(|m| self.err(c, m))?.into_iter().map(|p| p.1).collect();
        let (solid, skin) = (self.reduce(BinOp::Min, &solids), self.g.constant(0.1));
        let there = self.g.sub(solid, skin);
        let by = &mut loom.own[*owner];
        loom.crimps.push((end.clone(), housing.clone(), format!("{}/{name}", by.name), there));
        by.solved.crimps.push(Crimp { name: name.clone(), on: end.clone(), ways, picked: *named == Named::None, placed: false });
        by.placed.push(Instance::of(name.clone(), part.to_owned(), at));
        Ok(())
    }

    /// Each body of `child` placed at `at`: its path, and its solid there.
    fn solids_of(&mut self, path: &str, child: &str, at: &Xf) -> Result<Vec<(String, NodeId)>, String> {
        Ok(self.bodies_of(path, child, at)?.iter().map(|i| (i.label.clone(), self.placed_field(i))).collect())
    }

    /// Every body of a part placed at `at`, but the wires in it that were refused: those are in nothing's way.
    fn bodies_of(&mut self, path: &str, child: &str, at: &Xf) -> Result<Vec<Item>, String> {
        let refused: HashSet<String> = self.bodies_not_laid().into_keys().collect();
        if refused.contains(child) {
            return Ok(Vec::new());
        }
        let Some(b) = self.body(child) else {
            let mut all = self.flatten(child, at, path, &[])?;
            all.retain(|i| i.instance.as_ref().is_none_or(|(of, _)| !refused.contains(of)));
            return Ok(all);
        };
        Ok(vec![Item { label: path.to_string(), shape: b.shape, attrs: b.attrs.clone(), instance: Some((child.to_string(), *at)), links: Vec::new() }])
    }

    fn mate(&mut self, c: &Sexp, [a, b]: [&Sexp; 2], loom: &mut Loom) -> R<()> {
        let (ta, tb) = (self.terminal(a)?, self.terminal(b)?);
        let side = |t: &Terminal| Row {
            axis: t.at,
            rings: t.pins.iter().map(|p| p.ring).collect(),
            names: t.pins.iter().map(|p| p.name.clone()).collect(),
            at: t.pins.iter().map(|p| p.at).collect(),
        };
        let (mut a_row, mut b_row) = (side(&ta), side(&tb));
        let round = a_row.rings.iter().chain(&b_row.rings).any(Option::is_some);
        if round {
            // A single pin passed on as a port stands at the pin. Its axis is still the original port's.
            for (row, t) in [(&mut a_row, &ta), (&mut b_row, &tb)] {
                if let Some(port) = &t.port {
                    row.axis = self.frame_of(&t.own, Some(&port.name)).map_err(|m| self.err(c, m))?.0;
                }
            }
        }
        let places = [a_row.at.clone(), b_row.at.clone()];
        // Which contact is on which is the same wherever a slider takes both halves together: a drawing keeps it live.
        if self.drawing.is_some() && !round && self.slides_as_one(&places[0][0], &places[1][0]) {
            for at in a_row.at.iter_mut().chain(&mut b_row.at) {
                *at = self.as_loaded(at);
            }
        }
        let mut met = self.meeting(&a_row, &b_row, Meets::Face);
        let end = |[row, k]: [usize; 2]| &[&ta, &tb][row].pins[k].end;
        met.alone.retain(|(at, _)| !loom.bare(end(*at)));
        met.named = met.alone.iter().map(|(at, _)| end(*at).to_string()).collect();
        for &(i, k) in &met.pairs {
            if met.round.is_some() || self.stands(&a_row.at[i], &b_row.at[k], Meets::Face, met.most).is_ok() {
                loom.now().solved.mates.push([ta.pins[i].end.clone(), tb.pins[k].end.clone()]);
            }
        }
        self.mates_meet(c, &a.to_string(), [&places[0], &places[1]], &met, Meets::Face, loom)
    }

    /// Claims that the two rows meet as `met` has them: every contact of either on one of the other, and the halves face to
    /// face. Of a plug that says only where its wires leave, square to the socket: that its row stands over the socket's own.
    fn mates_meet(&mut self, c: &Sexp, what: &str, at: [&[Xf]; 2], met: &Meeting, how: Meets, loom: &mut Loom) -> R<()> {
        let own = loom.now().name.clone();
        let mut name = format!("wiring:{}/{own}/mates/{what}", self.building.as_ref().unwrap().asm.name);
        // A socket with several seats may stand first in several mates.
        if let Some(("mate", [_, other])) = c.head_args()
            && self.asserts.iter().any(|a| a.name == name)
        {
            name.push_str(&format!("/with/{other}"));
        }
        if let Some(round) = &met.round {
            let mut text = format!("the ports at {what} face each other on one axis and each contact meets one other at the same radius and depth");
            let repeated = met.pairs.iter().enumerate().any(|(n, (i, k))| met.pairs[..n].iter().any(|(p, q)| p == i || q == k));
            let value = if repeated {
                text.push_str(": a contact meets more than one pin");
                self.g.constant(-1.)
            } else if !met.named.is_empty() {
                if self.at_load(round.tilt) > met.most {
                    text.push_str(": the port axes do not face opposite ways");
                } else {
                    for (([side, k], gap), pin) in met.alone.iter().zip(&met.named) {
                        let r = self.at_load(round.radii[*side][*k]);
                        text.push_str(&format!(". {pin} at radius {r:.6} mm misses by {gap:.6} mm"));
                    }
                    let radii: Vec<_> = met.alone.iter().map(|([side, k], _)| self.at_load(round.radii[*side][*k])).collect();
                    if let [a, b] = radii.as_slice()
                        && a.min(*b) <= met.most
                        && a.max(*b) > met.most
                    {
                        let r = a.max(*b);
                        let point = &met.named[usize::from(a > b)];
                        text.push_str(&format!(
                            ". {point} is an axial point. Use points on both sides for a single axial contact, or matching rings for a nominal {} mm contact (pin NAME (ring {r}))",
                            2. * r,
                        ));
                    } else {
                        text.push_str(". Check the plug's nominal contact diameters and insertion depth");
                    }
                }
                self.g.constant(-1.)
            } else {
                let most = self.g.constant(met.most);
                self.g.sub(most, round.error)
            };
            return self.drive_claim(c, name, text, value, Vec::new());
        }
        let (mut off, mut short, mut turned) = (self.g.constant(0.0), self.g.constant(0.0), self.g.constant(-1.0));
        for (p, q) in met.pairs.iter().map(|&(i, k)| (&at[0][i], &at[1][k])) {
            let mut to = q.t;
            let along = |me: &mut Self, k: usize| {
                let terms: Vec<NodeId> = (0..3).map(|i| me.g.mul(p.r[i][k], q.r[i][k])).collect();
                let sum = me.g.add(terms[0], terms[1]);
                me.g.add(sum, terms[2])
            };
            let facing = along(self, 2);
            // Along the way the socket faces, and across it.
            let mut out = self.g.constant(0.0);
            for i in 0..3 {
                let d = self.g.sub(q.t[i], p.t[i]);
                let d = self.g.mul(d, p.r[i][2]);
                out = self.g.add(out, d);
            }
            for i in 0..3 {
                let d = self.g.mul(out, p.r[i][2]);
                to[i] = self.g.sub(to[i], d);
            }
            if how == Meets::Face {
                let out = self.g.un(UnOp::Abs, out);
                short = self.g.max(short, out);
            }
            let far = self.apart_of(p.t, to);
            off = self.g.max(off, far);
            let facing = if how == Meets::Behind { self.g.neg(facing) } else { facing };
            turned = self.g.max(turned, facing);
        }
        // One whose wires leave another way than the socket faces shows nothing of where its pins are.
        if how == Meets::Behind && self.at_load(turned) > -0.9 {
            let zero = self.g.constant(0.0);
            let unknown = crate::estimate::marker(
                self,
                c,
                zero,
                format!("nothing says where the pins of what goes on {what} are at the face it meets it by: give that part a (port mate F (pins ...))"),
            )?;
            return self.drive_claim(c, name, format!("what goes on {what} stands on its pins, each on its own"), unknown, Vec::new());
        }
        // One with nothing on it is no fit, however near the rest are.
        if let Some(far) = met.alone.iter().map(|a| a.1).reduce(f64::max) {
            let (far, value) = (self.g.constant(far), self.g.constant(-1.0));
            let bare = met.named.join(" ");
            let text = format!(
                "each contact of what meets at {what} stands on one of the other half: {} of them on none, {bare}. Of a plug that is meant for a part of them, say so in the wiring: (unused {bare})",
                met.alone.len()
            );
            return self.drive_claim(c, name, text, value, vec![("pins-off-mm".into(), far)]);
        }
        let most = self.g.constant(met.most);
        // (Within 25 degrees of face to face.)
        let faces = self.g.constant(-0.9);
        let (room, turn) = (self.g.sub(most, off), self.g.sub(faces, turned));
        let home = self.g.constant(MATED);
        let home = self.g.sub(home, short);
        let value = self.g.min(room, turn);
        let value = self.g.min(value, home);
        let text =
            format!("what meets at {what} stands face to face, each pin on the pin it is joined to: as near as half the pitch aside of it, nor {MATED} mm out of it or too far in");
        self.drive_claim(c, name, text, value, vec![("pins-off-mm".into(), off), ("apart-mm".into(), short), ("facing".into(), turned)])
    }

    pub(crate) fn apart_of(&mut self, a: [NodeId; 3], b: [NodeId; 3]) -> NodeId {
        let sq: Vec<NodeId> = a
            .iter()
            .zip(b)
            .map(|(&x, y)| {
                let d = self.g.sub(x, y);
                self.g.un(UnOp::Square, d)
            })
            .collect();
        let sum = self.g.add(sq[0], sq[1]);
        let sum = self.g.add(sum, sq[2]);
        self.g.un(UnOp::Sqrt, sum)
    }

    /// The numbers a make says of its wire (std.ink, `wire-make`), and its colour.
    fn make_read(&mut self, wire: &str, e: &Sexp, v: &Value) -> R<Read> {
        let how = "a make is what (fep-wire 24 \"red\"), (pvc-wire 18), (stranded-wire ...) or (wire-make RADIUS BEND GRAMS-PER-METRE EI-LEAST EI-MOST STOCK) gives";
        let bad = |me: &Self, what: String| Err(me.err_hint(e, what, Some(how.into())));
        let Value::Vec(v) = v else { return bad(self, format!("a wire's make is not a {}", v.kind())) };
        let (mut numbers, mut stock, mut look, mut alone) = (Vec::new(), String::new(), Vec::new(), Vec::new());
        let mut make = Make {
            radius: 0.,
            bend: 0.,
            moving_bend: None,
            weight: 0.,
            ei: [0.; 2],
            stock: String::new(),
            part: None,
            size: None,
            volts: None,
            between_volts: None,
            insulation_c: None,
            amps: None,
            ohms: None,
            cores: vec![String::new()],
            flat: None,
        };
        for part in v.iter() {
            match part {
                Value::Field(f, _) => numbers.push(self.const_of(e, *f)?),
                Value::Str(s) if stock.is_empty() => stock = s.clone(),
                Value::Vec(more) => {
                    let [Value::Str(word), values @ ..] = more.as_slice() else { return bad(self, "a make says more as (vec WORD VALUE ...)".into()) };
                    let mut given = Vec::new();
                    for v in values {
                        if let Value::Field(f, _) = v {
                            given.push(self.const_of(e, *f)?);
                        }
                    }
                    if given.iter().any(|x| !x.is_finite()) {
                        return bad(self, format!("a make's '{word}' takes finite numbers"));
                    }
                    match (word.as_str(), &given[..]) {
                        ("coloured", _) if let [color] = values => {
                            look.extend(self.wire_color(e, color)?);
                            if look.len() > 2 {
                                return bad(self, "a wire has a colour, and one more for its stripe".into());
                            }
                        }
                        ("part", _) if let [Value::Str(maker), Value::Str(number)] = values => make.part = Some([maker.clone(), number.clone()]),
                        ("volts", [x]) => make.volts = Some(*x),
                        ("volts", [x, y]) => (make.volts, make.between_volts) = (Some(*x), Some(*y)),
                        ("insulation", [x]) => make.insulation_c = Some(*x),
                        ("amps", [x, at]) => make.amps = Some((*x, *at)),
                        ("ohms", [x]) => make.ohms = Some(*x),
                        ("moving-bend", [x]) => make.moving_bend = Some(*x),
                        ("core", _) if let [Value::Vec(_)] | [Value::Str(_), Value::Vec(_)] = values => {
                            let of = if let [Value::Str(core), _] = values { core.clone() } else { String::new() };
                            let own = self.make_read(wire, e, values.last().expect("it has a make"))?;
                            alone.push((of, (own.make, own.look)));
                        }
                        ("mm2", [x]) => make.size = Some(Size::Mm2(*x)),
                        ("flat", [wide, thick]) if *thick > 0. && wide > thick => make.flat = Some([*wide, *thick]),
                        // So many, by their numbers.
                        ("cores", [n]) if values.len() == 1 && (1.0..=1e4).contains(n) && n.fract() == 0. => make.cores = (1..=*n as usize).map(|k| k.to_string()).collect(),
                        ("cores", _) if values.iter().all(|v| matches!(v, Value::Str(_))) => {
                            make.cores = values.iter().filter_map(|v| if let Value::Str(s) = v { Some(s.clone()) } else { None }).collect();
                            if let Some((_, twice)) = make.cores.iter().enumerate().find(|(k, n)| make.cores[..*k].contains(n)) {
                                return bad(self, format!("a make has two cores named '{twice}'"));
                            }
                        }
                        _ => return bad(self, format!("a make has no word '{word}', or it takes something else")),
                    }
                }
                other => return bad(self, format!("a make holds no {}", other.kind())),
            }
        }
        let (&[radius, bend, weight, least, most] | &[radius, bend, weight, least, most, _]) = &numbers[..] else { return bad(self, "a make begins with five numbers".into()) };
        if let Some(awg) = numbers.get(5) {
            make.size = Some(Size::Awg(*awg));
            stock = format!("{awg} AWG {stock}");
        }
        // (How stiff one that is flat is does not say how it lies.)
        let bends = make.flat.map_or(bend > radius && least > 0., |[_, thick]| bend > 0.5 * thick && least >= 0.);
        if !(numbers.iter().all(|x| x.is_finite()) && radius > 0. && bends && weight >= 0. && most >= least) {
            return bad(self, "a wire has a radius, a bend over it, a weight and a stiffness, each a finite positive number".into());
        }
        if radius * radius == 0. {
            return bad(self, format!("wire '{wire}' has a radius too small to represent its cross section"));
        }
        (make.radius, make.bend, make.weight, make.ei, make.stock) = (radius, bend, weight, [least, most], stock);
        if let Some((core, _)) = alone.iter().find(|(n, _)| !n.is_empty() && !make.cores.contains(n)) {
            return bad(self, format!("a make says what its core '{core}' is, and has none of that name"));
        }
        Ok(Read { make, look, cores: alone })
    }

    /// A wire's colour, by name or as it is. An earth's is two: green, with a yellow stripe.
    pub(super) fn wire_color(&self, e: &Sexp, v: &Value) -> R<Look> {
        let Value::Str(s) = v else { return Ok(vec![v.clone()]) };
        let named = |s: &str| COLORS.iter().find(|(n, _)| *n == s).map(|(_, hex)| Value::Str(hex.to_string()));
        match named(s) {
            Some(hex) => Ok(vec![hex]),
            None if s == EARTH => Ok(["green", "yellow"].iter().filter_map(|n| named(n)).collect()),
            None if s.starts_with('#') => Ok(vec![v.clone()]),
            None => Err(self.err(e, format!("no colour '{s}': \"#RRGGBB\", or {}", choices(s, "one of", COLORS.iter().map(|c| c.0).chain([EARTH]))))),
        }
    }

    fn wire(&mut self, c: &Sexp, args: &[Sexp], loom: &mut Loom) -> R<()> {
        let Some((name, args)) = args.split_first() else { return self.wire_err(c, "a wire has a name") };
        let name = self.pin_name(name)?;
        let cores = args.iter().position(|a| is(a, "cores"));
        if let Some(twice) = args.iter().filter(|a| is(a, "cores")).nth(1) {
            return self.wire_err(twice, format!("wire '{name}' says its cores twice: one (cores ...) has them all"));
        }
        let (ends, make, steps) = match (cores, args) {
            (Some(_), [make, steps @ ..]) => (None, make, steps),
            (None, [from, to, make, steps @ ..]) => (Some([from, to]), make, steps),
            _ => return self.wire_err(c, format!("wire '{name}' needs FROM, TO and what it is made of")),
        };
        let (mut puts, mut rest) = ([None, None], Vec::new());
        for s in steps {
            match s.head_args() {
                Some(("end", args)) => self.wire_end(s, args, &mut puts)?,
                _ => rest.push(s.clone()),
            }
        }
        let steps = &rest[..];
        let mut found = Vec::new();
        for e in ends.into_iter().flatten() {
            found.push(self.terminal(e)?);
        }
        // The wires a part comes with are what they are, and no longer.
        if is(make, "supplied") {
            let [from, to] = <[Terminal; 2]>::try_from(found).map_err(|_| self.err_hint(make, "(supplied) is FROM's own leads: the wire says FROM and TO", Some(WIRE.into())))?;
            self.wire_point(c, &from)?;
            let Some(leads) = from.port.as_ref().and_then(|p| p.leads.clone()) else {
                return self.wire_err(make, format!("'{}' comes with no wires: its port says no (leads MAKE MM)", from.part));
            };
            let [from_e, to_e] = ends.expect("two ends were found");
            if to.port.as_ref().is_some_and(|p| p.leads.is_some()) {
                return self.wire_err(to_e, format!("'{to_e}' comes with its own wires too: where the two are joined is a part of its own, a splice, which each goes to"));
            }
            if let Some(p) = &puts[0] {
                return self.wire_err(&p.c, format!("'{from_e}' has its own wires in it: nothing goes on them there"));
            }
            let to = self.plugged(to_e, to, 1, puts[1].as_ref(), loom)?;
            let pairs = self.paired(c, [from_e, to_e], [&from, &to])?;
            let Read { make: m, look, .. } = self.make_read(&name, make, &leads.make)?;
            if m.flat.is_some() {
                return self.wire_err(make, format!("'{}' comes with a flat cable of its own, and how that lies is not worked out yet: only one between two ports is", from.part));
            }
            let came = leads.length.map(|mm| self.const_of(make, mm)).transpose()?;
            let one = pairs.len() == 1;
            for (a, b) in pairs {
                let zero = self.g.constant(0.0);
                let lead = |t: &Terminal| t.port.as_ref().and_then(|p| p.lead).unwrap_or(zero);
                let pin = from.port.as_ref().and_then(|p| pin_of(p, &a.end));
                let look = match pin.and_then(|k| leads.colors.get(k)) {
                    Some(color) => self.wire_color(make, &Value::Str(color.clone()))?,
                    None => look.clone(),
                };
                let run = Run {
                    own: loom.own.len() - 1,
                    name: if one { name.clone() } else { format!("{name}-{}", a.name) },
                    c: c.clone(),
                    make: m.clone(),
                    look,
                    cores: vec![Core { name: String::new(), ends: [Some(a.end.clone()), Some(b.end.clone())], length: 0.0, make: None, color: None }],
                    ends: [(a.at, lead(&from)), (b.at, lead(&to))],
                    spots: Default::default(),
                    said: [a.end.to_string(), b.end.to_string()],
                    rides: [self.ridden(&from, &a.end), self.ridden(&to, &b.end)],
                    pins: [&a, &b].map(|p| vec![Pinned::of(&m, p.end.clone(), p.at)]),
                    stood: Vec::new(),
                    on: [a.end, b.end],
                    steps: Vec::new(),
                    length: None,
                    guarded: false,
                    supplied: Some(from.part.clone()),
                    loose: Vec::new(),
                    came,
                    into: Default::default(),
                    jackets: Default::default(),
                    fold: None,
                };
                self.wire_way(run, steps, loom)?;
            }
            return Ok(());
        }
        let value = self.eval(make, &mut self.arg_env())?;
        let made = self.make_read(&name, make, &value)?;
        let mut sides = match ends {
            Some(es) => {
                let mut ts = Vec::new();
                for (side, ((e, t), puts)) in es.iter().zip(found).zip(&puts).enumerate() {
                    self.comes_bare(e, &t)?;
                    ts.push(self.plugged(e, t, side, puts.as_ref(), loom)?);
                }
                let [a, b] = [&ts[0], &ts[1]];
                let names = &made.make.cores;
                if names.is_empty() {
                    // (No core: a tube.)
                    [a, b].map(|t| vec![(String::new(), t.clone(), At { at: t.at, ..t.pins[0].clone() })])
                } else {
                    let pairs = self.paired(c, es, [a, b])?;
                    if pairs.len() != names.len() {
                        return self.wire_err(
                            c,
                            format!(
                                "wire '{name}' has {} cores, and {} and {} have {} pins to join: say which core goes where, (cores (CORE FROM TO) ...)",
                                names.len(),
                                es[0],
                                es[1],
                                pairs.len()
                            ),
                        );
                    }
                    let side = |t: &Terminal, k: usize| names.iter().zip(&pairs).map(|(n, p)| (n.clone(), t.clone(), [&p.0, &p.1][k].clone())).collect::<Side>();
                    [side(a, 0), side(b, 1)]
                }
            }
            None => self.wire_cores(c, &name, &made.make, &args[cores.unwrap()], &puts, loom)?,
        };
        // In the make's order, whatever order they are written in.
        for side in &mut sides {
            side.sort_by_key(|(core, ..)| made.make.cores.iter().position(|n| n == core));
        }
        let goes = |side: &Side, core: &String| side.iter().find(|s| s.0 == *core).map(|s| s.2.end.clone());
        let core = |n: &String| Core { name: n.clone(), ends: [goes(&sides[0], n), goes(&sides[1], n)], length: 0.0, make: made.core(n).map(|c| c.0.clone()), color: None };
        let cores = made.make.cores.iter().map(core).collect();
        let mut steps: Vec<Sexp> = steps.iter().filter(|s| !is(s, "cores")).cloned().collect();
        let ([from, to], spares) = self.strips(&mut steps, loom)?;
        let fold = self.folds_at(&mut steps)?;
        if fold.is_some() && made.make.flat.is_none() {
            return self.wire_err(c, format!("wire '{name}' is round: only a flat cable is folded"));
        }
        if made.make.flat.is_some() && (from.is_some() || to.is_some() || sides.iter().any(|s| s.iter().any(|x| (&x.1.part, &x.1.on) != (&s[0].1.part, &s[0].1.on)))) {
            return self.wire_err(c, format!("wire '{name}' is flat: it goes whole from one port to one port"));
        }
        let [mut a, mut b]: [Ended; 2] = [self.ended(c, &name, &made, 0, &sides[0], from)?, self.ended(c, &name, &made, 1, &sides[1], to)?];
        for (end, spare) in [&mut a, &mut b].into_iter().zip(spares) {
            end.loose.iter_mut().for_each(|l| l.spare = spare);
        }
        if let Some([width, _]) = made.make.flat {
            a.at.0 = self.flat_end(c, &name, &sides[0], &a.at.0, width)?;
            b.at.0 = self.flat_end(c, &name, &sides[1], &b.at.0, width)?;
        }
        let run = Run {
            own: loom.own.len() - 1,
            name,
            c: c.clone(),
            make: made.make,
            look: made.look,
            cores,
            ends: [a.at, b.at],
            spots: Default::default(),
            said: [a.said, b.said],
            on: [a.on, b.on],
            rides: [a.rides, b.rides],
            steps: Vec::new(),
            length: None,
            guarded: false,
            supplied: None,
            came: None,
            into: Default::default(),
            pins: [a.pins, b.pins],
            stood: Vec::new(),
            loose: a.loose.into_iter().chain(b.loose).collect(),
            jackets: [a.jacket, b.jacket],
            fold,
        };
        self.wire_way(run, &steps, loom)?;
        if let Some(r) = loom.runs.last().filter(|r| r.make.flat.is_some() && !r.steps.is_empty()) {
            return self.wire_err(
                c,
                format!(
                    "wire '{}' is flat: it goes from port to port by itself, and what holds or leads it on its way is not laid yet. It takes (length MM) and (folded MM). For several cores in one moving clip, Ink supports a round cable with (cores ...). That does not check a flat lead",
                    r.name
                ),
            );
        }
        Ok(())
    }

    /// A wire of its own goes to `t` only where the part there brings none.
    fn comes_bare(&self, e: &Sexp, t: &Terminal) -> R<()> {
        if t.port.as_ref().is_some_and(|p| p.leads.is_some()) {
            let instead = "wire those, FROM that port with (supplied) for a make, and this one on from where they end, a pin or a splice you place";
            return self.wire_err(e, format!("'{e}' comes with its own wires: {instead}"));
        }
        Ok(())
    }

    /// `(end from|to PART [(ways N)])`: what this wire has on that end, in place of what the port says.
    fn wire_end(&mut self, c: &Sexp, args: &[Sexp], puts: &mut [Option<Puts>; 2]) -> R<()> {
        let bad = |me: &Self| {
            Err(me.err_hint(
                c,
                format!("'{c}' is no end of a wire"),
                Some("(end from|to PART [(ways N)]): what goes on that end, and how many wires it takes, crimped as one (1)".into()),
            ))
        };
        let [side, part, more @ ..] = args else { return bad(self) };
        let ways = match more {
            [] => None,
            [w] if matches!(w.head_args(), Some(("ways", [_]))) => Some(self.count_from_one(&w.list().unwrap()[1], "ways")?),
            _ => return bad(self),
        };
        let k = match side.sym() {
            Some("from") => 0,
            Some("to") => 1,
            _ => return bad(self),
        };
        let part = self.part_named(part)?;
        match puts[k].replace(Puts { c: c.clone(), part, crimp: None, ways, named: Named::Wire, side: k }) {
            Some(_) => self.wire_err(c, "a wire has one thing on each end"),
            None => Ok(()),
        }
    }

    /// `(cores (CORE FROM TO) ...)`: which cores go somewhere at each end, and where.
    fn wire_cores(&mut self, c: &Sexp, name: &str, make: &Make, written: &Sexp, puts: &[Option<Puts>; 2], loom: &mut Loom) -> R<[Side; 2]> {
        let mut seen: Vec<String> = Vec::new();
        let mut sides: [Side; 2] = Default::default();
        for w in self.expand_for(&written.list().unwrap()[1..])? {
            let Some([core, ends @ ..]) = w.list().filter(|l| l.len() == 3) else { return self.wire_err(&w, format!("'{w}' is not (CORE FROM TO)")) };
            let core = self.pin_name(core)?;
            if !make.cores.contains(&core) || seen.contains(&core) {
                return self.wire_err(&w, format!("wire '{name}' has no core '{core}' left. {}", choices(&core, "Its cores", make.cores.iter().map(String::as_str))));
            }
            for (which, ((e, side), puts)) in ends.iter().zip(&mut sides).zip(puts).enumerate() {
                if e.sym() == Some("open") {
                    continue;
                }
                let t = self.terminal(e)?;
                self.comes_bare(e, &t)?;
                let t = self.plugged(e, t, which, puts.as_ref(), loom)?;
                let [pin] = &t.pins[..] else { return self.wire_err(e, format!("a core ends on one pin, and '{e}' is a port of {}", t.pins.len())) };
                side.push((core.clone(), t.clone(), pin.clone()));
            }
            seen.push(core);
        }
        if let Some(left) = make.cores.iter().find(|n| !seen.contains(n)) {
            return self.wire_err(written, format!("wire '{name}' says nothing of its core '{left}': its two ends, or ({left} open open)"));
        }
        if sides.iter().any(Vec::is_empty) {
            return self.wire_err(c, format!("wire '{name}' has an end where no core goes anywhere"));
        }
        Ok(sides)
    }

    /// The pins two ends join, in FROM's order: one to one, or by name where both rows have the same.
    fn paired(&self, c: &Sexp, said: [&Sexp; 2], [a, b]: [&Terminal; 2]) -> R<Vec<(At, At)>> {
        if let ([a], [b]) = (&a.pins[..], &b.pins[..]) {
            return Ok(vec![(a.clone(), b.clone())]);
        }
        let row = |t: &Terminal| t.pins.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        if !same_names(&row(a), &row(b)) {
            let rows = format!("{} has the pins {}, and {} {}", said[0], row(a).join(" "), said[1], row(b).join(" "));
            return self.wire_err(
                c,
                format!(
                    "{rows}: pins pair by name only where both have the same. Say which goes where: (cores (CORE {}/{} {}/{}) ...)",
                    said[0], a.pins[0].name, said[1], b.pins[0].name
                ),
            );
        }
        Ok(a.pins.iter().map(|p| (p.clone(), b.pins.iter().find(|q| q.name == p.name).expect("the same names").clone())).collect())
    }

    /// Reads a wire's steps, and keeps it.
    fn wire_way(&mut self, mut run: Run, steps: &[Sexp], loom: &mut Loom) -> R<()> {
        let steps = self.expand_for(steps)?;
        self.steps(&mut run, &steps, loom, &mut Vec::new())?;
        if let Some(part) = &run.supplied {
            // Said no shorter, it is as long as it came.
            if run.length.is_none() && !run.steps.iter().any(|s| matches!(s, Way::Spare(_))) {
                if run.came.is_none() {
                    return self.wire_err(&run.c, format!("nobody says how long the wires of '{part}' are: say it here, (length MM) or (spare MM)"));
                }
                run.length = run.came;
            }
            if let (Some(mm), Some(came)) = (run.length, run.came)
                && mm > came
            {
                return self.wire_err(
                    &run.c,
                    format!("wire '{}' is cut to {mm} mm, and comes {came} mm long. Move the parts closer or add an extension at a splice or plug within reach", run.name),
                );
            }
        }
        run.spots = run.ends.map(|(f, _)| f.t.map(|n| self.load_eval(n)));
        self.strips_held(&mut run, loom)?;
        loom.runs.push(run);
        Ok(())
    }

    fn millimetres(&mut self, e: &Sexp, what: &str, none: bool) -> R<f64> {
        let f = self.field_of(e, Quantity::Length, what, &mut self.arg_env())?;
        match self.const_of(e, f)? {
            mm if mm > 0.0 && mm.is_finite() || none && mm == 0.0 => Ok(mm),
            mm => Err(self.err(e, format!("{what} is {}, not {mm}", if none { "0 or more" } else { "over 0" }))),
        }
    }

    fn steps(&mut self, run: &mut Run, steps: &[Sexp], loom: &mut Loom, within: &mut Vec<String>) -> R<()> {
        for s in steps {
            match s.head_args() {
                Some(("guarded", [])) if within.is_empty() => run.guarded = true,
                Some(("guarded", _)) => return self.wire_err(s, "say (guarded) on the wire itself if nothing conductive can reach it along its whole length"),
                Some(("spare", [mm])) => {
                    let mm = self.millimetres(mm, "a spare", true)?;
                    run.steps.push(Way::Spare(mm));
                }
                Some(("stretch", [mm])) => {
                    run.steps.push(Way::Stretch(self.millimetres(mm, "a stretch", false)?));
                }
                Some(("length", [mm])) => {
                    let mm = self.millimetres(mm, "a wire's length", false)?;
                    if run.length.replace(mm).is_some() {
                        return self.wire_err(s, format!("wire '{}' has its length already", run.name));
                    }
                }
                Some(("held", [f])) => {
                    let h = self.held(f, loom)?;
                    run.steps.push(Way::Held(h));
                }
                Some(("strip", _)) => return Err(self.err(s, "how far a jacket is off is said in the wire itself, not in a way")),
                None if let Some((_, way)) = s.sym().and_then(|n| loom.ways.iter().find(|(m, _)| m == n)).cloned() => {
                    let name = s.sym().unwrap().to_string();
                    if within.contains(&name) {
                        return Err(self.err(s, format!("way '{name}' goes through itself")));
                    }
                    within.push(name);
                    self.steps(run, &way, loom, within)?;
                    within.pop();
                }
                None if let Some(k) = s.sym().and_then(|p| self.wired_chain(p, loom)) => run.steps.push(Way::Chain(k)),
                None if let Some(h) = self.hold_there(s, loom)? => run.steps.push(Way::Held(h)),
                None if s.sym().is_some_and(|p| !self.wired_walk(p).0.is_empty()) => run.steps.push(Way::Through(s.clone(), self.terminal(s)?.at.t)),
                Some(("wire" | "tied" | "apart" | "cores", _)) => return self.wire_err(s, format!("'{s}' is no step of a wire")),
                _ => {
                    let f = self.frame_value(s, &mut self.arg_env(), "a wire's STEP").map_err(|no| match s.sym() {
                        Some(name) if self.scoped(name).is_none() && no.message.starts_with("unknown name") => {
                            let b = self.building.as_ref().unwrap();
                            let known =
                                loom.ways.iter().map(|w| w.0.as_str()).chain(loom.here.iter().map(|h| h.0.name.as_str())).chain(b.asm.instances.iter().map(|i| i.name.as_str()));
                            self.err_hint(
                                s,
                                format!("wire '{}' goes through '{name}', and there is none here. {}", run.name, choices(name, "Its ways, holds and parts", known)),
                                Some(WIRE.into()),
                            )
                        }
                        _ => no,
                    })?;
                    run.steps.push(Way::Through(s.clone(), f.t));
                }
            }
        }
        Ok(())
    }

    /// The hold this names: the assembly's own of that name, or a placed part's, its only one or the one of that name.
    fn hold_there(&mut self, e: &Sexp, loom: &mut Loom) -> R<Option<usize>> {
        if let Some(h) = self.own_hold(e, loom)? {
            return Ok(Some(h));
        }
        let Some((part, child, rest)) = e.sym().map(|p| self.wired_walk(p)).filter(|w| !w.0.is_empty()) else { return Ok(None) };
        let named = |name: &String| self.part_places(&child).is_some_and(|(_, p)| p.holds.iter().any(|h| h.name == *name));
        match &rest[..] {
            [] => self.holder(e, &part.join("/"), &child, None, loom).map(Some),
            [name] if named(name) => self.holder(e, &part.join("/"), &child, Some(name), loom).map(Some),
            _ => Ok(None),
        }
    }

    /// `(held PATH/FRAME)`: a clip or a notch that is part of a bigger part, and says no more of itself than where it is.
    fn held(&mut self, e: &Sexp, loom: &mut Loom) -> R<usize> {
        if let Some(h) = self.own_hold(e, loom)? {
            return Ok(h);
        }
        let named = e.sym().map(|p| self.wired_walk(p)).filter(|(path, _, rest)| !path.is_empty() && rest.len() == 1);
        if let Some((path, child, rest)) = &named
            && self.part_places(child).is_some_and(|(_, p)| p.holds.iter().any(|h| h.name == rest[0]))
        {
            return self.holder(e, &path.join("/"), child, Some(&rest[0]), loom);
        }
        let f = if named.is_some() { self.terminal(e)?.at } else { self.frame_value(e, &mut self.arg_env(), "a hold's FRAME")? };
        let (stood, same) = (self.stood_at(&f), self.same_hold(loom, &f));
        let hold =
            Holder { name: format!("the hold at {e}"), c: e.clone(), at: f, stood, grip: None, face: None, wide: None, seats: Vec::new(), tie: None, tie_guard: None, part: None };
        Ok(loom.keep(same, format!("(held {e})"), named.map(|(path, ..)| path.join("/")), hold))
    }

    /// The hold that is this place: one that stands where it does, turned as it is, all through the motion, is one place with
    /// it, whatever path or frame each was named by.
    fn same_hold(&mut self, loom: &Loom, at: &Xf) -> Option<usize> {
        let stood = self.stood_at(at);
        (0..loom.holds.len()).find(|&k| loom.holds[k].stood.iter().zip(&stood).all(|(a, b)| one_spot(a, b)) && self.together(&loom.holds[k].at, at))
    }

    /// A hold of the assembly's own, by its name: as the part inside has it, or a place on what is built here.
    fn own_hold(&mut self, e: &Sexp, loom: &mut Loom) -> R<Option<usize>> {
        let Some((hold, from)) = e.sym().and_then(|name| loom.here.iter().find(|(h, _)| h.name == name)).cloned() else { return Ok(None) };
        if let Some((path, child, there)) = from.filter(|(_, child, there)| self.part_places(child).is_some_and(|(_, p)| p.holds.iter().any(|h| h.name == *there))) {
            return self.holder(e, &path, &child, Some(&there), loom).map(Some);
        }
        let name = hold.name.clone();
        self.hold_kept(e, hold.at, hold, name, None, loom).map(Some)
    }

    /// A placed part that holds wires: by its one `(hold ...)`, or the one of this name.
    fn holder(&mut self, e: &Sexp, path: &str, child: &str, name: Option<&str>, loom: &mut Loom) -> R<usize> {
        let holds = self.part_places(child).map(|(_, p)| p.holds.clone()).unwrap_or_default();
        let hold = match (&holds[..], name) {
            ([only], None) => only.clone(),
            (all, Some(name)) if let Some(h) = all.iter().find(|h| h.name == name) => h.clone(),
            ([], _) => {
                let how = format!("{HOLD}. A place on it that a wire only goes through is {path}/FRAME, and one that clamps it (held {path}/FRAME)");
                return Err(self.err_hint(e, format!("'{path}' does not say how it holds a wire"), Some(how)));
            }
            (all, _) => {
                let names = all.iter().map(|h| format!("{path}/{}", h.name)).collect::<Vec<_>>().join(", ");
                return Err(self.err(e, format!("'{path}' holds wires in {} places: name one, {names}", all.len())));
            }
        };
        let key = if holds.len() == 1 { path.to_string() } else { format!("{path}/{}", hold.name) };
        let (f, _) = self.frame_of(path, Some(&hold.name)).map_err(|m| self.err(e, m))?;
        self.hold_kept(e, f, hold, key, Some((path, child)), loom)
    }

    /// The number of a hold that stands at `f`, of this part where it is one's.
    fn hold_kept(&mut self, e: &Sexp, f: Xf, hold: ports::Hold, key: String, of: Option<(&str, &str)>, loom: &mut Loom) -> R<usize> {
        let (stood, same) = (self.stood_at(&f), self.same_hold(loom, &f));
        if let Some(k) = same.filter(|&k| loom.holds[k].grip.is_some()) {
            return Ok(k);
        }
        let mut mm = |n: Option<NodeId>| n.map(|n| self.const_of(e, n)).transpose();
        let (grip, face, wide) = (mm(Some(hold.grip))?, mm(hold.face)?, mm(hold.wide)?);
        // A tie goes round what is under the face, as wide as that is, or by the slot it has behind.
        let mut tie = None;
        if let Some(t) = hold.tie {
            let mut round = Vec::new();
            if let Some(under) = mm(t.under)? {
                let (face, side) = (face.unwrap_or(0.), 0.5 * wide.unwrap_or(0.));
                round = vec![[-side, face - under], [side, face - under], [-side, face], [side, face]];
            }
            for [x, y] in t.round {
                round.push([self.const_of(e, x)?, self.const_of(e, y)?]);
            }
            tie = Some(round);
        }
        let part = match of {
            None => None,
            Some((path, child)) => {
                let asm = self.building.as_ref().unwrap().asm.name.clone();
                let (placed, _) = self.frame_of(path, None).map_err(|m| self.err(e, m))?;
                Some(Part { path: format!("{asm}/{path}"), child: child.to_string(), at: placed, rides: None })
            }
        };
        Ok(loom.keep(
            same,
            key.clone(),
            of.map(|(path, _)| path.to_string()),
            Holder { name: format!("'{key}'"), c: e.clone(), at: f, stood, grip, face, wide, seats: Vec::new(), tie, tie_guard: None, part },
        ))
    }

    /// Where a wire hangs is an estimate. One that was refused is a guess: whatever reads it is refused in its turn, by why
    /// it does not lie.
    fn judged(&mut self, c: &Sexp, name: &str, l: &mut Laid) -> R<()> {
        l.refused.iter_mut().map(Unlaid::why_mut).for_each(|no| *no = said_anew(no.clone()));
        l.node = match l.refused.first() {
            None => self.estimated(RESTS, l.node),
            Some(no) => {
                let zero = self.g.constant(0.0);
                let guess = crate::estimate::marker(self, c, zero, format!("wire '{name}' is not laid: {}", no.why().message))?;
                self.g.add(l.node, guess)
            }
        };
        Ok(())
    }

    /// Settles every wire of the assembly, and makes of them each wiring's bodies, claims and data.
    fn wires_made(&mut self, mut loom: Loom) -> R<()> {
        self.crimps_picked(&mut loom)?;
        if self.unwired() {
            return self.wires_left_out(loom);
        }
        self.guard_ties(&mut loom)?;
        let asm = self.building.as_ref().unwrap().asm.name.clone();
        if let Some(r) = loom.runs.first() {
            self.down_here(&r.c)?;
        }
        // Where each jacket ends, so that their order and which side of a contact each core lies on are by that; and again
        // once those lie there.
        for r in &mut loom.runs {
            self.jackets_end(r)?;
        }
        self.in_order(&mut loom);
        let find = |me: &Self, own: usize, e: &Sexp| -> R<usize> {
            let n = me.pin_name(e)?;
            let named = loom.runs.iter().position(|r| r.own == own && r.name == n);
            let names = || loom.runs.iter().filter(|r| r.own == own).map(|r| r.name.as_str()).collect::<Vec<_>>();
            named.ok_or_else(|| me.err(e, format!("no wire '{n}' here. {}", choices(&n, "Its wires", names().into_iter()))))
        };
        let (mut ties, mut apart) = (Vec::new(), Vec::new());
        for (k, own) in loom.own.iter().enumerate() {
            for t in &own.ties {
                let [_, mm, wires @ ..] = t.list().unwrap() else { unreachable!("it was read") };
                let f = self.field_of(mm, Quantity::Length, "how far along a tie is", &mut self.arg_env())?;
                let mm = self.const_of(mm, f)?;
                let wires = wires.iter().map(|w| find(self, k, w)).collect::<R<Vec<_>>>()?;
                if let Some(&w) = wires.iter().find(|&&w| loom.runs[w].make.flat.is_some()) {
                    return self.wire_err(t, format!("wire '{}' is flat: a tie round it is not drawn yet", loom.runs[w].name));
                }
                ties.push((k, wires, mm));
            }
            for a in &own.apart {
                let [_, one, other, mm] = a.list().unwrap() else { unreachable!("it was read") };
                let f = self.field_of(mm, Quantity::Length, "how far apart", &mut self.arg_env())?;
                apart.push((a.clone(), find(self, k, one)?, find(self, k, other)?, self.const_of(mm, f)?));
            }
        }
        let (mut kinds, mut told) = (ends::Kinds::new(), HashMap::<usize, ends::Told>::new());
        for r in 0..loom.runs.len() {
            // (A jacket that ends short of its pins is on nothing: its cores are.)
            let run = &loom.runs[r];
            let (c, name, mut stood) = (run.c.clone(), run.name.clone(), Vec::new());
            let loose: Vec<_> = run.loose.iter().map(|l| Pinned::of(&l.made.0, l.to.clone(), l.ends[1].0)).collect();
            let mut on = |pins: Vec<Pinned>| -> R<Vec<Entry>> {
                let mut into: Vec<Entry> = Vec::new();
                for pin in pins {
                    let (body, how) =
                        self.stands_on(&loom, &pin, &mut kinds, told.entry(run.own).or_default()).map_err(|(m, how)| self.err_hint(&c, format!("wire '{name}' {m}"), Some(how)))?;
                    for entry in body.into_iter().chain(self.mated_on(&loom, &pin.end)).chain(placed_crimp(&loom, &pin.end)) {
                        match into.iter_mut().find(|i| i.body == entry.body) {
                            Some(known) => known.face &= entry.face,
                            None => into.push(entry),
                        }
                    }
                    stood.push((pin.end, how));
                }
                Ok(into)
            };
            let [a, b] = run.pins.clone();
            let into = [on(a)?, on(b)?];
            let cores = loose.into_iter().map(|core| on(vec![core])).collect::<R<Vec<_>>>()?;
            let run = &mut loom.runs[r];
            (run.into, run.stood) = (into, stood);
            run.loose.iter_mut().zip(cores).for_each(|(l, into)| l.into = into);
        }
        let placed = self.building.as_ref().unwrap().asm.instances.iter().map(|i| Part { path: format!("{asm}/{}", i.name), child: i.child.clone(), at: i.at, rides: None });
        let mut near: Vec<Near> = std::mem::take(&mut loom.plugs).into_iter().map(|p| p.part).chain(placed).map(Near::Part).collect();
        near.extend(self.round_here().into_iter().map(|(path, still, moving)| Near::Round(path, still, moving)));
        // The wires that share a contact lie beside each other there. Then come the loose cores, whose ends are all known: a
        // cable cut to a length has what they leave of it for its jacket, and that goes round them.
        let gaps: Vec<f64> = loom.runs.iter().map(|r| loom.own[r.own].solved.clearance.unwrap_or(0.0)).collect();
        let inside = self.on_contacts(&loom);
        self.stacked(&mut loom, &gaps, &inside);
        for r in &mut loom.runs {
            self.jackets_end(r)?;
        }
        let runs: Vec<usize> = (0..loom.runs.len()).filter(|&r| loom.runs[r].make.flat.is_none()).collect();
        let mut seats = guided::Seats::new();
        if !runs.is_empty() {
            self.chains_seated(&loom, &runs, &mut seats)?;
            self.stripped_held(&mut loom, &runs, &seats, &gaps)?;
        }
        // Flat cables first, which lie the shortest way: all else goes round them.
        let mut laid: Vec<Option<Wired>> = loom.runs.iter().map(|_| None).collect();
        for (w, flat) in self.flats_laid(&loom, &near, &gaps)? {
            let r = &loom.runs[w];
            near.push(Near::Laid(format!("{asm}/{}/{}", loom.own[r.own].name, r.name), flat.node, None, gaps[w]));
            let shape = self.estimated(flat::LIES, flat.node);
            laid[w] = Some(Wired {
                tightest: flat.tightest,
                refused: Vec::new(),
                bend_guard: self.g.constant(0.0),
                stretches: vec![Lain { shape, on: None, length: flat.length, how: Ok(flat), says: Vec::new(), when: None }],
            });
        }
        let mut cores = self.cores_laid(&mut loom, &near, &gaps)?;
        for (r, cores) in loom.runs.iter_mut().zip(&cores) {
            let off = r.past(cores);
            // (Of a core that was refused it is not known how long it is: nor of its jacket, then.)
            if let Some(whole) = r.length.filter(|_| off > 0.0 && cores.iter().all(|c| c.refused.is_empty())) {
                if whole <= off {
                    return self.wire_err(&r.c, format!("wire '{}' is {whole} mm long, and {off:.1} mm of that is loose core: nothing is left of its jacket", r.name));
                }
                r.length = Some(whole - off);
            }
        }
        for ((r, cores), &gap) in loom.runs.iter().zip(&cores).zip(&gaps) {
            for (c, l) in r.loose.iter().zip(cores).filter(|(_, l)| l.refused.is_empty()) {
                let label = format!("{asm}/{}/{}", loom.own[r.own].name, r.core_said(c));
                self.placed_labels.entry(l.node).or_insert_with(|| label.clone());
                near.push(Near::Laid(label, l.node, c.on.map(|x| (x, self.rigid_in(&r.rides[c.side].to_string()))), gap));
            }
        }
        // And then all the wires together, the thickest first, each as clear as its own wiring asks.
        let mut drawn: Vec<(usize, harness::Made, Vec<String>)> = Vec::new();
        let (mut wires, mut bound) = (Vec::new(), Vec::new());
        if let Some(&first) = runs.first() {
            let c = loom.own[loom.runs[first].own].c.clone();
            let tied: Vec<(Vec<usize>, f64)> = ties.iter().map(|(_, wires, mm)| (wires.clone(), *mm)).collect();
            (wires, bound) = self.wires_laid(&c, &loom, &runs, &seats, &tied, near, &cores, &gaps)?;
        }
        let mut wires = wires.into_iter();
        let laid: Vec<Wired> = laid.into_iter().map(|flat| flat.or_else(|| wires.next()).expect("each is laid")).collect();
        for t in bound {
            // It is brought by the wiring that asks for it, or the first of those whose wires it holds.
            let Bound { of, on, .. } = t;
            let own = of.map_or_else(|k| ties[k].0, |h| loom.runs.iter().filter(|r| r.holds().any(|k| k == h)).map(|r| r.own).min().expect("a wire goes through it"));
            let at = self.rows_read(&loom.own[own].c, &t.frame)?;
            let dark = [0.032, 0.032, 0.036].map(|x| Value::Field(self.g.constant(x), None));
            let mut say = vec![
                ("color", Value::list(dark.to_vec())),
                ("roughness", Value::Field(self.g.constant(0.45), None)),
                ("process", Value::Str("buy".into())),
                ("harness", Value::Str("tie".into())),
                ("description", Value::Str("cable tie, 2.5 mm, nylon".into())),
                ("material", Value::Str("nylon-pa66".into())),
            ];
            say.extend(loom.own[own].tie.iter().flat_map(made_by));
            let round: Vec<String> = match of {
                Ok(h) => (0..loom.runs.len()).flat_map(|r| guided::stretches_held(&loom.runs[r], &laid[r], h).into_iter().map(move |k| (r, k))).collect(),
                Err(k) => ties[k].1.iter().map(|&r| (r, 0)).collect::<Vec<_>>(),
            }
            .into_iter()
            .map(|(r, k)| format!("{}/{}", loom.own[loom.runs[r].own].name, laid[r].named(&loom.runs[r].name)[k]))
            .collect();
            // Round wires that hang free, it hangs as they do.
            let shape = match t.shape {
                Value::Field(f, unit) if of.is_err() => Value::Field(self.estimated(RESTS, f), unit),
                shape => shape,
            };
            drawn.push((own, harness::Made { name: String::new(), at: Some(at), on, shape, attrs: say, loose: false }, round));
        }
        for (r, cores) in loom.runs.iter().zip(&mut cores) {
            for (core, l) in r.loose.iter().zip(cores) {
                self.judged(&r.c, &format!("{}' core '{}", r.name, core.core), l)?;
            }
        }
        for (at, a, b, mm) in apart {
            let (one, other) = (&loom.runs[a], &loom.runs[b]);
            let text = format!("wires '{}' and '{}' keep {mm} mm apart", one.name, other.name);
            let name = format!("wiring:{asm}/{}/apart/{}/{}", loom.own[one.own].name, one.name, other.name);
            // (All of each: its jacket and its cores past that.)
            let [a, b] = [a, b].map(|w| {
                let jacket = laid[w].stretches.iter().map(|s| (s.shape, s.on));
                let all: Vec<(NodeId, Option<Xf>)> = jacket.chain(loom.runs[w].loose.iter().zip(&cores[w]).map(|(c, l)| (l.node, c.on))).collect();
                let all: Vec<NodeId> = all.into_iter().map(|(n, on)| self.stretch_placed(n, on)).collect();
                self.reduce(BinOp::Min, &all)
            });
            self.drive_shape_claim(&at, name, Claim::Clearance(a, b, mm), text)?;
        }
        let unlaid = self.any_unlaid(&loom, &laid, &cores);
        self.none_in_another(&asm, &loom, &laid, &cores, unlaid.as_deref())?;
        self.chains_related(&loom.own[0].c.clone(), &loom, &laid)?;
        // A crimp is in its plug by what it is for.
        let site = format!("{}:{}", self.file, loom.own[0].c.line);
        let goes_in = |me: &mut Self, a: String, b: String, zone: NodeId, mend: Option<String>| {
            let what = format!("'{a}' in '{b}', which it goes into, as far as it is held there");
            let kind = crate::model::Kind {
                name: "wired".into(),
                skipped: Some(what),
                mend,
                claims: Vec::new(),
                data: Vec::new(),
                clauses: Vec::new(),
                site: site.clone(),
                wiring: true,
                unasked: false,
            };
            me.building.as_mut().unwrap().asm.relations.push(Relation { a, b, zone: Some(Zone { a: zone, b: None }), kind: Some(Arc::new(kind)) });
        };
        for (_, plug, crimp, there) in &loom.crimps {
            goes_in(self, crimp.clone(), plug.clone(), *there, None);
        }
        for (k, own) in loom.own.into_iter().enumerate() {
            let runs: Vec<(&Run, &Wired, &[Laid])> = loom.runs.iter().zip(&laid).zip(&cores).filter(|((r, _), _)| r.own == k).map(|((r, l), c)| (r, l, &c[..])).collect();
            let (ties, rest): (Vec<_>, Vec<_>) = drawn.into_iter().partition(|(o, ..)| *o == k);
            drawn = rest;
            let ties = ties.into_iter().map(|t| (t.1, t.2)).collect();
            self.wiring_made(&asm, own, &runs, ties, &loom.held, &loom.chains, unlaid.as_deref())?;
        }
        // And a wire is in what it goes into.
        let all = self.building.as_ref().unwrap().asm.wirings.clone();
        let all: Vec<&Wiring> = all.iter().map(|w| &**w).collect();
        let here = self.identity();
        for m in all.iter().flat_map(|w| w.met(&all, crate::wiring::MetIn::Wire)).filter(|m| m.copper.is_some()) {
            let mut zone = self.met_there(&m, 0.0, m.on.as_ref().unwrap_or(&here), None);
            // Over a whole turn the inverse rotation can put a point at
            // infinity inside the socket. The contact is within one rim
            // of the straight lead. Bound that segment by its two ends,
            // each placed forwards, in the assembly's coordinates.
            if let Some(at) = m.on.filter(|at| m.flat.is_none() && self.moves(at)) {
                let [a, b] = m.at.map(|p| {
                    let v = p.map(|x| self.g.constant(x));
                    [0, 1, 2].map(|i| crate::transform::frame_dot(&mut self.g, at.t[i], at.r[i], v))
                });
                let pad = self.g.constant(ink_route::rim(m.radius));
                let lo = [0, 1, 2].map(|i| {
                    let v = self.g.min(a[i], b[i]);
                    self.g.sub(v, pad)
                });
                let hi = [0, 1, 2].map(|i| {
                    let v = self.g.max(a[i], b[i]);
                    self.g.add(v, pad)
                });
                let room = self.box_nodes(lo, hi);
                zone = self.g.max(zone, room);
            }
            // (On a plug or a crimp, which a wiring brings, it is no bare end.)
            let bare = !all.iter().any(|w| within(&m.part, &w.name));
            let (why, change) = crate::wiring::END_IN_ITS_WAY;
            goes_in(self, m.body, m.part, zone, bare.then(|| format!("{why}. To change: {change}")));
        }
        Ok(())
    }

    /// The wirings with what they bring that stands somewhere, and each wire as one nobody has laid.
    fn wires_left_out(&mut self, loom: Loom) -> R<()> {
        let none = self.g.constant(crate::services::route::unlaid());
        for (k, own) in loom.own.into_iter().enumerate() {
            let named = loom.runs.iter().filter(|r| r.own == k).flat_map(|r| r.loose.iter().map(|l| r.core_said(l)).chain([r.name.clone()]));
            let made = named.map(|name| harness::Made { name, at: None, on: None, shape: Value::Field(none, None), attrs: Vec::new(), loose: true });
            let made: Vec<_> = made.collect();
            self.guessed_wires(made.len());
            self.harness_made(&own.c, &own.name, made, &own.attrs, own.placed)?;
        }
        Ok(())
    }

    /// No wire lies in another where the model loads. They are laid to go round each other; this measures them as they lie,
    /// and tells of what that misses, as one that goes past another's very end.
    fn none_in_another(&mut self, asm: &str, loom: &Loom, laid: &[Wired], cores: &[Vec<Laid>], unlaid: Option<&str>) -> R<()> {
        struct Body<'a> {
            run: usize,
            name: String,
            laid: &'a Laid,
            on: Option<Xf>,
        }
        let mut bodies: Vec<Body> = Vec::new();
        for (run, r) in loom.runs.iter().enumerate() {
            let jacket = laid[run].stretches.iter().zip(laid[run].named(&r.name)).filter_map(|(s, name)| Some((name, s.how.as_ref().ok()?, s.on)));
            let loose = r.loose.iter().zip(&cores[run]).map(|(c, l)| (r.core_said(c), l, c.on));
            bodies.extend(jacket.chain(loose).filter(|(_, l, _)| l.refused.is_empty()).map(|(name, laid, on)| Body { run, name, laid, on }));
        }
        let ctx = self.load_ctx();
        // (One that says a clearance asks more of its own wires already.)
        for (k, own) in loom.own.iter().enumerate().filter(|(_, own)| own.solved.clearance.is_none()) {
            let of = |b: &Body| loom.runs[b.run].own;
            let mut nearest: Option<(f64, String)> = None;
            for (i, a) in bodies.iter().enumerate().filter(|(_, a)| of(a) == k) {
                for (_, b) in bodies.iter().enumerate().filter(|(j, b)| b.run != a.run && (of(b) > k || of(b) == k && *j > i)) {
                    let most = nearest.as_ref().map_or(f64::INFINITY, |n| n.0);
                    let Some((mut room, [x, y, z])) = a.laid.room(b.laid, most) else { continue };
                    if room < 0.0 {
                        let nodes = [a, b].map(|w| self.stretch_placed(w.laid.node, w.on));
                        if !self.wires_meet(nodes, [a.laid, b.laid], &ctx) {
                            room = 0.0;
                        }
                    }
                    if room < most {
                        nearest = Some((room, format!("'{}' and '{}', at ({x:.1}, {y:.1}, {z:.1})", a.name, b.name)));
                    }
                }
            }
            let Some((room, which)) = nearest else { continue };
            // (Where one that does not lie would be is not known, nor where it would push another.)
            let unknown = unlaid.filter(|_| room >= 0.0);
            let room = self.g.constant(room);
            let room = self.estimated(RESTS, room);
            let (room, open) = self.till_laid(&own.c, room, unknown)?;
            let text = format!("no wire lies in another where the model loads: the nearest are {which}{open}");
            self.drive_claim(&own.c, format!("wiring:{asm}/{}/clear", own.name), text, room, vec![("room-mm".into(), room)])?;
        }
        Ok(())
    }

    /// A number read off the wires as they lie, left open while this one does not, and what a claim of it says of that.
    fn till_laid(&mut self, c: &Sexp, value: NodeId, unlaid: Option<&str>) -> R<(NodeId, String)> {
        let Some(wire) = unlaid else { return Ok((value, String::new())) };
        let zero = self.g.constant(0.0);
        let guess = crate::estimate::marker(self, c, zero, format!("wire '{wire}' is not laid: how it bends, and those it may push, is not known"))?;
        Ok((self.g.add(value, guess), format!(". Not settled till wire '{wire}' lies, which may push it: mend that first")))
    }

    /// One wire that does not lie, of these or of what is placed here. Where it will lie is not known: it may yet push any
    /// other here into another shape.
    fn any_unlaid(&self, loom: &Loom, laid: &[Wired], cores: &[Vec<Laid>]) -> Option<String> {
        let here = loom.runs.iter().zip(laid).zip(cores).find(|((_, l), cores)| !lies(l, cores));
        if let Some(((r, _), _)) = here {
            return Some(format!("{}/{}", loom.own[r.own].name, r.name));
        }
        let refused: HashSet<String> = self.bodies_not_laid().into_keys().collect();
        if refused.is_empty() {
            return None;
        }
        self.unlaid_in(&self.building.as_ref()?.asm, &refused)
    }

    /// The path in `asm` of the first of these bodies that is placed there, however deep.
    fn unlaid_in(&self, asm: &Assembly, refused: &HashSet<String>) -> Option<String> {
        asm.instances.iter().find_map(|i| match self.assembly(&i.child) {
            Some(of) => self.unlaid_in(of, refused).map(|deep| format!("{}/{deep}", i.name)),
            None => refused.contains(&i.child).then(|| i.name.clone()),
        })
    }

    /// Whether anything of this part is drawn round a wire that lies here, or within the gap a loose part is told by.
    fn drawn_at(&mut self, part: &str, [a, b]: [V3; 2], radius: f64) -> bool {
        use ink_core::v3::{add, norm, scale, sub};
        let (_, child, _) = self.wired_walk(part);
        let Ok((at, _)) = self.frame_of(part, None) else { return false };
        let solids = self.solids_of(part, &child, &at).unwrap_or_default();
        let ctx = self.load_ctx();
        let steps = || [-1.0, 0.0, 1.0].into_iter();
        let ways: Vec<V3> = steps().flat_map(|x| steps().flat_map(move |y| steps().map(move |z| [x, y, z]))).filter(|d| norm(*d) > 0.0).map(|d| scale(d, 1.0 / norm(d))).collect();
        solids.into_iter().any(|(_, node)| {
            let solid = Tape::new(&self.g, node);
            let is_in = |p: V3| eval_point(&solid, &ctx, p) <= 0.0;
            (0..=4)
                .map(|k| add(a, scale(sub(b, a), f64::from(k) / 4.0)))
                .any(|p| [0.0, 0.5, 1.0].into_iter().any(|more| ways.iter().any(|d| is_in(add(p, scale(*d, radius + more * crate::loose::GAP))))) || is_in(p))
        })
    }

    fn stretch_placed(&mut self, node: NodeId, on: Option<Xf>) -> NodeId {
        let Some(on) = on else { return node };
        let Value::Field(n, _) = self.to_world(&Value::Field(node, None), &on) else { unreachable!("a placed field is a field") };
        n
    }

    /// What a stretch of wire is painted: its colour, or that with a stripe down two sides, as narrow as `aside` is long: none on a
    /// guess, whose surface nothing reads.
    fn wire_look(&mut self, c: &Sexp, look: &Look, shape: NodeId, aside: Option<V3>) -> R<Value> {
        let ([color, stripe], Some(aside)) = (&look[..], aside) else { return Ok(look.first().cloned().unwrap_or_else(|| Value::Str(COLORS[0].1.into()))) };
        let mut args = vec![Value::Field(shape, None), Value::list(aside.map(|x| Value::Field(self.g.constant(x), None)).to_vec())];
        for v in [color, stripe] {
            args.push(crate::look::read(&mut self.g, "color", v.clone()).map_err(|m| self.err(c, m))?);
        }
        self.std_call("wire-stripe", args, c)
    }

    /// One wiring's instance, its claims and its data, of its wires as they lie and the ties it brings.
    #[allow(clippy::too_many_arguments)]
    fn wiring_made(
        &mut self,
        asm: &str,
        own: Own,
        runs: &[(&Run, &Wired, &[Laid])],
        ties: Vec<(harness::Made, Vec<String>)>,
        held: &[(String, Option<String>)],
        chains: &[guided::Through],
        unlaid: Option<&str>,
    ) -> R<()> {
        let Own { name, c, attrs, placed, mut solved, .. } = own;
        let mut made = Vec::new();
        for (r, l, cores) in runs {
            if let Some(came) = r.came.filter(|mm| lies(l, cores) && l.length() > mm + 1e-6) {
                return self.wire_err(&r.c, format!("wire '{}' takes {:.0} mm as it lies, and comes {came} mm long: spare it less, or a shorter way", r.name, l.length().ceil()));
            }
            for (core, l) in r.loose.iter().zip(*cores) {
                let mut say = vec![
                    ("color", self.wire_look(&r.c, if core.made.1.is_empty() { &r.look } else { &core.made.1 }, l.node, l.refused.is_empty().then(|| l.beside(STRIPED)))?),
                    ("roughness", Value::Field(self.g.constant(0.45), None)),
                    ("section-mm", Value::list(vec![Value::Field(self.g.constant(core.made.0.radius), None)])),
                    // It is bought with its wire.
                    ("role", Value::Str("reference".into())),
                    ("description", Value::Str(format!("core {} of {}", core.core, r.name))),
                ];
                if l.refused.is_empty() {
                    say.extend(self.weighs(&core.made.0, r)?);
                }
                made.push(harness::Made { name: r.core_said(core), at: None, on: core.on, shape: Value::Field(l.node, None), attrs: say, loose: false });
            }
            let mut say = vec![
                ("roughness", Value::Field(self.g.constant(0.45), None)),
                (
                    "section-mm",
                    Value::list(
                        r.make.flat.map_or(vec![r.make.radius], |[wide, thick]| vec![wide, thick, 0.0]).into_iter().map(|x| Value::Field(self.g.constant(x), None)).collect(),
                    ),
                ),
                ("from", Value::Str(r.said[0].clone())),
                ("to", Value::Str(r.said[1].clone())),
            ];
            match &r.supplied {
                // It comes with its part, to be cut all the same.
                Some(part) => {
                    say.extend([("role", Value::Str("reference".into())), ("supplied-with", Value::Str(part.clone()))]);
                    say.extend(r.came.map(|mm| ("supplied-mm", Value::Field(self.g.constant(mm), None))));
                }
                None => say.extend([("process", Value::Str("buy".into())), ("harness", Value::Str("wire".into()))]),
            }
            if r.make.flat.is_some() {
                say.push(("conductor-count", Value::Field(self.g.constant(r.make.cores.len() as f64), None)));
            }
            if !r.make.stock.is_empty() {
                say.push(("description", Value::Str(r.make.stock.clone())));
            }
            say.extend(r.make.part.iter().flat_map(made_by));
            // One that does not lie is drawn as a guess: what it weighs is not known.
            if lies(l, cores) {
                say.extend(self.weighs(&r.make, r)?);
            }
            for (k, (s, body)) in l.stretches.iter().zip(l.named(&r.name)).enumerate() {
                let mut say = say.clone();
                if let [Value::Str(a), Value::Str(b)] = &r.look[..] {
                    say.push(("striped", Value::Str(format!("{a}/{b}"))));
                }
                let paint = s.how.as_ref().ok().and_then(|l| l.paint.clone());
                say.push(("color", if let Some(own) = paint { own } else { self.wire_look(&r.c, &r.look, s.shape, s.lies().then(|| s.beside(r.make.radius)))? }));
                // (Its cores past the jacket are cut with it.)
                let past: f64 = [(0, 0), (1, l.stretches.len() - 1)].iter().filter(|e| e.1 == k).map(|e| r.past_end(e.0, cores)).sum();
                // How long to cut it is known of one that lies.
                if lies(l, cores) {
                    say.push(("cut-length-mm", Value::Field(self.g.constant(s.length + past), None)));
                }
                if !s.lies() {
                    say.push(("transmission", Value::Field(self.g.constant(GUESS), None)));
                }
                if l.stretches.len() > 1 {
                    let [k, n] = [k + 1, l.stretches.len()].map(|k| Value::Field(self.g.constant(k as f64), None));
                    say.push(("stretch-of", Value::list(vec![Value::Str(r.name.clone()), k, n, Value::Str(format!("{asm}/{name}"))])));
                }
                say.extend(s.says.iter().cloned());
                made.push(harness::Made { name: body, at: None, on: s.on, shape: Value::Field(s.shape, None), attrs: say, loose: true });
            }
        }
        let taken: Vec<String> = made.iter().map(|m| m.name.clone()).chain(placed.iter().map(|i| i.name.clone())).collect();
        if let Some((_, twice)) = taken.iter().enumerate().find(|(k, n)| taken[..*k].contains(n)) {
            return Err(self.err(runs.iter().rev().find(|r| r.0.name == *twice).map_or(&c, |r| &r.0.c), format!("two parts of wiring '{name}' are called '{twice}'")));
        }
        let mut free = (1..).map(|k| format!("tie-{k}")).filter(|n| !taken.contains(n));
        for (tie, wires) in ties {
            let name = free.next().expect("a free name");
            solved.ties.push(Tie { name: name.clone(), wires });
            made.push(harness::Made { name, ..tie });
        }
        self.harness_made(&c, &name, made, &attrs, placed)?;

        let why = |r: &Run, l: &Wired, cores: &[Laid]| {
            let all = l.refused.iter().chain(cores.iter().flat_map(|c| &c.refused));
            let said = all.map(Unlaid::why).map(|no| {
                if let Some(mm) = r.came
                    && r.length == Some(mm)
                {
                    return format!(
                        "{}. The supplied lead is {mm} mm long. Reposition the parts to give the lead a clear route or connect an extension at a splice or plug within reach",
                        no.message
                    );
                }
                format!("{}{}", no.message, no.hint.as_ref().map_or(String::new(), |h| format!(". To change: {h}")))
            });
            // (One reason may be that of every stretch.)
            let mut each: Vec<String> = Vec::new();
            said.for_each(|s| {
                if !each.contains(&s) {
                    each.push(s)
                }
            });
            each.into_iter().reduce(|a, b| format!("{a}. And {b}"))
        };
        for (r, l, cores) in runs {
            if let Some(why) = why(r, l, cores) {
                let value = if l.refused.iter().any(|no| matches!(no, Unlaid::Never(..))) {
                    let no = self.g.constant(-1.0);
                    let lost = l.stretches.iter().filter(|s| !s.lies()).map(|s| s.when).chain(cores.iter().filter(|c| !c.refused.is_empty()).map(|_| None));
                    lost.reduce(Option::and).flatten().map_or(no, |when| self.g.add(no, when))
                } else {
                    let zero = self.g.constant(0.0);
                    crate::estimate::marker(self, &r.c, zero, crate::wiring::NOT_FOUND.into())?
                };
                self.drive_claim(&r.c, format!("wiring:{asm}/{name}/laid/{}", r.name), crate::wiring::not_laid(&r.name, &why), value, Vec::new())?;
            }
        }
        let jackets = runs.iter().map(|(r, l, _)| (r.name.clone(), l.tightest, r.make.bend));
        let loose =
            runs.iter().flat_map(|(r, _, cores)| r.loose.iter().zip(*cores).filter(|(_, l)| l.refused.is_empty()).map(|(c, l)| (r.core_said(c), l.tightest, c.made.0.bend)));
        if let Some((nearest, tight, least)) = jackets.chain(loose).min_by(|a, b| (a.1 - a.2).total_cmp(&(b.1 - b.2))).filter(|n| n.1.is_finite()) {
            // How one that does not lie would bend is not known, nor how it would bend those it pushes.
            let unknown = unlaid.filter(|_| tight >= least);
            let (tight, least) = (self.g.constant(tight), self.g.constant(least));
            // The nearest wire at load need not be the nearest at another pose.
            let tight = runs.iter().fold(tight, |tight, (_, wire, _)| self.g.add(tight, wire.bend_guard));
            let tight = self.estimated(RESTS, tight);
            let (tight, open) = self.till_laid(&c, tight, unknown)?;
            let value = self.g.sub(tight, least);
            let text = format!("no wire bends tighter than its make allows, lying still: the nearest to it is '{nearest}'{open}");
            self.drive_claim(&c, format!("wiring:{asm}/{name}/bend"), text, value, vec![("bend-mm".into(), tight), ("least-mm".into(), least)])?;
        }
        // A wire is connected only where it touches what it is said to be on, and as long as it does.
        let stood = || runs.iter().flat_map(|(r, ..)| r.stood.iter().map(|(end, how)| (&r.name, end, how)));
        let off = stood().filter_map(|(wire, end, how)| Some((how.off.filter(|mm| *mm > 0.0)?, wire, end, how))).max_by(|a, b| a.0.total_cmp(&b.0));
        let unknown = stood().find(|s| s.2.off.is_none());
        let stays: Vec<NodeId> = stood().filter_map(|s| s.2.stays).collect();
        let doubt = stood().find_map(|(wire, end, how)| Some((wire, end, &how.on, how.doubt.as_ref()?))).filter(|_| !stood().any(|s| s.2.leaves));
        let mut drawn = stood().filter(|s| s.2.drawn).map(|s| s.1.to_string());
        // (Metal by its look alone may go from under a wire that stays on the body: then it may be on plastic.)
        let keeps: Vec<NodeId> = stood().filter_map(|s| s.2.keeps).collect();
        let drawn = drawn.next().map_or(String::new(), |end| {
            let more = drawn.count();
            let more = if more == 0 { String::new() } else { format!(" and {more} more") };
            format!(". At {end}{more} on metal, as it is drawn (no material stated)")
        });
        let said = format!("wiring:{asm}/{name}/ends");
        match (off, unknown) {
            (Some((mm, wire, end, how)), _) => {
                let on = &how.on;
                let text = match &how.instead {
                    _ if !mm.is_finite() => format!("nothing is drawn of '{on}', where wire '{wire}' ends"),
                    Some(other) => format!("wire '{wire}' ends on '{other}' at {end}, {mm:.1} mm off '{on}', which its port is of"),
                    None => format!("wire '{wire}' ends in the air at {end}, {mm:.1} mm off '{on}'"),
                };
                let mm = self.g.constant(mm.min(1e6));
                let value = self.g.neg(mm);
                self.drive_claim(&c, said, text, value, vec![("off-mm".into(), mm)])?;
            }
            (None, Some((wire, end, how))) => {
                let why = match how.near {
                    Some((mm, than)) => format!("wire '{wire}' ends {mm:.2} mm off '{}' at {end}, which is no more than {than}: whether it is on it is not settled", how.on),
                    None => format!("whether wire '{wire}' ends on '{}' at {end}, wherever that may be, is not settled", how.on),
                };
                let zero = self.g.constant(0.0);
                let value = crate::estimate::marker(self, &c, zero, why.clone())?;
                self.drive_claim(&c, said, why, value, Vec::new())?;
            }
            (None, None) if let Some((wire, end, on, (why, metal))) = doubt => {
                let more = stood().filter(|s| s.2.doubt.is_some()).count() - 1;
                let near = metal.as_ref().map_or(String::new(), |(metal, mm)| format!(". The nearest of it that is metal is '{metal}', {mm:.1} mm off"));
                let others = if more == 0 { String::new() } else { format!(". So for {more} more") };
                let why = format!("wire '{wire}' ends on '{on}' at {end}, {why}: it may end on no metal{near}{others}");
                let zero = self.g.constant(0.0);
                let value = crate::estimate::marker(self, &c, zero, why.clone())?;
                self.drive_claim(&c, said, why, value, Vec::new())?;
            }
            (None, None) if stays.is_empty() && keeps.is_empty() => {
                let mm = self.g.constant(0.0);
                self.drive_claim(&c, said, format!("every wire ends on the part its port is of{drawn}"), mm, vec![("off-mm".into(), mm)])?;
            }
            (None, None) => {
                let on: Vec<String> = stood().filter(|s| s.2.stays.or(s.2.keeps).is_some()).map(|s| s.1.to_string()).collect();
                let value = self.reduce(BinOp::Min, &stays);
                let value = self.kept_on_metal(&c, value, &keeps)?;
                // (What a setting alone would move is asked as it is set.)
                let goes = stays.iter().chain(&keeps).any(|&n| self.g.depends_on_t(n) || self.params_read(&[n]).iter().any(|&k| self.params[k].tol.is_some()));
                let how = if goes { "stays on it" } else { "is on it as things are set" };
                let text = format!("every wire ends on the part its port is of, and {how} at {}{drawn}", on.join(", "));
                self.drive_claim(&c, said, text, value, Vec::new())?;
            }
        }
        let used: Vec<usize> = (0..held.len()).filter(|&h| runs.iter().any(|(r, ..)| r.holds().any(|k| k == h))).collect();
        let hold = |&h: &usize| Hold { name: held[h].0.clone(), part: held[h].1.clone(), wires: (0..runs.len()).filter(|&w| runs[w].0.holds().any(|k| k == h)).collect() };
        solved.holds = used.iter().map(hold).collect();
        // Wires lie together in a chain as they do in a hold.
        let mut chained = Vec::new();
        for (k, t) in chains.iter().enumerate() {
            let wires: Vec<usize> = (0..runs.len()).filter(|&w| guided::chains_of(&runs[w].0.steps).any(|c| c == k)).collect();
            if !wires.is_empty() {
                chained.push((k, solved.holds.len()));
                solved.holds.push(Hold { name: t.name.clone(), part: Some(t.name.clone()), wires });
            }
        }
        let mut bare = vec![false; solved.holds.len()];
        // A `(hold ...)` of a part says that it holds. A frame, `(held PATH/FRAME)`, is only a place.
        for (h, hold) in solved.holds.iter().enumerate().filter(|(_, h)| h.name.starts_with("(held ")) {
            let grip = hold.wires.iter().find_map(|&w| guided::grip(runs[w].0, runs[w].1, used[h]).map(|at| (at, runs[w].0.make.radius)));
            bare[h] = grip.is_some_and(|(at, radius)| !hold.part.as_ref().is_some_and(|part| self.drawn_at(part, at, radius)));
        }
        let clearance = solved.clearance;
        let core = |r: &Run, l: &Wired, cores: &[Laid], c: &Core| {
            let past: f64 = r.loose.iter().zip(cores).filter(|(o, _)| o.core == c.name).map(|(_, l)| l.length).sum();
            let own = r.loose.iter().find(|o| o.core == c.name).map(|o| &o.made.1).filter(|look| !look.is_empty());
            // (Of a cable the colour is its jacket's.)
            let look = own.or((r.cores.len() == 1).then_some(&r.look));
            let named = look.and_then(|look| look.first()).and_then(|v| if let Value::Str(s) = v { COLORS.iter().find(|c| c.1 == s) } else { None });
            Core { length: l.length() + past, color: named.map(|c| c.0.to_string()), ..c.clone() }
        };
        let loose = |r: &Run, cores: &[Laid]| {
            let one = |(c, l): (&parted::Loose, &Laid)| Loose {
                name: r.core_said(c),
                core: c.core.clone(),
                make: c.made.0.clone(),
                length: l.length,
                tightest: l.tightest,
                at: l.at.map(|(line, _)| line),
                side: c.side,
                into: c.into.clone(),
                on: c.on,
            };
            r.loose.iter().zip(cores).map(one).collect()
        };
        let faces = |r: &Run| r.make.flat.map(|_| r.ends.map(|(at, _)| std::array::from_fn(|k| at.r.map(|row| self.load_eval(row[k])))));
        let holds = &solved.holds;
        let wire = |(r, l, cores): &(&Run, &Wired, &[Laid])| {
            let stretches = guided::stretches_said(r, l, chains, &used, clearance);
            // (Of one that was refused it is not known how long it is.)
            let past = [0, 1].map(|side| r.past_end(side, cores));
            Wire {
                faces: faces(r),
                holds: r
                    .steps
                    .iter()
                    .filter_map(|s| match s {
                        Way::Held(h) => used.iter().position(|u| u == h),
                        Way::Chain(k) => chained.iter().find(|c| c.0 == *k).map(|c| c.1),
                        Way::Through(..) | Way::Spare(_) | Way::Stretch(_) => None,
                    })
                    .collect(),
                name: r.name.clone(),
                make: r.make.clone(),
                cores: r.cores.iter().map(|c| core(r, l, cores, c)).collect(),
                on: r.on.clone(),
                length: l.length() + r.past(cores),
                loose: loose(r, cores),
                refused: why(r, l, cores),
                guarded: r.guarded,
                supplied: r.supplied.clone(),
                tightest: l.tightest,
                unheld: lies(l, cores).then(|| guided::unheld(r, l, &stretches, holds, &bare, past)).flatten(),
                strays: lies(l, cores).then(|| guided::strays(r, l)).flatten(),
                stretches,
                into: r.into.clone(),
            }
        };
        solved.wires = runs.iter().map(wire).collect();
        if let Some(every) = solved.held_every {
            let mut far: Vec<(&str, &Unheld)> = solved.wires.iter().filter_map(|w| Some((w.name.as_str(), w.unheld.as_ref()?))).collect();
            far.sort_by(|a, b| b.1.mm.total_cmp(&a.1.mm));
            let loops: Vec<String> = solved
                .wires
                .iter()
                .zip(runs)
                .filter(|(_, (_, l, cores))| lies(l, cores))
                .flat_map(|(w, (_, l, _))| l.loops().map(|mm| format!("'{}' {mm:.0} mm", w.name)))
                .collect();
            let mut aside = String::new();
            if !loops.is_empty() {
                aside += &format!(". Left out, as loops between parts that move apart: {}", loops.join(", "));
            }
            let mut not_counted = |of_part: bool, why: &str| {
                let these = solved.holds.iter().zip(&bare).filter(|(h, bare)| **bare && h.part.is_some() == of_part);
                let these: Vec<String> = these.map(|(h, _)| format!("'{}'", h.name)).collect();
                if !these.is_empty() {
                    aside += &format!(". Not counted, as {why}: {}", these.join(", "));
                }
            };
            not_counted(true, "nothing of its part is drawn round the wire there");
            not_counted(false, "it is no part's frame (name the part's own, (held PATH/FRAME))");
            let longest = far.first().map_or(String::new(), |(longest, u)| {
                let more = far.iter().skip(1).filter(|r| r.1.mm > every).map(|(name, u)| format!("'{name}' {:.0} mm", u.mm)).collect::<Vec<_>>();
                let more = if more.is_empty() { String::new() } else { format!(". Also over it: {}", more.join(", ")) };
                format!(": '{longest}' runs the farthest, {:.0} mm from {} to {}{more}", u.mm, u.between[0], u.between[1])
            });
            let text = format!("no wire runs over {every} mm with nothing holding it{longest}{aside}");
            let most = self.g.constant(every);
            // Of a wire that is not laid it is not known how far it runs: that leaves open what the others do not fail.
            let unknown = runs.iter().find(|(_, l, cores)| !lies(l, cores)).filter(|_| far.first().is_none_or(|f| f.1.mm <= every));
            let mm = match far.first() {
                _ if let Some((r, ..)) = unknown => {
                    let zero = self.g.constant(0.0);
                    crate::estimate::marker(self, &r.c, zero, format!("wire '{}' is not laid, and how far it runs is not known", r.name))?
                }
                Some((_, u)) => self.g.constant(u.mm),
                None => {
                    let zero = self.g.constant(0.0);
                    crate::estimate::marker(self, &c, zero, format!("no wire of it has a run to measure{aside}"))?
                }
            };
            let value = self.g.sub(most, mm);
            self.drive_claim(&c, format!("wiring:{asm}/{name}/held"), text, value, vec![("unheld-mm".into(), mm), ("most-mm".into(), most)])?;
        }
        self.building.as_mut().unwrap().asm.wirings.push(Arc::new(solved));
        Ok(())
    }

    /// The density a wire of this make is drawn with, so that it weighs what the make says a metre does: none where it says
    /// nothing. The leads a part comes with weigh nothing beside a mass published for that part, which has them in it.
    fn weighs(&mut self, make: &Make, r: &Run) -> R<Option<(&'static str, Value)>> {
        if make.weight == 0.0 {
            return Ok(None);
        }
        let counted = r.supplied.as_ref().is_some_and(|part| self.mass_is_published(&self.wired_walk(part).1));
        // (One that is flat is drawn as wide and thick as it is. Its radius goes round all of that.)
        let section = make.flat.map_or(std::f64::consts::PI * make.radius * make.radius, |[wide, thick]| wide * thick);
        let per_mm3 = if counted { 0.0 } else { make.weight / 1000.0 / section };
        if !per_mm3.is_finite() {
            return self.wire_err(&r.c, format!("wire '{}' has a weight and size whose density is not finite", r.name));
        }
        let said = crate::sexp::parse(&format!("{per_mm3}g/mm3")).map_err(|m| self.err(&r.c, m.msg))?;
        Ok(Some(("density", self.eval(&said[0], &mut self.arg_env())?)))
    }

    /// Whether a part, or what it is made of, weighs what is published for it.
    fn mass_is_published(&self, child: &str) -> bool {
        if let Some(b) = self.body(child) {
            let known = |f: NodeId| self.published.iter().any(|(k, _)| self.g.var_node(Var::Param(*k as u32)) == Some(f));
            return self.weighed_attrs(b, None).iter().any(|(k, v)| k == "density" && matches!(v, Value::Field(f, _) if known(*f)));
        }
        self.assembly(child).is_some_and(|a| a.mass.is_some() || a.instances.iter().any(|i| self.mass_is_published(&i.child)))
    }

    /// Puts the wires in an order of their own, thickest first and then by where they are, as a builder lays them, and
    /// numbers the holds as those come to them: how they lie does not turn on the order they are written in.
    fn in_order(&mut self, loom: &mut Loom) {
        let place = |me: &Self, r: &Run| -> Vec<f64> {
            // Ordering is fixed for the walk, not a reason to rebuild the
            // drawing at each slider value.
            let at = r.ends.iter().map(|e| e.0).chain(r.loose.iter().map(|l| l.ends[1].0)).flat_map(|f| f.t).map(|n| me.load_eval(n));
            std::iter::once(-r.make.radius).chain(at).collect()
        };
        let mut keyed: Vec<(Vec<f64>, String, Run)> = loom.runs.drain(..).map(|r| (place(self, &r), format!("{}/{}", loom.own[r.own].name, r.name), r)).collect();
        keyed.sort_by(|a, b| a.0.iter().zip(&b.0).map(|(x, y)| x.total_cmp(y)).find(|o| o.is_ne()).unwrap_or_else(|| a.1.cmp(&b.1)));
        loom.runs = keyed.into_iter().map(|k| k.2).collect();
        let mut order: Vec<usize> = Vec::new();
        for h in loom.runs.iter().flat_map(|r| r.holds()) {
            if !order.contains(&h) {
                order.push(h);
            }
        }
        for step in loom.runs.iter_mut().flat_map(|r| &mut r.steps) {
            if let Way::Held(h) = step {
                *h = order.iter().position(|o| o == h).expect("it was met");
            }
        }
        let mut holds: Vec<Option<Holder>> = loom.holds.drain(..).map(Some).collect();
        let mut held: Vec<Option<_>> = loom.held.drain(..).map(Some).collect();
        for h in order {
            loom.holds.extend(holds[h].take());
            loom.held.extend(held[h].take());
        }
    }

    /// Wires that end on one contact lie on each other there, square to the row: two forks under one screw. Those that are
    /// there already, wired `inside` a part, stay where they are.
    fn stacked(&mut self, loom: &mut Loom, gaps: &[f64], inside: &[Inside]) {
        let ends: Vec<(usize, On, V3, f64)> = (0..loom.runs.len()).flat_map(|r| loom.runs[r].on_pins().map(move |(on, radius, spot)| (r, on, spot, radius))).collect();
        let places: Vec<Xf> = ends.iter().map(|(r, on, ..)| *loom.runs[*r].stands(*on)).collect();
        // (One contact stands where another does all through the motion, or is another.)
        let mut left: Vec<usize> = (0..ends.len()).collect();
        while let Some(&k) = left.first() {
            let place = places[k];
            let (here, others): (Vec<usize>, Vec<usize>) = left.into_iter().partition(|&j| j == k || one_spot(&ends[j].2, &ends[k].2) && self.together(&place, &places[j]));
            left = others;
            let up = |me: &Self, p: V3| (0..3).map(|i| (p[i] - me.at_load(place.t[i])) * me.at_load(place.r[i][1])).sum::<f64>();
            let gap = here.iter().map(|&j| gaps[ends[j].0]).fold(0.0, f64::max);
            let on = loom.runs[ends[k].0].contacts(ends[k].1);
            // From where to where those there already lie, with the room they are to have.
            let taken = inside.iter().filter(|w| on.contains(&&w.on)).map(|w| (up(self, w.at), ink_route::stands(w.radius) + 0.5 * gap.max(w.gap)));
            let taken = taken.fold(None, |all: Option<[f64; 2]>, (at, half)| Some(all.map_or([at - half, at + half], |a| [a[0].min(at - half), a[1].max(at + half)])));
            if here.len() < 2 && taken.is_none() {
                continue;
            }
            // Each on the side of where it goes next, so that they do not start by crossing.
            let mut here: Vec<(f64, usize)> = here
                .into_iter()
                .map(|j| {
                    let next = self.goes_next(loom, &ends[j]);
                    (up(self, next), j)
                })
                .collect();
            here.sort_by(|a, b| a.0.total_cmp(&b.0));
            let size = |j: usize| 2.0 * ink_route::stands(ends[j].3) + gap;
            let of = |some: &[(f64, usize)]| some.iter().map(|&(_, j)| size(j)).sum::<f64>();
            let below = here.partition_point(|h| h.0 < 0.0);
            let mut at = taken.map_or(-0.5 * of(&here), |t| t[0] - of(&here[..below]));
            let mut stand = Vec::new();
            for (n, &(_, j)) in here.iter().enumerate() {
                if let Some([_, top]) = taken.filter(|_| n == below) {
                    at = top;
                }
                stand.push((j, at + 0.5 * size(j)));
                at += size(j);
            }
            for (j, up) in stand {
                let mut off = self.identity();
                off.t[1] = self.g.constant(up);
                *loom.runs[ends[j].0].stands(ends[j].1) = self.compose(&off, &place);
            }
        }
    }

    /// The ends of the wires of the parts placed here that are wired inside, of those on a contact that a wire of this loom
    /// is on too: where any other stands is not asked, as that would read it for the one pose the model loads at.
    fn on_contacts(&mut self, loom: &Loom) -> Vec<Inside> {
        let met: HashSet<End> = loom.runs.iter().flat_map(|r| r.on_pins().flat_map(|(on, ..)| r.contacts(on))).cloned().collect();
        let mut out = Vec::new();
        let mut left: Vec<(String, String, Xf)> = self.building.as_ref().unwrap().asm.instances.iter().map(|i| (i.name.clone(), i.child.clone(), i.at)).collect();
        while let Some((path, child, at)) = left.pop() {
            let Some(a) = self.assembly(&child) else { continue };
            let (wirings, instances) = (a.wirings.clone(), a.instances.iter().map(|i| (format!("{path}/{}", i.name), i.child.clone(), i.at)).collect::<Vec<_>>());
            left.extend(instances.into_iter().map(|(name, child, x)| (name, child, self.compose(&x, &at))));
            for w in &wirings {
                for x in &w.wires {
                    let mut ends: Vec<(&End, crate::wiring::Straight, f64)> = Vec::new();
                    for k in 0..2 {
                        if x.loose.iter().all(|l| l.side != k)
                            && let Some(ends_at) = [x.stretches.first(), x.stretches.last()][k].and_then(|s| s.ends)
                        {
                            let own = x.cores.iter().filter_map(|c| c.ends[k].as_ref());
                            ends.extend(own.map(|e| (e, ends_at[k], x.make.radius)));
                        }
                    }
                    for l in &x.loose {
                        let own = x.cores.iter().filter(|c| c.name == l.core).filter_map(|c| c.ends[l.side].as_ref());
                        ends.extend(own.map(|e| (e, (l.at[1], None), l.make.radius)));
                    }
                    for (e, (line, rides), radius) in ends {
                        let on = End { part: format!("{path}/{}", e.part), at: e.at.clone() };
                        if !met.contains(&on) {
                            continue;
                        }
                        let there = rides.map_or(at, |on| self.compose(&on, &at));
                        // (All of its straight is as far up the contact.)
                        let p = line[0];
                        let spot = std::array::from_fn(|i| self.at_load(there.t[i]) + (0..3).map(|j| self.at_load(there.r[i][j]) * p[j]).sum::<f64>());
                        out.push(Inside { on, at: spot, radius, gap: w.clearance.unwrap_or(0.0) });
                    }
                }
            }
        }
        out
    }

    /// Where a wire goes from this end of it, as the model loads: to the next place on its way; a core, to where its jacket ends.
    fn goes_next(&mut self, loom: &Loom, (r, on, ..): &(usize, On, V3, f64)) -> V3 {
        let run = &loom.runs[*r];
        match *on {
            On::Core(k) => run.loose[k].ends[0].0.t.map(|n| self.at_load(n)),
            On::End(k) => self.stops(run, loom, k).first().copied().unwrap_or(run.spots[1 - k]),
        }
    }

    /// The places on a wire's way, from this end of it on, as the model loads.
    fn stops(&mut self, run: &Run, loom: &Loom, k: usize) -> Vec<V3> {
        // (A chain is where the wire comes into it from there, whichever of its clamps is the nearer now.)
        let mut turned = self.ways_in(run, loom).into_iter();
        let at = |t: [NodeId; 3]| t.map(|n| self.at_load(n));
        let stops = run.steps.iter().filter_map(|s| match s {
            Way::Held(h) => Some(loom.holds[*h].stood[0]),
            Way::Through(_, p) => Some(at(*p)),
            Way::Chain(c) => turned.next().map(|turned| at(loom.chains[*c].chain.clamps[turned ^ k].t)),
            Way::Spare(_) | Way::Stretch(_) => None,
        });
        let mut stops: Vec<V3> = stops.collect();
        if k == 1 {
            stops.reverse();
        }
        stops
    }

    /// Four vectors, a frame by its rows as std has it, as numbers.
    fn rows_read(&mut self, at: &Sexp, frame: &Value) -> R<[[f64; 3]; 4]> {
        let mut out = [[0.0; 3]; 4];
        let Value::Vec(rows) = frame else { return Err(self.err(at, "a hold's frame is four vectors")) };
        for (to, row) in out.iter_mut().zip(rows.iter()) {
            let Value::Vec(row) = row else { return Err(self.err(at, "a hold's frame is four vectors")) };
            for (x, v) in to.iter_mut().zip(row.iter()) {
                let f = self.as_field(v.clone(), at)?;
                *x = self.const_of(at, f)?;
            }
        }
        Ok(out)
    }
}

/// The end of a wire of a part that is wired inside: its contact, where it lies there as the model loads, and how far it is
/// kept from others.
struct Inside {
    on: End,
    at: V3,
    radius: f64,
    gap: f64,
}

/// An end of a wire that is on a pin: its own, 0 or 1, or that of one of its loose cores.
#[derive(Clone, Copy)]
enum On {
    End(usize),
    Core(usize),
}

impl Run {
    /// What of it is on pins, how thick that is, and where.
    fn on_pins(&self) -> impl Iterator<Item = (On, f64, V3)> + '_ {
        let own = (0..2).filter(|&k| self.loose.iter().all(|l| l.side != k)).map(|k| (On::End(k), self.make.radius, self.spots[k]));
        own.chain(self.loose.iter().enumerate().map(|(k, l)| (On::Core(k), l.made.0.radius, l.spot)))
    }

    /// The contacts that is on.
    fn contacts(&self, on: On) -> Vec<&End> {
        match on {
            On::End(k) => self.cores.iter().filter_map(|c| c.ends[k].as_ref()).collect(),
            On::Core(k) => vec![&self.loose[k].to],
        }
    }

    /// Where that stands.
    fn stands(&mut self, on: On) -> &mut Xf {
        match on {
            On::End(k) => &mut self.ends[k].0,
            On::Core(k) => &mut self.loose[k].ends[1].0,
        }
    }

    /// The holds it goes through, in order.
    fn holds(&self) -> impl Iterator<Item = usize> + '_ {
        self.steps.iter().filter_map(|s| if let Way::Held(h) = s { Some(*h) } else { None })
    }
}

/// Whether all of a wire lies: its jacket and its cores.
fn lies(l: &Wired, cores: &[Laid]) -> bool {
    l.refused.is_empty() && cores.iter().all(|c| c.refused.is_empty())
}

/// The wirings whose moving stretches are followed together, as they share a hold, a cable chain or a contact, with the most any of them asks to be kept clear:
/// those that ask the most first.
fn groups(loom: &Loom) -> Vec<(f64, Vec<usize>)> {
    let mut of: Vec<usize> = (0..loom.own.len()).collect();
    for (i, a) in loom.runs.iter().enumerate() {
        for b in &loom.runs[..i] {
            let chained = guided::chains_of(&a.steps).any(|h| guided::chains_of(&b.steps).any(|k| k == h));
            let shared = chained || a.holds().any(|h| b.holds().any(|k| k == h)) || a.on_pins().any(|x| b.on_pins().any(|y| one_spot(&x.2, &y.2)));
            let (low, high) = (of[a.own].min(of[b.own]), of[a.own].max(of[b.own]));
            if shared && low != high {
                of.iter_mut().filter(|o| **o == high).for_each(|o| *o = low);
            }
        }
    }
    let mut out: Vec<(f64, Vec<usize>)> = Vec::new();
    for g in 0..of.len() {
        let owns: Vec<usize> = (0..of.len()).filter(|&o| of[o] == g).collect();
        if !owns.is_empty() {
            out.push((owns.iter().filter_map(|&o| loom.own[o].solved.clearance).fold(0.0, f64::max), owns));
        }
    }
    // (Those that ask the same in the order of their first wire.)
    let first = |owns: &[usize]| loom.runs.iter().position(|r| owns.contains(&r.own));
    out.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| first(&a.1).cmp(&first(&b.1))));
    out
}

/// Which pin of `port` this end is.
fn pin_of(port: &Port, end: &End) -> Option<usize> {
    let (_, pin) = end.at.split_once('/')?;
    port.pins.iter().position(|p| p.name == pin)
}

fn row(p: &Port) -> Vec<String> {
    p.pins.iter().map(|x| x.name.clone()).collect()
}

fn same_names(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|n| b.contains(n))
}

/// The solver's words, which are those of the wires std settles by themselves, in the words of a wiring: what it says to
/// write, its author can (`tests::wiring::hints`).
pub(crate) fn said_anew(mut no: InkError) -> InkError {
    const WORDS: [(&str, &str); 16] = [
        ("(tied WIRES MM) or (tied-at WIRES FRAME)", "(tied MM WIRE ...)"),
        ("(tied WIRES MM)", "(tied MM WIRE ...)"),
        ("loose wires", "wires"),
        ("loose wire", "wire"),
        (", or, where that part is what it comes out of, say (out-of SHAPE MM) or (into SHAPE MM)", ", or move its end out of that part: a (port ...) says where a wire leaves"),
        ("say how far from its end it is in there: (out-of SHAPE MM), (into SHAPE MM)", "move its end out of that: a (port ...) says where a wire leaves"),
        ("a longer (length MM),", "a longer (length MM) or (stretch MM), whichever it has,"),
        ("with (via X Y Z)", "through a frame, as a step"),
        ("(via X Y Z)", "a frame it goes through"),
        (
            "a (seat NAME X Y) is off the hold's origin: on a tie mount, whose bridge is 4.6 mm high, Y is that and the wire's radius or more",
            "its (face MM) is too low: the wires begin that far off its frame, and they are in it there",
        ),
        (
            "give it another row, (rows ROW ROW ...), or say (wide MM) where it may hang over",
            "say (wide MM) on that hold, where it may hang over, or hold that wire by a wider one",
        ),
        ("say where a tie stands with (tied-at WIRES FRAME)", "hold them by a part in place of the tie"),
        ("say where it stands instead: (tied-at WIRES FRAME)", "hold them there by a part in place of the tie"),
        ("its clips in order from its first end, each facing the way it goes", "its holds in order from its start, each with its z along the wire"),
        (
            "settle them in several goes, each with the wires before it among its obstacles: (min PARTS (cable-shape RUN))",
            "put some of them in an assembly of their own, with the parts they run on and a (wiring ...) of its own",
        ),
        ("mm) on that port", "mm) on that port, or, where that part is not yours to change, put an end of your own on the wire, (end from|to PART)"),
    ];
    for (from, to) in WORDS {
        no.message = no.message.replace(from, to);
        no.hint = no.hint.map(|h| h.replace(from, to));
    }
    no
}
