//! `(port NAME FRAME (pins NAME ...) ...)` on a part, and the facts about its pins (docs/IR.md, Ports).
use super::*;
use crate::ports::*;

const PORT: &str = "(port NAME FRAME (pins NAME ...) [(pitch MM)] [(rows N MM row-major|column-major)] [(lead MM)] [(seats N)] [(mates PART (crimp PART ... (ways N) (all)))] [(crimp PART ... (ways N) (all))] \
    [(leads [MAKE MM COLOUR ...])] [(takes-wire (mm2 0.2 0.5) (awg 24 20) (over 1.6mm))] [(limit 3A 250V)] [FACT ...]): FRAME the middle of the row(s), +z the way a wire leaves, +x along the row, the first pin at -x; \
    NAME a word, a whole number or a \"3V3\" in quotes, or (pin NAME FRAME) for one off the row, (pin NAME (ring R [Z])) for a circle about the port axis. Without (pins ...) it is one pin. In an assembly, \
    (port NAME (frame-of INSTANCE PORT)) passes on a port of a part inside. `ink spec --section Ports`";

/// The facts about pins, each with how it is written. Inside a port a bare name is its own pin, on the part it is PORT/PIN.
const FACTS: [(&str, &str); 8] = [
    (
        "gives",
        "(gives (+ -) 24V 8.8A [ac|dc] [(trip 10A) or (most 12A)] [(ambient -25degC 1 50degC 1 70degC 0.6 [(when horizontal)])] [(shared)] [(when CONDITION)]): a source, + before -; one voltage or (range 9.6V 12.6V), or 22.2V (nominal \"only the nameplate voltage is known\" 25.2V) with an optional example, never a bound; overloaded it stays off above trip, or feeds up to most for good; ambient, the share of its amps it gives by how warm it is there, at the points its maker gives, and the state of (states ...) it is mounted in for that; where its amps go by the volts on its input, in place of them (range 85V 3.6A 115V 4.5A), with (when (powered in/l in/n)); inside a two-pin port, (gives ?) if + and - are unidentified",
    ),
    (
        "takes",
        "(takes (+ -) 24V 0.2A [ac|dc] [either-way] [alone] [typical] [(peak 0.5A [10ms] [typical])] [(load coil|motor|resistive)] [(when STATE)]): a load, + before -, or either-way; its volts one number or (range 20V 28V), none where it is driven by current; amps that go by the volts (range 9V 6.2A 24V 3A); one for each place of a switch that sets which it takes, (range 90V 132V) ac (when \"115V\"); \
      inside a port, (takes ? 24V 0.2A) where nobody publishes which pin is which",
    ),
    (
        "signal",
        "(signal PIN in|out|both 3.3V [NAME] [(sinks) or (sources)] [(pulled-up [10kohm]), (pulled-down [10kohm]), (can-pull-up) or (no-pull)] [(leakage 5uA)] [(undriven low|high)] [(stands 30V)]): an input may give (range 2V 5V) for a high in place of 3.3V",
    ),
    ("flyback", "(flyback A K) for a diode, (flyback A B clamp) for a transient path from A to B or (flyback A B either-way) for both directions"),
    ("earth", "(earth PIN [origin]): bonded metal, origin where the building's earth comes in"),
    (
        "limit",
        "(limit (PIN ...) 6A [250V] [ac|dc]): what the pins may carry together; inside a port, (limit 3A 250V) is what each contact may, and besides by how warm it is there (limit 16A (range 30degC 16.6A 60degC 14.7A)), or (limit as-wire) for a solid crimp with (takes-wire ...)",
    ),
    (
        "joins",
        "(joins PIN PIN ... [(opens (hold 5A) (trip 10A) [(at 10A 150ms 5s)] 250V ac 150V dc) or (ohms 1100)] [(when CONDITION)]): one piece of copper inside the part, a fuse, a resistor or a contact; \
      what a fuse holds and opens by may go by how warm it is there too, (hold 30A (range 20degC 27A 65degC 23A)); \
      (joins PORT PORT) joins the pins of one name",
    ),
    ("unused", "(unused PIN ...) or (unused PORT): may stay unwired"),
];

const STATES: &str = "(states released pressed), one that reads as a number in quotes, \"24V\": the states a part has, the first being how the machine runs; a contact names one, (joins 11 12 (when released)). Those a (takes ...) names are of a switch that is set before power is on: a wiring says where it stands, (state PART \"24V\")";
const WHEN: &str = "(when released), a state of (states ...); (when (powered a1 a2)) or (unpowered a1 a2), a load of (takes ...); or (when (high enable)) or (low enable), an input of (signal ...). Where there are several, (when jumper-on (powered + -)), all are to hold";

const HOLD: &str = "(hold NAME FRAME (grip 9.2mm) [(face 4.6mm)] [(wide 9.2mm)] [(tie), (tie 1.2mm) or (tie (vec X Y) ...)]): FRAME's z along the wires and its y off the face they lie on; \
    grip, how much of each is held straight; face, how far off FRAME they begin; wide, how wide a row of them may be; tie, a cable tie round them, and round so much \
    under the face, or round these points of FRAME's x and y, where a slot takes it behind them. In an assembly, (hold NAME (frame-of INSTANCE HOLD)) passes on one of a part inside. `ink spec --section Wiring`";

const LEAD: &str = "a lead";
const FACE: &str = "a face";

/// A fact or a `states` as written, and the port it is written in.
pub(super) type Pending = Vec<(Option<usize>, Sexp)>;

/// Whether `head` says what pins do, and is read once every port is known (`Doc::ports_said`).
pub(super) fn is_fact(head: &str) -> bool {
    head == "states" || FACTS.iter().any(|(h, _)| *h == head)
}

fn current(e: &Sexp) -> Option<Current> {
    match e.sym()? {
        "ac" => Some(Current::Ac),
        "dc" => Some(Current::Dc),
        _ => None,
    }
}

/// Volts and amps as a fact says them, in either order.
#[derive(Default)]
struct Amounts {
    volts: Option<[NodeId; 2]>,
    amps: Option<NodeId>,
    /// `(range 9V 6.2A 24V 3A)`: amps by volts.
    curve: Vec<[NodeId; 2]>,
}

impl Doc {
    fn port_err<T>(&self, at: &Sexp, msg: impl Into<String>) -> R<T> {
        Err(self.err_hint(at, msg, Some(PORT.into())))
    }

    fn fact_err<T>(&self, at: &Sexp, head: &str, msg: impl Into<String>) -> R<T> {
        let how = FACTS.iter().find(|(h, _)| *h == head).map_or(STATES, |(_, how)| how);
        Err(self.err_hint(at, msg, Some(how.to_string())))
    }

    /// A pin's name as written, bare or PORT/PIN.
    fn pin_text(&self, e: &Sexp) -> R<String> {
        match &e.k {
            SK::Sym(s) if s == "?" => self.port_err(e, "? is no pin's name: it stands for all of a port's, (takes ? 24V), where nobody publishes which is which"),
            SK::Sym(s) | SK::Str(s) if !s.is_empty() => Ok(s.clone()),
            SK::Num(v, None, _) if v.fract() == 0.0 && *v >= 0.0 && *v < 1e9 => Ok(format!("{v}")),
            SK::Num(_, Some(_), _) => Err(self.err(e, format!("a name that reads as a number with a unit goes in quotes: \"{e}\""))),
            _ => self.port_err(e, format!("expected a pin's name, got {e}")),
        }
    }

    /// The name of a port, a pin, a state or a wire.
    pub(super) fn pin_name(&self, e: &Sexp) -> R<String> {
        let name = self.pin_text(e)?;
        match name.contains('/') {
            true => self.port_err(e, format!("'{name}': a '/' parts a port's name from a pin's, so neither has one")),
            false => Ok(name),
        }
    }

    /// A number of constants and params, in `q`'s unit: over 0, but amps, ohms and a lead may be none.
    fn amount(&mut self, e: &Sexp, q: Quantity, what: &str) -> R<NodeId> {
        let f = self.field_of(e, q, what, &mut self.arg_env())?;
        if self.g.depends_on_spatial_or_t(f) {
            return Err(self.err(e, format!("{what} is a number of constants and params, not a field of x y z or t")));
        }
        let none = matches!(q, Quantity::Current | Quantity::Resistance) || what == LEAD || what == FACE;
        match self.load_value(f) {
            Some(v) if !(v > 0.0 || none && v == 0.0) || v == f64::INFINITY => {
                Err(self.err(e, format!("{what} {} {v}{}", if none { "is not under 0, and is not" } else { "is over 0, not" }, q.unit())))
            }
            _ => Ok(f),
        }
    }

    pub(super) fn count_from_one(&mut self, e: &Sexp, what: &str) -> R<u32> {
        match self.whole(e, &mut self.arg_env(), what)? {
            n if (1.0..=1e6).contains(&n) => Ok(n as u32),
            n => Err(self.err(e, format!("{what} must be from 1, got {n}"))),
        }
    }

    /// The body or assembly `e` names, as an instance's CHILD does.
    pub(super) fn part_named(&self, e: &Sexp) -> R<String> {
        let name = self.path_of(e)?;
        if self.body(&name).is_none() && self.assembly(&name).is_none() {
            return self.port_err(e, format!("no body or assembly named '{name}': import it above this part"));
        }
        Ok(name)
    }

    /// The place of a port, or of a hold, as `(frame NAME FRAME)`, which it also is.
    pub(super) fn port_frame(&self, c: &Sexp) -> R<Sexp> {
        let [_, name, f, ..] = c.list().unwrap() else { return self.port_err(c, "a port, or a hold, has a name and a frame") };
        // (A model's own function may have any of those names, and give the frame.)
        let clause = |h: &str| is_fact(h) || matches!(h, "pins" | "pitch" | "rows" | "lead" | "seats" | "mates" | "crimp" | "leads" | "grip");
        if f.head_args().is_some_and(|(h, _)| clause(h) && self.function(h).is_none()) {
            return Err(self.err(
                c,
                format!(
                    "'{name}' has no FRAME before {f}: say where it is and which way a wire leaves, ({} {name} (at (rot-y 90) (move 10 0 3)) {f} ...)",
                    c.head_args().unwrap().0
                ),
            ));
        }
        let sym = |s: String| Sexp::new(SK::Sym(s), name.line, name.col);
        Ok(Sexp { k: SK::List([sym("frame".into()), sym(self.pin_name(name)?), f.clone()].into()), ..c.clone() })
    }

    /// `(port ...)`, its FRAME read as `at`. What it says its pins do is left in `pending`.
    pub(super) fn port_clause(&mut self, c: &Sexp, at: Xf, index: usize, pending: &mut Pending) -> R<Port> {
        let [_, name, _, options @ ..] = c.list().unwrap() else { unreachable!("port_frame read it") };
        let name = self.pin_name(name)?;
        let (mut said, mut pins) = (Vec::new(), None);
        let (mut pitch, mut rows, mut lead, mut seats, mut mates, mut crimp, mut leads, mut takes_wire) = (None, None, None, 1, None, None, None, None);
        let (mut unknown_leads, mut as_wire) = (false, false);
        let mut termination = Termination::default();
        for o in options {
            let Some((head, args)) = o.head_args() else { return self.port_err(o, format!("'{o}' is no part of a port")) };
            let wire_limit = head == "limit" && matches!(args, [a] if a.sym() == Some("as-wire"));
            if is_fact(head) && !wire_limit {
                pending.push((Some(index), o.clone()));
                continue;
            }
            if said.contains(&head) {
                return self.port_err(o, format!("port '{name}' has more than one ({head} ...)"));
            }
            said.push(head);
            match (head, args) {
                ("pins", [_, ..]) => pins = Some(self.expand_for(args)?),
                ("pitch", [mm]) => pitch = Some((self.amount(mm, Quantity::Length, "a pitch")?, o)),
                ("rows", [n, mm, order]) => {
                    let by_row = match order.sym() {
                        Some("row-major") => true,
                        Some("column-major") => false,
                        _ => return self.port_err(order, "the order pins fill the rows in is row-major or column-major"),
                    };
                    rows = Some((self.count_from_one(n, "a number of rows")? as usize, self.amount(mm, Quantity::Length, "the rows' distance")?, by_row, o));
                }
                ("lead", [mm]) => lead = Some(self.amount(mm, Quantity::Length, LEAD)?),
                ("seats", [n]) => seats = self.count_from_one(n, "seats")?,
                ("mates", [part, more @ ..]) => mates = Some(self.mates(part, more)?),
                ("crimp", args) => crimp = Some(self.crimps(o, args)?),
                ("limit", _) if wire_limit => as_wire = true,
                ("leads", []) => unknown_leads = true,
                ("leads", [make, more @ ..]) => {
                    let (mm, colors) = match more {
                        [mm, colors @ ..] if !matches!(mm.k, SK::Str(_)) => (Some(mm), colors),
                        colors => (None, colors),
                    };
                    let value = self.eval(make, &mut self.arg_env())?;
                    if !matches!(value, Value::Vec(_)) {
                        return self.port_err(make, format!("leads are of a make, such as (pvc-wire 22), not a {}", value.kind()));
                    }
                    let length = mm.map(|mm| self.amount(mm, Quantity::Length, "the leads' length")).transpose()?;
                    let mut named = Vec::new();
                    for c in colors {
                        let SK::Str(color) = &c.k else { return self.port_err(c, format!("a lead's colour is \"red\" or \"#RRGGBB\", not {c}")) };
                        self.wire_color(c, &Value::Str(color.clone()))?;
                        named.push(color.clone());
                    }
                    leads = Some(Leads { make: value, length, colors: named });
                }
                ("takes-wire", [_, ..]) if takes_wire.is_none() && termination.strip.is_none() && termination.ferrule.is_none() => {
                    takes_wire = self.takes_wires(o, args, &mut termination)?;
                }
                _ => return self.port_err(o, format!("bad ({head} ...) in port '{name}'")),
            }
        }
        let pins = match pins {
            Some(pins) => self.port_pins(c, &name, &at, &pins, pitch, rows)?,
            None => match pitch.map(|p| p.1).or(rows.map(|r| r.3)) {
                Some(o) => return self.port_err(o, format!("port '{name}' says how its pins stand, and no (pins ...)")),
                None => vec![PortPin { ring: None, name: name.clone(), at, of: None, on: self.written_on(None) }],
            },
        };
        if let Some(l) = leads.as_ref().filter(|l| !l.colors.is_empty() && l.colors.len() != pins.len()) {
            return self.port_err(c, format!("port '{name}' has {} pins and {} colours of leads: one for each, in the pins' order", pins.len(), l.colors.len()));
        }
        if as_wire && takes_wire.is_none() {
            return self.port_err(c, "(limit as-wire) needs (takes-wire ...) on the same port");
        }
        let fixed = unknown_leads || leads.is_some();
        if unknown_leads && mates.is_some() || fixed && (as_wire || crimp.is_some()) {
            return self.port_err(c, "fixed leads do not take a mate or a crimp at the part");
        }
        // (Else a wire that fits the housing would pass though no contact of it takes the wire.)
        if as_wire && (crimp.is_some() || mates.is_some()) {
            return self.port_err(c, "(limit as-wire) is for a barrel crimped on the wire itself: on a port with (crimp ...) or (mates ...) the wire goes in another part's contact, so say it on that contact");
        }
        Ok(Port { name, at, pins, lead, seats, mates, leads, unknown_leads, as_wire, takes_wire, termination, crimp })
    }

    /// `(takes-wire ...)`: what one contact takes, or `(contact ...)` for each that goes there. The strip and the ferrules are the port's.
    fn takes_wires(&mut self, o: &Sexp, args: &[Sexp], terminal: &mut Termination) -> R<Option<Vec<TakesWire>>> {
        let contact = |a: &Sexp| matches!(a.head_args(), Some(("contact", _)));
        let (contacts, port): (Vec<_>, Vec<_>) = args.iter().cloned().partition(contact);
        if contacts.is_empty() {
            return Ok(self.takes_wire(o, args, terminal)?.map(|t| vec![t]));
        }
        if let Some(size) = port.iter().find(|a| !matches!(a.head_args(), Some(("strip" | "ferrules", _)))) {
            return self.port_err(size, "beside (contact ...) stand only (strip ...) and (ferrules ...): a size is of one contact, inside it");
        }
        if !port.is_empty() {
            self.takes_wire(o, &port, terminal)?;
        }
        let mut choices = Vec::new();
        for a in &contacts {
            let mut own = Termination::default();
            let takes = self.takes_wire(a, a.head_args().unwrap().1, &mut own)?;
            let (Some(takes), None, None) = (takes, own.strip, own.ferrule) else {
                return self.port_err(a, "a (contact ...) says its (mm2 ...), (awg ...) and (over ...); (strip ...) and (ferrules ...) are the port's, beside it");
            };
            choices.push(takes);
        }
        Ok(Some(choices))
    }

    /// `(takes-wire (mm2 LEAST MOST) ... (awg THIN THICK) ... [(over [LEAST] MOST)])`: areas, gauges or both, as the maker prints them.
    fn takes_wire(&mut self, o: &Sexp, args: &[Sexp], terminal: &mut Termination) -> R<Option<TakesWire>> {
        const SAYS: &str = "the wire a contact takes is as its maker prints it, from the least to the most: (takes-wire (mm2 0.2 0.5) (awg 24 20) (over 1.6mm)), \
            (strip 6mm 7mm) or (strip 6mm (most 7mm)), (ferrules no) or (ferrules not-advised), the thickest alone where it prints no thinnest, (mm2 6), and over its insulation the most, or the least and the most";
        let mut takes = TakesWire { mm2: Vec::new(), awg: Vec::new(), over: None };
        for a in args {
            let mut size = |n: &Sexp, q, what| {
                let f = self.amount(n, q, what)?;
                self.const_of(n, f)
            };
            let range = match a.head_args() {
                Some(("strip", [first @ .., last])) if first.len() <= 1 && terminal.strip.is_none() => {
                    let last = match last.head_args() {
                        Some(("most", [n])) => {
                            terminal.maximum = true;
                            n
                        }
                        _ => last,
                    };
                    let what = "a terminal's strip length";
                    let hi = self.amount(last, Quantity::Length, what)?;
                    terminal.longest = self.g.real_value(hi).and_then(|e| e.ratio);
                    let hi = self.const_of(last, hi)?;
                    let lo = match first {
                        [n] => {
                            let f = self.amount(n, Quantity::Length, what)?;
                            self.const_of(n, f)?
                        }
                        _ if terminal.maximum => 0.,
                        _ => hi,
                    };
                    *terminal.strip.insert([lo, hi])
                }
                Some(("ferrules", [how])) if terminal.ferrule.is_none() => {
                    terminal.ferrule = Some(match how.sym() {
                        Some("no") => Ferrule::Forbidden,
                        Some("not-advised") => Ferrule::Discouraged,
                        _ => return self.port_err(a, SAYS),
                    });
                    continue;
                }
                Some(("mm2", [least @ .., most])) if least.len() < 2 => {
                    let least = least.first().map_or(Ok(0.0), |n| size(n, Quantity::Area, "a conductor's area"))?;
                    takes.mm2.push([least, size(most, Quantity::Area, "a conductor's area")?]);
                    takes.mm2[takes.mm2.len() - 1]
                }
                Some(("awg", [thin @ .., thick])) if thin.len() < 2 => {
                    let mut gauge = |n| self.whole(n, &mut self.arg_env(), "a gauge");
                    takes.awg.push([thin.first().map_or(Ok(f64::INFINITY), &mut gauge)?, gauge(thick)?]);
                    let [thin, thick] = takes.awg[takes.awg.len() - 1];
                    [-thin, -thick]
                }
                Some(("over", [least @ .., most])) if least.len() < 2 && takes.over.is_none() => {
                    let what = "a wire's size over its insulation";
                    let least = least.first().map_or(Ok(0.0), |n| size(n, Quantity::Length, what))?;
                    *takes.over.insert([least, size(most, Quantity::Length, what)?])
                }
                _ => return self.port_err(a, SAYS),
            };
            if range[0] > range[1] {
                return self.port_err(a, SAYS);
            }
        }
        if takes.mm2.is_empty() && takes.awg.is_empty() {
            if takes.over.is_some() || terminal.strip.is_none() && terminal.ferrule.is_none() {
                return self.port_err(o, SAYS);
            }
            return Ok(None);
        }
        Ok(Some(takes))
    }

    fn port_pins(&mut self, c: &Sexp, port: &str, at: &Xf, written: &[Sexp], pitch: Option<(NodeId, &Sexp)>, rows: Option<(usize, NodeId, bool, &Sexp)>) -> R<Vec<PortPin>> {
        let mut pins: Vec<PortPin> = Vec::new();
        let mut row = Vec::new();
        for p in written {
            let mut ring = None;
            let (name, own) = match p.head_args() {
                Some(("pin", [name, f])) => {
                    if let Some(b) = &mut self.building {
                        b.read.clear();
                    }
                    let at = if let Some(("ring", args)) = f.head_args() {
                        let ([r] | [r, _]) = args else {
                            return self.port_err(f, "a round contact is (ring RADIUS [Z])");
                        };
                        ring = Some(self.amount(r, Quantity::Length, "a ring radius")?);
                        let mut local = self.identity();
                        if let [_, z] = args {
                            local.t[2] = self.field_of(z, Quantity::Length, "a ring's axial position", &mut self.arg_env())?;
                        }
                        self.compose(&local, at)
                    } else {
                        self.frame_value(f, &mut self.arg_env(), "a pin's FRAME")?
                    };
                    let read = self.building.as_mut().map(|b| std::mem::take(&mut b.read));
                    (self.pin_name(name)?, Some((at, self.written_on(Some(read.unwrap_or_default())))))
                }
                Some(_) => return self.port_err(p, format!("bad pin {p}: a name, or (pin NAME FRAME)")),
                None => (self.pin_name(p)?, None),
            };
            if pins.iter().any(|p| p.name == name) {
                return self.port_err(p, format!("port '{port}' has two pins '{name}'"));
            }
            if own.is_none() {
                row.push(pins.len());
            }
            let (at, on) = own.unwrap_or_else(|| (*at, self.written_on(None)));
            pins.push(PortPin { ring, name, at, of: None, on });
        }
        if pins.is_empty() {
            return self.port_err(c, format!("port '{port}' has a (pins ...) that names none"));
        }
        let (n, apart, by_row) = rows.map_or((1, None, true), |(n, mm, by_row, _)| (n, Some(mm), by_row));
        if row.len() % n != 0 {
            return self.port_err(rows.unwrap().3, format!("the {} pins of port '{port}' do not fill {n} rows", row.len()));
        }
        let long = row.len() / n;
        if long > 1 && pitch.is_none() {
            return self.port_err(&written[0], format!("port '{port}' has {long} pins in a row: say how far apart, (pitch 2.54mm)"));
        }
        for (k, &pin) in row.iter().enumerate() {
            let (i, j) = if by_row { (k % long, k / long) } else { (k / n, k % n) };
            let mut place = self.identity();
            for (axis, (step, count), mm) in [(0, (i, long), pitch.map(|p| p.0)), (1, (j, n), apart)] {
                if let (Some(mm), true) = (mm, count > 1) {
                    let steps = self.g.constant(step as f64 - (count - 1) as f64 / 2.0);
                    place.t[axis] = self.g.mul(steps, mm);
                }
            }
            pins[pin].at = self.compose(&place, at);
        }
        Ok(pins)
    }

    fn mates(&mut self, part: &Sexp, more: &[Sexp]) -> R<Mates> {
        let part = self.part_named(part)?;
        let crimp = match more {
            [] => None,
            [o] => match o.head_args() {
                Some(("crimp", args)) => Some(self.crimps(o, args)?),
                _ => return self.port_err(o, format!("what goes on a port says its crimp, (crimp PART (ways 2)), not {o}")),
            },
            [_, o, ..] => return self.port_err(o, "one crimp for a port"),
        };
        Ok(Mates { part, crimp })
    }

    /// `(crimp PART ... [(ways N)] [(all)])`.
    fn crimps(&mut self, o: &Sexp, args: &[Sexp]) -> R<Crimp> {
        let (mut parts, mut ways, mut all): (Vec<String>, _, _) = (Vec::new(), None, false);
        for a in args {
            match a.head_args() {
                Some(("ways", [n])) if ways.is_none() => ways = Some(self.count_from_one(n, "ways")?),
                Some(("all", [])) if !all => all = true,
                Some(_) => return self.port_err(a, format!("a crimp says how many wires it takes, (ways 2), and (all) where its maker has no other for this, not {a}")),
                None => parts.push(self.part_named(a)?),
            }
        }
        match parts.is_empty() {
            true => self.port_err(o, "a crimp is a contact, or those that the wire picks from: (crimp PART ... (ways 2) (all))"),
            false => Ok(Crimp { parts, ways: ways.unwrap_or(1), all }),
        }
    }

    /// The part `(frame-of INSTANCE THERE)` reads, by its path and what it is, and THERE.
    pub(super) fn passed_from(&self, f: &Sexp) -> Option<(String, String, String)> {
        let ("frame-of", [path, there]) = f.head_args()? else { return None };
        let there = there.sym()?;
        if self.scoped("frame-of").is_some() {
            return None;
        }
        // In a body, another part by its own name.
        let Some(building) = &self.building else {
            let part = self.path_of(path).ok()?;
            return (self.body(&part).is_some() || self.assembly(&part).is_some()).then(|| (part.clone(), part, there.into()));
        };
        let path = path.sym()?;
        let mut child = building.asm.name.clone();
        for step in path.split('/') {
            let asm = self.building.as_ref().map(|b| &b.asm).filter(|a| a.name == child).or(self.assembly(&child))?;
            child = asm.instances.iter().find(|i| i.name == step)?.child.clone();
        }
        Some((path.into(), child, there.into()))
    }

    /// The very part inside that a pin is written on, by name through every frame and port between: what its own FRAME `read`,
    /// or else what the port just placed did. None where that is no one part.
    fn written_on(&self, read: Option<Vec<String>>) -> Option<String> {
        let read = read.or_else(|| Some(self.building.as_ref()?.asm.frame_on.last()?.1.clone()))?;
        read.first().filter(|one| read.iter().all(|r| r == *one)).cloned()
    }

    /// `(hold NAME FRAME (grip MM) ...)`, its FRAME read as `at`; or in an assembly one of a part inside, passed on.
    pub(super) fn hold_clause(&mut self, c: &Sexp, at: Xf) -> R<Hold> {
        let [_, name, f, options @ ..] = c.list().unwrap() else { unreachable!("port_frame read it") };
        let name = self.pin_name(name)?;
        let bad = |me: &Self, o: &Sexp, what: String| Err(me.err_hint(o, what, Some(HOLD.into())));
        if options.is_empty()
            && let Some((_, child, there)) = self.passed_from(f)
            && let Some(inside) = self.part_places(&child).and_then(|(_, p)| p.holds.iter().find(|h| h.name == there))
        {
            return Ok(Hold { name, at, ..inside.clone() });
        }
        let (mut grip, mut face, mut wide, mut tie) = (None, None, None, None);
        for o in options {
            let twice = match o.head_args() {
                Some(("grip", [mm])) => grip.replace(self.amount(mm, Quantity::Length, "a grip")?).is_some(),
                Some(("face", [mm])) => face.replace(self.amount(mm, Quantity::Length, FACE)?).is_some(),
                Some(("wide", [mm])) => wide.replace(self.amount(mm, Quantity::Length, "how wide a row is")?).is_some(),
                Some(("tie", round)) => tie.replace(self.tie_round(round)?).is_some(),
                _ => return bad(self, o, format!("'{o}' is no part of hold '{name}'")),
            };
            if twice {
                return bad(self, o, format!("hold '{name}' says that twice"));
            }
        }
        let Some(grip) = grip else { return bad(self, c, format!("hold '{name}' does not say how much of a wire it holds straight")) };
        if tie.as_ref().is_some_and(|t| t.under.is_some()) && (face.is_none() || wide.is_none()) {
            return bad(self, c, format!("the tie of hold '{name}' goes round what is under its face: say the (face MM) and how (wide MM) it is"));
        }
        Ok(Hold { name, at, grip, face, wide, tie })
    }

    /// What `(tie ...)` goes round besides the wires: nothing, so much under the face, or points.
    fn tie_round(&mut self, args: &[Sexp]) -> R<Tie> {
        let mut out = Tie::default();
        for a in args {
            let points = match self.eval(a, &mut self.arg_env())? {
                Value::Vec(v) if v.iter().all(|p| matches!(p, Value::Vec(_))) => v.iter().cloned().collect(),
                v @ Value::Vec(_) => vec![v],
                _ if args.len() == 1 => {
                    out.under = Some(self.amount(a, Quantity::Length, "what a tie goes round")?);
                    continue;
                }
                _ => return Err(self.err_hint(a, format!("'{a}' is no point (vec X Y) a tie goes round"), Some(HOLD.into()))),
            };
            for p in points {
                let mut xy = match &p {
                    Value::Vec(p) if p.len() == 2 => [p[0].clone(), p[1].clone()],
                    _ => return Err(self.err_hint(a, "a point a tie goes round is (vec X Y), in the hold's own x and y", Some(HOLD.into()))),
                };
                for v in &mut xy {
                    self.fits(v, a, Quantity::Length, "a point a tie goes round")?;
                }
                let [x, y] = xy;
                out.round.push([self.as_field(x, a)?, self.as_field(y, a)?]);
            }
        }
        Ok(out)
    }

    /// The pin (or frame) `at` of the part at `path` in `root`, and what each part on the way in calls it that only passes it
    /// on: the last says what it is.
    fn pin_inside(&self, root: &str, path: &str, at: &str) -> Vec<(String, String)> {
        let (mut path, mut at) = (path.to_string(), at.to_string());
        let mut way = Vec::new();
        loop {
            let of = self.part_at(root, &path).and_then(|child| {
                let (port, pin) = at.split_once('/')?;
                self.part_places(child)?.1.port(port)?.pins.iter().find(|p| p.name == pin)?.of.clone()
            });
            way.push((path.clone(), at));
            let Some((inside, there)) = of else { return way };
            path = if path.is_empty() { inside } else { format!("{path}/{inside}") };
            at = there;
        }
    }

    /// What the instance at `path` in `root` is of.
    pub fn part_at<'a>(&'a self, root: &'a str, path: &str) -> Option<&'a str> {
        path.split('/').filter(|s| !s.is_empty()).try_fold(root, |child, step| Some(&*self.assembly(child)?.instances.iter().find(|i| i.name == step)?.child))
    }

    /// `ports`, each of `from` a (PORT, (PART, ITS PORT)) taken from a part the body is drawn over, with what that part says of
    /// them, and each part inside it: every one of its own pins alone, two of one kind being two.
    pub(super) fn facts_passed_on(&self, mut ports: Ports, from: &[(usize, (String, String))]) -> Ports {
        // Each pin here by the part and the pin it is there, and the parts that say something of it.
        type There = (String, (String, String));
        let mut pins: Vec<(There, Pin)> = Vec::new();
        let mut parts: Vec<(&String, String)> = Vec::new();
        for (own, (root, port)) in from {
            for (k, pin) in ports.ports[*own].pins.iter().enumerate() {
                let way = self.pin_inside(root, "", &format!("{port}/{}", pin.name));
                pins.extend(way.last().map(|last| ((root.clone(), last.clone()), (*own, k))));
                for (path, _) in way {
                    if !parts.iter().any(|(r, p)| *r == root && *p == path) {
                        parts.push((root, path));
                    }
                }
            }
        }
        let said: Vec<(&String, String, &Ports)> =
            parts.into_iter().filter_map(|(root, path)| Some((root, path.clone(), self.part_places(self.part_at(root, &path)?)?.1))).collect();
        // Two that have a state of one name are each in their own: it is said with the part's path.
        let own_states = ports.states.clone();
        for (k, (root, path, theirs)) in said.iter().enumerate() {
            let named = |list: &[String]| -> Vec<String> {
                let taken = |other: &[String]| other.iter().any(|s| list.contains(s));
                let two = said.iter().enumerate().any(|(o, (.., p))| o != k && p.states.iter().any(|s| taken(s)));
                let own = own_states.iter().any(|s| s == list);
                match !own && (two || own_states.iter().any(|s| taken(s))) {
                    true => list.iter().map(|s| [root.as_str(), path, s].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/")).collect(),
                    false => list.to_vec(),
                }
            };
            let states: Vec<(&Vec<String>, Vec<String>)> = theirs.states.iter().map(|s| (s, named(s))).collect();
            let state = |s: &String| states.iter().find_map(|(old, new)| old.iter().position(|o| o == s).map(|k| new[k].clone())).unwrap_or_else(|| s.clone());
            let here = |&(port, pin): &Pin| {
                let (port, pin) = (&theirs.ports[port].name, &theirs.ports[port].pins[pin].name);
                let there = (root.to_string(), self.pin_inside(root, path, &format!("{port}/{pin}")).pop()?);
                pins.iter().find(|p| p.0 == there).map(|p| p.1)
            };
            for f in &theirs.facts {
                let Some(says) = f.says.on(&here, &state, theirs) else { continue };
                if !ports.facts.iter().any(|f| f.says == says) {
                    ports.facts.push(Fact { says, ..f.clone() });
                }
            }
            for (_, new) in states {
                if !ports.states.contains(&new) {
                    ports.states.push(new);
                }
            }
        }
        ports
    }

    /// The port of another part that a body's `(port NAME (frame-of PART PORT))` is.
    pub(super) fn drawn_from(&self, c: &Sexp) -> Option<(String, String)> {
        let (_, part, port) = self.passed_from(&c.list()?[2])?;
        self.part_places(&part)?.1.port(&port)?;
        Some((part, port))
    }

    /// A port that names a part's own port where that part is no instance: it would be a plain frame, its pins lost.
    fn unplaced(&self, name: &Sexp, f: &Sexp) -> R<()> {
        let (Some(("frame-of", [part, there])), Some(building), None) = (f.head_args(), &self.building, self.scoped("frame-of")) else { return Ok(()) };
        let (Ok(of), Some(there)) = (self.path_of(part), there.sym()) else { return Ok(()) };
        if self.part_places(&of).is_none_or(|(_, p)| p.port(there.split('/').next().unwrap_or_default()).is_none()) {
            return Ok(());
        }
        let placed = building.asm.instances.iter().find(|i| i.child == of).map(|i| i.name.as_str());
        let write = format!("(port {name} (frame-of {} {there}))", placed.unwrap_or("NAME"));
        let first = if placed.is_none() { format!("(instance NAME {part}), and then ") } else { String::new() };
        self.port_err(f, format!("'{part}' is a part and no instance placed above: its port is passed on from where it is placed, {first}{write}"))
    }

    /// `(port NAME (frame-of INSTANCE THERE))` with nothing more: the port, pin or frame THERE of a part inside, passed on.
    pub(super) fn port_passed_on(&mut self, c: &Sexp, at: &Xf) -> R<Option<Port>> {
        let [_, name, f, options @ ..] = c.list().unwrap() else { return Ok(None) };
        let Some((path, child, there)) = self.passed_from(f) else { return self.unplaced(name, f).map(|_| None) };
        let Some((_, inside)) = self.part_places(&child) else { return Ok(None) };
        let (port, pin) = there.split_once('/').map_or((there.as_str(), None), |(port, pin)| (port, Some(pin)));
        let whole = inside.port(port).cloned();
        if let (Some(_), [o, ..]) = (&whole, options) {
            return self.port_err(o, format!("'{port}' is a port of '{path}', which says what it is: (port {name} {f}) passes it on, and says no more"));
        }
        if !options.is_empty() {
            return Ok(None);
        }
        if let (true, Some(_), None) = (pin.is_some(), &whole, &self.building) {
            return self.port_err(f, format!("a body takes a whole port of another part, with all that is said of it: (port {port} (frame-of {path} {port}))"));
        }
        let name = self.pin_name(name)?;
        // An assembly holds that very part; a body is only drawn as it is.
        let inside_it = self.building.is_some();
        let of = |there: String| inside_it.then(|| (path.clone(), there));
        Ok(Some(match (whole, pin) {
            (Some(p), None) => {
                let inst = if inside_it { self.frame_of(&path, None).map_err(|m| self.err(f, m))?.0 } else { self.identity() };
                let mut pins = Vec::with_capacity(p.pins.len());
                for pin in p.pins {
                    let there = format!("{port}/{}", pin.name);
                    pins.push(PortPin { ring: pin.ring, name: pin.name, at: self.compose(&pin.at, &inst), of: of(there), on: None });
                }
                Port { name, at: *at, pins, ..p }
            }
            // It is that very pin: what goes on it, and its own lead.
            (Some(p), Some(pin)) => {
                let k = p.pins.iter().position(|x| x.name == pin);
                let leads = p.leads.map(|l| Leads { colors: k.and_then(|k| l.colors.get(k).cloned()).into_iter().collect(), ..l });
                Port { pins: vec![PortPin { ring: k.and_then(|i| p.pins[i].ring), name: name.clone(), at: *at, of: of(there.clone()), on: None }], name, at: *at, leads, ..p }
            }
            (None, _) => Port {
                pins: vec![PortPin { ring: None, name: name.clone(), at: *at, of: of(there.clone()), on: None }],
                name,
                at: *at,
                lead: None,
                seats: 1,
                mates: None,
                leads: None,
                unknown_leads: false,
                as_wire: false,
                takes_wire: None,
                termination: Termination::default(),
                crimp: None,
            },
        }))
    }

    /// What `pending` says of `ports`, every one of the part's.
    pub(super) fn ports_said(&mut self, at: &Sexp, frames: &[(String, Xf)], ports: Vec<Port>, pending: Pending) -> R<Ports> {
        for (p, pin) in ports.iter().flat_map(|p| p.pins.iter().map(move |pin| (p, pin))) {
            let both = format!("{}/{}", p.name, pin.name);
            if frames.iter().any(|(f, _)| *f == both) {
                return self.port_err(at, format!("'{both}' is a frame, and a pin of port '{}': one name for two places", p.name));
            }
        }
        let mut out = Ports { ports, ..Ports::default() };
        for (_, c) in pending.iter().filter(|(_, c)| c.head_args().is_some_and(|(h, _)| h == "states")) {
            let names = c.list().unwrap()[1..].iter().map(|s| self.pin_name(s)).collect::<R<Vec<_>>>()?;
            if names.len() < 2 {
                return self.fact_err(c, "states", "a part has two states or more");
            }
            if let Some(twice) = names.iter().enumerate().find(|(i, n)| names[..*i].contains(n) || out.states.iter().flatten().any(|o| o == *n)) {
                return self.fact_err(c, "states", format!("two states named '{}'", twice.1));
            }
            out.states.push(names);
        }
        let mut whens = Vec::new();
        for (own, c) in &pending {
            let (head, args) = c.head_args().unwrap();
            if head == "states" {
                continue;
            }
            let args = self.expand_for(args)?;
            for says in self.fact_said(c, head, &args, *own, &out, &mut whens)? {
                out.facts.push(Fact { says, file: self.file.clone(), line: c.line });
            }
        }
        for (when, at) in whens {
            self.when_stands(&when, &out, &at)?;
        }
        self.settings_stand(at, &out)?;
        self.ways_in_stand(at, &out)?;
        Ok(out)
    }

    /// A switch that sets what a part takes is asked for before power is on: it says for each of its places what is taken there, and does nothing else.
    fn settings_stand(&self, at: &Sexp, said: &Ports) -> R<()> {
        let bad = |line: u32, what: String| Err(self.err_hint(&Sexp { line, ..at.clone() }, what, Some(STATES.into())));
        let same = |a: &[Pin], b: &[Pin]| a.len() == b.len() && a.iter().all(|p| b.contains(p));
        for f in &said.facts {
            let Says::Takes { pins, when, .. } = &f.says else { continue };
            let [When::State(state)] = &when[..] else { continue };
            let places = said.states.iter().find(|s| s.contains(state)).expect("it is a state of the part");
            let of = |w: &[When]| w.iter().find_map(|w| if let When::State(s) = w { places.contains(s).then(|| s.clone()) } else { None });
            let mut taken = Vec::new();
            for o in &said.facts {
                match &o.says {
                    Says::Takes { pins: on, when, .. } if same(on, pins) => match of(when) {
                        Some(place) => taken.push(place),
                        None => {
                            return bad(
                                o.line,
                                format!(
                                    "({}) is taken at a place of a switch, (when {state}), and here at none: say for each (takes ...) on those pins at which of {}",
                                    said.list(pins),
                                    places.join(", ")
                                ),
                            );
                        }
                    },
                    Says::Gives { when, .. } | Says::Joins { when, .. } if of(when).is_some() => {
                        return bad(
                            o.line,
                            format!(
                                "'{}' is a place of the switch that sets what ({}) takes: that is set before power is on, and opens, closes or feeds nothing else",
                                of(when).unwrap(),
                                said.list(pins)
                            ),
                        );
                    }
                    _ => {}
                }
            }
            if let Some(none) = places.iter().find(|p| !taken.contains(p)) {
                return bad(
                    f.line,
                    format!("({}) is taken at '{state}', and nothing says what is taken at '{none}', another place of that switch: say a (takes ...) for each", said.list(pins)),
                );
            }
        }
        Ok(())
    }

    /// `alone` is said of each way into a part of which one may be fed at a time, by each of its ratings: of one way only, it says nothing.
    fn ways_in_stand(&self, at: &Sexp, said: &Ports) -> R<()> {
        let taken: Vec<(&Fact, &[Pin], bool)> =
            said.facts.iter().filter_map(|f| if let Says::Takes { pins, alone, .. } = &f.says { Some((f, &pins[..], *alone)) } else { None }).collect();
        let same = |a: &[Pin], b: &[Pin]| a.len() == b.len() && a.iter().all(|p| b.contains(p));
        for (f, pins, _) in taken.iter().filter(|t| t.2) {
            let what = if let Some((other, ..)) = taken.iter().find(|t| !t.2 && same(t.1, pins)) {
                let (line, other) = (f.line, other.line);
                format!("({}) is taken alone on line {line} and not on line {other}, at another of its ratings: say alone on both, or on neither", said.list(pins))
            } else if !taken.iter().any(|t| t.2 && !same(t.1, pins)) {
                format!("({}) is taken alone, and no other way into the part is: say alone on each (takes ...) of which one may be fed at a time", said.list(pins))
            } else {
                continue;
            };
            return Err(self.err(&Sexp { line: f.line, ..at.clone() }, what));
        }
        Ok(())
    }

    /// The pins `e` names: one, or all of a port's. A bare name in port `own` is its own pin.
    fn pins_named(&self, e: &Sexp, own: Option<usize>, said: &Ports) -> R<Vec<Pin>> {
        let written = self.pin_text(e)?;
        let port = |name: &str| said.ports.iter().position(|p| p.name == name);
        let pin = |k: usize, name: &str| match said.ports[k].pins.iter().position(|p| p.name == name) {
            Some(i) => Ok(vec![(k, i)]),
            None => {
                let pins = said.ports[k].pins.iter().map(|p| p.name.as_str());
                self.port_err(e, format!("port '{}' has no pin '{name}'. {}", said.ports[k].name, choices(name, "Its pins", pins)))
            }
        };
        let (at, name) = written.split_once('/').map_or((written.as_str(), None), |(at, name)| (at, Some(name)));
        match (own, name, port(at)) {
            (Some(k), None, _) => pin(k, at),
            (_, Some(name), Some(k)) => pin(k, name),
            (None, None, Some(k)) => Ok((0..said.ports[k].pins.len()).map(|i| (k, i)).collect()),
            (_, _, None) => {
                let within = said.ports.iter().find(|p| name.is_none() && p.pins.iter().any(|x| x.name == at));
                let hint =
                    within.map_or_else(|| choices(at, "Its ports", said.ports.iter().map(|p| p.name.as_str())), |p| format!("on the part a pin is PORT/PIN: {}/{at}", p.name));
                // (Of a part placed here its wiring says it.)
                let placed = self.building.as_ref().is_some_and(|b| b.asm.instances.iter().any(|i| i.name == at));
                let hint = if placed {
                    format!("'{at}' is a part placed here: what stays bare of it, and how it stands, is said in a wiring, (wiring NAME (unused {written}))")
                } else {
                    hint
                };
                self.port_err(e, format!("the part has no port '{at}'. {hint}"))
            }
        }
    }

    fn pin_named(&self, e: &Sexp, own: Option<usize>, said: &Ports) -> R<Pin> {
        match self.pins_named(e, own, said)?[..] {
            [pin] => Ok(pin),
            _ => self.port_err(e, format!("'{e}' is a port of several pins: name one, {e}/PIN")),
        }
    }

    /// The pins of `(PIN ...)`, or of a port by its name, each once.
    fn pin_set(&self, e: &Sexp, own: Option<usize>, said: &Ports) -> R<Vec<Pin>> {
        self.pins_each(e, e.list().unwrap_or(std::slice::from_ref(e)), own, said)
    }

    fn pins_each(&self, at: &Sexp, written: &[Sexp], own: Option<usize>, said: &Ports) -> R<Vec<Pin>> {
        let mut pins = Vec::new();
        for p in written {
            for pin in self.pins_named(p, own, said)? {
                if pins.contains(&pin) {
                    return self.port_err(p, format!("'{}' is named twice", said.name(pin)));
                }
                pins.push(pin);
            }
        }
        match pins.is_empty() {
            true => self.port_err(at, format!("{at} names no pins")),
            false => Ok(pins),
        }
    }

    /// Volts or amps, by their unit: `false` where `e` is another word.
    fn volts_or_amps(&mut self, head: &str, e: &Sexp, into: &mut Amounts) -> R<bool> {
        if let Some(("range", points)) = e.head_args().filter(|(word, args)| *word == "range" && args.len() > 2) {
            return self.curve(head, e, points, into).map(|_| true);
        }
        if let Some(("range", [lo, hi])) = e.head_args() {
            let ends = [self.amount(lo, Quantity::Voltage, "a range of volts")?, self.amount(hi, Quantity::Voltage, "a range of volts")?];
            if let [Some(l), Some(h)] = ends.map(|n| self.load_value(n))
                && l > h
            {
                return self.fact_err(e, head, format!("the range {l}V to {h}V runs from its most to its least"));
            }
            if into.volts.replace(ends).is_some() {
                return self.fact_err(e, head, "its volts are said twice");
            }
            return Ok(true);
        }
        if e.sym().is_some_and(|s| !self.names_amount(s)) {
            return Ok(false);
        }
        let of = match self.eval(e, &mut self.arg_env())? {
            Value::Field(_, Some(said)) => said.read().map(|r| r.0),
            _ => None,
        };
        let twice = match of {
            Some(Quantity::Voltage) => {
                let v = self.amount(e, Quantity::Voltage, "volts")?;
                into.volts.replace([v, v]).is_some()
            }
            Some(Quantity::Current) => {
                let a = self.amount(e, Quantity::Current, "amps")?;
                into.amps.replace(a).is_some()
            }
            _ => return self.fact_err(e, head, format!("({head} ...) takes volts and amps, each with its unit, and {e} is neither")),
        };
        match twice {
            true => self.fact_err(e, head, "its volts or amps are said twice"),
            false => Ok(true),
        }
    }

    /// Points of volts and amps, by turns: the volts rise, and two at the same volts are a step.
    fn curve(&mut self, head: &str, e: &Sexp, points: &[Sexp], into: &mut Amounts) -> R<()> {
        if !matches!(head, "gives" | "takes") || !points.len().is_multiple_of(2) {
            return self.fact_err(e, head, format!("{e} is neither (range 9V 36V) nor, of what gives or takes, amps by volts, (range 9V 6.2A 24V 3A)"));
        }
        if !into.curve.is_empty() {
            return self.fact_err(e, head, "its amps are said twice");
        }
        for point in points.chunks(2) {
            let point = [self.amount(&point[0], Quantity::Voltage, "volts")?, self.amount(&point[1], Quantity::Current, "amps")?];
            into.curve.push(point);
        }
        let volts: Vec<f64> = into.curve.iter().filter_map(|p| self.load_value(p[0])).collect();
        if volts.windows(2).any(|v| v[0] > v[1]) || volts.windows(3).any(|v| v[0] == v[2]) || volts.first() == volts.last() && !volts.is_empty() {
            return self.fact_err(e, head, "its volts rise from point to point, and two points at the same volts are a step");
        }
        Ok(())
    }

    /// Amps, and beside them `(range 20degC 27A 65degC 23A)`, those a maker gives by how warm it is there. It falls as that rises.
    fn by_heat(&mut self, args: &[Sexp], word: &str, at: &Sexp, head: &str) -> R<ByHeat> {
        let (rated, e) = match args {
            [one] if one.head_args().is_none_or(|(h, _)| h != "range") => return Ok(ByHeat::One(self.amount(one, Quantity::Current, word)?)),
            [rated, range] => (self.amount(rated, Quantity::Current, word)?, range),
            _ => return self.unrated(at, word, head),
        };
        self.heat_table(rated, e, word, head)
    }

    fn unrated<T>(&self, at: &Sexp, word: &str, head: &str) -> R<T> {
        self.fact_err(at, head, format!("say its {word} at any temperature first, and then by how warm it is there: 30A (range 20degC 27A 65degC 23A)"))
    }

    fn heat_table(&mut self, rated: NodeId, e: &Sexp, word: &str, head: &str) -> R<ByHeat> {
        let Some(("range", points)) = e.head_args() else { return self.fact_err(e, head, format!("'{e}' is no (range 20degC 27A 65degC 23A)")) };
        let points = self.heat_points(points, Some(Quantity::Current), word, e, head)?;
        let amps: Vec<f64> = points.iter().filter_map(|p| self.load_value(p[1])).collect();
        match amps.windows(2).any(|a| a[0] < a[1]) {
            true => self.fact_err(e, head, format!("its {word} rises as it gets warmer")),
            false => Ok(ByHeat::Points { rated, at: points }),
        }
    }

    /// Points of degC and an amount, by turns or as a list of pairs, the degC rising. No unit is a share.
    fn heat_points(&mut self, args: &[Sexp], unit: Option<Quantity>, word: &str, at: &Sexp, head: &str) -> R<Vec<[NodeId; 2]>> {
        let mut said: Vec<(Value, &Sexp)> = vec![];
        for a in args {
            match self.eval(a, &mut self.arg_env())? {
                Value::Vec(pairs) => {
                    for pair in pairs.iter() {
                        let Value::Vec(pair) = pair else { return self.fact_err(a, head, format!("{a} is no list of pairs, (vec (vec 20degC 27A) ...)")) };
                        said.extend(pair.iter().map(|v| (v.clone(), a)));
                    }
                }
                v => said.push((v, a)),
            }
        }
        if said.is_empty() || !said.len().is_multiple_of(2) {
            return self.fact_err(at, head, format!("{at} says its {word} by how warm it is, each with its degC: 20degC, what it is there, 65degC, what it is there"));
        }
        let mut out = vec![];
        for pair in said.chunks(2) {
            let mut point = [NodeId::default(); 2];
            for (k, q) in [Some(Quantity::Temperature), unit].into_iter().enumerate() {
                let (mut v, a) = pair[k].clone();
                match q {
                    Some(q) => self.fits(&mut v, a, q, word)?,
                    None if matches!(v, Value::Field(_, Some(_))) => return self.fact_err(a, head, format!("the share it gives is a number from 0 to 1, not {a}")),
                    None => {}
                }
                point[k] = self.as_field(v, a)?;
                if self.g.depends_on_spatial_or_t(point[k]) {
                    return Err(self.err(a, format!("{word} is a number of constants and params, not a field of x y z or t")));
                }
            }
            if self.load_value(point[1]).is_some_and(|v| !(v >= 0.0 && v.is_finite()) || unit.is_none() && v > 1.0) {
                return self.fact_err(at, head, if unit.is_none() { "the share it gives is a number from 0 to 1".into() } else { format!("its {word} is not under 0") });
            }
            out.push(point);
        }
        let warm: Vec<f64> = out.iter().filter_map(|p| self.load_value(p[0])).collect();
        match warm.windows(2).any(|t| t[0] >= t[1]) {
            true => self.fact_err(at, head, "it gets warmer from point to point"),
            false => Ok(out),
        }
    }

    /// One amount in a word of its own, `(trip 10A)`.
    fn worded(&mut self, args: &[Sexp], q: Quantity, word: &str, at: &Sexp, head: &str, slot: &mut Option<NodeId>) -> R<()> {
        let [e] = args else { return self.fact_err(at, head, format!("({word} ...) takes one number")) };
        match slot.replace(self.amount(e, q, word)?) {
            Some(_) => self.fact_err(at, head, format!("more than one ({word} ...)")),
            None => Ok(()),
        }
    }

    fn fact_said(&mut self, c: &Sexp, head: &str, args: &[Sexp], own: Option<usize>, said: &Ports, whens: &mut Vec<(When, Sexp)>) -> R<Vec<Says>> {
        let bad = |me: &Doc, o: &Sexp| me.fact_err(o, head, format!("'{o}' is no part of ({head} ...)"));
        let Some((first, rest)) = args.split_first() else { return self.fact_err(c, head, format!("({head} ...) names pins")) };
        let mut amounts = Amounts::default();
        let mut when = Vec::new();
        Ok(vec![match head {
            "gives" if first.sym() == Some("?") => {
                let Some(k) = own.filter(|&k| said.ports[k].pins.len() == 2 && rest.is_empty()) else {
                    return self.fact_err(c, head, "write (gives ?) alone inside a two-pin port whose + and - are unidentified");
                };
                Says::UnknownPolarity([(k, 0), (k, 1)])
            }
            "gives" => {
                let pins = self.supply(first, head, own, said)?;
                let mut nominal = None;
                let (mut trip, mut most, mut of, mut shared, mut share, mut share_when) = (None, None, None, false, vec![], vec![]);
                for o in rest {
                    match o.head_args() {
                        Some(("trip", a)) => self.worded(a, Quantity::Current, "trip", o, head, &mut trip)?,
                        Some(("most", a)) => self.worded(a, Quantity::Current, "most", o, head, &mut most)?,
                        Some(("shared", [])) => shared = true,
                        Some(("ambient", points)) if share.is_empty() => {
                            let (points, mounted) = match points.split_last().and_then(|(last, points)| Some((points, last, last.head_args()?))) {
                                Some((points, last, ("when", a))) => (points, Some((last, a))),
                                _ => (points, None),
                            };
                            share = self.heat_points(points, None, "ambient", o, head)?;
                            if let Some((last, a)) = mounted {
                                share_when = self.when(last, a, own, said, whens)?;
                                if !matches!(share_when[..], [When::State(_)]) {
                                    return self.fact_err(last, head, "what it gives by how warm it is goes by how it is mounted, one state of (states ...)");
                                }
                            }
                        }
                        Some(("nominal", [why, v @ ..])) if nominal.is_none() && v.len() <= 1 => {
                            let SK::Str(why) = &why.k else { return bad(self, o) };
                            let example = v.first().map(|v| self.amount(v, Quantity::Voltage, "example voltage")).transpose()?;
                            nominal = Some((why.clone(), example));
                        }
                        Some(("when", a)) if when.is_empty() => when = self.when(o, a, own, said, whens)?,
                        None if of.is_none() && current(o).is_some() => of = current(o),
                        _ if self.volts_or_amps(head, o, &mut amounts)? => {}
                        _ => return bad(self, o),
                    }
                }
                let volts = amounts.volts;
                if nominal.is_some() && !matches!(volts, Some([lo, hi]) if lo == hi) {
                    return self.fact_err(c, head, "nominal goes with one voltage, in place of a known range");
                }
                if !amounts.curve.is_empty() && amounts.amps.is_some() {
                    return self.fact_err(c, head, "its amps are said twice");
                }
                if !amounts.curve.is_empty() && !when.iter().any(|w| matches!(w, When::Powered(_))) {
                    return self.fact_err(c, head, "the volts of a source's (range 85V 3.6A 115V 4.5A) are those on its input: say which, (when (powered in/l in/n))");
                }
                if trip.is_some() && most.is_some() {
                    return self.fact_err(c, head, "overloaded, a source stays off, (trip 10A), or goes on feeding, (most 12A)");
                }
                Says::Gives { pins, volts, nominal, amps: amounts.amps, curve: amounts.curve, share, share_when, trip, most, ac: of == Some(Current::Ac), shared, when }
            }
            "takes" => {
                let known = first.sym() != Some("?");
                let pins = match own {
                    _ if known => self.supply(first, head, own, said)?,
                    Some(k) if said.ports[k].pins.len() > 1 => (0..said.ports[k].pins.len()).map(|i| (k, i)).collect(),
                    _ => return self.fact_err(first, head, "? stands for the pins of a port, inside it, where nobody publishes which is which"),
                };
                let mut load = None;
                let (mut typical, mut typical_peak) = (None, false);
                let mut duration = None;
                let (mut peak, mut of, mut either_way, mut alone) = (None, None, false, false);
                let mut waits = Vec::new();
                for o in rest {
                    match o.head_args() {
                        Some(("load", [kind])) if load.is_none() => {
                            load = Some(match kind.sym() {
                                Some("coil") => LoadKind::Coil,
                                Some("resistive") => LoadKind::Resistive,
                                Some("motor") => LoadKind::Motor,
                                _ => return self.fact_err(o, head, "say (load coil), (load motor) or (load resistive)"),
                            });
                        }
                        Some(("peak", mut a)) => {
                            if let [amps @ .., kind] = a
                                && !amps.is_empty()
                                && kind.sym() == Some("typical")
                            {
                                typical_peak = true;
                                a = amps;
                            }
                            if let [amps, t] = a {
                                duration = Some(self.amount(t, Quantity::Time, "duration of the peak")?);
                                a = std::slice::from_ref(amps);
                            }
                            self.worded(a, Quantity::Current, "peak", o, head, &mut peak)?;
                        }
                        Some(("typical", [maker, v @ ..])) if typical.is_none() && v.len() <= 1 => {
                            let SK::Str(maker) = &maker.k else { return bad(self, o) };
                            let at = v.first().map(|v| self.amount(v, Quantity::Voltage, "test voltage")).transpose()?;
                            typical = Some((maker.clone(), at));
                        }
                        None if o.sym() == Some("typical") && typical.is_none() => typical = Some((String::new(), None)),
                        Some(("when", a)) if when.is_empty() => {
                            when = self.when(o, a, own, said, &mut waits)?;
                            if !matches!(when[..], [When::State(_)]) {
                                return self.fact_err(o, head, "what a part takes goes by how one switch is set, a state of (states ...), and by nothing else");
                            }
                            whens.append(&mut waits);
                        }
                        None if of.is_none() && current(o).is_some() => of = current(o),
                        None if o.sym() == Some("either-way") => either_way = true,
                        None if o.sym() == Some("alone") => alone = true,
                        _ if self.volts_or_amps(head, o, &mut amounts)? => {}
                        _ => return bad(self, o),
                    }
                }
                if let [first, .., last] = amounts.curve[..] {
                    if amounts.volts.is_some() || amounts.amps.is_some() {
                        return self.fact_err(c, head, "its volts or amps are said twice");
                    }
                    amounts.volts = Some([first[0], last[0]]);
                }
                if typical.is_some() && amounts.amps.is_none() && amounts.curve.is_empty() {
                    return self.fact_err(c, head, "typical needs a running current, as in 2A typical, or put it inside (peak 3A typical)");
                }
                self.rises(c, head, ("amps", amounts.amps), ("peak", peak))?;
                if !when.is_empty() && amounts.volts.is_none() {
                    return self.fact_err(c, head, "a switch sets which volts a part takes: say them, (range 90V 132V), beside the (when ...)");
                }
                Says::Takes {
                    pins,
                    known,
                    either_way,
                    alone,
                    volts: amounts.volts,
                    amps: amounts.amps,
                    curve: amounts.curve,
                    peak,
                    typical,
                    typical_peak,
                    duration,
                    load,
                    ac: of == Some(Current::Ac),
                    when,
                }
            }
            "signal" => {
                let pin = self.pin_named(first, own, said)?;
                let Some((way, rest)) = rest.split_first() else { return self.fact_err(c, head, "a signal is in, out or both") };
                let way = match way.sym() {
                    Some("in") => Way::In,
                    Some("out") => Way::Out,
                    Some("both") => Way::Both,
                    _ => return self.fact_err(way, head, format!("a signal is in, out or both, not {way}")),
                };
                let mut s = Signal {
                    pin,
                    way,
                    volts: None,
                    high: None,
                    name: None,
                    drives: None,
                    pulled: None,
                    pull_ohms: None,
                    leakage: None,
                    no_pull: false,
                    can_pull_up: false,
                    undriven: None,
                    stands: None,
                };
                for o in rest {
                    let level = |a: &Sexp| match a.sym() {
                        Some("low") => Some(Level::Low),
                        Some("high") => Some(Level::High),
                        _ => None,
                    };
                    let (fits, twice) = match o.head_args() {
                        Some(("range", [_, _])) => {
                            self.volts_or_amps(head, o, &mut amounts)?;
                            s.high = amounts.volts;
                            (way != Way::Out, false)
                        }
                        Some(("sinks", [])) => (way != Way::In, s.drives.replace(Drives::Sinks).is_some()),
                        Some(("sources", [])) => (way != Way::In, s.drives.replace(Drives::Sources).is_some()),
                        Some((word @ ("pulled-up" | "pulled-down"), args)) => {
                            let pull = if word == "pulled-up" { Level::High } else { Level::Low };
                            if !args.is_empty() {
                                self.worded(args, Quantity::Resistance, word, o, head, &mut s.pull_ohms)?;
                                if s.pull_ohms.and_then(|r| self.load_value(r)) == Some(0.) {
                                    return self.fact_err(o, head, "give a positive pull resistance");
                                }
                            }
                            (way != Way::Out, s.no_pull || s.can_pull_up || s.pulled.replace(pull).is_some())
                        }
                        Some(("leakage", a)) => {
                            self.worded(a, Quantity::Current, "leakage", o, head, &mut s.leakage)?;
                            (way != Way::Out, false)
                        }
                        Some(("no-pull", [])) => (way != Way::Out, s.pulled.is_some() || s.can_pull_up || std::mem::replace(&mut s.no_pull, true)),
                        Some(("can-pull-up", [])) => (way != Way::Out, s.pulled.is_some() || s.no_pull || std::mem::replace(&mut s.can_pull_up, true)),
                        Some(("undriven", [l])) if level(l).is_some() => (way != Way::Out, std::mem::replace(&mut s.undriven, level(l)).is_some()),
                        Some(("stands", a)) => {
                            self.worded(a, Quantity::Voltage, "stands", o, head, &mut s.stands)?;
                            (true, false)
                        }
                        _ if self.volts_or_amps(head, o, &mut amounts)? => (true, false),
                        None if o.sym().is_some() => (true, s.name.replace(self.pin_name(o)?).is_some()),
                        _ => return bad(self, o),
                    };
                    if !fits {
                        return self.fact_err(o, head, format!("{o} is not said of an {}", if way == Way::In { "in" } else { "out" }));
                    }
                    if twice {
                        return self.fact_err(o, head, format!("{o} says again, or otherwise, what is already said"));
                    }
                }
                if way == Way::Out && s.stands.is_some() && s.drives != Some(Drives::Sinks) {
                    return self.fact_err(c, head, "only an out that sinks can say what pull-up voltage it stands");
                }
                if amounts.amps.is_some() {
                    return self.fact_err(c, head, "a signal level takes volts, not amps");
                }
                if s.high.is_none() {
                    s.volts = amounts.volts.map(|[v, _]| v);
                }
                Says::Signal(s)
            }
            "flyback" => {
                let [a, k, tail @ ..] = args else { return self.fact_err(c, head, "name both pins of the flyback path") };
                let pair = [self.pin_named(a, own, said)?, self.pin_named(k, own, said)?];
                if pair[0] == pair[1] {
                    return self.fact_err(c, head, "the two ends of a flyback path must be different pins");
                }
                match tail {
                    [] => Says::Flyback(pair),
                    [mode] if matches!(mode.sym(), Some("clamp" | "either-way")) => Says::Clamp { pins: pair, either_way: mode.sym() == Some("either-way") },
                    _ => return self.fact_err(c, head, "after the two pins say clamp or either-way, or leave it out for a diode"),
                }
            }
            "earth" => {
                let pin = self.pin_named(first, own, said)?;
                let origin = match rest {
                    [] => false,
                    [o] if o.sym() == Some("origin") => true,
                    [o, ..] => return bad(self, o),
                };
                Says::Earth { pin, origin }
            }
            "limit" => {
                // Inside a port the amps may come first: then it is each contact's.
                let each = own.is_some() && !self.names_pins(first, own, said);
                let pins = if each { (0..said.ports[own.unwrap()].pins.len()).map(|i| (own.unwrap(), i)).collect() } else { self.pin_set(first, own, said)? };
                let (mut of, mut warm, mut duty) = (None, None, None);
                for o in if each { args } else { rest } {
                    if let Some(("duty", [d, opts @ ..])) = o.head_args()
                        && duty.is_none()
                    {
                        let exact = match opts {
                            [] => false,
                            [x] if x.sym() == Some("exact") => true,
                            _ => return bad(self, o),
                        };
                        let (load, kind) = match d.sym() {
                            Some("AC1") => (LoadKind::Resistive, Some(Current::Ac)),
                            Some("DC1") => (LoadKind::Resistive, Some(Current::Dc)),
                            Some("AC15") => (LoadKind::Coil, Some(Current::Ac)),
                            Some("DC13") => (LoadKind::Coil, Some(Current::Dc)),
                            Some("motor") => (LoadKind::Motor, None),
                            _ => return self.fact_err(o, head, "give AC1, DC1, AC15, DC13 or motor as the switching duty"),
                        };
                        duty = Some(((load, exact), kind));
                    } else if of.is_none() && current(o).is_some() {
                        of = current(o);
                    } else if each && warm.is_none() && matches!(o.head_args(), Some(("range", _))) {
                        warm = Some(o);
                    } else if !self.volts_or_amps(head, o, &mut amounts)? {
                        return bad(self, o);
                    }
                }
                let amps = match (amounts.amps, warm) {
                    (Some(rated), Some(range)) => Some(self.heat_table(rated, range, "limit", head)?),
                    (None, Some(_)) => return self.unrated(c, "limit", head),
                    (amps, None) => amps.map(ByHeat::One),
                };
                match amounts {
                    Amounts { volts: None, .. } if amps.is_none() => return self.fact_err(c, head, "a limit is of amps, volts or both"),
                    Amounts { volts: Some([lo, hi]), .. } if lo != hi => return self.fact_err(c, head, "a limit is one number of volts"),
                    Amounts { volts, .. } => {
                        if let Some((_, kind)) = duty
                            && (amps.is_none() || volts.is_none() || of.is_none() || kind.is_some() && kind != of)
                        {
                            return self.fact_err(c, head, "give amps, volts and matching ac or dc with a switching duty");
                        }
                        Says::Limit { pins, each, amps, volts: volts.map(|v| v[0]), of, duty: duty.map(|(d, _)| d) }
                    }
                }
            }
            "joins" => {
                let many = args.iter().take_while(|a| a.list().is_none()).count();
                let mut by = By::Copper;
                for o in &args[many..] {
                    match o.head_args() {
                        Some(("opens", a)) if by == By::Copper => {
                            let mut opening = None;
                            let (mut hold, mut trip, mut ac, mut dc) = (None, None, None, None);
                            let mut args = a.iter().peekable();
                            while let Some(x) = args.next() {
                                match x.head_args() {
                                    Some((word @ ("hold" | "trip"), said)) => {
                                        let amps = self.by_heat(said, word, x, head)?;
                                        if (if word == "hold" { &mut hold } else { &mut trip }).replace(amps).is_some() {
                                            return self.fact_err(x, head, format!("more than one ({word} ...)"));
                                        }
                                    }
                                    Some(("at", [amps, earliest, latest])) if opening.is_none() => {
                                        let at = self.amount(amps, Quantity::Current, "opening current")?;
                                        let lo = self.amount(earliest, Quantity::Time, "earliest opening")?;
                                        let hi = self.amount(latest, Quantity::Time, "latest opening")?;
                                        if self.load_value(at) == Some(0.) || self.load_value(lo).zip(self.load_value(hi)).is_some_and(|(a, b)| a > b) {
                                            return self.fact_err(x, head, "give a positive test current and opening times in order");
                                        }
                                        opening = Some([at, lo, hi]);
                                    }
                                    Some(("at", _)) => return self.fact_err(x, head, "give one opening window (at 10A 150ms 5s)"),
                                    _ => {
                                        let v = self.amount(x, Quantity::Voltage, "a fuse's breaking voltage")?;
                                        let kind = args.next_if(|y| current(y).is_some()).and_then(current);
                                        if kind != Some(Current::Dc) && ac.replace(v).is_some() || kind != Some(Current::Ac) && dc.replace(v).is_some() {
                                            return self.fact_err(x, head, "give one breaking voltage, or one of each kind: 250V ac 150V dc");
                                        }
                                    }
                                }
                            }
                            self.holds_below(o, head, &hold, &trip)?;
                            if let Some([test, ..]) = opening {
                                // (The coldest it holds the most.)
                                let Some(holds) = hold.as_ref().map(|h| match h {
                                    ByHeat::One(a) => vec![*a],
                                    ByHeat::Points { rated, at } => vec![*rated, at[0][1]],
                                }) else {
                                    return self.fact_err(o, head, "give the hold current with an opening time");
                                };
                                if holds.into_iter().any(|h| self.load_value(h).zip(self.load_value(test)).is_some_and(|(a, b)| a >= b)) {
                                    return self.fact_err(o, head, "the opening current must exceed what the fuse holds");
                                }
                            }
                            by = By::Opens { hold, trip, opening, ac, dc };
                        }
                        Some(("ohms", [r])) if by == By::Copper => {
                            // The word says the unit: a bare number is ohms.
                            let f = match self.eval(r, &mut self.arg_env())? {
                                Value::Field(f, None) if !self.g.depends_on_spatial_or_t(f) => f,
                                _ => self.amount(r, Quantity::Resistance, "ohms")?,
                            };
                            by = By::Ohms(f);
                        }
                        Some(("when", a)) if when.is_empty() => when = self.when(o, a, own, said, whens)?,
                        _ => return bad(self, o),
                    }
                }
                let ends = args[..many].iter().map(|e| Ok((e, self.pins_named(e, own, said)?))).collect::<R<Vec<_>>>()?;
                if ends.len() < 2 || (by != By::Copper && ends.len() != 2) {
                    let what = if by == By::Copper { "two pins or more" } else { "the two ends of a fuse or a resistor" };
                    return self.fact_err(c, head, format!("(joins ...) names {what}"));
                }
                let groups = self.joined(&ends, said)?;
                return Ok(groups.into_iter().map(|pins| Says::Joins { pins, by: by.clone(), when: when.clone() }).collect());
            }
            _ => Says::Unused { pins: self.pins_each(c, args, own, said)? },
        }])
    }

    /// What `ends` join: the pins themselves, or of ports the pins of one name.
    fn joined(&self, ends: &[(&Sexp, Vec<Pin>)], said: &Ports) -> R<Vec<Vec<Pin>>> {
        let (first, pins) = &ends[0];
        let mut groups: Vec<Vec<Pin>> = pins.iter().map(|p| vec![*p]).collect();
        let name = |(port, pin): Pin| said.ports[port].pins[pin].name.as_str();
        let row = |pins: &[Pin]| pins.iter().map(|p| name(*p)).collect::<Vec<_>>().join(" ");
        for (e, more) in &ends[1..] {
            for g in &mut groups {
                let like = if pins.len() == 1 && more.len() == 1 { Some(&more[0]) } else { more.iter().find(|p| name(**p) == name(g[0])) };
                let Some(like) = like.filter(|_| more.len() == pins.len()) else {
                    return self.fact_err(
                        e,
                        "joins",
                        format!("'{first}' has the pins {}, and '{e}' {}: ports join where both have the same names. Join these pin by pin", row(pins), row(more)),
                    );
                };
                if g.contains(like) {
                    return self.fact_err(e, "joins", format!("'{}' is joined to itself", said.name(*like)));
                }
                g.push(*like);
            }
        }
        Ok(groups)
    }

    /// Whether `e` names pins, where it may be an amount instead: `(+ -)` is pins of a port that has them.
    fn names_pins(&self, e: &Sexp, own: Option<usize>, said: &Ports) -> bool {
        if self.pin_set(e, own, said).is_ok() {
            return true;
        }
        let amount = |x: &Sexp| matches!(x.k, SK::Num(_, Some(_), _));
        match e.list() {
            Some(l) => !l.iter().any(|x| amount(x) || x.list().is_some()) && !l.first().and_then(Sexp::sym).is_some_and(|h| self.calls(h)),
            None => !amount(e) && !e.sym().is_some_and(|s| self.names_amount(s)),
        }
    }

    /// Whether the word `s` is a def's, a param's or an argument's, with a unit: any other is a name, of a pin or a signal.
    fn names_amount(&self, s: &str) -> bool {
        let value = self.args.iter().rev().find(|(k, _)| k == s).map(|(_, v)| v).or_else(|| self.def(s));
        matches!(value, Some(Value::Field(_, Some(_)))) || self.param_index(s).is_some_and(|k| self.param_said.contains_key(&k))
    }

    /// A source's or a load's pins: two at least, since current comes back.
    fn supply(&self, e: &Sexp, head: &str, own: Option<usize>, said: &Ports) -> R<Vec<Pin>> {
        let pins = self.pin_set(e, own, said)?;
        match pins.len() {
            0 | 1 => self.fact_err(e, head, format!("({head} ...) is of two pins or more: name the return as well, + before -")),
            _ => Ok(pins),
        }
    }

    /// What a fuse holds is less than what it opens by: as it is rated, and at each temperature either is given at.
    fn holds_below(&self, at: &Sexp, head: &str, hold: &Option<ByHeat>, trip: &Option<ByHeat>) -> R<()> {
        let (Some(hold), Some(trip)) = (hold, trip) else { return Ok(()) };
        let points = |of: &ByHeat| -> Option<Vec<(f64, f64)>> {
            match of {
                ByHeat::One(a) => Some(vec![(f64::NEG_INFINITY, self.load_value(*a)?), (f64::INFINITY, self.load_value(*a)?)]),
                // (Its rating beside them is asked of apart.)
                ByHeat::Points { at, .. } => at.iter().map(|p| self.load_value(p[0]).zip(self.load_value(p[1]))).collect(),
            }
        };
        let rated = |of: &ByHeat| match of {
            ByHeat::One(a) | ByHeat::Points { rated: a, .. } => self.load_value(*a),
        };
        let over = |holds: f64, opens: f64, there: String| self.fact_err(at, head, format!("its hold, {holds}A, is not under its trip, {opens}A{there}"));
        if let (Some(holds), Some(opens)) = (rated(hold), rated(trip))
            && holds >= opens
        {
            return over(holds, opens, String::new());
        }
        let (Some(hold), Some(trip)) = (points(hold), points(trip)) else { return Ok(()) };
        for &(c, _) in hold.iter().chain(&trip) {
            // (It falls as that rises: between two points it holds no less than at the warmer, and opens by no more than at the colder.)
            if let (Some(&(_, holds)), Some(&(_, opens))) =
                (hold.iter().find(|p| p.0 >= c).filter(|_| hold[0].0 <= c), trip.iter().rfind(|p| p.0 <= c).filter(|_| trip[trip.len() - 1].0 >= c))
                && holds >= opens
            {
                return over(holds, opens, format!(" at {c} degC"));
            }
        }
        Ok(())
    }

    fn rises(&self, at: &Sexp, head: &str, (low, a): (&str, Option<NodeId>), (high, b): (&str, Option<NodeId>)) -> R<()> {
        match [a, b].map(|n| n.and_then(|n| self.load_value(n))) {
            [Some(a), Some(b)] if a > b => self.fact_err(at, head, format!("its {low}, {a}A, is over its {high}, {b}A")),
            _ => Ok(()),
        }
    }

    fn when(&self, at: &Sexp, args: &[Sexp], own: Option<usize>, said: &Ports, whens: &mut Vec<(When, Sexp)>) -> R<Vec<When>> {
        if args.is_empty() {
            return Err(self.err_hint(at, "a condition", Some(WHEN.into())));
        }
        let each = args.iter().map(|c| {
            let when = match c.head_args() {
                None if c.list().is_none() => When::State(self.pin_name(c)?),
                Some(("powered", pins @ [_, ..])) => When::Powered(self.pins_each(c, pins, own, said)?),
                Some(("unpowered", pins @ [_, ..])) => When::Unpowered(self.pins_each(c, pins, own, said)?),
                Some(("high", [p])) => When::Input(self.pin_named(p, own, said)?, Level::High),
                Some(("low", [p])) => When::Input(self.pin_named(p, own, said)?, Level::Low),
                _ => return Err(self.err_hint(c, format!("'{c}' is no condition"), Some(WHEN.into()))),
            };
            whens.push((when.clone(), at.clone()));
            Ok(when)
        });
        each.collect()
    }

    /// A condition rests on something the part says of itself.
    fn when_stands(&self, when: &When, said: &Ports, at: &Sexp) -> R<()> {
        let missing = match when {
            When::State(s) if !said.states.iter().flatten().any(|n| n == s) => {
                format!("the part has no state '{s}'. {}", choices(s, "Its states", said.states.iter().flatten().map(String::as_str)))
            }
            When::Powered(set) | When::Unpowered(set)
                if !said.facts.iter().any(|f| matches!(&f.says, Says::Takes { pins, .. } if pins.len() == set.len() && set.iter().all(|p| pins.contains(p)))) =>
            {
                "no (takes ...) says what load is on those pins".to_string()
            }
            When::Input(pin, _) if !said.facts.iter().any(|f| matches!(&f.says, Says::Signal(s) if s.pin == *pin && s.way != Way::Out)) => {
                format!("no (signal {} in ...) says that pin is an input", said.name(*pin))
            }
            _ => return Ok(()),
        };
        Err(self.err_hint(at, missing, Some(WHEN.into())))
    }
}
